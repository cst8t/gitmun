use super::*;
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

const STORE: &str = "gitmun-worktree-archives";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    pub id: String,
    pub path: String,
    pub head: Option<String>,
    pub branch: Option<String>,
    pub digest: String,
}

#[derive(Debug, Serialize)]
pub struct Review {
    #[serde(flatten)]
    pub candidate: Candidate,
    pub blocker: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Outcome {
    path: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Archive {
    version: u8,
    pub archive_id: String,
    created_at: u64,
    #[serde(flatten)]
    pub registration: Candidate,
    checksum: String,
}

fn code(error: GitError) -> String {
    match error {
        GitError::InvalidInput(message) => {
            message.trim_start_matches("GITMUN_WORKTREE_").to_owned()
        }
        _ => "DAMAGED".into(),
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && !id.contains(['/', '\\', ':', '\0'])
        && !id.ends_with([' ', '.'])
        && Path::new(id).file_name() == Some(id.as_ref())
}

fn same_path(a: &Path, b: &Path) -> bool {
    a == b
        || a.to_string_lossy().replace('\\', "/").to_lowercase()
            == b.to_string_lossy().replace('\\', "/").to_lowercase()
}

pub(super) fn checkout_exists(path: &Path) -> GitResult<bool> {
    checked_path(path)?;
    if !path.is_absolute()
        || path.components().any(|part| {
            part == Component::ParentDir || part.as_os_str().eq_ignore_ascii_case(".git")
        })
    {
        return Err(invalid("PATH"));
    }
    for ancestor in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        match metadata(ancestor)? {
            Some(meta) if meta.is_dir() => (),
            Some(_) => return Err(invalid("PATH")),
            None => return Ok(false),
        }
    }
    Ok(true)
}

fn digest(dir: &Path) -> GitResult<String> {
    tree_digest(dir, false)
}

fn tree_digest(dir: &Path, skip_lock: bool) -> GitResult<String> {
    fn visit(dir: &Path, hash: &mut Sha256, skip_lock: bool) -> GitResult<()> {
        let mut entries = fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| invalid("ENCODING"))?;
            if skip_lock && name == "locked" {
                continue;
            }
            let meta = metadata(&path)?.ok_or_else(|| invalid("CHANGED"))?;
            hash.update((name.len() as u64).to_be_bytes());
            hash.update(name);
            if meta.is_dir() {
                hash.update(b"d");
                visit(&path, hash, false)?;
            } else {
                hash.update(b"f");
                hash.update(meta.len().to_be_bytes());
                if std::io::copy(&mut fs::File::open(path)?, hash)? != meta.len() {
                    return Err(invalid("CHANGED"));
                }
            }
        }
        hash.update(0u64.to_be_bytes());
        Ok(())
    }
    if !metadata(dir)?.is_some_and(|m| m.is_dir()) {
        return Err(invalid("DAMAGED"));
    }
    let mut hash = Sha256::new();
    visit(dir, &mut hash, skip_lock)?;
    Ok(format!("{:x}", hash.finalize()))
}

fn validate(
    common: &Path,
    tree: &WorktreeInfo,
    id: &str,
    open: &[PathBuf],
    exclusions: &[u8],
) -> GitResult<String> {
    let path = Path::new(&tree.path);
    let dir = common.join("worktrees").join(id);
    if !valid_id(id)
        || tree.is_main
        || tree.is_bare
        || path.starts_with(common)
        || (!tree.is_detached && tree.branch.is_none())
    {
        return Err(invalid("DAMAGED"));
    }
    if tree.is_locked || metadata(&dir.join("locked"))?.is_some() {
        return Err(invalid("LOCKED"));
    }
    if checkout_exists(path)? || !tree.is_prunable {
        return Err(invalid("CHANGED"));
    }
    ensure_unused(path, open)?;
    protect_modules(&dir)?;
    if let Some(reason) = operation_blocker(&dir)? {
        return Err(invalid(reason));
    }
    if !metadata(&dir.join("commondir"))?.is_some_and(|m| m.is_file())
        || fs::read_to_string(dir.join("commondir"))?.trim_end() != "../.."
        || tree.head.is_none()
        || !dir.join("index").is_file()
    {
        return Err(invalid("DAMAGED"));
    }
    let hash = digest(&dir).map_err(|e| {
        if fs::File::open(dir.join("logs/HEAD"))
            .is_err_and(|err| err.kind() != std::io::ErrorKind::NotFound)
        {
            invalid("REFLOGCHECK")
        } else {
            e
        }
    })?;
    if detached_work(common, tree)?
        || !git(
            &dir,
            &[
                "--git-dir=.",
                "diff",
                "--cached",
                "--name-only",
                "--ignore-submodules=none",
                "-z",
                "--",
            ],
        )?
        .is_empty()
    {
        return Err(invalid("RECOVERABLE"));
    }
    protect_history(&dir, &tree.path, exclusions)?;
    Ok(hash)
}

