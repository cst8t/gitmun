use super::shared_file::{SharedPermissions, lock_path, stash_locked};
use super::*;
use serde::{Deserialize, Serialize};
use std::io::Seek;

const JOURNAL_NAME: &str = "gitmun-stash-cleanup.json";

/// Written before either stash file is replaced, so that an interrupted removal
/// can be undone. It lives in the common directory shared by linked worktrees.
#[derive(Serialize, Deserialize)]
struct Journal {
    tip: String,
    next_tip: String,
    reflog: Vec<u8>,
    next_reflog: Vec<u8>,
    /// Marks the locks of this removal, because times and sizes can be shared
    /// with a lock that another process has taken since.
    owner: String,
}

struct StashFiles {
    reference: PathBuf,
    reflog: PathBuf,
    journal: PathBuf,
    permissions: SharedPermissions,
}

impl StashFiles {
    fn of(repo: &Path) -> GitResult<Self> {
        let common = CliGitHandler::common_dir(repo)?;
        Ok(Self {
            reference: common.join("refs/stash"),
            reflog: common.join("logs/refs/stash"),
            journal: common.join(JOURNAL_NAME),
            permissions: SharedPermissions::of(repo)?,
        })
    }

    fn save_journal(&self, journal: &Journal) -> GitResult<()> {
        let data = serde_json::to_vec(journal).map_err(|e| GitError::IoError(e.to_string()))?;
        // Gitmun's own stash lock is held here, so a leftover lock on the journal
        // can only come from a process that has ended.
        drop(fs::remove_file(self.journal.with_extension("json.lock")));
        self.replace(self.permissions.lock(&self.journal)?, &data)
    }

    fn replace(&self, mut file: gix::lock::File, contents: &[u8]) -> GitResult<()> {
        write_synced(&mut file, contents)?;
        drop(file.commit().map_err(|err| err.error)?);
        Ok(())
    }

    /// Locks both stash files under the name of one removal.
    fn lock_both(&self, owner: &str) -> GitResult<(gix::lock::File, gix::lock::File)> {
        let mut reference = self.permissions.lock(&self.reference)?;
        let mut reflog = self.permissions.lock(&self.reflog)?;
        write_synced(&mut reference, owner.as_bytes())?;
        write_synced(&mut reflog, owner.as_bytes())?;
        Ok((reference, reflog))
    }

    /// Removes the locks that still carry the mark of the interrupted removal, and
    /// stops at any other. A removal that was interrupted while it replaced the mark
    /// also stops here, because nothing proves whose lock is left.
    fn remove_stale_locks(&self, owner: &str) -> GitResult<()> {
        for path in [&self.reference, &self.reflog] {
            let lock = lock_path(path);
            match fs::read(&lock) {
                Ok(contents) if contents == owner.as_bytes() => fs::remove_file(&lock)?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                _ => return Err(stash_locked(&lock)),
            }
        }
        Ok(())
    }
}

/// Replaces what the lock file holds.
fn write_synced(file: &mut gix::lock::File, contents: &[u8]) -> std::io::Result<()> {
    file.with_mut(|file| {
        file.set_len(0)?;
        file.rewind()?;
        file.write_all(contents)?;
        file.sync_all()
    })
}

fn new_owner() -> GitResult<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|error| GitError::IoError(error.to_string()))?;
    Ok(format!("gitmun {:032x}\n", u128::from_ne_bytes(bytes)))
}

fn read_or_empty(path: &Path) -> std::io::Result<Vec<u8>> {
    match fs::read(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        result => result,
    }
}

pub(super) fn stash_changed() -> GitError {
    GitError::InvalidInput("GITMUN_STASH_CHANGED".into())
}

impl CliGitHandler {
    pub(super) fn common_dir(repo: &Path) -> GitResult<PathBuf> {
        Ok(PathBuf::from(Self::run_git(
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            Some(repo),
        )?))
    }

    pub(super) fn back_up_stash(repo: &Path, oid: &str) -> GitResult<String> {
        let backup = format!("refs/gitmun/stash-recovery/{oid}");
        Self::run_git(&["update-ref", &backup, oid], Some(repo))?;
        Ok(backup)
    }

