use std::{
    fs, io,
    path::{Path, PathBuf},
};

const PUBLISH_RETRIES: u32 = if cfg!(windows) { 30 } else { 0 };

#[derive(Debug)]
pub(super) enum PublishError {
    /// Nothing of the clone is left.
    Unavailable,
    /// The clone and anything added to it meanwhile, which cannot be told apart.
    Kept(PathBuf),
}

impl PublishError {
    pub(super) fn code(&self) -> String {
        match self {
            Self::Unavailable => "GITMUN_CLONE_DESTINATION".into(),
            Self::Kept(path) => format!("GITMUN_CLONE_KEPT:{}", path.display()),
        }
    }
}

impl From<io::Error> for PublishError {
    fn from(_: io::Error) -> Self {
        Self::Unavailable
    }
}

pub(super) struct CloneWorkspace {
    directory: tempfile::TempDir,
    destination: PathBuf,
    existed: bool,
}

impl CloneWorkspace {
    pub(super) fn new(destination: &Path) -> io::Result<Self> {
        let parent = destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(parent)?;
        let existed = match destination.symlink_metadata() {
            Ok(meta) if meta.is_dir() && fs::read_dir(destination)?.next().is_none() => true,
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(e) => return Err(e),
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "Clone destination unavailable",
                ));
            }
        };
        // An empty folder may be a mount point, or have a parent that is not writable.
        let directory = tempfile::Builder::new()
            .prefix(".gitmun-clone-")
            .tempdir_in(if existed { destination } else { parent })?;
        Ok(Self {
            directory,
            destination: destination.into(),
            existed,
        })
    }

    pub(super) fn path(&self) -> PathBuf {
        self.directory.path().join("repository")
    }

    pub(super) fn publish(self) -> Result<(), PublishError> {
        self.publish_with(rename_when_released)
    }

    fn publish_with(
        self,
        rename: impl Fn(&Path, &Path) -> io::Result<()>,
    ) -> Result<(), PublishError> {
        if !self.existed {
            return Ok(rename(&self.path(), &self.destination)?);
        }
        for entry in fs::read_dir(&self.destination)? {
            if Some(entry?.file_name().as_os_str()) != self.directory.path().file_name() {
                return Err(PublishError::Unavailable);
            }
        }
        let mut names = fs::read_dir(self.path())?
            .map(|entry| Ok(entry?.file_name()))
            .collect::<io::Result<Vec<_>>>()?;
        // Git recognises the folder only once everything else is in place.
        names.sort_by_key(|name| name == ".git");
        for (index, name) in names.iter().enumerate() {
            let result = rename(&self.path().join(name), &self.destination.join(name));
            if let Err(error) = result {
                if index == 0 {
                    return Err(error.into());
                }
                for name in &names[..index] {
                    drop(rename(
                        &self.destination.join(name),
                        &self.path().join(name),
                    ));
                }
                // Another program may have written to what was already in place.
                let kept = self.path();
                drop(self.directory.keep());
                return Err(PublishError::Kept(kept));
            }
        }
        Ok(())
    }
}

fn rename_when_released(from: &Path, to: &Path) -> io::Result<()> {
    let mut attempts = 0;
    loop {
        match crate::file_move::move_file_new(from, to) {
            // Windows refuses the rename while a scanner still has a new file open.
            Err(error)
                if error.kind() == io::ErrorKind::PermissionDenied
                    && attempts < PUBLISH_RETRIES =>
            {
                attempts += 1;
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            result => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancelled_clone_keeps_concurrent_destination() {
        let root = tempfile::tempdir().unwrap();
        let destination = root.path().join("clone");
        let workspace = CloneWorkspace::new(&destination).unwrap();
        fs::create_dir(&destination).unwrap();
        fs::write(destination.join("sentinel"), "keep").unwrap();
        drop(workspace);
        assert_eq!(fs::read(destination.join("sentinel")).unwrap(), b"keep");
    }
    #[cfg(windows)]
    #[test]
    fn publish_waits_for_a_file_that_is_still_open() {
        let root = tempfile::tempdir().unwrap();
        let dest = root.path().join("clone");
        let workspace = CloneWorkspace::new(&dest).unwrap();
        fs::create_dir(workspace.path()).unwrap();
        fs::write(workspace.path().join("pack"), "data").unwrap();
        let scanner = fs::File::open(workspace.path().join("pack")).unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            drop(scanner);
        });
        workspace.publish().unwrap();
        release.join().unwrap();
        assert_eq!(fs::read(dest.join("pack")).unwrap(), b"data");
    }
    #[test]
    fn publish_refuses_a_new_destination() {
        let root = tempfile::tempdir().unwrap();
        let dest = root.path().join("clone");
        let workspace = CloneWorkspace::new(&dest).unwrap();
        fs::create_dir(workspace.path()).unwrap();
        fs::create_dir(&dest).unwrap();
        assert!(workspace.publish().is_err());
        assert!(dest.is_dir());
    }
    #[test]
    fn cancellation_preserves_an_existing_empty_destination() {
        let dest = tempfile::tempdir().unwrap();
        let workspace = CloneWorkspace::new(dest.path()).unwrap();
        fs::create_dir(workspace.path()).unwrap();
        drop(workspace);
        assert_eq!(fs::read_dir(dest.path()).unwrap().count(), 0);
        let workspace = CloneWorkspace::new(dest.path()).unwrap();
        fs::create_dir(workspace.path()).unwrap();
        fs::write(workspace.path().join("file"), "ok").unwrap();
        workspace.publish().unwrap();
        assert!(dest.path().join("file").exists());
        assert_eq!(fs::read_dir(dest.path()).unwrap().count(), 1);
    }
    #[test]
    fn publish_into_an_existing_folder_keeps_files_added_meanwhile() {
        let dest = tempfile::tempdir().unwrap();
        let workspace = CloneWorkspace::new(dest.path()).unwrap();
        fs::create_dir(workspace.path()).unwrap();
        fs::write(workspace.path().join("notes"), "cloned").unwrap();
        fs::write(dest.path().join("notes"), "keep").unwrap();
        assert!(workspace.publish().is_err());
        assert_eq!(fs::read(dest.path().join("notes")).unwrap(), b"keep");
        assert_eq!(fs::read_dir(dest.path()).unwrap().count(), 1);
    }
    #[test]
    fn failed_publish_keeps_files_written_to_published_folders() {
        let dest = tempfile::tempdir().unwrap();
        let workspace = CloneWorkspace::new(dest.path()).unwrap();
        fs::create_dir_all(workspace.path().join("notes")).unwrap();
        fs::create_dir(workspace.path().join(".git")).unwrap();
        fs::write(workspace.path().join("notes/cloned.txt"), "cloned").unwrap();
        let published = dest.path().join("notes");
        let result = workspace.publish_with(|from, to| {
            rename_when_released(from, to)?;
            if to == published {
                fs::write(published.join("concurrent.txt"), "keep")?;
                fs::create_dir(dest.path().join(".git"))?;
            }
            Ok(())
        });
        let Err(PublishError::Kept(kept)) = result else {
            panic!("{result:?}");
        };
        assert_eq!(
            fs::read(kept.join("notes/concurrent.txt")).unwrap(),
            b"keep"
        );
        assert_eq!(fs::read(kept.join("notes/cloned.txt")).unwrap(), b"cloned");
        assert!(kept.join(".git").is_dir());
        assert!(!published.exists());
        assert!(dest.path().join(".git").is_dir());
    }
}