fn candidates(common: &Path, open: &[PathBuf]) -> GitResult<Vec<Review>> {
    let dirs = registrations(common)?;
    let trees = registered(common)?;
    let mut rows = Vec::new();
    let mut exclusions = None;
    for tree in trees.into_iter().filter(|t| !t.is_main && !t.is_bare) {
        let path = Path::new(&tree.path);
        if !tree.is_prunable && !matches!(checkout_exists(path), Ok(false)) {
            continue;
        }
        let id = dirs
            .iter()
            .find(|(_, p)| p.as_ref().is_ok_and(|p| p == path))
            .map(|(id, _)| id);
        let result = match (id, exclusions.get_or_insert_with(|| survivors(common))) {
            (None, _) => Err(invalid("DAMAGED")),
            (Some(id), Ok(input)) => validate(common, &tree, id, open, input),
            (Some(_), Err(_)) => Err(invalid("REFLOGCHECK")),
        };
        let (digest, blocker) = match result {
            Ok(hash) => (hash, None),
            Err(e) => (String::new(), Some(code(e))),
        };
        rows.push(Review {
            candidate: Candidate {
                id: id.unwrap_or(&tree.path).clone(),
                path: tree.path,
                head: tree.head,
                branch: tree.branch,
                digest,
            },
            blocker,
        });
    }
    Ok(rows)
}

pub fn preview(repo: &str, open: &[PathBuf]) -> GitResult<Vec<Review>> {
    let common = common_dir(Path::new(repo))?;
    let _lock = management_lock(&common)?;
    candidates(&common, open)
}

#[cfg(windows)]
pub(super) fn move_new(from: &Path, to: &Path) -> GitResult<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    // WRITE_THROUGH only. Neither replacement nor cross-volume copy is allowed.
    if unsafe { MoveFileExW(wide(from).as_ptr(), wide(to).as_ptr(), 8) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

#[cfg(unix)]
pub(super) fn move_new(from: &Path, to: &Path) -> GitResult<()> {
    use std::os::unix::ffi::OsStrExt;
    let path =
        |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(|_| invalid("PATH"));
    let (a, b) = (path(from)?, path(to)?);
    #[cfg(target_os = "linux")]
    let result = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(target_os = "macos")]
    let result = unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_EXCL) };
    if result != 0 {
        let error = std::io::Error::last_os_error();
        if !unsupported(&error) || metadata(to)?.is_some() {
            return Err(error.into());
        }
        // The management lock covers the gap between this check and the rename.
        fs::rename(from, to)?;
    }
    for dir in [from.parent(), to.parent()].into_iter().flatten() {
        match fs::File::open(dir)?.sync_all() {
            Err(error) if !unsupported(&error) => return Err(error.into()),
            _ => {}
        }
    }
    Ok(())
}

// NFS and 9p accept neither exclusive renames nor, in some versions, directory syncs.
#[cfg(unix)]
fn unsupported(error: &std::io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP)
    )
}