    pub(super) fn reject_reftable_stashes(repo: &Path) -> GitResult<()> {
        let storage = Self::config_value(repo, "extensions.refStorage")?;
        if storage.is_empty() || storage.eq_ignore_ascii_case("files") {
            Ok(())
        } else {
            Err(GitError::InvalidInput("GITMUN_STASH_REFTABLE".into()))
        }
    }

    /// Reads the common directory from disk where it can, because every refresh of
    /// the stash list asks.
    pub(super) fn stash_cleanup_pending(repo: &Path) -> bool {
        let common = match resolve_git_dir(repo) {
            Some(directory) => match fs::read_to_string(directory.join("commondir")) {
                Ok(common) => Ok(directory.join(common.trim())),
                Err(_) => Ok(directory),
            },
            None => Self::common_dir(repo),
        };
        common.is_ok_and(|common| common.join(JOURNAL_NAME).exists())
    }

    pub(super) fn stash_ids(repo: &Path) -> GitResult<String> {
        Self::run_git(&["stash", "list", "--format=%H"], Some(repo))
    }

    fn stash_tip(repo: &Path) -> GitResult<String> {
        Self::run_git_allow_exit_codes(
            &["rev-parse", "--verify", "--quiet", "refs/stash"],
            Some(repo),
            &[1],
        )
    }

    /// Undoes a stash removal that was interrupted between its two file updates.
    /// The caller must hold Gitmun's stash lock.
    pub(super) fn recover_stash_cleanup(repo: &Path, common: &Path) -> GitResult<()> {
        let path = common.join(JOURNAL_NAME);
        let data = match fs::read(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            result => result?,
        };
        let inconsistent =
            || GitError::InvalidInput(format!("GITMUN_STASH_INCONSISTENT:{}", path.display()));
        let journal: Journal = serde_json::from_slice(&data).map_err(|_| inconsistent())?;
        let files = StashFiles::of(repo)?;
        files.remove_stale_locks(&journal.owner)?;
        let reflog = read_or_empty(&files.reflog)?;
        let tip = Self::stash_tip(repo)?;
        if reflog == journal.next_reflog && tip == journal.tip && tip != journal.next_tip {
            // The mark is the same, so this can be interrupted and resumed too.
            let (reference, mut log) = files.lock_both(&journal.owner)?;
            if read_or_empty(&files.reflog)? != journal.next_reflog
                || Self::stash_tip(repo)? != journal.tip
            {
                return Err(inconsistent());
            }
            write_synced(&mut log, &journal.reflog)?;
            drop(log.commit().map_err(|err| err.error)?);
            drop(reference);
        } else {
            // Nothing or everything was replaced, or Git has since updated both.
            let width = journal.tip.len();
            let newest = reflog
                .split_inclusive(|byte| *byte == b'\n')
                .next_back()
                .map_or(&b""[..], |line| {
                    line.get(width + 1..2 * width + 1).unwrap_or(b"?")
                });
            if newest != tip.as_bytes() {
                return Err(inconsistent());
            }
        }
        Ok(fs::remove_file(&path)?)
    }

