//! Installs a staged Local Copy without losing changes made at the destination.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::{fs, io};

use super::{
    canonical_destination_path, check_local_copy_cancelled, filesystem_failure,
    is_git_metadata_name, local_copy_error, parent_folder,
};
use crate::file_move::move_file_new;
use crate::git::types::{LocalCopyDestinationMode, LocalCopyError, LocalCopyWarning};

/// A private directory next to the destination, removed when dropped.
pub(super) struct CopyWorkspace(Option<tempfile::TempDir>);

impl CopyWorkspace {
    pub(super) fn new(destination: &Path) -> Result<Self, LocalCopyError> {
        let parent = parent_folder(destination);
        let mut builder = tempfile::Builder::new();
        builder.prefix(".gitmun-local-copy-");
        // Files are more exposed here than in the folder they are copied from.
        #[cfg(unix)]
        builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
        builder
            .tempdir_in(parent)
            .map(|directory| Self(Some(directory)))
            .map_err(|error| filesystem_failure(parent, error))
    }

    pub(super) fn join(&self, name: &str) -> PathBuf {
        self.0
            .as_ref()
            .expect("workspace is present until it is removed")
            .path()
            .join(name)
    }

    /// Leaves the workspace in place for the user.
    fn keep(mut self) {
        drop(self.0.take().map(tempfile::TempDir::keep));
    }

    pub(super) fn remove(mut self) -> Option<LocalCopyWarning> {
        let path = self.0.take()?.keep();
        remove_tree(&path)
            .err()
            .map(|error| warning("backupCleanupFailed", &path, Some(error)))
    }
}

impl Drop for CopyWorkspace {
    fn drop(&mut self) {
        if let Some(directory) = self.0.take() {
            drop(remove_tree(&directory.keep()));
        }
    }
}

fn changed(destination: &Path) -> LocalCopyError {
    local_copy_error("destinationChanged", Some(destination), None)
}

fn warning(code: &str, path: &Path, detail: Option<io::Error>) -> LocalCopyWarning {
    LocalCopyWarning {
        code: code.to_string(),
        path: Some(path.to_string_lossy().to_string()),
        detail: detail.map(|error| error.to_string()),
    }
}

/// Changes permissions only if something cannot be removed without that.
fn remove_tree(folder: &Path) -> io::Result<()> {
    fs::remove_dir_all(folder).or_else(|_| {
        drop(make_tree_removable(folder));
        fs::remove_dir_all(folder)
    })
}

/// Removing a file needs access to its folder only. Files keep their permissions,
/// because a hard link shares them with a file outside the workspace.
#[cfg(unix)]
fn make_tree_removable(folder: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::symlink_metadata(folder)?.permissions().mode();
    if mode & 0o700 != 0o700 {
        fs::set_permissions(folder, fs::Permissions::from_mode(mode | 0o700))?;
    }
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            make_tree_removable(&entry.path())?;
        }
    }
    Ok(())
}

/// Some Windows file systems also refuse to remove files that are read-only.
#[cfg(not(unix))]
fn make_tree_removable(folder: &Path) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let metadata = entry.metadata()?;
        if metadata.is_dir() {
            make_tree_removable(&entry.path())?;
        }
        let mut permissions = metadata.permissions();
        if permissions.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
            drop(fs::set_permissions(entry.path(), permissions));
        }
    }
    Ok(())
}

/// Moves a file or folder, and fails if something exists at `to`.
pub(super) fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    // A folder that its owner cannot write to cannot be moved elsewhere on Unix.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let metadata = from.symlink_metadata()?;
        let permissions = metadata.permissions();
        if metadata.is_dir() && permissions.mode() & 0o200 == 0 {
            fs::set_permissions(from, fs::Permissions::from_mode(permissions.mode() | 0o200))?;
            let result = move_file_new(from, to);
            let moved = if result.is_ok() { to } else { from };
            fs::set_permissions(moved, permissions)?;
            return result;
        }
    }
    move_file_new(from, to)
}