impl Archive {
    fn new(registration: Candidate) -> GitResult<Self> {
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|_| invalid("ARCHIVE"))?;
        let archive_id = random.iter().map(|b| format!("{b:02x}")).collect();
        let created_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| invalid("ARCHIVE"))?
            .as_secs();
        let mut record = Self {
            version: 1,
            archive_id,
            created_at,
            registration,
            checksum: String::new(),
        };
        record.checksum = record.hash()?;
        Ok(record)
    }

    fn hash(&self) -> GitResult<String> {
        let body = serde_json::to_vec(&(
            self.version,
            &self.archive_id,
            self.created_at,
            &self.registration,
        ))
        .map_err(|_| invalid("ARCHIVE"))?;
        Ok(format!("{:x}", Sha256::digest(body)))
    }

    fn head(&self) -> GitResult<&str> {
        self.registration
            .head
            .as_deref()
            .filter(|s| matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| invalid("DAMAGED"))
    }

    fn reference(&self) -> String {
        format!("refs/gitmun/worktree-archives/{}", self.archive_id)
    }
    fn stored(&self, common: &Path) -> PathBuf {
        common.join(STORE).join(&self.archive_id)
    }
    fn live(&self, common: &Path) -> PathBuf {
        common.join("worktrees").join(&self.registration.id)
    }

    fn verify_ref(&self, common: &Path) -> GitResult<()> {
        let out = git(
            common,
            &[
                "for-each-ref",
                "--format=%(objectname) %(symref)",
                &self.reference(),
            ],
        )?;
        if out != format!("{} \n", self.head()?).as_bytes() {
            return Err(invalid("ARCHIVEREF"));
        }
        Ok(())
    }

    fn verify(&self, common: &Path) -> GitResult<()> {
        self.verify_ref(common)?;
        if digest(&self.stored(common))? != self.registration.digest {
            return Err(invalid("INTEGRITY"));
        }
        Ok(())
    }

    fn finish(&self, common: &Path, journal: &Path) -> GitResult<()> {
        let reference = self.reference();
        let refs = git(common, &["for-each-ref", "--format=%(refname)", &reference])?;
        if !refs.is_empty() {
            self.verify_ref(common)?;
            git(
                common,
                &["update-ref", "--no-deref", "-d", &reference, self.head()?],
            )?;
        }
        fs::remove_file(journal)?;
        Ok(())
    }

    fn store(&self, common: &Path) -> GitResult<()> {
        let dir = self.stored(common);
        let live = self.live(common);
        let journal = dir.with_extension("pending");
        let mut file = tempfile::NamedTempFile::new_in(common.join(STORE))?;
        serde_json::to_writer(&mut file, self).map_err(|_| invalid("ARCHIVE"))?;
        file.as_file().sync_all()?;
        file.persist_noclobber(&journal).map_err(|e| e.error)?;
        let result = self.move_to_store(common, &live, &dir);
        if result.is_err() && metadata(&dir)?.is_none() {
            drop(self.finish(common, &journal));
        }
        result?;
        self.verify(common)?;
        move_new(&journal, &dir.with_extension("json"))
    }

    fn move_to_store(&self, common: &Path, live: &Path, dir: &Path) -> GitResult<()> {
        git(
            common,
            &[
                "update-ref",
                "--no-deref",
                &self.reference(),
                self.head()?,
                "",
            ],
        )?;
        self.verify_ref(common)?;
        if checkout_exists(Path::new(&self.registration.path))?
            || digest(live)? != self.registration.digest
        {
            return Err(invalid("CHANGED"));
        }
        move_new(live, dir)
    }
}

fn returned_checkout(record: &Archive, common: &Path) -> GitResult<bool> {
    let path = Path::new(&record.registration.path);
    if !checkout_exists(path)? {
        return Ok(false);
    }
    let link = path.join(".git");
    if !metadata(&link)?.is_some_and(|m| m.is_file()) {
        return Err(invalid("BACKLINK"));
    }
    let raw = fs::read_to_string(link)?;
    let value = raw
        .trim_end_matches(['\r', '\n'])
        .strip_prefix("gitdir: ")
        .ok_or_else(|| invalid("BACKLINK"))?;
    let mut destination = PathBuf::new();
    for part in path.join(value).components() {
        if part == Component::ParentDir {
            if !destination.pop() {
                return Err(invalid("BACKLINK"));
            }
        } else {
            destination.push(part);
            metadata(&destination)?;
        }
    }
    if destination != record.live(common) {
        return Err(invalid("BACKLINK"));
    }
    Ok(true)
}

