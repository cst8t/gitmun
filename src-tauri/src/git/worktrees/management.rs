use super::*;
use crate::shell::operations::RepositoryLock;
use std::collections::HashSet;
use std::io::Write;
use std::process::{Command, Output, Stdio};

pub(super) const RESTORED_LOCK: &str = "GITMUN_WORKTREE_RECONNECT";

pub(super) fn management_lock(common: &Path) -> GitResult<RepositoryLock> {
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(common.join("gitmun-worktrees.lock"))?;
    lock.try_lock().map_err(|_| invalid("BUSY"))?;
    Ok(RepositoryLock(lock))
}

#[derive(Default, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    changed_files: usize,
    staged: usize,
    unstaged: usize,
    untracked: usize,
    conflicts: usize,
    operation_in_progress: bool,
    removal_blockers: Vec<&'static str>,
}

fn parse_status(bytes: &[u8], hidden: &[u8]) -> GitResult<Status> {
    let mut status = Status::default();
    let mut changed = HashSet::new();
    let mut unstaged = HashSet::new();
    let mut records = bytes.split(|c| *c == 0).filter(|r| !r.is_empty());
    while let Some(row) = records.next() {
        // Porcelain v2 paths can contain spaces and non-UTF-8 bytes.
        let fields = match row[0] {
            b'?' => 1,
            b'1' => 8,
            b'2' => 9,
            b'u' => 10,
            _ => return Err(invalid("STATUS")),
        };
        let path = row
            .splitn(fields + 1, |&b| b == b' ')
            .nth(fields)
            .filter(|name| !name.is_empty())
            .ok_or_else(|| invalid("STATUS"))?;
        // Git reports an absent uninitialised submodule as a deletion.
        if row.starts_with(b"1 .D S... 160000 160000 000000 ") {
            continue;
        }
        changed.insert(path);
        match row[0] {
            b'?' => status.untracked += 1,
            b'u' => status.conflicts += 1,
            _ => {
                status.staged += usize::from(row[2] != b'.');
                if row[3] != b'.' {
                    unstaged.insert(path);
                }
                if row[0] == b'2' {
                    records.next().ok_or_else(|| invalid("STATUS"))?;
                }
            }
        }
    }
    for path in hidden.split(|&b| b == 0).filter(|name| !name.is_empty()) {
        changed.insert(path);
        unstaged.insert(path);
    }
    status.changed_files = changed.len();
    status.unstaged = unstaged.len();
    Ok(status)
}

fn git(root: &Path, args: &[&str]) -> GitResult<Vec<u8>> {
    CliGitHandler::run_git_bytes(args, Some(root))
}

fn metadata(path: &Path) -> GitResult<Option<fs::Metadata>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(invalid("PATH"));
        }
    }
    if !meta.is_dir() && !meta.is_file() {
        return Err(invalid("PATH"));
    }
    Ok(Some(meta))
}

fn checked_entry(root: &Path, name: &Path) -> GitResult<Option<fs::Metadata>> {
    let mut current = root.to_owned();
    let mut result = None;
    for part in name.components() {
        let Component::Normal(part) = part else {
            return Err(invalid("PATH"));
        };
        current.push(part);
        result = metadata(&current)?;
        if result.is_none() {
            break;
        }
    }
    Ok(result)
}

fn protect_modules(dir: &Path) -> GitResult<()> {
    if !matches!(metadata(&dir.join("modules")), Ok(None)) {
        return Err(invalid("MODULES"));
    }
    Ok(())
}

fn protect_gitlink(root: &Path, name: &[u8]) -> GitResult<()> {
    let name = Path::new(std::str::from_utf8(name).map_err(|_| invalid("ENCODING"))?);
    if let Some(meta) = checked_entry(root, name)?
        && (!meta.is_dir() || fs::read_dir(root.join(name))?.next().is_some())
    {
        return Err(invalid("GITLINK"));
    }
    Ok(())
}

fn hidden_changes(path: &Path, mut links: Option<&mut HashSet<PathBuf>>) -> GitResult<Vec<u8>> {
    let entries = git(path, &["ls-files", "-v", "--stage", "-z"])?;
    let mut flagged = Vec::new();
    for entry in entries.split_inclusive(|&b| b == 0) {
        if let Some(links) = links.as_deref_mut()
            && matches!(entry.get(2..9), Some(b"160000 " | b"120000 "))
        {
            let (info, name) = entry.split_at(
                entry
                    .iter()
                    .position(|&b| b == b'\t')
                    .ok_or_else(|| invalid("STATUS"))?,
            );
            if info.ends_with(b" 0") {
                let name = &name[1..name.len() - 1];
                if info[2..].starts_with(b"160000 ") {
                    protect_gitlink(path, name).map_err(|_| invalid("GITLINK"))?;
                } else {
                    links.insert(
                        path.join(std::str::from_utf8(name).map_err(|_| invalid("ENCODING"))?),
                    );
                }
            }
        }
        if entry[0] != b'S' && !entry[0].is_ascii_lowercase() {
            continue;
        }
        let record = entry.get(2..).ok_or_else(|| invalid("STATUS"))?;
        if entry[0].eq_ignore_ascii_case(&b'S') {
            let name = record
                .strip_suffix(&[0])
                .and_then(|row| row.splitn(2, |&b| b == b'\t').nth(1))
                .ok_or_else(|| invalid("STATUS"))?;
            let name = std::str::from_utf8(name).map_err(|_| invalid("ENCODING"))?;
            match fs::symlink_metadata(path.join(name)) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
                Ok(_) => {}
            }
        }
        flagged.extend_from_slice(record);
    }
    if flagged.is_empty() {
        return Ok(Vec::new());
    }

    // Keep scratch files outside the watched Git directory. Host Git cannot see Flatpak's /tmp.
    let tmp = if matches!(crate::git_backend(), crate::GitBackend::FlatpakHost) {
        let cache = std::env::var_os("XDG_CACHE_HOME").ok_or_else(|| invalid("STATUS"))?;
        tempfile::tempdir_in(cache)?
    } else {
        tempfile::tempdir()?
    };
    let index = tmp.path().join("index");
    let input = tmp.path().join("entries");
    fs::write(&input, flagged)?;
    let command = || {
        let mut cmd = crate::git_command_with_environment(&[(
            "GIT_INDEX_FILE",
            dunce::simplified(&index).as_os_str(),
        )]);
        crate::configure_command(&mut cmd);
        cmd.current_dir(path).args([
            "-c",
            "core.sparseCheckout=false",
            "-c",
            "core.ignoreStat=false",
            "-c",
            "core.splitIndex=false",
        ]);
        cmd
    };
    let update = command()
        .args(["update-index", "-z", "--index-info"])
        .stdin(fs::File::open(input)?)
        .output()?;
    if !update.status.success() {
        return Err(invalid("STATUS"));
    }
    let diff = command()
        .args([
            "diff",
            "--name-only",
            "--no-ext-diff",
            "--ignore-submodules=none",
            "-z",
            "--",
        ])
        .output()?;
    if !diff.status.success() {
        return Err(invalid("STATUS"));
    }
    Ok(diff.stdout)
}

fn detached_work(root: &Path, tree: &WorktreeInfo) -> GitResult<bool> {
    if !tree.is_detached {
        return Ok(false);
    }
    let head = tree.head.as_deref().ok_or_else(|| invalid("UNAVAILABLE"))?;
    Ok(git(
        root,
        &[
            "for-each-ref",
            &format!("--contains={head}"),
            "--count=1",
            "--format=%(refname)",
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ],
    )?
    .is_empty())
}

fn check_private_history(dir: &Path) -> GitResult<()> {
    // Git can silently omit unreadable loose refs and reflogs from rev-list.
    for root in [dir.join("logs"), dir.join("refs")] {
        if metadata(&root)?.is_none() {
            continue;
        }
        let mut pending = vec![root];
        while let Some(folder) = pending.pop() {
            for entry in fs::read_dir(folder)? {
                let path = entry?.path();
                let meta = metadata(&path)?.ok_or_else(|| invalid("REFLOGCHECK"))?;
                if meta.is_dir() {
                    pending.push(path);
                } else {
                    std::io::copy(&mut fs::File::open(path)?, &mut std::io::sink())?;
                }
            }
        }
    }
    Ok(())
}

fn output_with_input(command: &mut Command, input: &[u8]) -> std::io::Result<Output> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stdin = child.stdin.take().expect("piped Git input");
    std::thread::scope(|scope| {
        let writer = scope.spawn(move || stdin.write_all(input));
        let result = child.wait_with_output();
        writer.join().expect("Git input writer panicked")?;
        result
    })
}

fn history_objects(dir: &Path, exclude: Option<&[u8]>) -> GitResult<String> {
    if exclude.is_none() && checked_entry(dir, Path::new("logs/HEAD"))?.is_some() {
        drop(fs::File::open(dir.join("logs/HEAD"))?);
    }
    let mut command = crate::configured_git_command();
    command.current_dir(dir).args([
        "--git-dir=.",
        "--no-replace-objects",
        "rev-list",
        "--single-worktree",
        "--all",
        "--reflog",
        // Include explicit non-commit roots without walking every commit's file tree.
        "--objects",
        "--no-object-names",
        "--filter=tree:0",
    ]);
    let output = if let Some(input) = exclude {
        output_with_input(command.arg("--stdin"), input)?
    } else {
        command.arg("--no-walk=unsorted").output()?
    };
    let ids = String::from_utf8(output.stdout).map_err(|_| invalid("REFLOGCHECK"))?;
    if !output.status.success()
        || !output.stderr.is_empty()
        || ids
            .lines()
            .any(|id| !matches!(id.len(), 40 | 64) || !id.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(invalid("REFLOGCHECK"));
    }
    Ok(ids)
}