/// Enough to notice an edit without reading the contents. A rename preserves it.
#[derive(Debug, PartialEq)]
enum Fingerprint {
    Missing,
    File {
        len: u64,
        modified: Option<std::time::SystemTime>,
        #[cfg(unix)]
        inode: u64,
    },
    Link(PathBuf),
    Folder(BTreeMap<OsString, Fingerprint>),
    Other,
}

impl Fingerprint {
    fn of(path: &Path) -> io::Result<Self> {
        let metadata = match path.symlink_metadata() {
            Ok(metadata) => metadata,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(Self::Missing);
            }
            Err(error) => return Err(error),
        };
        if metadata.is_symlink() {
            return Ok(Self::Link(fs::read_link(path)?));
        }
        if metadata.is_dir() {
            return fs::read_dir(path)?
                .map(|entry| {
                    let entry = entry?;
                    Ok((entry.file_name(), Self::of(&entry.path())?))
                })
                .collect::<io::Result<_>>()
                .map(Self::Folder);
        }
        if !metadata.is_file() {
            return Ok(Self::Other);
        }
        Ok(Self::File {
            len: metadata.len(),
            modified: metadata.modified().ok(),
            #[cfg(unix)]
            inode: std::os::unix::fs::MetadataExt::ino(&metadata),
        })
    }
}

/// Lists what replaces something when `source` is laid over `destination`. Folders
/// on both sides are merged, so only their contents are listed.
fn overlaid_paths(
    source: &Path,
    destination: &Path,
    include_git: bool,
) -> io::Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    let mut folders = vec![PathBuf::new()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(source.join(&folder))? {
            let entry = entry?;
            let is_git = is_git_metadata_name(&entry.file_name());
            if is_git && !include_git {
                continue;
            }
            let path = folder.join(entry.file_name());
            let existing = destination.join(&path).symlink_metadata();
            if !is_git
                && entry.file_type()?.is_dir()
                && existing.is_ok_and(|existing| existing.is_dir())
            {
                folders.push(path);
            } else {
                paths.push(path);
            }
        }
    }
    Ok(paths)
}

/// What the destination held before the copy was staged.
pub(super) struct DestinationSnapshot {
    /// Absent when the copy creates the destination.
    canonical: Option<PathBuf>,
    pub(super) has_git: bool,
    mode: LocalCopyDestinationMode,
    /// The paths that the copy replaces, relative to the destination.
    replaced: BTreeMap<PathBuf, Fingerprint>,
}

impl DestinationSnapshot {
    pub(super) fn record(
        destination: &Path,
        mode: LocalCopyDestinationMode,
        has_git: bool,
    ) -> Result<Self, LocalCopyError> {
        let mut snapshot = Self {
            canonical: None,
            has_git,
            mode,
            replaced: BTreeMap::new(),
        };
        if destination.exists() {
            snapshot.canonical = Some(canonical_destination_path(destination)?);
            if mode == LocalCopyDestinationMode::DeleteExisting {
                snapshot.replaced = Self::contents(destination)
                    .map_err(|error| filesystem_failure(destination, error))?;
            }
        }
        Ok(snapshot)
    }

    #[cfg(unix)]
    pub(super) fn creates_destination(&self) -> bool {
        self.canonical.is_none()
    }

    /// Records what the source will replace, before any of it is copied.
    pub(super) fn record_overlay(
        &mut self,
        source: &Path,
        destination: &Path,
    ) -> Result<(), LocalCopyError> {
        if self.canonical.is_none() || self.mode != LocalCopyDestinationMode::DropOnTop {
            return Ok(());
        }
        self.replaced = overlaid_paths(source, destination, false)
            .and_then(|paths| {
                paths
                    .into_iter()
                    .map(|path| {
                        let fingerprint = Fingerprint::of(&destination.join(&path))?;
                        Ok((path, fingerprint))
                    })
                    .collect()
            })
            .map_err(|error| filesystem_failure(destination, error))?;
        Ok(())
    }