fn verify_restored(common: &Path, record: &Archive, locked: bool) -> GitResult<()> {
    let r = &record.registration;
    let dir = record.live(common);
    if !registered(common)?.iter().any(|t| {
        t.path == r.path && t.branch == r.branch && t.head == r.head && t.is_locked == locked
    }) || (!returned_checkout(record, common)? && !locked)
        || backlink(&dir)? != Path::new(&r.path).join(".git")
        || (locked && fs::read_to_string(dir.join("locked"))? != RESTORED_LOCK)
        || tree_digest(&dir, locked)? != r.digest
    {
        return Err(invalid("RECOVERY"));
    }
    Ok(())
}

// The manifest suffix is the journal. Only a verified, unambiguous move can complete on restart.
fn recover(common: &Path, record: &Archive, journal: &Path, state: &str) -> GitResult<()> {
    let stored = record.stored(common);
    let live = record.live(common);
    let saved = metadata(&stored)?.is_some();
    let active = metadata(&live)?.is_some();
    let locked = state == "reconnect";
    match (state, saved, active) {
        ("pending", true, false) => record.verify(common)?,
        // The registration never moved, so it may have been used since.
        ("pending", false, true) => return record.finish(common, journal),
        ("delete", true, false) => {
            record.verify_ref(common)?;
            if !digest(&stored).is_ok_and(|hash| hash == record.registration.digest) {
                // The deletion was confirmed and has started. There is nothing intact to keep.
                remove_stored(&stored)?;
                return record.finish(common, journal);
            }
        }
        ("restore" | "reconnect", false, true) => {
            verify_restored(common, record, locked)?;
            return record.finish(common, journal);
        }
        ("restore" | "reconnect", true, false) => {
            let lock = stored.join("locked");
            if locked && metadata(&lock)?.is_some() {
                if fs::read_to_string(&lock)? != RESTORED_LOCK
                    || tree_digest(&stored, true)? != record.registration.digest
                {
                    return Err(invalid("RECOVERY"));
                }
                fs::remove_file(lock)?;
            }
            record.verify(common)?;
        }
        ("delete", false, false) => return record.finish(common, journal),
        _ => return Err(invalid("RECOVERY")),
    }
    move_new(journal, &stored.with_extension("json"))
}

fn remove_stored(dir: &Path) -> GitResult<()> {
    fs::remove_dir_all(dir).map_err(|_| invalid("DELETE"))?;
    if metadata(dir)?.is_some() {
        return Err(invalid("DELETE"));
    }
    Ok(())
}

fn manifests(common: &Path) -> GitResult<Vec<(Archive, PathBuf, String)>> {
    let root = common.join(STORE);
    if metadata(&root)?.is_none() {
        return Ok(vec![]);
    }
    metadata(&common.join("worktrees"))?;
    let mut records: Vec<(Archive, PathBuf, String)> = vec![];
    let mut dirs = HashSet::new();
    for entry in fs::read_dir(&root)? {
        let path = entry?.path();
        if metadata(&path)?.is_some_and(|m| m.is_dir()) {
            dirs.insert(path);
            continue;
        }
        let state = path
            .extension()
            .and_then(|s| s.to_str())
            .ok_or_else(|| invalid("RECOVERY"))?;
        let record: Archive =
            serde_json::from_slice(&fs::read(&path)?).map_err(|_| invalid("RECOVERY"))?;
        let r = &record.registration;
        if record.version != 1
            || record.archive_id.len() != 32
            || !record.archive_id.bytes().all(|b| b.is_ascii_hexdigit())
            || path.file_stem() != Some(record.archive_id.as_ref())
            || record.checksum != record.hash()?
            || !valid_id(&r.id)
            || !Path::new(&r.path).is_absolute()
            || record.head().is_err()
            || records.iter().any(|(other, _, _)| {
                other.archive_id == record.archive_id
                    || other.registration.id.eq_ignore_ascii_case(&r.id)
                    || same_path(Path::new(&other.registration.path), Path::new(&r.path))
            })
        {
            return Err(invalid("INTEGRITY"));
        }
        records.push((record, path.clone(), state.to_owned()));
    }
    if dirs
        .iter()
        .any(|dir| !records.iter().any(|(r, _, _)| r.stored(common) == *dir))
    {
        return Err(invalid("RECOVERY"));
    }
    Ok(records)
}

