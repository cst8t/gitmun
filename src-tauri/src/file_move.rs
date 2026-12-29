//! Moves that never replace something created at the destination.

use std::fs;
use std::io;
use std::path::Path;

/// Renames within one volume and fails if `to` exists, even when it appears
/// while the rename is in progress.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    use rustix::io::Errno;
    match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        // Network and shared file systems often lack this kind of rename.
        Err(Errno::INVAL | Errno::NOSYS | Errno::NOTSUP) => rename_unflagged(from, to),
        result => Ok(result?),
    }
}

/// A plain rename replaces files, but never a directory that has contents.
#[cfg(any(target_os = "linux", target_os = "macos", test))]
fn rename_unflagged(from: &Path, to: &Path) -> io::Result<()> {
    if to.symlink_metadata().is_ok() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    if from.symlink_metadata()?.is_dir() {
        return fs::rename(from, to);
    }
    match fs::hard_link(from, to) {
        Ok(()) => fs::remove_file(from).inspect_err(|_| drop(fs::remove_file(to))),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(error),
        // Without hard links the caller has to copy, as it does between volumes.
        Err(_) => Err(io::ErrorKind::CrossesDevices.into()),
    }
}

#[cfg(windows)]
pub(crate) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use windows::Win32::Storage::FileSystem::{MOVE_FILE_FLAGS, MoveFileExW};
    use windows::core::HSTRING;

    // The raw call needs verbatim paths to exceed the traditional length limit.
    let verbatim = |path: &Path| {
        path.parent()
            .zip(path.file_name())
            .and_then(|(parent, name)| Some(fs::canonicalize(parent).ok()?.join(name)))
            .unwrap_or_else(|| path.to_owned())
    };
    // SAFETY: both strings are valid and terminated for the duration of the call.
    unsafe {
        MoveFileExW(
            &HSTRING::from(verbatim(from).as_path()),
            &HSTRING::from(verbatim(to).as_path()),
            MOVE_FILE_FLAGS(0),
        )
    }
    .map_err(|_| io::Error::last_os_error())
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(crate) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    if to.symlink_metadata().is_ok() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    fs::rename(from, to)
}

/// Like [`rename_new`], but copies a file or symbolic link between volumes.
pub(crate) fn move_file_new(from: &Path, to: &Path) -> io::Result<()> {
    match rename_new(from, to) {
        Err(error) if error.kind() == io::ErrorKind::CrossesDevices => copy_then_remove(from, to),
        result => result,
    }
}

fn recreate_link(from: &Path, to: &Path) -> io::Result<()> {
    let target = fs::read_link(from)?;
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&target, to)?;
        fs::remove_file(from).inspect_err(|_| drop(fs::remove_file(to)))
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::{FileTypeExt, symlink_dir, symlink_file};
        if from.symlink_metadata()?.file_type().is_symlink_dir() {
            symlink_dir(&target, to)?;
            fs::remove_dir(from).inspect_err(|_| drop(fs::remove_dir(to)))
        } else {
            symlink_file(&target, to)?;
            fs::remove_file(from).inspect_err(|_| drop(fs::remove_file(to)))
        }
    }
}

fn copy_then_remove(from: &Path, to: &Path) -> io::Result<()> {
    let meta = from.symlink_metadata()?;
    if meta.is_symlink() {
        return recreate_link(from, to);
    }
    if !meta.is_file() {
        return Err(io::ErrorKind::CrossesDevices.into());
    }
    let mut source = fs::File::open(from)?;
    let mut copy = fs::File::create_new(to)?;
    let result = io::copy(&mut source, &mut copy)
        .and_then(|_| copy.sync_all())
        .and_then(|()| {
            fs::set_permissions(to, source.metadata()?.permissions())?;
            // The source may have changed while it was being copied.
            if same_contents(from, to)? {
                fs::remove_file(from)
            } else {
                Err(io::Error::other("The file changed while it was moved"))
            }
        });
    if result.is_err() {
        drop(copy);
        drop(fs::remove_file(to));
    }
    result
}

fn same_contents(left: &Path, right: &Path) -> io::Result<bool> {
    Ok(file_digest(left)? == file_digest(right)?)
}

pub(crate) fn file_digest(path: &Path) -> io::Result<[u8; 32]> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    io::copy(&mut fs::File::open(path)?, &mut hash)?;
    Ok(hash.finalize().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_destinations_are_never_replaced() {
        let root = tempfile::tempdir().unwrap();
        let from = root.path().join("from");
        let to = root.path().join("to");
        fs::write(&from, "new").unwrap();
        fs::write(&to, "keep").unwrap();
        assert!(rename_new(&from, &to).is_err());
        assert!(copy_then_remove(&from, &to).is_err());
        assert!(rename_unflagged(&from, &to).is_err());
        assert_eq!(fs::read(&to).unwrap(), b"keep");
        assert_eq!(fs::read(&from).unwrap(), b"new");
    }

    #[test]
    fn moves_work_without_support_for_exclusive_renames() {
        let root = tempfile::tempdir().unwrap();
        let from = root.path().join("notes");
        let to = root.path().join("moved");
        fs::write(&from, "contents").unwrap();
        rename_unflagged(&from, &to).unwrap();
        assert_eq!(fs::read(&to).unwrap(), b"contents");
        assert!(!from.exists());

        let folder = root.path().join("folder");
        fs::create_dir(&folder).unwrap();
        assert!(rename_unflagged(&folder, &to).is_err());
        fs::write(folder.join("inside"), "kept").unwrap();
        rename_unflagged(&folder, &root.path().join("renamed")).unwrap();
        assert_eq!(fs::read(root.path().join("renamed/inside")).unwrap(), b"kept");
    }

    #[cfg(unix)]
    #[test]
    fn links_are_recreated_between_volumes() {
        let root = tempfile::tempdir().unwrap();
        let from = root.path().join("link");
        let to = root.path().join("moved");
        std::os::unix::fs::symlink("missing target", &from).unwrap();
        copy_then_remove(&from, &to).unwrap();
        assert_eq!(fs::read_link(&to).unwrap(), Path::new("missing target"));
        assert!(from.symlink_metadata().is_err());
    }

    #[test]
    fn long_paths_and_copies_keep_contents() {
        let root = tempfile::tempdir().unwrap();
        let deep = root
            .path()
            .join("nested".repeat(20))
            .join("deeper".repeat(20));
        fs::create_dir_all(&deep).unwrap();
        let from = root.path().join("from");
        fs::write(&from, "contents").unwrap();
        rename_new(&from, &deep.join("notes")).unwrap();
        copy_then_remove(&deep.join("notes"), &from).unwrap();
        assert_eq!(fs::read(&from).unwrap(), b"contents");
        assert!(!deep.join("notes").exists());
    }
}
