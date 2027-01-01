use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::recovery::{Entry, RecoveryStore, inspect_entry, unsafe_selection};
use super::{CliGitHandler, GitError, GitResult};

// Keep inspection arguments below the Windows command-line limit, including quoting.
const ARGUMENT_BUDGET: usize = 24_000;

// Record parents first, so cleanup can visit children first without ever
// recursively deleting a directory that has acquired new contents.
fn snapshot(root: &Path, hash: &mut Sha256) -> GitResult<Vec<(PathBuf, Entry)>> {
    let mut pending = vec![root.to_owned()];
    let mut entries = Vec::new();
    while let Some(path) = pending.pop() {
        let entry = inspect_entry(&path)?;
        hash.update(path.as_os_str().as_encoded_bytes());
        hash.update([0]);
        match &entry {
            Entry::Directory => {
                hash.update(b"D");
                let mut children = Vec::new();
                for child in fs::read_dir(&path)? {
                    let child = child?;
                    if child.file_name().eq_ignore_ascii_case(".git") {
                        return Err(unsafe_selection());
                    }
                    children.push(child.path());
                }
                children.sort();
                pending.extend(children);
            }
            Entry::File(bytes) => {
                hash.update(b"F");
                hash.update(bytes);
            }
            Entry::Missing => hash.update(b"M"),
            Entry::Link(link) => {
                hash.update(b"L");
                hash.update(link.as_os_str().as_encoded_bytes());
                hash.update([0]);
            }
        }
        entries.push((path, entry));
    }
    Ok(entries)
}

struct DiscardPlan {
    version: String,
    /// Index entries to write back, separated by NUL.
    restore: Vec<u8>,
    remove: Vec<(PathBuf, Entry)>,
}

impl CliGitHandler {
    pub(crate) fn preview_discard(
        repo: &Path,
        files: &[String],
        directories: &[String],
    ) -> GitResult<String> {
        Ok(Self::discard_plan(repo, files, Some(directories))?.version)
    }

    fn discard_plan(
        repo: &Path,
        files: &[String],
        directories: Option<&[String]>,
    ) -> GitResult<DiscardPlan> {
        let mut hash = Sha256::new();
        let paths: std::collections::BTreeSet<&str> = files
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
            hash.update(&index);
            let mut tracked = HashSet::new();
            let mut indexed = HashSet::new();
            for entry in index.split(|b| *b == 0).filter(|e| !e.is_empty()) {
                let record = std::str::from_utf8(entry).map_err(|_| unsafe_selection())?;
                let (meta, name) = record.split_once('\t').ok_or_else(unsafe_selection)?;
                if meta.starts_with("160000 ") || !meta.ends_with(" 0") {
                    return Err(unsafe_selection());
                }
                tracked.extend(Path::new(name).ancestors());
                indexed.insert(Path::new(name));
                restore.extend_from_slice(name.as_bytes());
                restore.push(0);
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
                if let Some(directories) = directories {
                    let expected = directories
                        .iter()
                        .any(|dir| dir.trim_end_matches('/') == path);
                    if expected != full.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                        return Err(unsafe_selection());
                    }
                }
                let entries = snapshot(&full, &mut hash)?;
                if tracked.contains(relative) {
                    if untracked.contains(relative) || ignored.contains(relative) {
                        return Err(unsafe_selection());
                    }
                    // Keep directories unless they stand where a file belongs.
                    remove.extend(entries.into_iter().filter(|(_, entry)| match entry {
                        Entry::Missing => false,
                        Entry::Directory => indexed.contains(relative),
                        _ => true,
                    }));
                } else {
                    let directory = full.symlink_metadata()?.is_dir();
                    if !(untracked.contains(relative) || directory && ignored.contains(relative)) {
                        return Err(unsafe_selection());
                    }
                    remove.extend(entries);
                }
            }
        }
        Ok(DiscardPlan {
            version: format!("{:x}", hash.finalize()),
            restore,
            remove,
        })
    }

    /// Discards the selection and returns the directory holding the removed files.
    pub(crate) fn discard_reviewed(
        repo: &Path,
        files: &[String],
        expected: Option<&str>,
    ) -> GitResult<Option<PathBuf>> {
        let DiscardPlan {
            version,
            restore,
            remove,
        } = Self::discard_plan(repo, files, None)?;
        if expected.is_some_and(|v| v != version) {
            return Err(unsafe_selection());
        }
        let mut store = RecoveryStore::create(repo, "discard", &remove)?;
        let root = store.root.clone();
        let result = (|| -> GitResult<()> {
            for (path, entry) in remove.into_iter().rev() {
                store.take(repo, path, &entry)?;
            }
            if !restore.is_empty() {
                // The old contents have moved away. Without --force, Git refuses to
                // overwrite anything saved at these paths in the meantime.
                Self::run_git_with_stdin(
                    &["checkout-index", "-u", "-z", "--stdin"],
                    repo,
                    &restore,
                )?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            return Err(if store.put_back() {
                error
            } else {
                GitError::InvalidInput(format!("GITMUN_DISCARD_RECOVERY:{}", root.display()))
            });
        }
        if store.moved.is_empty() {
            drop(fs::remove_dir_all(&root));
            return Ok(None);
        }
        Ok(Some(root))
    }
}
