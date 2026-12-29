use super::*;
use sha2::{Digest, Sha256};
use std::ffi::OsString;

impl CliGitHandler {
    pub(super) fn check_reset_paths(repo: &Path, target: &str) -> GitResult<()> {
        let index = Self::run_git_bytes(&["ls-files", "--stage", "-z"], Some(repo))?;
        let ignore_case = Self::config_flag(repo, "core.ignorecase")?;
        let key = |name: &Path| Self::path_key(name, ignore_case);
        let mut tracked = HashMap::new();
        for record in index.split(|byte| *byte == 0).filter(|v| !v.is_empty()) {
            let (meta, name) = split_record(record)
                .ok_or_else(|| GitError::InvalidInput("GITMUN_RESET_INDEX".into()))?;
            let gitlink = meta.starts_with(b"160000 ") && meta.ends_with(b" 0");
            tracked.insert(key(&name), gitlink);
        }
        let tracked_file = |name: &Path| tracked.get(&key(name)) == Some(&false);
        let tree = Self::run_git_bytes(&["ls-tree", "-rz", target], Some(repo))?;
        let mut checked = HashSet::new();
        for record in tree.split(|byte| *byte == 0).filter(|v| !v.is_empty()) {
            let (meta, name) = split_record(record)
                .ok_or_else(|| GitError::InvalidInput("GITMUN_RESET_TREE".into()))?;
            let path = name.as_path();
            for item in path
                .ancestors()
                .filter(|v| !v.as_os_str().is_empty())
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
            {
                if !checked.insert(item.to_owned()) {
                    continue;
                }
                let entry = match repo.join(item).symlink_metadata() {
                    // Unix reports a path beneath a file as NotADirectory. The file
                    // itself was checked as an ancestor.
                    Err(e)
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                        ) =>
                    {
                        continue;
                    }
                    result => result?,
                };
                let replaceable = if !entry.is_dir() {
                    // Tracked contents are what a hard reset discards, including a
                    // file that the target replaces with a directory.
                    tracked_file(item)
                } else if item != path {
                    true
                } else {
                    meta.starts_with(b"160000 ") && tracked.get(&key(path)) == Some(&true)
                        || only_tracked_files(repo, item, &tracked_file)?
                };
                if !replaceable {
                    return Err(GitError::InvalidInput(format!(
                        "GITMUN_RESET_COLLISION:{}",
                        item.display()
                    )));
                }
            }
        }
        Ok(())
    }

    /// The name to compare paths by when `core.ignorecase` may be set. Names that are
    /// not UTF-8 are compared exactly, so that none passes for another.
    pub(super) fn path_key(path: &Path, ignore_case: bool) -> OsString {
        match path.to_str() {
            Some(name) if ignore_case => name.to_lowercase().into(),
            _ => path.into(),
        }
    }

    /// Keeps patches applicable whatever the user's diff display settings are.
    pub(super) const PORTABLE_PATCH: [&str; 6] = [
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--submodule=short",
        "--src-prefix=a/",
        "--dst-prefix=b/",
    ];

    /// Git refuses to apply an exported patch that has no context.
    pub(super) const EXPORT_CONTEXT: &str = "--unified=3";

    /// A type change is a deletion followed by a creation. Applying one hunk of
    /// it would stage an empty file.
    pub(super) fn has_several_file_headers(diff: &[u8]) -> bool {
        diff.split(|byte| *byte == b'\n')
            .filter(|line| line.starts_with(b"diff --git "))
            .nth(1)
            .is_some()
    }

    pub(super) fn hunk_diff(repo: &Path, path: &str, staged: bool) -> GitResult<(Vec<u8>, String)> {
        Self::validate_repo_relative_path(path)?;
        let mut args = vec![
            "--no-optional-locks",
            "--literal-pathspecs",
            "diff",
            "--full-index",
        ];
        args.extend(Self::PORTABLE_PATCH);
        if staged {
            args.push("--cached");
        }
        args.extend(["--", path]);
        let raw = Self::run_git_bytes(&args, Some(repo))?;
        let mut hash = Sha256::new();
        hash.update([staged as u8]);
        hash.update(path.as_bytes());
        hash.update([0]);
        // Include the index entry even when a mode-only diff omits the index header.
        hash.update(Self::run_git_bytes(
            &[
                "--literal-pathspecs",
                "ls-files",
                "--stage",
                "-z",
                "--",
                path,
            ],
            Some(repo),
        )?);
        hash.update(&raw);
        Ok((raw, format!("{:x}", hash.finalize())))
    }

    pub(super) fn apply_reviewed_hunk(
        request: &HunkStageRequest,
        staged: bool,
    ) -> GitResult<OperationResult> {
        let repo = Self::normalise_repo_path(&request.repo_path)?;
        let path = &request.file_path;
        Self::reject_gitlink_file_operation(&repo, path)?;
        let (raw, version) = Self::hunk_diff(&repo, path, staged)?;
        let stale = || GitError::InvalidInput("GITMUN_HUNK_STALE".into());
        if version != request.version {
            return Err(stale());
        }
        if Self::has_several_file_headers(&raw) {
            return Err(GitError::InvalidInput("GITMUN_HUNK_UNSUPPORTED".into()));
        }
        let mut patch = Vec::new();
        let mut count = 0;
        for line in raw.split_inclusive(|b| *b == b'\n') {
            if line.starts_with(b"@@ ") {
                count += 1;
            }
            if count == 0 {
                patch.extend_from_slice(line);
            } else if count - 1 == request.hunk_index {
                if line.starts_with(b"@@ ") {
                    patch.extend(standalone_hunk_header(line, staged).ok_or_else(stale)?);
                } else {
                    patch.extend_from_slice(line);
                }
            }
        }
        if count <= request.hunk_index {
            return Err(stale());
        }
        // The version check above replaces the context that diff.context=0 leaves out.
        let mut args = vec![
            "apply",
            "--cached",
            "--unidiff-zero",
            "--whitespace=nowarn",
            "--no-ignore-whitespace",
        ];
        if staged {
            args.push("-R");
        }
        Self::run_git_with_stdin(&args, &repo, &patch)?;
        let action = if staged { "Unstaged" } else { "Staged" };
        Ok(OperationResult {
            message: format!("{action} hunk {} of {path}", request.hunk_index),
            output: None,
            repo_path: Some(Self::path_to_string(&repo)),
            backend_used: "git-cli".into(),
            interpreted_error: None,
        })
    }

    pub(super) fn apply_stash(repo: &Path, oid: &str) -> GitResult<String> {
        if !Self::stash_ids(repo)?.lines().any(|id| id == oid) {
            return Err(super::stash_cleanup::stash_changed());
        }
        Self::check_ignored_files(repo, Incoming::Stash, oid)?;
        Self::run_git(&["stash", "apply", oid], Some(repo))
    }

    pub(super) fn remove_stash(
        repo: &Path,
        request: &StashRequest,
        apply_first: bool,
    ) -> GitResult<String> {
        let before = Self::stash_ids(repo)?;
        let oid = request.oid.as_str();
        let slot = request.stash_index as usize;
        if before.lines().nth(slot) != Some(oid)
            || before.lines().filter(|s| *s == oid).count() != 1
        {
            return Err(super::stash_cleanup::stash_changed());
        }
        let mut output = String::new();
        if apply_first {
            // Refuse before the working tree changes, not when removing the entry.
            if before.lines().count() > 1 {
                Self::reject_reftable_stashes(repo)?;
            }
            Self::check_ignored_files(repo, Incoming::Stash, oid)?;
            Self::back_up_stash(repo, oid)?;
            output = Self::run_git(&["stash", "apply", oid], Some(repo))?;
        }
        let backup = Self::remove_stash_entry(repo, &before, slot)?;
        output.push_str(&format!("\n{backup}"));
        Ok(output)
    }
}