fn survivors(common: &Path) -> GitResult<Vec<u8>> {
    // Only the main checkout and shared history are guaranteed to survive.
    let roots = history_objects(common, None).map_err(|_| invalid("REFLOGCHECK"))?;
    let mut exclude = Vec::with_capacity(roots.len() + roots.len() / 40);
    for id in roots.lines() {
        exclude.push(b'^');
        exclude.extend_from_slice(id.as_bytes());
        exclude.push(b'\n');
    }
    Ok(exclude)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrivateCommit {
    id: String,
    subject: String,
}

fn describe_objects(dir: &Path, objects: &str, args: &[&str]) -> GitResult<String> {
    let output = output_with_input(
        crate::configured_git_command()
            .current_dir(dir)
            .args(["--git-dir=.", "--no-replace-objects"])
            .args(args),
        objects.as_bytes(),
    )
    .map_err(|_| invalid("REFLOGCHECK"))?;
    if !output.status.success() || !output.stderr.is_empty() {
        return Err(invalid("REFLOGCHECK"));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// List the commits that only this worktree's reflogs still record.
fn private_commits(dir: &Path, path: &str, exclude: &[u8]) -> GitResult<Vec<PrivateCommit>> {
    check_private_history(dir).map_err(|_| invalid("REFLOGCHECK"))?;
    let refs = crate::configured_git_command()
        .current_dir(dir)
        .args([
            "--git-dir=.",
            "--no-replace-objects",
            "for-each-ref",
            "--format=%(objecttype) %(objectname)",
            "refs/worktree",
            "refs/bisect",
            "refs/rewritten",
        ])
        .output()
        .map_err(|_| invalid("REFLOGCHECK"))?;
    if !refs.status.success() || !refs.stderr.is_empty() {
        return Err(invalid("REFLOGCHECK"));
    }
    let refs = String::from_utf8_lossy(&refs.stdout);
    let mut targets = Vec::new();
    for row in refs.lines() {
        targets.push(
            row.strip_prefix("commit ")
                .ok_or_else(|| invalid("PRIVATE"))?,
        );
    }
    let objects = history_objects(dir, Some(exclude)).map_err(|_| invalid("REFLOGCHECK"))?;
    if objects.is_empty() {
        return Ok(Vec::new());
    }
    let kinds = describe_objects(
        dir,
        &objects,
        &["cat-file", "--batch-check=%(objecttype) %(objectname)"],
    )?;
    if let Some(row) = kinds.lines().find(|row| !row.starts_with("commit ")) {
        let id = row
            .split(' ')
            .nth(1)
            .ok_or_else(|| invalid("REFLOGCHECK"))?;
        return Err(invalid(&format!("PRIVATE {id} {path}")));
    }
    // A private reference was created on purpose, so it has to be saved elsewhere first.
    if let Some(id) = objects.lines().find(|id| targets.contains(id)) {
        return Err(invalid(&format!("REFLOG {id} {path}")));
    }
    let subjects = describe_objects(
        dir,
        &objects,
        &[
            "rev-list",
            "--no-walk=unsorted",
            "--encoding=UTF-8",
            "--format=%H %s",
            "--stdin",
        ],
    )?;
    let commits = subjects
        .lines()
        .filter(|line| !line.starts_with("commit "))
        .filter_map(|line| line.split_once(' '))
        .map(|(id, subject)| PrivateCommit {
            id: id.to_owned(),
            subject: subject.to_owned(),
        })
        .collect::<Vec<_>>();
    if commits.len() != objects.lines().count() {
        return Err(invalid("REFLOGCHECK"));
    }
    Ok(commits)
}

fn protect_history(dir: &Path, path: &str, exclude: &[u8]) -> GitResult<()> {
    match private_commits(dir, path, exclude)?.first() {
        Some(commit) => Err(invalid(&format!("REFLOG {} {path}", commit.id))),
        None => Ok(()),
    }
}

fn operation_blocker(dir: &Path) -> GitResult<Option<&'static str>> {
    let present = |name: &str| match fs::symlink_metadata(dir.join(name)) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    };
    if present("index.lock")? {
        return Ok(Some("INDEXLOCK"));
    }
    let refs = [
        "MERGE_AUTOSTASH",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "REBASE_HEAD",
    ];
    for name in [
        "rebase-merge",
        "rebase-apply",
        "sequencer",
        "BISECT_START",
        "MERGE_HEAD",
        super::super::cli::quick_pull::JOURNAL_NAME,
    ]
    .into_iter()
    .chain(refs)
    {
        if present(name)? {
            return Ok(Some("OPERATION"));
        }
    }
    // Reftable can store recovery refs without a corresponding loose file.
    if present("reftable")? {
        let mut args = vec![
            "--git-dir=.",
            "for-each-ref",
            "--include-root-refs",
            "--format=%(refname)",
        ];
        args.extend(refs);
        if !git(dir, &args)?.is_empty() {
            return Ok(Some("OPERATION"));
        }
    }
    Ok(None)
}

fn status(tree: &WorktreeInfo, links: Option<&mut HashSet<PathBuf>>) -> GitResult<Status> {
    let path = Path::new(&tree.path);
    let dir = super::super::cli::resolve_git_dir(path).ok_or_else(|| invalid("UNAVAILABLE"))?;
    let ordinary = git(
        path,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain=v2",
            "--no-show-stash",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=none",
        ],
    )?;
    if links.is_some()
        && ordinary
            .split(|&b| b == 0)
            .any(|row| !row.is_empty() && !row.starts_with(b"1 .D S... 160000 160000 000000 "))
    {
        return Err(invalid("PROTECTED"));
    }
    let mut state = parse_status(&ordinary, &hidden_changes(path, links)?)?;
    state.operation_in_progress = operation_blocker(&dir)?.is_some();
    let reasons = &mut state.removal_blockers;
    if tree.is_main {
        reasons.push("main");
    }
    if tree.is_active {
        reasons.push("current");
    }
    if tree.is_locked {
        reasons.push("locked");
    }
    if state.operation_in_progress {
        reasons.push("operation");
    }
    if state.conflicts > 0 {
        reasons.push("conflicts");
    } else if state.changed_files > 0 {
        reasons.push("dirty");
    }
    if detached_work(path, tree)? {
        reasons.push("unreachable");
    }
    Ok(state)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Removal {
    path: String,
    branch: Option<String>,
    head: Option<String>,
    registration: PathBuf,
    ignored: Vec<String>,
    ignored_digest: String,
    link_digest: String,
    private_commits: Vec<PrivateCommit>,
}

fn registered_target(repo: &str, target: &str) -> GitResult<WorktreeInfo> {
    let root = checkout_path(Path::new(repo))?;
    checked_path(Path::new(target))?;
    let mut tree = registered(&root)?
        .into_iter()
        .find(|t| t.path == target && !t.is_bare)
        .ok_or_else(|| invalid("UNAVAILABLE"))?;
    let path = checkout_path(Path::new(target))?;
    // A link in place of the registered directory is a different checkout.
    if Path::new(target).is_symlink()
        || !path.join(".git").exists()
        || common_dir(&path)? != common_dir(&root)?
    {
        return Err(invalid("UNAVAILABLE"));
    }
    tree.is_active = path == root;
    Ok(tree)
}

pub fn inspect(repo: &str, target: &str) -> GitResult<Status> {
    status(&registered_target(repo, target)?, None)
}

fn linked_dir(common: &Path, tree: &WorktreeInfo) -> GitResult<PathBuf> {
    let path = Path::new(&tree.path);
    let dir = super::super::cli::resolve_git_dir(path).ok_or_else(|| invalid("UNAVAILABLE"))?;
    let dir = checkout_path(&dir)?;
    if tree.is_main
        || dir.parent() != Some(common.join("worktrees").as_path())
        || resolved(&backlink(&dir)?) != resolved(&path.join(".git"))
    {
        return Err(invalid("UNAVAILABLE"));
    }
    Ok(dir)
}

fn backlink(dir: &Path) -> GitResult<PathBuf> {
    if !metadata(&dir.join("gitdir"))?.is_some_and(|m| m.is_file()) {
        return Err(invalid("DAMAGED"));
    }
    let raw = fs::read_to_string(dir.join("gitdir"))?;
    let path = dir.join(raw.trim_end_matches(['\r', '\n']));
    let parent = path.parent().ok_or_else(|| invalid("UNAVAILABLE"))?;
    if path.file_name() != Some(".git".as_ref()) {
        return Err(invalid("UNAVAILABLE"));
    }
    let mut resolved = PathBuf::new();
    for part in parent.components() {
        if part == Component::ParentDir {
            if !resolved.pop() {
                return Err(invalid("PATH"));
            }
        } else {
            resolved.push(part);
            if matches!(part, Component::Normal(_)) {
                metadata(&resolved)?;
            }
        }
    }
    Ok(resolved.join(".git"))
}

// On Windows this includes junctions. Removing a mounted volume would unmount it, so reject those.
fn is_unfollowed_link(path: &Path) -> GitResult<bool> {
    if !fs::symlink_metadata(path)?.is_symlink() {
        return Ok(false);
    }
    if cfg!(windows)
        && fs::read_link(path)?
            .as_os_str()
            .as_encoded_bytes()
            .starts_with(br"\\?\Volume{")
    {
        return Err(invalid("PATH"));
    }
    Ok(true)
}

/// Git for Windows deletes the contents of a junction's target, so remove ignored links first.
fn unlink_ignored(root: &Path, ignored: &[String]) -> (HashSet<String>, GitResult<()>) {
    let mut unlinked = HashSet::new();
    for name in ignored {
        let path = root.join(name);
        let result = is_unfollowed_link(&path).and_then(|link| {
            if link {
                // Neither call follows a link. Windows needs the first for directory links.
                fs::remove_dir(&path).or_else(|_| fs::remove_file(&path))?;
                unlinked.insert(name.clone());
            }
            Ok(())
        });
        if result.is_err() {
            return (unlinked, result);
        }
    }
    (unlinked, Ok(()))
}

fn ignored_files(root: &Path, mut links: HashSet<PathBuf>) -> GitResult<Vec<String>> {
    let output = crate::configured_git_command()
        .current_dir(root)
        .args([
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            // Git for Windows would otherwise look inside junctions, which can form cycles.
            "--directory",
            "-z",
        ])
        .output()?;
    if !output.status.success() || !output.stderr.is_empty() {
        return Err(invalid("STATUS"));
    }
    let names = std::str::from_utf8(&output.stdout).map_err(|_| invalid("ENCODING"))?;
    let mut ignored = Vec::new();
    let mut listed = Vec::new();
    for name in names.split_terminator('\0') {
        let name = name.trim_end_matches('/');
        if let Some(parent) = Path::new(name).parent() {
            checked_entry(root, parent)?;
        }
        listed.push(name.to_owned());
    }
    while let Some(name) = listed.pop() {
        let path = root.join(&name);
        if is_unfollowed_link(&path)? {
            links.insert(path);
        } else if metadata(&path)?.ok_or_else(|| invalid("CHANGED"))?.is_dir() {
            for item in fs::read_dir(path)? {
                let item = item?.file_name();
                let item = item.to_str().ok_or_else(|| invalid("ENCODING"))?;
                listed.push(format!("{name}/{item}"));
            }
            continue;
        }
        ignored.push(name);
    }
    // Git can silently skip inaccessible directories and collapse nested repositories.
    let mut pending = vec![root.to_owned()];
    while let Some(dir) = pending.pop() {
        for item in fs::read_dir(&dir)? {
            let item = item?;
            if item.file_name().eq_ignore_ascii_case(".git") {
                if dir == root {
                    continue;
                }
                return Err(invalid("NESTEDREPO"));
            }
            let path = item.path();
            if links.contains(&path) && item.file_type()?.is_symlink() {
                continue;
            }
            if metadata(&path)?.ok_or_else(|| invalid("CHANGED"))?.is_dir() {
                if metadata(&path.join("HEAD"))?.is_some()
                    && metadata(&path.join("objects"))?.is_some()
                {
                    return Err(invalid("NESTEDREPO"));
                }
                pending.push(path);
            }
        }
    }
    ignored.sort();
    Ok(ignored)
}

pub fn preview(repo: &str, target: &str) -> GitResult<Removal> {
    if !archives::checkout_exists(Path::new(target))?
        || !metadata(&Path::new(target).join(".git"))?.is_some_and(|m| m.is_file())
    {
        return Err(invalid("PROTECTED"));
    }
    let tree = registered_target(repo, target)?;
    let common = common_dir(Path::new(repo))?;
    let registration = linked_dir(&common, &tree)?;
    protect_modules(&registration)?;
    let mut tracked_links = HashSet::new();
    let state = status(&tree, Some(&mut tracked_links))?;
    if !state.removal_blockers.is_empty() {
        return Err(invalid("PROTECTED"));
    }
    // Even an ignored directory can contain a separate registered checkout.
    if registered(Path::new(repo))?
        .iter()
        .any(|other| other.path != target && Path::new(&other.path).starts_with(target))
    {
        return Err(invalid("PROTECTED"));
    }
    let private_commits = private_commits(&registration, target, &survivors(&common)?)?;
    let ignored =
        ignored_files(Path::new(target), tracked_links).map_err(|_| invalid("NESTEDREPO"))?;
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    let mut links = Sha256::new();
    for file in &ignored {
        let path = Path::new(target).join(file);
        if is_unfollowed_link(&path).map_err(|_| invalid("NESTEDREPO"))? {
            let link = fs::read_link(path).map_err(|_| invalid("NESTEDREPO"))?;
            let link = link.as_os_str().as_encoded_bytes();
            links.update((link.len() as u64).to_be_bytes());
            links.update(link);
            continue;
        }
        let mut input = fs::File::open(path).map_err(|_| invalid("NESTEDREPO"))?;
        hash.update(input.metadata()?.len().to_be_bytes());
        std::io::copy(&mut input, &mut hash).map_err(|_| invalid("NESTEDREPO"))?;
    }
    Ok(Removal {
        ignored_digest: format!("{:x}", hash.finalize()),
        link_digest: format!("{:x}", links.finalize()),
        private_commits,
        path: tree.path,
        branch: tree.branch,
        head: tree.head,
        registration,
        ignored,
    })
}

pub(crate) fn ensure_unused(path: &Path, open: &[PathBuf]) -> GitResult<()> {
    let path = resolved(path);
    if open.iter().any(|other| resolved(other).starts_with(&path)) {
        return Err(invalid("OPEN"));
    }
    Ok(())
}

fn matches_review(repo: &str, expected: &Removal, unlinked: &HashSet<String>) -> bool {
    preview(repo, &expected.path).is_ok_and(|mut current| {
        let mut expected = expected.clone();
        if !unlinked.is_empty() {
            expected.ignored.retain(|name| !unlinked.contains(name));
            expected.link_digest.clear();
            current.link_digest.clear();
        }
        current == expected
    })
}

pub fn remove(
    repo: &str,
    expected: &Removal,
    acknowledged: bool,
    open: impl Fn() -> GitResult<Vec<PathBuf>>,
    attempted: &mut bool,
) -> GitResult<()> {
    let root = checkout_path(Path::new(repo))?;
    let common = common_dir(&root)?;
    let _shared = management_lock(&common)?;
    let target = &expected.path;
    let tree = registered_target(repo, target)?;
    if tree.is_main || tree.is_active || tree.is_locked {
        return Err(invalid("PROTECTED"));
    }
    linked_dir(&common, &tree)?;
    ensure_unused(Path::new(target), &open()?)?;
    let _operation =
        crate::shell::operations::lock_repository(target).map_err(|_| invalid("BUSY"))?;
    if &preview(repo, target)? != expected {
        return Err(invalid("CHANGED"));
    }
    if !acknowledged {
        if !expected.ignored.is_empty() {
            return Err(invalid("IGNORED"));
        }
        if !expected.private_commits.is_empty() {
            return Err(invalid("COMMITS"));
        }
    }
    // The review can take minutes, so look for new windows again before deleting anything.
    ensure_unused(Path::new(target), &open()?)?;
    let path = Path::new(target);
    if cfg!(windows) {
        // Git would follow a junction created during the review out of the checkout.
        let mut links = HashSet::new();
        hidden_changes(path, Some(&mut links))?;
        if ignored_files(path, links).map_err(|_| invalid("NESTEDREPO"))? != expected.ignored {
            return Err(invalid("CHANGED"));
        }
    }
    *attempted = true;
    let (unlinked, ready) = if cfg!(windows) {
        unlink_ignored(path, &expected.ignored)
    } else {
        (HashSet::new(), Ok(()))
    };
    let result = ready.and_then(|()| git(&root, &["worktree", "remove", "--", target]));
    let checkout = metadata(path);
    let admin = metadata(&expected.registration);
    let code = match (checkout, admin) {
        (Ok(None), Ok(None)) if result.is_ok() => return Ok(()),
        (Ok(None), Ok(None)) => "REMOVED",
        (Ok(Some(_)), Ok(None)) => "PARTIAL",
        (_, Ok(Some(_))) if matches_review(repo, expected, &unlinked) => {
            if unlinked.is_empty() {
                "INTACT"
            } else {
                "UNLINKED"
            }
        }
        (_, Ok(Some(_))) => "SURVIVOR",
        _ => "UNCERTAIN",
    };
    Err(invalid(code))
}

type Registration = (String, GitResult<PathBuf>);

pub(super) fn registrations(common: &Path) -> GitResult<Vec<Registration>> {
    let parent = common.join("worktrees");
    if metadata(&parent)?.is_none() {
        return Ok(vec![]);
    }
    let mut dirs: Vec<Registration> = Vec::new();
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            continue;
        }
        dirs.push(match entry.file_name().into_string() {
            Ok(id) => (id, registration_path(&entry.path())),
            Err(name) => (
                name.to_string_lossy().into_owned(),
                Err(invalid("ENCODING")),
            ),
        });
    }
    let mut seen = HashSet::new();
    let repeated = dirs
        .iter()
        .filter_map(|(_, path)| path.as_ref().ok())
        .filter(|path| !seen.insert(*path))
        .cloned()
        .collect::<HashSet<_>>();
    for (_, path) in &mut dirs {
        if path.as_ref().is_ok_and(|p| repeated.contains(p)) {
            *path = Err(invalid("DAMAGED"));
        }
    }
    Ok(dirs)
}