fn inventory(common: &Path) -> GitResult<Vec<Archive>> {
    let mut archives = Vec::new();
    for (record, path, state) in manifests(common)? {
        if state != "json" {
            recover(common, &record, &path, &state).map_err(|_| {
                invalid(if state == "delete" {
                    "DELETE"
                } else {
                    "RECOVERY"
                })
            })?;
            if metadata(&record.stored(common))?.is_none() {
                continue;
            }
        }
        record.verify(common).map_err(|e| match e {
            GitError::InvalidInput(_) => e,
            _ => invalid("INTEGRITY"),
        })?;
        archives.push(record);
    }
    archives.sort_by_key(|r| std::cmp::Reverse(r.created_at));
    Ok(archives)
}

pub fn list(repo: &str) -> GitResult<Vec<Archive>> {
    let common = common_dir(Path::new(repo))?;
    let _lock = management_lock(&common)?;
    inventory(&common)
}

pub(crate) fn check_destination(common: &Path, dest: &Path) -> GitResult<()> {
    let name = dest
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| invalid("PATH"))?;
    // Git sanitises the checkout basename as a ref component before adding a numeric suffix.
    let mut base = String::new();
    for ch in name.chars() {
        if ch == '.' && base.ends_with('.') {
            continue;
        }
        if ch.is_ascii_control()
            || " ~^:?*[\\".contains(ch)
            || (ch == '{' && base.ends_with('@'))
            || (ch == '.' && base.is_empty())
        {
            base.push('-');
        } else {
            base.push(ch);
        }
    }
    let base = base
        .trim_end_matches('.')
        .trim_end_matches(".lock")
        .to_lowercase();
    // Creation only needs the reserved names, even while an archive needs attention.
    let records = inventory(common).or_else(|_| {
        manifests(common).map(|rows| rows.into_iter().map(|(record, _, _)| record).collect())
    })?;
    for record in records {
        let r = record.registration;
        if same_path(Path::new(&r.path), dest)
            || r.id
                .to_lowercase()
                .strip_prefix(&base)
                .is_some_and(|suffix| suffix.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err(invalid("RESERVED"));
        }
    }
    Ok(())
}

pub fn archive(
    repo: &str,
    expected: &[Candidate],
    open: &[PathBuf],
    attempted: &mut bool,
) -> GitResult<Vec<Outcome>> {
    let common = common_dir(Path::new(repo))?;
    let _lock = management_lock(&common)?;
    let archives = inventory(&common)?;
    let current = candidates(&common, open)?;
    let mut ids = HashSet::new();
    for item in expected {
        let row = current
            .iter()
            .find(|row| row.candidate.id == item.id)
            .ok_or_else(|| invalid("CHANGED"))?;
        if let Some(reason) = &row.blocker {
            return Err(invalid(reason));
        }
        if &row.candidate != item
            || !ids.insert(item.id.to_lowercase())
            || archives.iter().any(|a| {
                a.registration.id.eq_ignore_ascii_case(&item.id)
                    || same_path(Path::new(&a.registration.path), Path::new(&item.path))
            })
        {
            return Err(invalid("CHANGED"));
        }
    }
    if expected.is_empty() {
        return Err(invalid("CHANGED"));
    }
    *attempted = true;
    let root = common.join(STORE);
    if metadata(&root)?.is_none() {
        fs::create_dir(&root)?;
    }
    let mut outcomes = vec![];
    for item in expected {
        let result = Archive::new(item.clone()).and_then(|a| a.store(&common));
        outcomes.push(Outcome {
            path: item.path.clone(),
            error: result.err().map(|e| match e {
                GitError::InvalidInput(_) => code(e),
                _ => "ARCHIVE".into(),
            }),
        });
    }
    Ok(outcomes)
}

fn reviewed(common: &Path, expected: &Archive, open: &[PathBuf]) -> GitResult<Archive> {
    let record = inventory(common)?
        .into_iter()
        .find(|r| r == expected)
        .ok_or_else(|| invalid("CHANGED"))?;
    let path = Path::new(&record.registration.path);
    ensure_unused(path, open)?;
    if metadata(&record.live(common))?.is_some()
        || registered(common)?
            .iter()
            .any(|t| same_path(Path::new(&t.path), path))
    {
        return Err(invalid("COLLISION"));
    }
    Ok(record)
}