    /// Removes one entry and returns the ref that still holds it.
    pub(super) fn remove_stash_entry(repo: &Path, before: &str, slot: usize) -> GitResult<String> {
        let ids: Vec<_> = before.lines().collect();
        let tip = ids.first().ok_or_else(stash_changed)?;
        let oid = ids.get(slot).ok_or_else(stash_changed)?;
        if ids.len() == 1 {
            let backup = Self::back_up_stash(repo, oid)?;
            Self::remove_only_stash(repo, before, tip)?;
            return Ok(backup);
        }
        Self::reject_reftable_stashes(repo)?;
        let backup = Self::back_up_stash(repo, oid)?;

        // Git's positional drop cannot check an expected OID under lock.
        // For the files backend, hold Git's ref lock across the entire edit.
        let files = StashFiles::of(repo)?;
        let owner = new_owner()?;
        let (mut reference, mut reflog) = files.lock_both(&owner)?;
        let bytes = fs::read(&files.reflog).map_err(|_| stash_changed())?;
        let (next_reflog, next_tip) = Self::reflog_without(&bytes, &ids, slot)?;
        #[cfg(test)]
        super::safety_tests::interrupt("locked");
        files.save_journal(&Journal {
            tip: (*tip).to_owned(),
            next_tip: next_tip.clone(),
            reflog: bytes.clone(),
            next_reflog: next_reflog.clone(),
            owner,
        })?;
        let result = (|| -> GitResult<()> {
            if Self::stash_tip(repo)? != *tip
                || !Self::run_git_allow_exit_codes(
                    &["symbolic-ref", "-q", "refs/stash"],
                    Some(repo),
                    &[1],
                )?
                .is_empty()
            {
                return Err(stash_changed());
            }
            #[cfg(test)]
            super::safety_tests::interrupt("journal-saved");
            write_synced(&mut reflog, &next_reflog)?;
            drop(reflog.commit().map_err(|err| err.error)?);
            #[cfg(test)]
            super::safety_tests::interrupt("reflog-replaced");
            if slot == 0 {
                let written = write_synced(&mut reference, format!("{next_tip}\n").as_bytes());
                if let Err(error) = written {
                    files.replace(files.permissions.lock(&files.reflog)?, &bytes)?;
                    return Err(error.into());
                }
                if let Err(err) = reference.commit() {
                    // The failed commit still owns refs/stash.lock during rollback.
                    files.replace(files.permissions.lock(&files.reflog)?, &bytes)?;
                    return Err(err.error.into());
                }
            }
            #[cfg(test)]
            super::safety_tests::interrupt("reference-replaced");
            Ok(())
        })();
        // The journal is needed only while the files disagree.
        if result.is_ok() || fs::read(&files.reflog).is_ok_and(|current| current == bytes) {
            drop(fs::remove_file(&files.journal));
        }
        result.map(|()| backup)
    }

    fn reflog_without(bytes: &[u8], ids: &[&str], slot: usize) -> GitResult<(Vec<u8>, String)> {
        let records: Vec<_> = bytes.split_inclusive(|b| *b == b'\n').collect();
        if records.len() != ids.len() {
            return Err(stash_changed());
        }
        let width = ids[0].len();
        let mut next = Vec::with_capacity(bytes.len());
        let mut previous = "0".repeat(width);
        for (index, (line, id)) in records.iter().zip(ids.iter().rev()).enumerate() {
            if line.get(width + 1..2 * width + 1) != Some(id.as_bytes())
                || line.get(width) != Some(&b' ')
                || !line.ends_with(b"\n")
            {
                return Err(stash_changed());
            }
            if index != ids.len() - 1 - slot {
                next.extend_from_slice(previous.as_bytes());
                next.extend_from_slice(&line[width..]);
                previous = (*id).to_owned();
            }
        }
        Ok((next, previous))
    }

    fn remove_only_stash(repo: &Path, before: &str, tip: &str) -> GitResult<()> {
        // Git removes the entire reflog when deleting its ref. Verify the
        // list after prepare has locked it, including for packed refs.
        let mut command = crate::git_command();
        Self::configure_command(&mut command);
        let mut child = command
            .current_dir(repo)
            .args(["update-ref", "--no-deref", "--stdin"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let result = (|| -> GitResult<()> {
            use std::io::{BufRead, BufReader};
            let mut input = child.stdin.take().unwrap();
            let mut output = BufReader::new(child.stdout.take().unwrap());
            writeln!(input, "start\ndelete refs/stash {tip}\nprepare")?;
            for expected in ["start: ok", "prepare: ok"] {
                let mut reply = String::new();
                output.read_line(&mut reply)?;
                if reply.trim_end() != expected {
                    return Err(stash_changed());
                }
            }
            if Self::stash_ids(repo)? != before {
                return Err(stash_changed());
            }
            writeln!(input, "commit")?;
            let mut reply = String::new();
            output.read_line(&mut reply)?;
            if reply.trim_end() != "commit: ok" {
                return Err(stash_changed());
            }
            Ok(())
        })();
        let status = child.wait()?;
        result?;
        if status.success() {
            Ok(())
        } else {
            Err(stash_changed())
        }
    }
}