fn registration_path(dir: &Path) -> GitResult<PathBuf> {
    if !metadata(dir)?.is_some_and(|m| m.is_dir()) {
        return Err(invalid("DAMAGED"));
    }
    Ok(backlink(dir)?
        .parent()
        .ok_or_else(|| invalid("DAMAGED"))?
        .to_owned())
}

pub(super) fn registration_id(common: &Path, path: &Path) -> GitResult<String> {
    registrations(common)?
        .into_iter()
        .find(|(_, p)| p.as_ref().is_ok_and(|p| p == path))
        .map(|(id, _)| id)
        .ok_or_else(|| invalid("CHANGED"))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Unlock {
    pub path: String,
    registration_id: String,
    lock_reason: Option<String>,
}

pub enum LockAction<'a> {
    Lock(&'a str),
    Unlock(&'a Unlock),
}

pub fn set_lock(repo: &str, target: &str, action: LockAction<'_>) -> GitResult<()> {
    let root = checkout_path(Path::new(repo))?;
    let common = common_dir(&root)?;
    let _shared = management_lock(&common)?;
    checked_path(Path::new(target))?;
    let tree = registered(&root)?
        .into_iter()
        .find(|t| t.path == target && !t.is_main && !t.is_bare)
        .ok_or_else(|| invalid("UNAVAILABLE"))?;
    let reason = match action {
        LockAction::Lock(text) => Some(text),
        LockAction::Unlock(review) => {
            if !tree.is_locked
                || review.lock_reason != tree.lock_reason
                || review.path != target
                || registration_id(&common, Path::new(target))? != review.registration_id
            {
                return Err(invalid("STALELOCK"));
            }
            if tree.lock_reason.as_deref() == Some(RESTORED_LOCK)
                && !Path::new(target).try_exists()?
            {
                return Err(invalid("RECONNECT"));
            }
            None
        }
    };
    if tree.is_locked == reason.is_some() {
        return Err(invalid("CHANGED"));
    }
    if reason.is_some() || Path::new(target).try_exists()? {
        linked_dir(&common, &registered_target(repo, target)?)?;
    }
    match reason.map(str::trim) {
        Some("") => git(&root, &["worktree", "lock", "--", target])?,
        Some(text) => git(&root, &["worktree", "lock", "--reason", text, "--", target])?,
        None => git(&root, &["worktree", "unlock", "--", target])?,
    };
    Ok(())
}

pub mod archives;

#[cfg(test)]
mod tests {
    use super::*;

    use archives::{Candidate, archive};

    fn eligible(repo: &str, open: &[PathBuf]) -> GitResult<Vec<Candidate>> {
        archives::preview(repo, open)?
            .into_iter()
            .filter(|row| row.blocker.as_deref() != Some("LOCKED"))
            .map(|row| {
                if let Some(code) = row.blocker {
                    Err(invalid(&code))
                } else {
                    Ok(row.candidate)
                }
            })
            .collect()
    }

    fn no_windows() -> GitResult<Vec<PathBuf>> {
        Ok(vec![])
    }

    fn commit(path: &Path, message: &str) {
        git(
            path,
            &[
                "-c",
                "user.name=Tests",
                "-c",
                "user.email=test@example.org",
                "commit",
                "--no-gpg-sign",
                "--allow-empty",
                "-m",
                message,
            ],
        )
        .unwrap();
    }

    fn fixture() -> (tempfile::TempDir, String, String) {
        let tmp = tempfile::tempdir().unwrap();
        let root = canonical(tmp.path()).unwrap();
        let main = root.join("main");
        fs::create_dir(&main).unwrap();
        git(&main, &["init", "-b", "main"]).unwrap();
        fs::create_dir(main.join("docs")).unwrap();
        fs::write(main.join("docs/guide.md"), "initial").unwrap();
        git(&main, &["add", "docs/guide.md"]).unwrap();
        commit(&main, "initial");
        let linked = root.join("test ü").to_str().unwrap().to_owned();
        git(&main, &["worktree", "add", "-b", "topic", &linked]).unwrap();
        let main = registered(&main).unwrap();
        (tmp, main[0].path.clone(), main[1].path.clone())
    }

    #[test]
    fn worktree_status_ignores_stash_headers_and_stale_auto_merge() {
        let (_tmp, repo, target) = fixture();
        let path = Path::new(&target);
        git(path, &["config", "user.name", "Tests"]).unwrap();
        git(path, &["config", "user.email", "test@example.org"]).unwrap();
        git(path, &["config", "status.showStash", "true"]).unwrap();
        fs::write(path.join("docs/guide.md"), "stashed").unwrap();
        git(path, &["stash"]).unwrap();
        assert_eq!(inspect(&repo, &target).unwrap().changed_files, 0);
        preview(&repo, &target).unwrap();

        fs::write(path.join("docs/guide.md"), "committed").unwrap();
        git(path, &["add", "docs/guide.md"]).unwrap();
        commit(path, "conflict");
        assert!(git(path, &["stash", "pop"]).is_err());
        git(path, &["checkout", "HEAD", "--", "docs/guide.md"]).unwrap();
        assert!(git(path, &["rev-parse", "--verify", "AUTO_MERGE"]).is_ok());
        assert!(!inspect(&repo, &target).unwrap().operation_in_progress);
    }

    #[test]
    fn worktree_removal_checks_open_windows_again_before_deleting() {
        let (_tmp, repo, target) = fixture();
        let plan = preview(&repo, &target).unwrap();
        let checks = std::cell::Cell::new(0);
        let opened_during_review = || {
            checks.set(checks.get() + 1);
            Ok(if checks.get() > 1 {
                vec![PathBuf::from(&target)]
            } else {
                vec![]
            })
        };
        let mut attempted = false;
        let error = remove(&repo, &plan, false, opened_during_review, &mut attempted).unwrap_err();
        assert_eq!(error.to_string(), invalid("OPEN").to_string());
        assert!(!attempted && Path::new(&target).exists());
    }

    #[test]
    fn worktree_damaged_registration_only_blocks_itself() {
        let (dir, repo, target) = fixture();
        let root = Path::new(&repo);
        git(root, &["worktree", "add", "-b", "broken", "../broken"]).unwrap();
        fs::rename(&target, dir.path().join("away")).unwrap();
        fs::rename(dir.path().join("broken"), dir.path().join("gone")).unwrap();
        let admin = root.join(".git/worktrees");
        fs::write(admin.join("broken/gitdir"), "../../../../broken\n").unwrap();
        fs::write(admin.join("notes"), "stray file").unwrap();
        let common = common_dir(root).unwrap();
        assert!(registration_id(&common, Path::new(&target)).is_ok());
        let rows = archives::preview(&repo, &[]).unwrap();
        let row = rows.iter().find(|r| r.candidate.path == target).unwrap();
        assert!(row.blocker.is_none());
        assert!(
            rows.iter()
                .filter(|r| r.candidate.path != target)
                .all(|r| r.blocker.as_deref() == Some("DAMAGED"))
        );
    }

    #[test]
    fn worktree_interrupted_archive_deletion_finishes_and_never_blocks_creation() {
        let (tmp, repo, target) = fixture();
        fs::rename(&target, tmp.path().join("away")).unwrap();
        let record = archive_one(&repo);
        let common = common_dir(Path::new(&repo)).unwrap();
        let dir = common
            .join("gitmun-worktree-archives")
            .join(&record.archive_id);
        fs::rename(dir.with_extension("json"), dir.with_extension("delete")).unwrap();
        fs::remove_file(dir.join("HEAD")).unwrap();
        archives::check_destination(&common, &tmp.path().join("next")).unwrap();
        assert!(archives::list(&repo).unwrap().is_empty());
        assert!(!dir.exists() && !dir.with_extension("delete").exists());
        assert!(
            git(
                Path::new(&repo),
                &["for-each-ref", "refs/gitmun/worktree-archives"]
            )
            .unwrap()
            .is_empty()
        );
    }

    #[test]
    fn worktree_creation_only_needs_reserved_names_from_a_damaged_archive() {
        let (tmp, repo, target) = fixture();
        fs::rename(&target, tmp.path().join("away")).unwrap();
        let record = archive_one(&repo);
        let common = common_dir(Path::new(&repo)).unwrap();
        let dir = common
            .join("gitmun-worktree-archives")
            .join(&record.archive_id);
        fs::write(dir.join("HEAD"), "damaged").unwrap();
        assert!(archives::list(&repo).is_err());
        archives::check_destination(&common, &tmp.path().join("next")).unwrap();
        assert!(archives::check_destination(&common, Path::new(&target)).is_err());
    }

    #[test]
    fn worktree_unfinished_archive_is_abandoned_after_the_checkout_returns() {
        let (tmp, repo, target) = fixture();
        let away = tmp.path().join("away");
        fs::rename(&target, &away).unwrap();
        let record = archive_one(&repo);
        let common = common_dir(Path::new(&repo)).unwrap();
        let dir = common
            .join("gitmun-worktree-archives")
            .join(&record.archive_id);
        let live = common.join("worktrees").join(&record.registration.id);
        fs::rename(dir.with_extension("json"), dir.with_extension("pending")).unwrap();
        fs::rename(&dir, &live).unwrap();
        fs::rename(&away, &target).unwrap();
        commit(Path::new(&target), "later work");
        assert!(archives::list(&repo).unwrap().is_empty());
        assert!(!dir.with_extension("pending").exists());
        preview(&repo, &target).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn worktree_failed_archive_rolls_back_its_journal_and_reference() {
        use std::os::windows::fs::OpenOptionsExt;

        let (tmp, repo, target) = fixture();
        fs::rename(&target, tmp.path().join("away")).unwrap();
        let selected = eligible(&repo, &[]).unwrap();
        let common = common_dir(Path::new(&repo)).unwrap();
        let log = common
            .join("worktrees")
            .join(&selected[0].id)
            .join("logs/HEAD");
        let open = fs::File::options()
            .read(true)
            .share_mode(1)
            .open(log)
            .unwrap();
        let results = archive(&repo, &selected, &[], &mut false).unwrap();
        assert!(results[0].error.is_some());
        let store = common.join("gitmun-worktree-archives");
        assert_eq!(fs::read_dir(store).unwrap().count(), 0);
        assert!(
            git(
                Path::new(&repo),
                &["for-each-ref", "refs/gitmun/worktree-archives"]
            )
            .unwrap()
            .is_empty()
        );
        drop(open);
        archive_one(&repo);
    }

    #[cfg(unix)]
    #[test]
    fn worktree_removal_reviews_ignored_links_without_following_them() {
        use std::os::unix::fs::symlink;
        let (tmp, repo, target) = fixture();
        let path = Path::new(&target);
        fs::write(Path::new(&repo).join(".git/info/exclude"), "modules/\n").unwrap();
        let outside = tmp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("notes"), "keep").unwrap();
        fs::create_dir(path.join("modules")).unwrap();
        let link = path.join("modules/tool");
        symlink(&repo, &link).unwrap();
        let stale = preview(&repo, &target).unwrap();
        assert_eq!(stale.ignored, ["modules/tool"]);
        fs::remove_file(&link).unwrap();
        symlink(&outside, &link).unwrap();
        let mut attempted = false;
        assert!(remove(&repo, &stale, true, no_windows, &mut attempted).is_err());
        assert!(!attempted);
        let plan = preview(&repo, &target).unwrap();
        assert!(remove(&repo, &plan, false, no_windows, &mut attempted).is_err());
        remove(&repo, &plan, true, no_windows, &mut attempted).unwrap();
        assert!(!path.exists());
        assert_eq!(fs::read_to_string(outside.join("notes")).unwrap(), "keep");
    }

    #[cfg(windows)]
    fn junction(link: &Path, target: &Path) {
        // mklink reads forward slashes as options.
        let native = |path: &Path| path.to_str().unwrap().replace('/', "\\");
        let output = Command::new("cmd")
            .args(["/C", "mklink", "/J", &native(link), &native(target)])
            .output()
            .unwrap();
        assert!(output.status.success());
    }

    #[cfg(windows)]
    fn junction_fixture() -> (tempfile::TempDir, String, String, PathBuf) {
        let (tmp, repo, target) = fixture();
        fs::write(Path::new(&repo).join(".git/info/exclude"), "modules/\n").unwrap();
        let outside = canonical(tmp.path()).unwrap().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("notes"), "keep").unwrap();
        // Package managers link dependencies to each other, which forms cycles.
        let modules = dunce::simplified(Path::new(&target)).join("modules");
        for (name, other) in [("first", "second"), ("second", "first")] {
            fs::create_dir_all(modules.join(name)).unwrap();
            fs::create_dir_all(modules.join(other)).unwrap();
            junction(&modules.join(name).join(other), &modules.join(other));
        }
        junction(&modules.join("tool"), &outside);
        (tmp, repo, target, outside)
    }

    #[cfg(windows)]
    #[test]
    fn worktree_removal_unlinks_ignored_junctions_without_following_them() {
        let (_tmp, repo, target, outside) = junction_fixture();
        let plan = preview(&repo, &target).unwrap();
        assert_eq!(
            plan.ignored,
            [
                "modules/first/second",
                "modules/second/first",
                "modules/tool"
            ]
        );
        let mut attempted = false;
        assert!(remove(&repo, &plan, false, no_windows, &mut attempted).is_err());
        let link = Path::new(&target).join("modules/tool");
        fs::remove_dir(&link).unwrap();
        junction(&link, Path::new(&repo));
        let error = remove(&repo, &plan, true, no_windows, &mut attempted).unwrap_err();
        assert_eq!(error.to_string(), invalid("CHANGED").to_string());
        fs::remove_dir(&link).unwrap();
        junction(&link, &outside);
        assert!(!attempted);
        remove(&repo, &plan, true, no_windows, &mut attempted).unwrap();
        assert!(!Path::new(&target).exists());
        assert_eq!(fs::read_to_string(outside.join("notes")).unwrap(), "keep");
    }

    #[cfg(windows)]
    #[test]
    fn worktree_removal_rejects_a_junction_created_during_the_review() {
        let (_tmp, repo, target, outside) = junction_fixture();
        let plan = preview(&repo, &target).unwrap();
        let late = Path::new(&target).join("modules/late");
        let checks = std::cell::Cell::new(0);
        let windows = || {
            checks.set(checks.get() + 1);
            if checks.get() == 2 {
                junction(&late, &outside);
            }
            Ok(vec![])
        };
        let mut attempted = false;
        let error = remove(&repo, &plan, true, windows, &mut attempted).unwrap_err();
        assert_eq!(error.to_string(), invalid("CHANGED").to_string());
        assert!(!attempted);
        assert!(outside.join("notes").exists());
    }

    #[cfg(windows)]
    #[test]
    fn worktree_failed_removal_reports_links_it_already_removed() {
        let (_tmp, repo, target, outside) = junction_fixture();
        let plan = preview(&repo, &target).unwrap();
        let removed = HashSet::from(["modules/tool".to_owned()]);
        assert!(matches_review(&repo, &plan, &HashSet::new()));
        fs::remove_dir(Path::new(&target).join("modules/tool")).unwrap();
        assert!(!matches_review(&repo, &plan, &HashSet::new()));
        assert!(matches_review(&repo, &plan, &removed));
        assert!(outside.join("notes").exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn worktree_archive_moves_without_exclusive_rename_support() {
        // Set this to a directory on NFS or 9p to cover the fallback.
        let Some(parent) = std::env::var_os("GITMUN_TEST_PLAIN_RENAME_DIR") else {
            return;
        };
        let tmp = tempfile::tempdir_in(parent).unwrap();
        let (from, to) = (tmp.path().join("from"), tmp.path().join("to"));
        fs::create_dir(&from).unwrap();
        fs::create_dir(&to).unwrap();
        assert!(archives::move_new(&from, &to).is_err());
        fs::remove_dir(&to).unwrap();
        archives::move_new(&from, &to).unwrap();
        assert!(!from.exists() && to.exists());
    }

    #[test]
    fn worktree_removal_protects_gitlink_drafts_and_old_stores() {
        let (_tmp, repo, target) = fixture();
        let path = Path::new(&target);
        let admin = preview(&repo, &target).unwrap().registration;
        let manual = path.join("manual");
        let hash = String::from_utf8(git(path, &["rev-parse", "HEAD"]).unwrap()).unwrap();
        git(
            path,
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("160000,{},manual", hash.trim()),
            ],
        )
        .unwrap();
        commit(path, "manual");
        fs::create_dir(&manual).unwrap();
        let review = preview(&repo, &target).unwrap();
        fs::write(manual.join("notes"), "unpublished").unwrap();
        let mut attempted = false;
        assert!(
            remove(&repo, &review, true, no_windows, &mut attempted)
                .unwrap_err()
                .to_string()
                .contains("GITLINK")
        );
        assert!(!attempted);
        assert!(manual.join("notes").exists());
        fs::rename(&manual, path.with_file_name("saved")).unwrap();
        preview(&repo, &target).unwrap();
        let store = admin.join("modules/manual");
        fs::create_dir_all(&store).unwrap();
        git(&store, &["init", "--bare"]).unwrap();
        assert!(
            preview(&repo, &target)
                .unwrap_err()
                .to_string()
                .contains("MODULES")
        );
        git(path, &["update-index", "--force-remove", "manual"]).unwrap();
        commit(path, "remove gitlink");
        assert!(
            preview(&repo, &target)
                .unwrap_err()
                .to_string()
                .contains("MODULES")
        );
    }

    #[test]
    fn worktree_removal_rechecks_ignored_independent_and_linked_repositories() {
        for linked in [true, false] {
            let (dir, repo, target) = fixture();
            let root = Path::new(&repo);
            fs::write(root.join(".git/info/exclude"), "ignored/\n").unwrap();
            let ignored = Path::new(&target).join("ignored");
            fs::create_dir(&ignored).unwrap();
            fs::write(ignored.join("draft"), "draft").unwrap();
            let review = preview(&repo, &target).unwrap();
            let inner = ignored.join("manual");
            if linked {
                let other = dir.path().join("other");
                fs::create_dir(&other).unwrap();
                git(&other, &["init"]).unwrap();
                commit(&other, "initial");
                git(
                    &other,
                    &["worktree", "add", "--detach", inner.to_str().unwrap()],
                )
                .unwrap();
            } else {
                git(&ignored, &["init", "manual"]).unwrap();
                commit(&inner, "unpublished");
            }
            let mut attempted = false;
            assert!(
                remove(&repo, &review, true, no_windows, &mut attempted)
                    .unwrap_err()
                    .to_string()
                    .contains("NESTEDREPO")
            );
            assert!(!attempted);
            assert!(inner.join(".git").exists());
        }
    }

    #[test]
    fn worktree_removal_rejects_replaced_lock() {
        let (_dir, repo, target) = fixture();
        set_lock(&repo, &target, LockAction::Lock("new reason")).unwrap();
        let mut review = Unlock {
            path: target.clone(),
            registration_id: registration_id(
                &common_dir(Path::new(&repo)).unwrap(),
                Path::new(&target),
            )
            .unwrap(),
            lock_reason: Some("old reason".into()),
        };
        assert!(set_lock(&repo, &target, LockAction::Unlock(&review)).is_err());
        review.lock_reason = Some("new reason".into());
        review.registration_id.push('2');
        assert!(set_lock(&repo, &target, LockAction::Unlock(&review)).is_err());
        assert!(registered(Path::new(&repo)).unwrap()[1].is_locked);
    }

    #[test]
    fn worktree_removal_rechecks_hidden_edits_without_changing_index_flags() {
        let mut attempted = false;
        for flag in ["--assume-unchanged", "--skip-worktree"] {
            let (_dir, repo, target) = fixture();
            let path = Path::new(&target);
            let file = "docs/guide.md";
            git(path, &["update-index", flag, file]).unwrap();
            let flags = git(path, &["ls-files", "-v"]).unwrap();
            let plan = preview(&repo, &target).unwrap();
            fs::write(path.join(file), "changed").unwrap();
            assert!(git(path, &["status", "--porcelain"]).unwrap().is_empty());
            let state = inspect(&repo, &target).unwrap();
            assert_eq!((state.changed_files, state.unstaged), (1, 1), "{flag}");
            assert!(state.removal_blockers.contains(&"dirty"));
            assert!(remove(&repo, &plan, true, no_windows, &mut attempted).is_err());
            assert_eq!(fs::read_to_string(path.join(file)).unwrap(), "changed");
            assert_eq!(git(path, &["ls-files", "-v"]).unwrap(), flags);
        }
    }

    #[test]
    fn worktree_counts_hidden_edits_alongside_untracked_and_staged_paths() {
        for flag in ["--assume-unchanged", "--skip-worktree"] {
            let (_dir, repo, target) = fixture();
            let path = Path::new(&target);
            let admin = preview(&repo, &target).unwrap().registration;
            let file = "docs/guide.md";
            fs::write(path.join(file), "staged").unwrap();
            git(path, &["add", file]).unwrap();
            git(path, &["update-index", flag, file]).unwrap();
            fs::write(path.join(file), "hidden").unwrap();
            let index = fs::read(admin.join("index")).unwrap();
            let state = inspect(&repo, &target).unwrap();
            assert_eq!(
                (state.changed_files, state.staged, state.unstaged),
                (1, 1, 1),
                "{flag}"
            );
            fs::write(path.join("notes.txt"), "draft").unwrap();
            let state = inspect(&repo, &target).unwrap();
            assert_eq!(
                (state.changed_files, state.untracked, state.unstaged),
                (2, 1, 1),
                "{flag}"
            );
            assert_eq!(fs::read(admin.join("index")).unwrap(), index);
            git(path, &["add", "notes.txt"]).unwrap();
            let state = inspect(&repo, &target).unwrap();
            assert_eq!(
                (state.changed_files, state.staged, state.unstaged),
                (2, 2, 1),
                "{flag}"
            );
            assert!(state.removal_blockers.contains(&"dirty"));
            assert!(preview(&repo, &target).is_err());
        }
    }

    #[test]
    fn worktree_lock_preserves_hidden_edit_status() {
        let (_dir, repo, target) = fixture();
        let path = Path::new(&target);
        git(
            path,
            &["update-index", "--assume-unchanged", "docs/guide.md"],
        )
        .unwrap();
        fs::write(path.join("docs/guide.md"), "changed").unwrap();
        assert_eq!(inspect(&repo, &target).unwrap().changed_files, 1);
        set_lock(&repo, &target, LockAction::Lock("")).unwrap();
        let state = inspect(&repo, &target).unwrap();
        assert_eq!((state.changed_files, state.unstaged), (1, 1));
        assert!(state.removal_blockers.contains(&"locked"));
        assert!(state.removal_blockers.contains(&"dirty"));
        assert!(preview(&repo, &target).is_err());
    }

    #[test]
    fn worktree_hidden_edit_check_does_not_trigger_another_refresh() {
        use std::sync::mpsc;
        use std::time::Duration;

        let (_dir, repo, target) = fixture();
        let path = Path::new(&target);
        fs::write(path.join("notes.txt"), "first").unwrap();
        git(path, &["add", "notes.txt"]).unwrap();
        commit(path, "notes");
        git(
            path,
            &["update-index", "--assume-unchanged", "docs/guide.md"],
        )
        .unwrap();
        fs::write(path.join("docs/guide.md"), "changed").unwrap();
        let (send, receive) = mpsc::channel();
        let _watch = crate::start_repo_watch(repo.clone(), move |change| {
            drop(send.send(change));
        })
        .unwrap();
        // macOS can report writes from just before the watch started.
        git(path, &["tag", "watch-started"]).unwrap();
        assert!(receive.recv_timeout(Duration::from_secs(5)).is_ok());
        while receive.recv_timeout(Duration::from_secs(1)).is_ok() {}
        assert_eq!(inspect(&repo, &target).unwrap().unstaged, 1);
        fs::write(path.join("notes.txt"), "second").unwrap();
        let mixed = inspect(&repo, &target).unwrap();
        assert_eq!((mixed.changed_files, mixed.unstaged), (2, 2));
        assert!(matches!(
            receive.recv_timeout(Duration::from_secs(1)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        git(path, &["tag", "real-change"]).unwrap();
        assert!(receive.recv_timeout(Duration::from_secs(5)).is_ok());
    }

    #[test]
    fn worktree_removal_allows_clean_sparse_checkout() {
        let mut attempted = false;
        let (_dir, repo, target) = fixture();
        let path = Path::new(&target);
        git(path, &["sparse-checkout", "set", "--cone", "src"]).unwrap();
        assert!(!path.join("docs/guide.md").exists());
        assert_eq!(inspect(&repo, &target).unwrap().changed_files, 0);
        let plan = preview(&repo, &target).unwrap();
        remove(&repo, &plan, false, no_windows, &mut attempted).unwrap();
        assert!(attempted);
        assert!(!path.exists());
    }

    #[test]
    fn worktree_removal_preserves_branch_and_rechecks_protection() {
        let mut attempted = false;
        let (_dir, repo, target) = fixture();
        let path = Path::new(&target);
        let plan = preview(&repo, &target).unwrap();
        assert!(preview(&target, &repo).is_err());
        assert!(preview(&target, &target).is_err());
        assert!(
            remove(
                &repo,
                &plan,
                false,
                || Ok(vec![path.to_owned()]),
                &mut attempted
            )
            .is_err()
        );
        set_lock(&repo, &target, LockAction::Lock("external drive")).unwrap();
        assert!(remove(&repo, &plan, false, no_windows, &mut attempted).is_err());
        let review = Unlock {
            path: target.clone(),
            registration_id: registration_id(
                &common_dir(Path::new(&repo)).unwrap(),
                Path::new(&target),
            )
            .unwrap(),
            lock_reason: registered(Path::new(&repo)).unwrap()[1].lock_reason.clone(),
        };
        set_lock(&repo, &target, LockAction::Unlock(&review)).unwrap();
        let guard = crate::shell::operations::lock_repository(&target).unwrap();
        assert!(remove(&repo, &plan, false, no_windows, &mut attempted).is_err());
        drop(guard);
        fs::write(path.join("notes"), "first").unwrap();
        assert!(remove(&repo, &plan, false, no_windows, &mut attempted).is_err());
        git(path, &["add", "notes"]).unwrap();
        fs::write(path.join("notes"), "second").unwrap();
        let status = inspect(&repo, &target).unwrap();
        assert_eq!(
            (status.changed_files, status.staged, status.unstaged),
            (1, 1, 1)
        );
        assert!(remove(&repo, &plan, false, no_windows, &mut attempted).is_err());
    }

    #[test]
    fn worktree_ignored_set_requires_matching_acknowledgement() {
        let mut attempted = false;
        let (_dir, repo, target) = fixture();
        let path = Path::new(&target);
        fs::write(Path::new(&repo).join(".git/info/exclude"), "*.env\n").unwrap();
        fs::write(path.join("one.env"), "data").unwrap();
        let plan = preview(&repo, &target).unwrap();
        assert_eq!(plan.ignored, ["one.env"]);
        assert!(remove(&repo, &plan, false, no_windows, &mut attempted).is_err());
        fs::write(path.join("one.env"), "edit").unwrap();
        assert!(remove(&repo, &plan, true, no_windows, &mut attempted).is_err());
        assert!(!attempted);
        fs::write(path.join("one.env"), "data").unwrap();
        fs::write(path.join("two.env"), "data").unwrap();
        assert!(remove(&repo, &plan, true, no_windows, &mut attempted).is_err());
        remove(
            &repo,
            &preview(&repo, &target).unwrap(),
            true,
            no_windows,
            &mut attempted,
        )
        .unwrap();
        assert!(attempted);
        assert!(!path.exists());
        git(
            Path::new(&repo),
            &["show-ref", "--verify", "refs/heads/topic"],
        )
        .unwrap();
    }

    #[test]
    fn worktree_removal_protects_nested_ignored_checkouts() {
        let (_dir, repo, target) = fixture();
        let nested = Path::new(&target).join("nested");
        fs::write(Path::new(&repo).join(".git/info/exclude"), "nested/\n").unwrap();
        git(
            Path::new(&repo),
            &["worktree", "add", "--detach", nested.to_str().unwrap()],
        )
        .unwrap();
        assert_eq!(inspect(&repo, &target).unwrap().changed_files, 0);
        assert!(preview(&repo, &target).is_err());
    }

    #[test]
    fn worktree_detached_commit_must_be_reachable_before_removal() {
        let mut attempted = false;
        let (_dir, repo, target) = fixture();
        let path = Path::new(&target);
        git(path, &["checkout", "--detach"]).unwrap();
        let plan = preview(&repo, &target).unwrap();
        commit(path, "detached work");
        assert!(
            inspect(&repo, &target)
                .unwrap()
                .removal_blockers
                .contains(&"unreachable")
        );
        assert!(preview(&repo, &target).is_err());
        git(path, &["branch", "saved"]).unwrap();
        assert!(remove(&repo, &plan, false, no_windows, &mut attempted).is_err());
        assert!(preview(&repo, &target).is_ok());
    }

    fn draft(id: &str) -> PrivateCommit {
        PrivateCommit {
            id: id.to_owned(),
            subject: "draft".into(),
        }
    }

    #[test]
    fn worktree_reflog_commits_need_acknowledgement_until_rescued() {
        let (_dir, repo, target) = fixture();
        let stale = preview(&repo, &target).unwrap();
        let path = Path::new(&target);
        let oid = abandoned_commit(path);
        let mut attempted = false;
        let error = remove(&repo, &stale, true, no_windows, &mut attempted).unwrap_err();
        assert_eq!(error.to_string(), invalid("CHANGED").to_string());
        assert!(inspect(&repo, &target).unwrap().removal_blockers.is_empty());

        // Leave the commit only on the old side of the checkout record.
        git(path, &["reflog", "delete", "HEAD@{1}"]).unwrap();
        let plan = preview(&repo, &target).unwrap();
        assert_eq!(plan.private_commits, [draft(&oid)]);
        let error = remove(&repo, &plan, false, no_windows, &mut attempted).unwrap_err();
        assert_eq!(error.to_string(), invalid("COMMITS").to_string());
        assert!(!attempted);
        let root = Path::new(&repo);
        git(root, &["branch", "rescue", &oid]).unwrap();
        let saved = preview(&repo, &target).unwrap();
        assert!(saved.private_commits.is_empty());
        remove(&repo, &saved, false, no_windows, &mut attempted).unwrap();
        assert_eq!(
            git(root, &["log", "-1", "--format=%s", "rescue"]).unwrap(),
            b"draft\n"
        );
    }

    #[test]
    fn worktree_removal_discards_acknowledged_rebase_leftovers() {
        let (_dir, repo, target) = fixture();
        let path = Path::new(&target);
        for (text, message) in [("one", "notes é"), ("two", "fixup! notes é")] {
            fs::write(path.join("notes.txt"), text).unwrap();
            git(path, &["add", "notes.txt"]).unwrap();
            commit(path, message);
        }
        commit(Path::new(&repo), "upstream");
        git(
            path,
            &[
                "-c",
                "user.name=Tests",
                "-c",
                "user.email=test@example.org",
                "-c",
                "commit.gpgSign=false",
                "-c",
                "sequence.editor=true",
                "rebase",
                "-i",
                "--autosquash",
                "main",
            ],
        )
        .unwrap();
        let first = abandoned_commit(path);
        let second = abandoned_commit(path);
        let plan = preview(&repo, &target).unwrap();
        for id in [&first, &second] {
            assert!(plan.private_commits.contains(&draft(id)));
        }
        assert!(
            plan.private_commits
                .iter()
                .any(|commit| commit.subject == "notes é")
        );
        let mut attempted = false;
        remove(&repo, &plan, true, no_windows, &mut attempted).unwrap();
        assert!(!path.exists());
        assert_eq!(
            git(Path::new(&repo), &["show", "topic:notes.txt"]).unwrap(),
            b"two"
        );
    }

    fn abandoned_commit(path: &Path) -> String {
        git(path, &["switch", "--detach"]).unwrap();
        commit(path, "draft");
        let head = git(path, &["rev-parse", "HEAD"]).unwrap();
        git(path, &["switch", "-"]).unwrap();
        String::from_utf8(head).unwrap().trim().to_owned()
    }

    #[test]
    fn worktree_reflog_rechecks_the_entire_archive_batch() {
        let (dir, repo, target) = fixture();
        let root = Path::new(&repo);
        let other = dir.path().join("other");
        git(root, &["worktree", "add", "-b", "other", "../other"]).unwrap();
        let moved = dir.path().join("moved");
        fs::rename(&other, dir.path().join("away")).unwrap();
        fs::rename(&target, &moved).unwrap();
        let plan = eligible(&repo, &[]).unwrap();
        assert_eq!(plan.len(), 2);
        fs::rename(&moved, &target).unwrap();
        let oid = abandoned_commit(Path::new(&target));
        fs::rename(&target, &moved).unwrap();
        let mut attempted = false;
        let error = archive(&repo, &plan, &[], &mut attempted).unwrap_err();
        assert!(error.to_string().contains(&oid));
        assert!(!attempted);
        assert_eq!(registered(root).unwrap().len(), 3);

        fs::rename(dir.path().join("away"), &other).unwrap();
        git(&other, &["switch", "--detach", &oid]).unwrap();
        git(&other, &["switch", "other"]).unwrap();
        fs::rename(&other, dir.path().join("away")).unwrap();
        assert!(eligible(&repo, &[]).unwrap_err().to_string().contains(&oid));
        git(root, &["branch", "rescue", &oid]).unwrap();
        let saved = eligible(&repo, &[]).unwrap();
        archive(&repo, &saved, &[], &mut attempted).unwrap();
        assert_eq!(registered(root).unwrap().len(), 1);
    }

    #[test]
    fn worktree_reflog_allows_shared_branch_history_and_tagged_descendants() {
        let (dir, repo, target) = fixture();
        let path = Path::new(&target);
        commit(path, "before reset");
        git(path, &["reset", "--hard", "HEAD^"]).unwrap();
        git(path, &["switch", "--detach"]).unwrap();
        commit(path, "parent");
        commit(path, "child");
        git(path, &["tag", "saved"]).unwrap();
        git(path, &["switch", "topic"]).unwrap();
        preview(&repo, &target).unwrap();
        fs::rename(path, dir.path().join("away")).unwrap();
        assert_eq!(eligible(&repo, &[]).unwrap().len(), 1);
    }

    #[test]
    fn worktree_reflog_preserves_a_blob_after_the_private_ref_moves() {
        let (dir, repo, target) = fixture();
        let path = Path::new(&target);
        let plan = preview(&repo, &target).unwrap();
        let draft = dir.path().join("draft");
        fs::write(&draft, "unpublished").unwrap();
        let blob = git(path, &["hash-object", "-w", "../draft"]).unwrap();
        let blob = std::str::from_utf8(&blob).unwrap().trim();
        let reference = "refs/worktree/save";
        git(path, &["update-ref", "--create-reflog", reference, blob]).unwrap();
        git(path, &["update-ref", reference, "HEAD"]).unwrap();
        let mut attempted = false;
        let error = remove(&repo, &plan, false, no_windows, &mut attempted).unwrap_err();
        assert!(!attempted);
        assert!(error.to_string().contains(blob));
        fs::rename(path, dir.path().join("away")).unwrap();
        assert!(eligible(&repo, &[]).unwrap_err().to_string().contains(blob));
        git(Path::new(&repo), &["tag", "saved", blob]).unwrap();
        assert_eq!(eligible(&repo, &[]).unwrap().len(), 1);
    }

    #[test]
    fn worktree_reflog_rejects_git_warnings_about_missing_objects() {
        let (dir, repo, target) = fixture();
        let admin = preview(&repo, &target).unwrap().registration;
        let oid = abandoned_commit(Path::new(&target));
        let log = admin.join("logs/HEAD");
        let entries = fs::read_to_string(&log).unwrap();
        fs::write(&log, entries.replace(&oid, &"d".repeat(oid.len()))).unwrap();
        fs::rename(&target, dir.path().join("away")).unwrap();
        assert_eq!(
            eligible(&repo, &[]).unwrap_err().to_string(),
            invalid("REFLOGCHECK").to_string()
        );
        assert!(log.exists());
    }

    #[cfg(windows)]
    #[test]
    fn worktree_reflog_locked_on_windows_blocks_removal_and_archive() {
        use std::os::windows::fs::OpenOptionsExt;

        let (dir, repo, target) = fixture();
        let plan = preview(&repo, &target).unwrap();
        let oid = abandoned_commit(Path::new(&target));
        let log = plan.registration.join("logs/HEAD");
        let lock = fs::File::options()
            .read(true)
            .share_mode(0)
            .open(&log)
            .unwrap();
        let mut attempted = false;
        let error = remove(&repo, &plan, false, no_windows, &mut attempted).unwrap_err();
        assert!(!attempted);
        assert_eq!(error.to_string(), invalid("REFLOGCHECK").to_string());
        fs::rename(&target, dir.path().join("away")).unwrap();
        assert_eq!(
            eligible(&repo, &[]).unwrap_err().to_string(),
            invalid("REFLOGCHECK").to_string()
        );
        drop(lock);
        assert!(eligible(&repo, &[]).unwrap_err().to_string().contains(&oid));
        assert!(log.exists());
    }

    #[test]
    fn worktree_status_counts_renames_and_conflicts_once() {
        let state = parse_status(
            b"2 R. N... 1 1 1 a b R100 new name\0old name\0u UU N... 1 1 1 1 a b c conflict\0? untracked\0",
            b"new name\0",
        ).unwrap();
        assert_eq!(state.unstaged, 1);
        assert_eq!(
            (
                state.changed_files,
                state.staged,
                state.conflicts,
                state.untracked
            ),
            (3, 1, 1, 1)
        );
        assert!(parse_status(b"2 R. N... 1 1 1 a b R100 incomplete\0", b"").is_err());
        let overlap = parse_status(b"1 MM N... 1 1 1 a b \xff name\0", b"\xff name\0").unwrap();
        assert_eq!(
            (overlap.changed_files, overlap.staged, overlap.unstaged),
            (1, 1, 1)
        );
    }

    const PAUSE_REBASE: &str =
        r#"sequence.editor=sh -c 'todo=$(cat "$1") && { echo break; echo "$todo"; } > "$1"' -"#;

    #[test]
    fn worktree_archive_preserves_rebase_and_merge_autostashes() {
        for rebase in [true, false] {
            let (dir, repo, target) = fixture();
            let root = Path::new(&repo);
            let path = Path::new(&target);
            let admin = preview(&repo, &target).unwrap().registration;
            git(root, &["config", "user.name", "Tests"]).unwrap();
            git(root, &["config", "user.email", "test@example.org"]).unwrap();
            commit(if rebase { path } else { root }, "next");
            fs::write(path.join("docs/guide.md"), "draft").unwrap();
            let stash = if rebase {
                git(path, &[
                    "-c", PAUSE_REBASE,
                    "rebase", "-i", "--autostash", "main",
                ]).unwrap();
                assert_eq!(
                    git(path, &["rev-parse", "HEAD"]).unwrap(),
                    git(root, &["rev-parse", "main"]).unwrap()
                );
                admin.join("rebase-merge/autostash")
            } else {
                git(
                    path,
                    &["merge", "--no-ff", "--no-commit", "--autostash", "main"],
                )
                .unwrap();
                admin.join("MERGE_AUTOSTASH")
            };
            assert!(git(path, &["status", "--porcelain"]).unwrap().is_empty());
            assert!(inspect(&repo, &target).unwrap().operation_in_progress);
            let oid = fs::read_to_string(&stash).unwrap();
            fs::rename(path, dir.path().join("away")).unwrap();
            assert_eq!(
                eligible(&repo, &[]).unwrap_err().to_string(),
                invalid("OPERATION").to_string()
            );
            assert_eq!(fs::read_to_string(stash).unwrap(), oid);
            assert_eq!(
                git(root, &["show", &format!("{}:docs/guide.md", oid.trim())]).unwrap(),
                b"draft"
            );
        }
    }

    #[test]
    fn worktree_archive_blocks_a_cherry_pick_resolved_to_the_current_tree() {
        let (dir, repo, target) = fixture();
        let root = Path::new(&repo);
        let path = Path::new(&target);
        let file = "docs/guide.md";
        for (checkout, text) in [(root, "theirs"), (path, "ours")] {
            fs::write(checkout.join(file), text).unwrap();
            git(checkout, &["add", file]).unwrap();
            commit(checkout, text);
        }
        assert!(git(path, &["cherry-pick", "main"]).is_err());
        git(path, &["checkout", "--ours", file]).unwrap();
        git(path, &["add", file]).unwrap();
        assert!(git(path, &["status", "--porcelain"]).unwrap().is_empty());
        assert!(inspect(&repo, &target).unwrap().operation_in_progress);
        fs::rename(path, dir.path().join("moved")).unwrap();
        assert_eq!(
            eligible(&repo, &[]).unwrap_err().to_string(),
            invalid("OPERATION").to_string()
        );
    }

    #[test]
    fn worktree_archive_rechecks_every_registration_for_operations() {
        let mut attempted = false;
        let (dir, repo, target) = fixture();
        let root = Path::new(&repo);
        let admin = preview(&repo, &target).unwrap().registration;
        git(root, &["worktree", "add", "-b", "other", "../other"]).unwrap();
        fs::rename(&target, dir.path().join("moved")).unwrap();
        fs::rename(dir.path().join("other"), dir.path().join("away")).unwrap();
        let plan = eligible(&repo, &[]).unwrap();
        assert_eq!(plan.len(), 2);
        for name in [
            "rebase-merge",
            "rebase-apply",
            "sequencer",
            "MERGE_HEAD",
            "MERGE_AUTOSTASH",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "REBASE_HEAD",
            "BISECT_START",
            "gitmun-quick-pull.json",
            "index.lock",
        ] {
            let marker = admin.join(name);
            fs::write(&marker, "recovery").unwrap();
            let code = if name == "index.lock" {
                "INDEXLOCK"
            } else {
                "OPERATION"
            };
            assert_eq!(
                archive(&repo, &plan, &[], &mut attempted)
                    .unwrap_err()
                    .to_string(),
                invalid(code).to_string(),
                "{name}"
            );
            assert!(!attempted);
            assert_eq!(fs::read(&marker).unwrap(), b"recovery");
            assert!(admin.with_file_name("other").is_dir());
            fs::remove_file(marker).unwrap();
        }
        archive(&repo, &plan, &[], &mut attempted).unwrap();
        assert!(attempted);
        assert_eq!(registered(root).unwrap().len(), 1);
    }

    fn reftable_fixture() -> Option<(tempfile::TempDir, String, String)> {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-b", "main", "--ref-format=reftable"]).ok()?;
        commit(root, "initial");
        git(root, &["worktree", "add", "-b", "topic", "linked"]).unwrap();
        let trees = registered(root).unwrap();
        Some((dir, trees[0].path.clone(), trees[1].path.clone()))
    }

    #[test]
    fn worktree_reflog_protects_reftable_without_a_loose_log() {
        let Some((dir, repo, target)) = reftable_fixture() else {
            return;
        };
        let plan = preview(&repo, &target).unwrap();
        let oid = abandoned_commit(Path::new(&target));
        assert!(!plan.registration.join("logs/HEAD").exists());
        assert_eq!(
            preview(&repo, &target).unwrap().private_commits,
            [draft(&oid)]
        );
        fs::rename(&target, dir.path().join("away")).unwrap();
        assert!(eligible(&repo, &[]).unwrap_err().to_string().contains(&oid));
    }

    #[test]
    fn worktree_reftable_autostash_blocks_removal_and_archive() {
        let Some((dir, repo, target)) = reftable_fixture() else {
            return;
        };
        let root = dir.path();
        let (repo, target) = (&repo, &target);
        let path = Path::new(target);
        let admin = preview(repo, target).unwrap().registration;
        git(path, &["update-ref", "MERGE_AUTOSTASH", "HEAD"]).unwrap();
        assert!(!admin.join("MERGE_AUTOSTASH").exists());
        assert!(inspect(repo, target).unwrap().operation_in_progress);
        fs::rename(path, root.join("away")).unwrap();
        assert_eq!(
            eligible(repo, &[]).unwrap_err().to_string(),
            invalid("OPERATION").to_string()
        );
    }

    #[test]
    fn worktree_archive_rechecks_detached_commit_reachability() {
        let mut attempted = false;
        let (dir, repo, target) = fixture();
        let path = Path::new(&target);
        git(path, &["checkout", "--detach"]).unwrap();
        commit(path, "detached work");
        git(path, &["branch", "saved"]).unwrap();
        fs::rename(path, dir.path().join("moved")).unwrap();
        let plan = eligible(&repo, &[]).unwrap();
        assert_eq!(plan.len(), 1);
        git(Path::new(&repo), &["branch", "-D", "saved"]).unwrap();
        assert!(archive(&repo, &plan, &[], &mut attempted).is_err());
        assert!(eligible(&repo, &[]).is_err());
        assert_eq!(registered(Path::new(&repo)).unwrap().len(), 2);
    }

    #[test]
    fn worktree_archive_protects_the_missing_worktrees_index() {
        let mut attempted = false;
        let (dir, repo, target) = fixture();
        let moved = dir.path().join("moved");
        fs::rename(&target, &moved).unwrap();
        let plan = eligible(&repo, &[]).unwrap();
        fs::rename(&moved, &target).unwrap();
        let path = Path::new(&target);
        fs::write(path.join("notes"), "staged only").unwrap();
        git(path, &["add", "notes"]).unwrap();
        fs::write(path.join("notes"), "later edits").unwrap();
        fs::rename(path, &moved).unwrap();
        assert!(archive(&repo, &plan, &[], &mut attempted).is_err());
        assert!(eligible(&repo, &[]).is_err());
        fs::rename(&moved, &target).unwrap();
        assert_eq!(git(path, &["show", ":notes"]).unwrap(), b"staged only");
    }

    #[test]
    fn worktree_missing_relative_backlink_resolves_from_registration() {
        let (dir, repo, target) = fixture();
        let admin = preview(&repo, &target).unwrap().registration;
        fs::write(admin.join("gitdir"), "../../../../test ü/.git\n").unwrap();
        fs::rename(&target, dir.path().join("moved")).unwrap();
        assert_eq!(backlink(&admin).unwrap(), Path::new(&target).join(".git"));
    }

    #[test]
    fn worktree_archive_rejects_a_damaged_registration_on_retry() {
        let (dir, repo, target) = fixture();
        let admin = preview(&repo, &target).unwrap().registration;
        fs::rename(&target, dir.path().join("away")).unwrap();
        fs::remove_file(admin.join("commondir")).unwrap();
        assert_eq!(
            eligible(&repo, &[]).unwrap_err().to_string(),
            invalid("DAMAGED").to_string()
        );
        assert!(admin.join("index").exists());
    }

    #[cfg(windows)]
    #[test]
    fn worktree_remove_marks_a_failed_write_for_refresh() {
        use std::os::windows::fs::OpenOptionsExt;

        let (_dir, repo, target) = fixture();
        let plan = preview(&repo, &target).unwrap();
        let _file = fs::File::options()
            .read(true)
            .share_mode(1)
            .open(Path::new(&target).join("docs/guide.md"))
            .unwrap();
        let mut attempted = false;
        assert!(
            remove(&repo, &plan, false, no_windows, &mut attempted)
                .unwrap_err()
                .to_string()
                .contains("PARTIAL")
        );
        assert!(attempted);
    }

    #[test]
    fn worktree_eligible_matches_missing_registration_only() {
        let mut attempted = false;
        let (dir, repo, target) = fixture();
        set_lock(&repo, &target, LockAction::Lock("")).unwrap();
        fs::rename(&target, dir.path().join("moved")).unwrap();
        assert!(eligible(&repo, &[]).unwrap().is_empty());
        let review = Unlock {
            path: target.clone(),
            registration_id: registration_id(
                &common_dir(Path::new(&repo)).unwrap(),
                Path::new(&target),
            )
            .unwrap(),
            lock_reason: registered(Path::new(&repo)).unwrap()[1].lock_reason.clone(),
        };
        set_lock(&repo, &target, LockAction::Unlock(&review)).unwrap();
        let plan = eligible(&repo, &[]).unwrap();
        assert_eq!(plan[0].path, target);
        assert!(archive(&repo, &plan, &[PathBuf::from(&target)], &mut attempted).is_err());
        fs::rename(dir.path().join("moved"), &target).unwrap();
        assert!(archive(&repo, &plan, &[], &mut attempted).is_err());
        fs::rename(&target, dir.path().join("moved")).unwrap();
        archive(&repo, &plan, &[], &mut attempted).unwrap();
        assert!(attempted);
        assert_eq!(registered(Path::new(&repo)).unwrap().len(), 1);
    }

    fn archive_one(repo: &str) -> archives::Archive {
        let selected = eligible(repo, &[]).unwrap();
        let results = archive(repo, &selected, &[], &mut false).unwrap();
        assert_eq!(results.len(), 1);
        assert!(results[0].error.is_none(), "{results:?}");
        archives::list(repo).unwrap().pop().unwrap()
    }

    #[test]
    fn worktree_archive_selected_subset_preserves_late_missing_and_protected() {
        let (tmp, repo, target) = fixture();
        let root = Path::new(&repo);
        for name in ["late", "protected", "other"] {
            git(
                root,
                &["worktree", "add", "-b", name, &format!("../{name}")],
            )
            .unwrap();
        }
        fs::rename(&target, tmp.path().join("moved")).unwrap();
        let selected = eligible(&repo, &[]).unwrap();
        let late = tmp.path().join("late");
        fs::write(late.join("notes"), "staged").unwrap();
        git(&late, &["add", "notes"]).unwrap();
        for name in ["late", "protected", "other"] {
            fs::rename(
                tmp.path().join(name),
                tmp.path().join(format!("away-{name}")),
            )
            .unwrap();
        }
        let modules = root.join(".git/worktrees/protected/modules/manual");
        fs::create_dir_all(&modules).unwrap();
        git(&modules, &["init"]).unwrap();
        commit(&modules, "unpublished");
        let rows = archives::preview(&repo, &[]).unwrap();
        assert_eq!(rows.len(), 4);
        assert!(rows.iter().any(|r| r.blocker.as_deref() == Some("MODULES")));
        assert!(
            rows.iter()
                .any(|r| r.blocker.as_deref() == Some("RECOVERABLE"))
        );
        let results = archive(&repo, &selected, &[], &mut false).unwrap();
        assert!(results[0].error.is_none());
        assert_eq!(registered(root).unwrap().len(), 4);
        assert_eq!(
            git(&modules, &["log", "-1", "--format=%s"]).unwrap(),
            b"unpublished\n"
        );
        assert!(root.join(".git/worktrees/late/index").exists());
        let common = common_dir(root).unwrap();
        assert!(archives::check_destination(&common, Path::new(&target)).is_err());
        assert!(archives::check_destination(&common, &tmp.path().join("nested/test ü")).is_err());
    }

    #[test]
    fn worktree_archive_restore_preserves_metadata_and_checks_returned_checkout() {
        for returned in [false, true] {
            let (tmp, repo, target) = fixture();
            let root = Path::new(&repo);
            let admin = preview(&repo, &target).unwrap().registration;
            let index = fs::read(admin.join("index")).unwrap();
            let moved = tmp.path().join("moved");
            fs::rename(&target, &moved).unwrap();
            let record = archive_one(&repo);
            let reference = format!("refs/gitmun/worktree-archives/{}", record.archive_id);
            git(root, &["gc", "--prune=now"]).unwrap();
            git(root, &["show-ref", "--verify", &reference]).unwrap();
            assert_eq!(archives::list(&repo).unwrap(), [record.clone()]);
            if returned {
                fs::rename(&moved, &target).unwrap();
                let file = Path::new(&target).join(".git");
                let bytes = fs::read(&file).unwrap();
                fs::write(&file, "gitdir: ../main/.git\n").unwrap();
                assert!(archives::restore(&repo, &record, &[], &mut false).is_err());
                fs::write(&file, bytes).unwrap();
                assert!(archives::delete(&repo, &record, true, &[], &mut false).is_err());
            }
            archives::restore(&repo, &record, &[], &mut false).unwrap();
            assert_eq!(fs::read(admin.join("index")).unwrap(), index);
            assert_eq!(registered(root).unwrap()[1].is_locked, !returned);
            assert_eq!(Path::new(&target).exists(), returned);
            assert!(archives::list(&repo).unwrap().is_empty());
            assert!(git(root, &["show-ref", "--verify", &reference]).is_err());
        }
    }

    #[test]
    fn worktree_archive_restore_refuses_a_paused_rebase() {
        let (tmp, repo, target) = fixture();
        let root = Path::new(&repo);
        commit(Path::new(&target), "topic work");
        fs::rename(&target, tmp.path().join("away")).unwrap();
        let record = archive_one(&repo);
        git(root, &["switch", "topic"]).unwrap();
        git(
            root,
            &[
                "-c",
                "user.name=Tests",
                "-c",
                "user.email=test@example.org",
                "-c",
                PAUSE_REBASE,
                "rebase",
                "-i",
                "HEAD~1",
            ],
        )
        .unwrap();
        assert!(registered(root).unwrap()[0].is_detached);
        let mut attempted = false;
        let error = archives::restore(&repo, &record, &[], &mut attempted).unwrap_err();
        assert_eq!(error.to_string(), invalid("OCCUPIED").to_string());
        assert!(!attempted);
        assert_eq!(archives::list(&repo).unwrap(), [record.clone()]);
        git(root, &["rebase", "--abort"]).unwrap();
        git(root, &["switch", "main"]).unwrap();
        archives::restore(&repo, &record, &[], &mut attempted).unwrap();
    }

    #[test]
    fn worktree_archive_restore_checks_bisect_in_a_linked_checkout() {
        let (tmp, repo, target) = fixture();
        let path = Path::new(&target);
        commit(path, "middle");
        commit(path, "tip");
        fs::rename(path, tmp.path().join("away")).unwrap();
        let record = archive_one(&repo);
        let other = tmp.path().join("other");
        git(Path::new(&repo), &["worktree", "add", "../other", "topic"]).unwrap();
        git(&other, &["bisect", "start", "HEAD", "main"]).unwrap();
        assert!(registered(Path::new(&repo)).unwrap()[1].is_detached);
        let mut attempted = false;
        let error = archives::restore(&repo, &record, &[], &mut attempted).unwrap_err();
        assert_eq!(error.to_string(), invalid("OCCUPIED").to_string());
        assert!(!attempted);
        assert_eq!(archives::list(&repo).unwrap(), [record]);
    }

    #[cfg(unix)]
    #[test]
    fn worktree_management_unlocks_even_with_an_inherited_descriptor() {
        let dir = tempfile::tempdir().unwrap();
        let lock = management_lock(dir.path()).unwrap();
        let _inherited = lock.0.try_clone().unwrap();
        assert!(management_lock(dir.path()).is_err());
        drop(lock);
        assert!(management_lock(dir.path()).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn worktree_removal_unlinks_only_clean_tracked_symlinks() {
        use std::os::unix::fs::symlink;
        let (_tmp, repo, target) = fixture();
        let path = Path::new(&target);
        symlink(&repo, path.join("link")).unwrap();
        git(path, &["add", "link"]).unwrap();
        commit(path, "tracked link");
        let plan = preview(&repo, &target).unwrap();
        fs::write(Path::new(&repo).join(".git/info/exclude"), "ignored\n").unwrap();
        symlink(&repo, path.join("ignored")).unwrap();
        let mut attempted = false;
        assert!(remove(&repo, &plan, true, no_windows, &mut attempted).is_err());
        assert!(!attempted);
        fs::remove_file(path.join("ignored")).unwrap();
        remove(&repo, &plan, false, no_windows, &mut attempted).unwrap();
        assert!(Path::new(&repo).join("docs/guide.md").exists());
    }

    #[cfg(unix)]
    #[test]
    fn worktree_removal_rechecks_unreadable_private_reflogs() {
        use std::os::unix::fs::PermissionsExt;
        let (_tmp, repo, target) = fixture();
        let path = Path::new(&target);
        let plan = preview(&repo, &target).unwrap();
        let oid = abandoned_commit(path);
        let reference = "refs/worktree/save";
        git(path, &["update-ref", "--create-reflog", reference, &oid]).unwrap();
        git(path, &["update-ref", reference, "HEAD"]).unwrap();
        git(path, &["reflog", "expire", "--expire=now", "HEAD"]).unwrap();
        let log = plan.registration.join("logs").join(reference);
        let permissions = fs::metadata(&log).unwrap().permissions();
        fs::set_permissions(&log, fs::Permissions::from_mode(0)).unwrap();
        let mut attempted = false;
        let error = remove(&repo, &plan, false, no_windows, &mut attempted).unwrap_err();
        assert!(!attempted);
        if fs::File::open(&log).is_err() {
            assert_eq!(error.to_string(), invalid("REFLOGCHECK").to_string());
        }
        fs::set_permissions(&log, permissions).unwrap();
        assert_eq!(
            preview(&repo, &target).unwrap().private_commits,
            [draft(&oid)]
        );
    }

    #[test]
    fn worktree_archive_refuses_collisions_moved_branch_and_stale_deletion() {
        let (tmp, repo, target) = fixture();
        let root = Path::new(&repo);
        let admin = preview(&repo, &target).unwrap().registration;
        fs::rename(&target, tmp.path().join("away")).unwrap();
        let record = archive_one(&repo);
        fs::create_dir_all(&admin).unwrap();
        assert!(archives::restore(&repo, &record, &[], &mut false).is_err());
        fs::remove_dir(&admin).unwrap();
        git(root, &["worktree", "add", "../other", "topic"]).unwrap();
        assert!(archives::restore(&repo, &record, &[], &mut false).is_err());
        git(root, &["worktree", "remove", "../other"]).unwrap();
        commit(root, "advance");
        git(root, &["branch", "-f", "topic", "HEAD"]).unwrap();
        assert!(archives::restore(&repo, &record, &[], &mut false).is_err());
        git(root, &["branch", "-D", "topic"]).unwrap();
        assert!(archives::restore(&repo, &record, &[], &mut false).is_err());
        let mut stale = record.clone();
        stale.registration.id = "..".into();
        let mut attempted = false;
        assert!(archives::delete(&repo, &stale, true, &[], &mut attempted).is_err());
        assert!(archives::delete(&repo, &record, false, &[], &mut attempted).is_err());
        assert!(!attempted);
        assert_eq!(archives::list(&repo).unwrap(), [record.clone()]);
        archives::delete(&repo, &record, true, &[], &mut attempted).unwrap();
        assert!(attempted);
        assert!(archives::list(&repo).unwrap().is_empty());
    }

    #[test]
    fn worktree_archive_recovery_checks_both_sides_and_missing_manifests() {
        let (tmp, repo, target) = fixture();
        let admin = preview(&repo, &target).unwrap().registration;
        fs::rename(&target, tmp.path().join("away")).unwrap();
        let record = archive_one(&repo);
        let dir = Path::new(&repo)
            .join(".git/gitmun-worktree-archives")
            .join(&record.archive_id);
        let manifest = dir.with_extension("json");
        fs::rename(&manifest, tmp.path().join("manifest")).unwrap();
        assert!(archives::list(&repo).is_err());
        fs::rename(tmp.path().join("manifest"), dir.with_extension("pending")).unwrap();
        assert_eq!(archives::list(&repo).unwrap(), [record.clone()]);
        fs::rename(&manifest, dir.with_extension("delete")).unwrap();
        assert_eq!(archives::list(&repo).unwrap(), [record.clone()]);
        fs::rename(&manifest, dir.with_extension("reconnect")).unwrap();
        fs::create_dir_all(&admin).unwrap();
        assert!(archives::list(&repo).is_err());
        assert!(dir.exists() && admin.exists());
        fs::remove_dir(&admin).unwrap();
        fs::write(dir.join("locked"), RESTORED_LOCK).unwrap();
        fs::rename(&dir, &admin).unwrap();
        assert!(archives::list(&repo).unwrap().is_empty());
        assert!(admin.join("locked").exists());
    }

    #[test]
    fn worktree_private_refs_without_logs_require_shared_history() {
        for format in [
            "--ref-format=files",
            "--ref-format=reftable",
            "--object-format=sha256",
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path();
            if git(root, &["init", "-b", "main", format]).is_err() {
                continue;
            }
            commit(root, "initial");
            git(root, &["worktree", "add", "-b", "topic", "linked"]).unwrap();
            let trees = registered(root).unwrap();
            let (repo, target) = (&trees[0].path, &trees[1].path);
            let path = Path::new(target);
            let oid = abandoned_commit(path);
            git(
                path,
                &[
                    "-c",
                    "core.logAllRefUpdates=false",
                    "update-ref",
                    "refs/worktree/save",
                    &oid,
                ],
            )
            .unwrap();
            git(path, &["reflog", "expire", "--expire=now", "HEAD"]).unwrap();
            assert!(
                preview(repo, target)
                    .unwrap_err()
                    .to_string()
                    .contains(&oid)
            );
            fs::rename(path, root.join("away")).unwrap();
            assert!(eligible(repo, &[]).unwrap_err().to_string().contains(&oid));
            git(root, &["branch", "rescue", &oid]).unwrap();
            assert_eq!(eligible(repo, &[]).unwrap().len(), 1);
            fs::rename(root.join("away"), path).unwrap();
            git(path, &["update-ref", "refs/worktree/tree", "HEAD^{tree}"]).unwrap();
            assert!(
                preview(repo, target)
                    .unwrap_err()
                    .to_string()
                    .contains("PRIVATE")
            );
        }
    }

    #[test]
    fn worktree_archive_keeps_unpublished_submodule_history_after_deinit() {
        let (tmp, repo, target) = fixture();
        let path = Path::new(&target);
        let dir = preview(&repo, &target).unwrap().registration;
        git(
            path,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                "--",
                &repo,
                "manual",
            ],
        )
        .unwrap();
        commit(path, "add manual");
        let manual = path.join("manual");
        git(&manual, &["switch", "-c", "unpublished"]).unwrap();
        commit(&manual, "unpublished");
        let oid = git(&manual, &["rev-parse", "HEAD"]).unwrap();
        git(&manual, &["switch", "--detach", "HEAD^"]).unwrap();
        assert!(
            preview(&repo, &target)
                .unwrap_err()
                .to_string()
                .contains("MODULES")
        );
        git(path, &["submodule", "deinit", "--", "manual"]).unwrap();
        assert!(
            preview(&repo, &target)
                .unwrap_err()
                .to_string()
                .contains("MODULES")
        );
        fs::rename(path, tmp.path().join("offline")).unwrap();
        assert!(
            eligible(&repo, &[])
                .unwrap_err()
                .to_string()
                .contains("MODULES")
        );
        let store = dir.join("modules/manual");
        let saved = git(
            Path::new(&repo),
            &[
                "--git-dir",
                checked_path(&store).unwrap(),
                "--work-tree",
                &repo,
                "rev-parse",
                "unpublished",
            ],
        )
        .unwrap();
        assert_eq!(saved, oid);
    }

    #[test]
    fn worktree_archive_unique_ref_survives_gc_and_interrupted_delete() {
        let (tmp, repo, target) = fixture();
        let root = Path::new(&repo);
        commit(Path::new(&target), "saved only here");
        fs::rename(&target, tmp.path().join("away")).unwrap();
        let record = archive_one(&repo);
        let head = record.registration.head.as_deref().unwrap();
        let reference = format!("refs/gitmun/worktree-archives/{}", record.archive_id);
        git(root, &["branch", "-D", "topic"]).unwrap();
        git(root, &["reflog", "expire", "--expire=now", "--all"]).unwrap();
        git(root, &["gc", "--prune=now"]).unwrap();
        assert_eq!(
            git(root, &["log", "-1", "--format=%s", head]).unwrap(),
            b"saved only here\n"
        );
        assert_eq!(
            git(
                root,
                &["for-each-ref", "--contains", head, "--format=%(refname)"]
            )
            .unwrap(),
            format!("{reference}\n").as_bytes()
        );
        let dir = root
            .join(".git/gitmun-worktree-archives")
            .join(&record.archive_id);
        fs::rename(dir.with_extension("json"), dir.with_extension("delete")).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert!(archives::list(&repo).unwrap().is_empty());
        assert!(git(root, &["show-ref", "--verify", &reference]).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn worktree_removal_refuses_unreadable_ignored_files() {
        use std::os::windows::fs::OpenOptionsExt;
        let (_tmp, repo, target) = fixture();
        let ignored = Path::new(&target).join("ignored");
        fs::create_dir(&ignored).unwrap();
        fs::write(Path::new(&repo).join(".git/info/exclude"), "ignored/\n").unwrap();
        let file = ignored.join("notes");
        fs::write(&file, "draft").unwrap();
        let review = preview(&repo, &target).unwrap();
        let _lock = fs::File::options()
            .read(true)
            .share_mode(0)
            .open(&file)
            .unwrap();
        let mut attempted = false;
        assert!(remove(&repo, &review, true, no_windows, &mut attempted).is_err());
        assert!(!attempted);
        assert!(file.exists());
    }

    #[test]
    fn worktree_archive_detects_stale_metadata_and_ref_changes() {
        let (tmp, repo, target) = fixture();
        let root = Path::new(&repo);
        let admin = preview(&repo, &target).unwrap().registration;
        fs::rename(&target, tmp.path().join("away")).unwrap();
        let selected = eligible(&repo, &[]).unwrap();
        fs::write(admin.join("ORIG_HEAD"), "changed").unwrap();
        let mut attempted = false;
        assert!(archive(&repo, &selected, &[], &mut attempted).is_err());
        assert!(!attempted);
        let record = archive_one(&repo);
        let reference = format!("refs/gitmun/worktree-archives/{}", record.archive_id);
        commit(root, "move");
        git(root, &["update-ref", &reference, "HEAD"]).unwrap();
        assert!(archives::delete(&repo, &record, true, &[], &mut attempted).is_err());
        assert!(!attempted);
        assert!(
            root.join(".git/gitmun-worktree-archives")
                .join(record.archive_id)
                .is_dir()
        );
    }

    #[cfg(windows)]
    #[test]
    fn worktree_archive_locked_directory_reports_partial_batch_and_retains_refs() {
        use std::os::windows::fs::OpenOptionsExt;
        let (tmp, repo, target) = fixture();
        let root = Path::new(&repo);
        let admin = preview(&repo, &target).unwrap().registration;
        git(root, &["worktree", "add", "-b", "other", "../other"]).unwrap();
        fs::rename(tmp.path().join("other"), tmp.path().join("elsewhere")).unwrap();
        fs::rename(&target, tmp.path().join("away")).unwrap();
        let plans = eligible(&repo, &[]).unwrap();
        let lock = fs::File::options()
            .read(true)
            .custom_flags(0x02000000)
            .share_mode(1)
            .open(&admin)
            .unwrap();
        let outcomes = archive(&repo, &plans, &[], &mut false).unwrap();
        assert_eq!(outcomes.iter().filter(|r| r.error.is_some()).count(), 1);
        assert!(admin.join("index").exists());
        drop(lock);
        let records = archives::list(&repo).unwrap();
        assert_eq!(records.len(), 1);
        let record = &records[0];
        let dir = root
            .join(".git/gitmun-worktree-archives")
            .join(&record.archive_id);
        let _lock = fs::File::options()
            .read(true)
            .share_mode(1)
            .open(dir.join("gitdir"))
            .unwrap();
        assert!(archives::delete(&repo, record, true, &[], &mut false).is_err());
        let reference = format!("refs/gitmun/worktree-archives/{}", record.archive_id);
        git(root, &["show-ref", "--verify", &reference]).unwrap();
        assert!(dir.join("gitdir").exists());
    }

    #[cfg(windows)]
    #[test]
    fn worktree_failed_removal_reports_damaged_registration() {
        use std::os::windows::fs::OpenOptionsExt;
        let (_tmp, repo, target) = fixture();
        let plan = preview(&repo, &target).unwrap();
        let _lock = fs::File::options()
            .read(true)
            .share_mode(1)
            .open(plan.registration.join("gitdir"))
            .unwrap();
        let error = remove(&repo, &plan, false, no_windows, &mut false).unwrap_err();
        assert!(error.to_string().contains("SURVIVOR"));
        assert!(plan.registration.join("gitdir").exists());
    }
}