fn check_branch_available(common: &Path, branch: &str) -> GitResult<()> {
    if registered(common)?
        .iter()
        .any(|tree| tree.branch.as_deref() == Some(branch))
    {
        return Err(invalid("OCCUPIED"));
    }
    // Git reports a detached HEAD while rebase and bisect still own the branch.
    let full = format!("refs/heads/{branch}");
    let linked = registrations(common)?
        .into_iter()
        .map(|(id, _)| common.join("worktrees").join(id));
    for dir in std::iter::once(common.to_owned()).chain(linked) {
        for name in [
            "BISECT_START",
            "rebase-merge/head-name",
            "rebase-apply/head-name",
            "rebase-merge/update-refs",
        ] {
            if checked_entry(&dir, Path::new(name))?.is_none() {
                continue;
            }
            let contents = fs::read_to_string(dir.join(name))?;
            if contents
                .lines()
                .any(|line| line == full || (name == "BISECT_START" && line == branch))
            {
                return Err(invalid("OCCUPIED"));
            }
        }
    }
    Ok(())
}

pub fn restore(
    repo: &str,
    expected: &Archive,
    open: &[PathBuf],
    attempted: &mut bool,
) -> GitResult<()> {
    let common = common_dir(Path::new(repo))?;
    let _lock = management_lock(&common)?;
    let record = reviewed(&common, expected, open)?;
    let missing = !returned_checkout(&record, &common)?;
    let dir = record.stored(&common);
    let journal = dir.with_extension(if missing { "reconnect" } else { "restore" });
    record.verify(&common)?;
    if let Some(branch) = &record.registration.branch {
        check_branch_available(&common, branch)?;
        let out = git(
            &common,
            &[
                "show-ref",
                "--verify",
                "--hash",
                &format!("refs/heads/{branch}"),
            ],
        )
        .map_err(|_| invalid("MOVED"))?;
        if out != format!("{}\n", record.head()?).as_bytes() {
            return Err(invalid("MOVED"));
        }
    }
    *attempted = true;
    let parent = common.join("worktrees");
    if metadata(&parent)?.is_none() {
        fs::create_dir(parent)?;
    }
    move_new(&dir.with_extension("json"), &journal)?;
    if missing {
        let mut lock = fs::File::create_new(dir.join("locked"))?;
        lock.write_all(RESTORED_LOCK.as_bytes())?;
        lock.sync_all()?;
    }
    move_new(&dir, &record.live(&common)).map_err(|_| invalid("RECOVERY"))?;
    verify_restored(&common, &record, missing)?;
    record.finish(&common, &journal)
}

#[cfg(windows)]
fn check_delete_access(path: &Path) -> GitResult<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let meta = metadata(path)?.ok_or_else(|| invalid("CHANGED"))?;
    // Request DELETE access before touching any files, including locked children.
    let _handle = fs::File::options()
        .access_mode(0x10000)
        .custom_flags(0x02000000)
        .open(path)?;
    if meta.is_dir() {
        for entry in fs::read_dir(path)? {
            check_delete_access(&entry?.path())?;
        }
    }
    Ok(())
}

pub fn delete(
    repo: &str,
    expected: &Archive,
    acknowledged: bool,
    open: &[PathBuf],
    attempted: &mut bool,
) -> GitResult<()> {
    if !acknowledged {
        return Err(invalid("ACKNOWLEDGE"));
    }
    let common = common_dir(Path::new(repo))?;
    let _lock = management_lock(&common)?;
    let record = reviewed(&common, expected, open)?;
    let dir = record.stored(&common);
    let journal = dir.with_extension("delete");
    record.verify(&common)?;
    if checkout_exists(Path::new(&record.registration.path))? {
        return Err(invalid("RETURNED"));
    }
    *attempted = true;
    #[cfg(windows)]
    check_delete_access(&dir).map_err(|_| invalid("DELETE"))?;
    move_new(&dir.with_extension("json"), &journal)?;
    remove_stored(&dir)?;
    record.finish(&common, &journal)
}