    fn contents(destination: &Path) -> io::Result<BTreeMap<PathBuf, Fingerprint>> {
        let mut contents = BTreeMap::new();
        for entry in fs::read_dir(destination)? {
            let entry = entry?;
            if !is_git_metadata_name(&entry.file_name()) {
                contents.insert(entry.file_name().into(), Fingerprint::of(&entry.path())?);
            }
        }
        Ok(contents)
    }

    fn is_current(&self, destination: &Path) -> Result<bool, LocalCopyError> {
        let Some(canonical) = &self.canonical else {
            return Ok(destination.symlink_metadata().is_err());
        };
        if !destination.exists()
            || canonical_destination_path(destination)? != *canonical
            || destination.join(".git").symlink_metadata().is_ok() != self.has_git
        {
            return Ok(false);
        }
        let current = || -> io::Result<bool> {
            if self.mode == LocalCopyDestinationMode::DeleteExisting {
                return Ok(Self::contents(destination)? == self.replaced);
            }
            for (path, expected) in &self.replaced {
                if Fingerprint::of(&destination.join(path))? != *expected {
                    return Ok(false);
                }
            }
            Ok(true)
        };
        current().map_err(|error| filesystem_failure(destination, error))
    }

    /// Moves the staged result into the destination. Whatever it replaces goes to a
    /// backup first, and returns if anything has changed since this was recorded.
    pub(super) fn install(
        self,
        destination: &Path,
        staged: &Path,
        workspace: CopyWorkspace,
        cancel: &AtomicBool,
        on_rollback: impl FnOnce(),
    ) -> Result<Option<LocalCopyWarning>, LocalCopyError> {
        check_local_copy_cancelled(cancel)?;
        if !self.is_current(destination)? {
            return Err(changed(destination));
        }
        if self.canonical.is_none() {
            move_new(staged, destination).map_err(|error| match error.kind() {
                io::ErrorKind::AlreadyExists => changed(destination),
                _ => filesystem_failure(destination, error),
            })?;
            return Ok(workspace.remove());
        }

        let backup = workspace.join("backup");
        fs::create_dir(&backup).map_err(|error| filesystem_failure(&backup, error))?;
        let mut installation = Installation {
            snapshot: &self,
            destination,
            staged,
            backup: &backup,
            backed_up: Vec::new(),
            installed: Vec::new(),
        };
        if let Err(error) = installation.run(cancel) {
            on_rollback();
            if installation.roll_back() {
                return Err(error);
            }
            workspace.keep();
            return Err(local_copy_error(
                "rollbackFailure",
                Some(&backup),
                error.detail,
            ));
        }
        if installation.backup_is_intact() {
            return Ok(workspace.remove());
        }
        workspace.keep();
        Ok(Some(warning("backupKept", &backup, None)))
    }
}

struct Installation<'a> {
    snapshot: &'a DestinationSnapshot,
    destination: &'a Path,
    staged: &'a Path,
    backup: &'a Path,
    backed_up: Vec<PathBuf>,
    installed: Vec<(PathBuf, Fingerprint)>,
}

