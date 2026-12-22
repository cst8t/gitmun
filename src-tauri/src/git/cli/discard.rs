use std::collections::HashSet;
use std::fs;
use std::path::Path;

use super::{CliGitHandler, GitError, GitResult};

// Keep inspection arguments below the Windows command-line limit, including quoting.
const ARGUMENT_BUDGET: usize = 24_000;

fn unsafe_selection() -> GitError {
    GitError::InvalidInput("GITMUN_DISCARD_UNSAFE".into())
}

fn check_directory(root: &Path) -> GitResult<()> {
    let mut pending = vec![root.to_owned()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            if entry.file_name().eq_ignore_ascii_case(".git") {
                return Err(unsafe_selection());
            }
            if entry.file_type()?.is_dir() {
                pending.push(entry.path());
            }
        }
    }
    Ok(())
}

impl CliGitHandler {
    pub(super) fn discard_paths(repo: &Path, files: &[String]) -> GitResult<()> {
        let paths: HashSet<&str> = files
            .iter()
            .map(|s| s.strip_suffix('/').unwrap_or(s))
            .collect();
        if paths.is_empty() || !repo.join(".git").try_exists()? {
            return Err(unsafe_selection());
        }
        let mut parents = HashSet::new();
        for &path in &paths {
            if path.len() + 3 > ARGUMENT_BUDGET
                || path.contains('\0')
                || path.split('/').any(|part| {
                    matches!(part, "" | "." | "..")
                        || part.eq_ignore_ascii_case(".git")
                        || cfg!(windows)
                            && (part.contains(['\\', ':'])
                                || part.ends_with([' ', '.'])
                                || part.eq_ignore_ascii_case("git~1"))
                })
            {
                return Err(unsafe_selection());
            }
            for (offset, _) in path.match_indices('/') {
                let parent = &path[..offset];
                if paths.contains(parent) {
                    return Err(unsafe_selection());
                }
                if parents.insert(parent) {
                    let dir = repo.join(parent);
                    match dir.symlink_metadata() {
                        Ok(meta) if meta.is_dir() && !dir.join(".git").try_exists()? => {}
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        _ => return Err(unsafe_selection()),
                    }
                }
            }
        }

        let has_head = Self::has_head_commit(repo)?;
        let mut restore = Vec::new();
        let mut remove = Vec::new();
        let mut remaining = paths.into_iter().peekable();
        while remaining.peek().is_some() {
            let mut budget = ARGUMENT_BUDGET;
            let mut batch = Vec::new();
            while let Some(&path) = remaining.peek() {
                let cost = path.len() + 3;
                if cost > budget {
                    break;
                }
                budget -= cost;
                batch.push(path);
                remaining.next();
            }
            let inspect = |args: &[&str]| {
                let mut command = vec!["--no-optional-locks", "--literal-pathspecs"];
                command.extend_from_slice(args);
                command.push("--");
                command.extend_from_slice(&batch);
                Self::run_git_bytes(&command, Some(repo))
            };
            if has_head {
                let tree = inspect(&["ls-tree", "-r", "-z", "HEAD"])?;
                if tree
                    .split(|b| *b == 0)
                    .any(|entry| entry.starts_with(b"160000 "))
                {
                    return Err(unsafe_selection());
                }
            }
            let index = inspect(&["ls-files", "--stage", "-z"])?;
            let mut tracked = HashSet::new();
            for entry in index.split(|b| *b == 0).filter(|e| !e.is_empty()) {
                let record = std::str::from_utf8(entry).map_err(|_| unsafe_selection())?;
                let (meta, name) = record.split_once('\t').ok_or_else(unsafe_selection)?;
                if meta.starts_with("160000 ") || !meta.ends_with(" 0") {
                    return Err(unsafe_selection());
                }
                tracked.extend(Path::new(name).ancestors());
            }
            let status = inspect(&[
                "status",
                "--porcelain=v1",
                "-z",
                "--no-renames",
                "--untracked-files=all",
                "--ignored=matching",
            ])?;
            let mut untracked = HashSet::new();
            let mut ignored = HashSet::new();
            for entry in status.split(|b| *b == 0).filter(|e| !e.is_empty()) {
                let group = match entry.get(..3) {
                    Some(b"?? ") => &mut untracked,
                    Some(b"!! ") => &mut ignored,
                    _ => continue,
                };
                let name = std::str::from_utf8(&entry[3..]).map_err(|_| unsafe_selection())?;
                group.extend(Path::new(name).ancestors());
            }
            for path in batch {
                let relative = Path::new(path);
                let full = repo.join(path);
                if tracked.contains(relative) {
                    if untracked.contains(relative) || ignored.contains(relative) {
                        return Err(unsafe_selection());
                    }
                    restore.extend_from_slice(path.as_bytes());
                    restore.push(0);
                } else {
                    let directory = full.symlink_metadata()?.is_dir();
                    if !(untracked.contains(relative) || directory && ignored.contains(relative)) {
                        return Err(unsafe_selection());
                    }
                    if directory {
                        check_directory(&full)?;
                    }
                    remove.push((full, directory));
                }
            }
        }
        if !restore.is_empty() {
            Self::run_git_with_stdin(
                &[
                    "--literal-pathspecs",
                    "restore",
                    "--worktree",
                    "--pathspec-from-file=-",
                    "--pathspec-file-nul",
                ],
                repo,
                &restore,
            )?;
        }
        for (path, directory) in remove {
            if directory {
                fs::remove_dir_all(path)?;
            } else {
                fs::remove_file(path)?;
            }
        }
        Ok(())
    }
}
