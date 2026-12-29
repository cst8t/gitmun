use super::*;

/// Where Git and `gix::lock` keep the lock for `path`.
pub(super) fn lock_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".lock");
    name.into()
}

pub(super) fn stash_locked(lock: &Path) -> GitError {
    GitError::InvalidInput(format!("GITMUN_STASH_LOCKED:{}", lock.display()))
}

/// Permissions for files that Gitmun replaces inside the Git directory.
pub(super) struct SharedPermissions(i32);

impl SharedPermissions {
    pub(super) fn of(repo: &Path) -> GitResult<Self> {
        let value = CliGitHandler::config_value(repo, "core.sharedRepository")?;
        if value.is_empty() {
            return Ok(Self(0));
        }
        gix::config::tree::Core::SHARED_REPOSITORY
            .try_into_shared_repository(Some(std::borrow::Cow::<gix::bstr::BStr>::Owned(
                value.into(),
            )))
            .map(Self)
            .map_err(|error| GitError::IoError(error.to_string()))
    }

    pub(super) fn apply(&self, path: &Path) -> std::io::Result<()> {
        gix::fs::set_shared_repository_permissions(path, self.0)
    }

    /// Locks `path` for replacement. The replacement keeps the access granted to
    /// the current file, which a rename would otherwise discard.
    pub(super) fn lock(&self, path: &Path) -> GitResult<gix::lock::File> {
        let lock_path = lock_path(path);
        let lock =
            gix::lock::File::acquire_to_update_resource(path, Default::default(), None, self.0)
                .map_err(|error| {
                    if lock_path.exists() {
                        stash_locked(&lock_path)
                    } else {
                        GitError::IoError(error.to_string())
                    }
                })?;
        if path.exists() {
            self.copy_access(path, lock.lock_path())?;
        }
        Ok(lock)
    }

    #[cfg(unix)]
    fn copy_access(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let current = from.metadata()?;
        let replacement = to.metadata()?;
        if current.gid() != replacement.gid() {
            std::os::unix::fs::chown(to, None, Some(current.gid()))?;
        }
        // A negative policy is an exact mode, so the existing mode must not widen it.
        if self.0 >= 0 {
            let mut mode = current.mode() & 0o777;
            if self.0 > 0 {
                mode |= replacement.mode() & 0o777;
            }
            fs::set_permissions(to, fs::Permissions::from_mode(mode))?;
        }
        Ok(())
    }

    #[cfg(windows)]
    fn copy_access(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        use windows::Win32::Foundation::{HLOCAL, LocalFree};
        use windows::Win32::Security::Authorization::{
            GetNamedSecurityInfoW, SE_FILE_OBJECT, SetNamedSecurityInfoW,
        };
        use windows::Win32::Security::{
            DACL_SECURITY_INFORMATION, GetSecurityDescriptorControl,
            PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SE_DACL_PROTECTED,
            UNPROTECTED_DACL_SECURITY_INFORMATION,
        };
        use windows::core::HSTRING;

        let mut list = std::ptr::null_mut();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: the output pointers are valid. `list` points into `descriptor`,
        // which is released only after its last use.
        unsafe {
            GetNamedSecurityInfoW(
                &HSTRING::from(from),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(&mut list),
                None,
                &mut descriptor,
            )
            .ok()?;
            let result = (|| {
                // File systems without access control return no list to copy.
                if list.is_null() {
                    return Ok(());
                }
                let mut control = 0;
                let mut revision = 0;
                GetSecurityDescriptorControl(descriptor, &mut control, &mut revision)?;
                let inheritance = if control & SE_DACL_PROTECTED.0 != 0 {
                    PROTECTED_DACL_SECURITY_INFORMATION
                } else {
                    UNPROTECTED_DACL_SECURITY_INFORMATION
                };
                SetNamedSecurityInfoW(
                    &HSTRING::from(to),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION | inheritance,
                    None,
                    None,
                    Some(list),
                    None,
                )
                .ok()
            })();
            LocalFree(Some(HLOCAL(descriptor.0)));
            Ok(result?)
        }
    }
}