/// Git places a hunk by the line number of the result, which counts the other hunks
/// of the file too. This header describes the hunk applied, or reversed, on its own.
fn standalone_hunk_header(line: &[u8], reverse: bool) -> Option<Vec<u8>> {
    let end = line.windows(3).skip(1).position(|part| part == b" @@")? + 1;
    let ranges = std::str::from_utf8(&line[3..end]).ok()?;
    let (old, new) = ranges.split_once(' ')?;
    let old = old.strip_prefix('-')?;
    let new = new.strip_prefix('+')?;
    let (from, to) = if reverse { (new, old) } else { (old, new) };
    let (start, length) = from.split_once(',').unwrap_or((from, "1"));
    let start = start.parse::<usize>().ok()?;
    // An empty range names the line before the insertion.
    let start = if length == "0" { start + 1 } else { start };
    let to = match to.split_once(',') {
        Some((_, length)) => format!("{start},{length}"),
        None => start.to_string(),
    };
    let (old, new) = if reverse {
        (to.as_str(), from)
    } else {
        (from, to.as_str())
    };
    let mut header = format!("@@ -{old} +{new}").into_bytes();
    header.extend_from_slice(&line[end..]);
    Some(header)
}

/// Splits `<details>\t<name>`. Names keep their bytes, which need not be UTF-8.
pub(super) fn split_record(record: &[u8]) -> Option<(&[u8], PathBuf)> {
    let tab = record.iter().position(|byte| *byte == b'\t')?;
    Some((&record[..tab], path_on_disk(&record[tab + 1..])))
}

/// The path that Git reads and writes for a name in its index or a tree.
#[cfg(unix)]
pub(super) fn path_on_disk(name: &[u8]) -> PathBuf {
    <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(name).into()
}

/// The path that Git reads and writes for a name in its index or a tree. Git for
/// Windows reads invalid UTF-8 as Latin-1 and spells out control characters in hex.
#[cfg(not(unix))]
pub(super) fn path_on_disk(name: &[u8]) -> PathBuf {
    let mut path = String::with_capacity(name.len());
    for chunk in name.utf8_chunks() {
        path.push_str(chunk.valid());
        for byte in chunk.invalid() {
            if *byte >= 0xa0 {
                path.push(char::from(*byte));
            } else {
                path.push_str(&format!("{byte:02x}"));
            }
        }
    }
    path.into()
}

fn only_tracked_files(
    repo: &Path,
    directory: &Path,
    tracked: &dyn Fn(&Path) -> bool,
) -> GitResult<bool> {
    let mut pending = vec![directory.to_owned()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(repo.join(&directory))? {
            let entry = entry?;
            // Git separates names with a slash on every platform.
            let mut path = directory.clone().into_os_string();
            path.push("/");
            path.push(entry.file_name());
            let path = PathBuf::from(path);
            if entry.file_type()?.is_dir() {
                pending.push(path);
            } else if !tracked(&path) {
                return Ok(false);
            }
        }
    }
    Ok(true)
}