impl Installation<'_> {
    fn run(&mut self, cancel: &AtomicBool) -> Result<(), LocalCopyError> {
        let snapshot = self.snapshot;
        if snapshot.mode == LocalCopyDestinationMode::DeleteExisting {
            for path in snapshot.replaced.keys() {
                check_local_copy_cancelled(cancel)?;
                self.back_up(path)?;
            }
        }
        // Without a repository at the destination, the result holds a new one.
        let paths = overlaid_paths(self.staged, self.destination, !snapshot.has_git)
            .map_err(|error| filesystem_failure(self.staged, error))?;
        for path in paths {
            check_local_copy_cancelled(cancel)?;
            if snapshot.mode == LocalCopyDestinationMode::DropOnTop {
                self.back_up(&path)?;
            }
            self.install(path)?;
        }
        Ok(())
    }

    fn back_up(&mut self, path: &Path) -> Result<(), LocalCopyError> {
        // Anything the source gained since then was not there to be replaced.
        let expected = self
            .snapshot
            .replaced
            .get(path)
            .unwrap_or(&Fingerprint::Missing);
        if *expected == Fingerprint::Missing {
            return Ok(());
        }
        let from = self.destination.join(path);
        let to = self.backup.join(path);
        let matches = |place: &Path| {
            Fingerprint::of(place)
                .map(|now| now == *expected)
                .map_err(|error| filesystem_failure(place, error))
        };
        if !matches(&from)? {
            return Err(changed(self.destination));
        }
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).map_err(|error| filesystem_failure(parent, error))?;
        }
        move_new(&from, &to).map_err(|error| filesystem_failure(&from, error))?;
        self.backed_up.push(path.to_path_buf());
        if !matches(&to)? {
            return Err(changed(self.destination));
        }
        Ok(())
    }

    fn install(&mut self, path: PathBuf) -> Result<(), LocalCopyError> {
        let from = self.staged.join(&path);
        let to = self.destination.join(&path);
        let fingerprint =
            Fingerprint::of(&from).map_err(|error| filesystem_failure(&from, error))?;
        move_new(&from, &to).map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => changed(self.destination),
            _ => filesystem_failure(&to, error),
        })?;
        self.installed.push((path, fingerprint));
        Ok(())
    }

    /// An editor can still write to a file in the backup through an open handle.
    fn backup_is_intact(&self) -> bool {
        self.backed_up.iter().all(|path| {
            Fingerprint::of(&self.backup.join(path))
                .is_ok_and(|now| now == self.snapshot.replaced[path])
        })
    }

    /// Returns whether the destination is as it was before.
    fn roll_back(&self) -> bool {
        let mut complete = true;
        for (path, fingerprint) in self.installed.iter().rev() {
            let place = self.destination.join(path);
            complete &= match Fingerprint::of(&place) {
                Ok(Fingerprint::Missing) => true,
                // Something edited since it was installed stays where it is.
                Ok(now) => now == *fingerprint && move_new(&place, &self.staged.join(path)).is_ok(),
                Err(_) => false,
            };
        }
        for path in self.backed_up.iter().rev() {
            complete &= move_new(&self.backup.join(path), &self.destination.join(path)).is_ok();
        }
        complete
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Copy {
        root: tempfile::TempDir,
        workspace: CopyWorkspace,
        snapshot: DestinationSnapshot,
    }

    impl Copy {
        /// Stages `result` over a destination that holds `old.txt` and `folder/`.
        fn new(mode: LocalCopyDestinationMode, result: &[&str]) -> Self {
            let root = tempfile::tempdir().unwrap();
            let destination = root.path().join("destination");
            fs::create_dir_all(destination.join("folder")).unwrap();
            fs::create_dir(destination.join(".git")).unwrap();
            fs::write(destination.join("old.txt"), "old").unwrap();
            fs::write(destination.join("folder/kept.txt"), "kept").unwrap();
            let workspace = CopyWorkspace::new(&destination).unwrap();
            let staged = workspace.join("result");
            for path in result {
                let path = staged.join(path);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, "new").unwrap();
            }
            let mut snapshot = DestinationSnapshot::record(&destination, mode, true).unwrap();
            snapshot.record_overlay(&staged, &destination).unwrap();
            Self {
                root,
                workspace,
                snapshot,
            }
        }

        fn destination(&self) -> PathBuf {
            self.root.path().join("destination")
        }

        fn started<R>(&self, test: impl FnOnce(&mut Installation) -> R) -> R {
            let backup = self.workspace.join("backup");
            fs::create_dir(&backup).unwrap();
            test(&mut Installation {
                snapshot: &self.snapshot,
                destination: &self.destination(),
                staged: &self.workspace.join("result"),
                backup: &backup,
                backed_up: Vec::new(),
                installed: Vec::new(),
            })
        }
    }

    #[test]
    fn rollback_restores_both_kinds_of_copy() {
        for mode in [
            LocalCopyDestinationMode::DropOnTop,
            LocalCopyDestinationMode::DeleteExisting,
        ] {
            let copy = Copy::new(mode, &["old.txt", "folder/new.txt", "added/new.txt"]);
            let destination = copy.destination();
            let before = Fingerprint::of(&destination).unwrap();
            copy.started(|installation| {
                installation.run(&AtomicBool::new(false)).unwrap();
                assert_eq!(fs::read(destination.join("old.txt")).unwrap(), b"new");
                assert!(installation.roll_back());
            });
            assert_eq!(Fingerprint::of(&destination).unwrap(), before);
        }
    }

    #[test]
    fn rollback_keeps_an_edit_made_to_an_installed_file() {
        let copy = Copy::new(LocalCopyDestinationMode::DropOnTop, &["old.txt"]);
        let file = copy.destination().join("old.txt");
        copy.started(|installation| {
            installation.run(&AtomicBool::new(false)).unwrap();
            fs::write(&file, "edited later").unwrap();
            assert!(!installation.roll_back());
        });
        assert_eq!(fs::read(&file).unwrap(), b"edited later");
        assert_eq!(
            fs::read(copy.workspace.join("backup/old.txt")).unwrap(),
            b"old"
        );
    }

    #[test]
    fn a_file_created_where_a_new_one_belongs_is_not_replaced() {
        let copy = Copy::new(LocalCopyDestinationMode::DropOnTop, &["old.txt", "z.txt"]);
        let destination = copy.destination();
        copy.started(|installation| {
            fs::write(destination.join("z.txt"), "late").unwrap();
            let error = installation.run(&AtomicBool::new(false)).unwrap_err();
            assert_eq!(error.code, "destinationChanged");
            assert!(installation.roll_back());
        });
        assert_eq!(fs::read(destination.join("z.txt")).unwrap(), b"late");
        assert_eq!(fs::read(destination.join("old.txt")).unwrap(), b"old");
    }

    #[test]
    fn a_write_through_an_open_handle_is_found_in_the_backup() {
        use std::io::Write;
        let copy = Copy::new(LocalCopyDestinationMode::DropOnTop, &["old.txt"]);
        let mut editor = fs::File::options()
            .append(true)
            .open(copy.destination().join("old.txt"))
            .unwrap();
        copy.started(|installation| {
            installation.run(&AtomicBool::new(false)).unwrap();
            assert!(installation.backup_is_intact());
            editor.write_all(b" and edited").unwrap();
            drop(editor);
            assert!(!installation.backup_is_intact());
        });
    }

    #[cfg(windows)]
    #[test]
    fn removing_a_workspace_leaves_hard_linked_files_read_only() {
        let root = tempfile::tempdir().unwrap();
        let shared = root.path().join("shared");
        fs::write(&shared, "").unwrap();
        let writable = shared.metadata().unwrap().permissions();
        let mut read_only = writable.clone();
        read_only.set_readonly(true);
        fs::set_permissions(&shared, read_only).unwrap();
        let workspace = CopyWorkspace::new(&root.path().join("destination")).unwrap();
        let link = workspace.join("link");
        fs::hard_link(&shared, &link).unwrap();
        assert!(workspace.remove().is_none());
        assert!(!link.exists());
        assert!(shared.metadata().unwrap().permissions().readonly());
        fs::set_permissions(&shared, writable).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn removing_a_workspace_leaves_hard_linked_files_unchanged() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let shared = root.path().join("shared");
        fs::write(&shared, "").unwrap();
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o444)).unwrap();
        let workspace = CopyWorkspace::new(&root.path().join("destination")).unwrap();
        let folder = workspace.join("read-only");
        fs::create_dir(&folder).unwrap();
        fs::hard_link(&shared, folder.join("link")).unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
        assert!(workspace.remove().is_none());
        assert!(!folder.exists());
        assert_eq!(
            shared.metadata().unwrap().permissions().mode() & 0o777,
            0o444
        );
    }
}
