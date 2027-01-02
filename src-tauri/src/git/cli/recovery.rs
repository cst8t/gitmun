//! Keeps files that a discard or a stash takes out of the worktree.

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use super::shared_file::SharedPermissions;
use super::{CliGitHandler, GitError, GitResult};
use crate::file_move::{file_digest, move_file_new};

const KEEP_SECONDS: u64 = 30 * 24 * 60 * 60;
const RECORD: &str = "recovery.json";
/// Marks copies that could not be put back, which nobody chose to remove.
const KEEP_MARKER: &str = "keep";

pub(super) fn unsafe_selection() -> GitError {
    GitError::InvalidInput("GITMUN_DISCARD_UNSAFE".into())
}

#[derive(Debug, PartialEq)]
pub(super) enum Entry {
    Missing,
    Directory,
    Link(PathBuf),
    File([u8; 32]),
}

pub(super) fn inspect_entry(path: &Path) -> GitResult<Entry> {
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        // A path below a file does not exist either.
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(Entry::Missing);
        }
        Err(e) => return Err(e.into()),
    };
    if meta.is_symlink() {
        return Ok(Entry::Link(fs::read_link(path)?));
    }
    if meta.is_dir() {
        return Ok(Entry::Directory);
    }
    if !meta.is_file() {
        return Err(unsafe_selection());
    }
    Ok(Entry::File(file_digest(path)?))
}

/// Holds removed files in the common Git directory, which outlives linked
/// worktrees. They stay there for a while even when a stash holds them too, because
/// another program may still be writing to a file through a handle it opened before.
pub(super) struct RecoveryStore {
    pub(super) root: PathBuf,
    pub(super) moved: Vec<(PathBuf, PathBuf)>,
}

impl RecoveryStore {
    pub(super) fn create(
        repo: &Path,
        operation: &str,
        remove: &[(PathBuf, Entry)],
    ) -> GitResult<Self> {
        let parent = CliGitHandler::common_dir(repo)?.join("gitmun-recovery");
        match fs::create_dir(&parent) {
            // Everyone who shares the repository keeps recovery copies here.
            Ok(()) => SharedPermissions::of(repo)?.apply(&parent)?,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        let seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        remove_expired(&parent, seconds);
        let prefix = format!("{seconds}-");
        let mut builder = tempfile::Builder::new();
        builder.prefix(&prefix);
        // The folder that kept a file private does not move with it.
        #[cfg(unix)]
        builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
        let root = builder.tempdir_in(parent)?.keep();
        // Written first, so an interrupted operation can still be traced.
        let record = serde_json::json!({
            "operation": operation,
            "worktree": repo,
            "removedAt": seconds,
            "files": remove
                .iter()
                .filter(|(_, entry)| *entry != Entry::Directory)
                .map(|(path, _)| path.strip_prefix(repo).unwrap_or(path))
                .collect::<Vec<_>>(),
        });
        let mut file = fs::File::create_new(root.join(RECORD))?;
        file.write_all(format!("{record:#}\n").as_bytes())?;
        file.sync_all()?;
        Ok(Self {
            root,
            moved: Vec::new(),
        })
    }

    pub(super) fn take(&mut self, repo: &Path, path: PathBuf, entry: &Entry) -> GitResult<()> {
        let relative = path.strip_prefix(repo).map_err(|_| unsafe_selection())?;
        for parent in relative.ancestors().skip(1) {
            if !repo.join(parent).symlink_metadata()?.is_dir() {
                return Err(unsafe_selection());
            }
        }
        if inspect_entry(&path)? != *entry {
            return Err(unsafe_selection());
        }
        if *entry == Entry::Directory {
            return Ok(fs::remove_dir(path)?);
        }
        let saved = self.root.join("files").join(relative);
        fs::create_dir_all(saved.parent().ok_or_else(unsafe_selection)?)?;
        move_file_new(&path, &saved)?;
        self.moved.push((path, saved.clone()));
        if inspect_entry(&saved)? != *entry {
            return Err(unsafe_selection());
        }
        Ok(())
    }

    /// Returns whether every file is back in the worktree.
    pub(super) fn put_back(&self) -> bool {
        let mut complete = true;
        for (path, saved) in self.moved.iter().rev() {
            complete &= path
                .parent()
                .is_some_and(|parent| fs::create_dir_all(parent).is_ok())
                && move_file_new(saved, path).is_ok();
        }
        if complete {
            drop(fs::remove_dir_all(&self.root));
        } else {
            self.keep();
        }
        complete
    }

    /// Exempts these copies from expiry.
    pub(super) fn keep(&self) {
        drop(fs::File::create(self.root.join(KEEP_MARKER)));
    }
}

/// Failures are ignored, because old copies must not stop the current operation.
fn remove_expired(parent: &Path, now: u64) {
    let Ok(copies) = fs::read_dir(parent) else {
        return;
    };
    for copy in copies.flatten() {
        let name = copy.file_name();
        let created = name
            .to_str()
            .and_then(|name| name.split_once('-'))
            .and_then(|(seconds, _)| seconds.parse::<u64>().ok());
        let expired = created.is_some_and(|created| now.saturating_sub(created) > KEEP_SECONDS);
        let root = copy.path();
        if expired
            && copy.file_type().is_ok_and(|kind| kind.is_dir())
            && root.join(RECORD).is_file()
            && matches!(root.join(KEEP_MARKER).try_exists(), Ok(false))
        {
            drop(fs::remove_dir_all(root));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_old_unmarked_recovery_copies_expire() {
        let parent = tempfile::tempdir().unwrap();
        let now = 100 * KEEP_SECONDS;
        let old = now - KEEP_SECONDS - 1;
        let add = |name: String, files: &[&str]| {
            let root = parent.path().join(name);
            fs::create_dir(&root).unwrap();
            for file in files {
                fs::write(root.join(file), "").unwrap();
            }
            root
        };
        let expired = add(format!("{old}-a"), &[RECORD]);
        let kept = [
            add(format!("{}-b", now - KEEP_SECONDS), &[RECORD]),
            add(format!("{}-future", now + 5), &[RECORD]),
            add(format!("{old}-marked"), &[RECORD, KEEP_MARKER]),
            add(format!("{old}-unknown"), &[]),
            add("notes".into(), &[RECORD]),
        ];
        remove_expired(parent.path(), now);
        assert!(!expired.exists());
        for root in kept {
            assert!(root.exists(), "{}", root.display());
        }
    }
}
