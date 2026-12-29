use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::ignored_files::Incoming;
use super::{CliGitHandler, GitError, GitResult};

pub(crate) const JOURNAL_NAME: &str = "gitmun-quick-pull.json";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recovery {
    pub id: String,
    pub branch: String,
    pub head: String,
    pub stash_oid: Option<String>,
    pub can_restore: bool,
    pub interrupted: bool,
    phase: Phase,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Creating,
    Stashed,
    Applying,
    Applied,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RestoreOutcome {
    Restored,
    Retained,
    RestoredRetained,
    RestoreFailed,
    Kept,
}

fn git(path: &Path, args: &[&str]) -> GitResult<String> {
    CliGitHandler::run_git(args, Some(path))
}

fn git_dir(path: &Path) -> GitResult<PathBuf> {
    super::resolve_git_dir(path)
        .ok_or_else(|| GitError::InvalidInput("GITMUN_QUICK_PULL_CHANGED".into()))
}

fn io_error(error: impl std::fmt::Display) -> GitError {
    GitError::IoError(error.to_string())
}

fn save(path: &Path, recovery: &Recovery, create: bool) -> GitResult<()> {
    let directory = git_dir(path)?;
    let journal = directory.join(JOURNAL_NAME);
    let data = serde_json::to_vec(recovery).map_err(io_error)?;
    let mut temporary = tempfile::NamedTempFile::new_in(&directory)?;
    temporary.write_all(&data)?;
    temporary.as_file().sync_all()?;
    if create {
        temporary.persist_noclobber(&journal).map_err(io_error)?;
    } else {
        temporary.persist(&journal).map_err(io_error)?;
    }
    Ok(())
}

fn load(path: &Path) -> GitResult<Option<Recovery>> {
    match fs::read(git_dir(path)?.join(JOURNAL_NAME)) {
        Ok(data) => serde_json::from_slice(&data).map(Some).map_err(io_error),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_error(error)),
    }
}

fn remove(path: &Path) -> GitResult<()> {
    fs::remove_file(git_dir(path)?.join(JOURNAL_NAME)).map_err(io_error)
}

fn branch(path: &Path) -> GitResult<String> {
    Ok(git(path, &["symbolic-ref", "--quiet", "--short", "HEAD"])?
        .trim()
        .to_string())
}

fn head(path: &Path) -> GitResult<String> {
    Ok(git(path, &["rev-parse", "HEAD"])?.trim().to_string())
}

fn clean(path: &Path) -> GitResult<bool> {
    Ok(git(
        path,
        &[
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
            "--ignore-submodules=none",
        ],
    )?
    .is_empty())
}

fn operation_in_progress(path: &Path) -> GitResult<bool> {
    let directory = git_dir(path)?;
    Ok([
        "MERGE_HEAD",
        "rebase-merge",
        "rebase-apply",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "sequencer",
    ]
    .iter()
    .any(|name| directory.join(name).exists()))
}

fn stash(path: &Path, recovery: &Recovery) -> GitResult<Option<(String, String)>> {
    let output = git(path, &["stash", "list", "--format=%gd%x09%H%x09%gs"])?;
    let marker = format!("Gitmun Quick Pull - {} - {}", recovery.branch, recovery.id);
    let mut entries = output.lines().filter_map(|line| {
        let mut fields = line.splitn(3, '\t');
        let reference = fields.next()?;
        let oid = fields.next()?;
        let message = fields.next()?;
        if message.ends_with(&marker)
            && recovery
                .stash_oid
                .as_ref()
                .is_none_or(|expected| expected == oid)
        {
            Some((reference.to_string(), oid.to_string()))
        } else {
            None
        }
    });
    let first = entries.next();
    Ok(first.filter(|_| entries.next().is_none()))
}

pub fn begin(path: &Path, expected_branch: &str) -> GitResult<Recovery> {
    if branch(path)? != expected_branch || operation_in_progress(path)? {
        return Err(GitError::InvalidInput("GITMUN_QUICK_PULL_CHANGED".into()));
    }
    let status = git(
        path,
        &["status", "--porcelain=v2", "--ignore-submodules=none"],
    )?;
    if status.lines().any(|line| {
        let mut fields = line.split_whitespace();
        matches!(fields.next(), Some("1" | "2" | "u"))
            && fields
                .nth(1)
                .is_some_and(|submodule| submodule.starts_with('S') && submodule != "S...")
    }) {
        return Err(GitError::InvalidInput(
            "GITMUN_QUICK_PULL_STASH_FAILED".into(),
        ));
    }
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io_error)?
        .as_nanos();
    let mut recovery = Recovery {
        id: format!("{}-{timestamp}", std::process::id()),
        branch: expected_branch.to_string(),
        head: head(path)?,
        stash_oid: None,
        can_restore: false,
        interrupted: false,
        phase: Phase::Creating,
    };
    if load(path)?.is_some() {
        return Err(GitError::InvalidInput("GITMUN_QUICK_PULL_PENDING".into()));
    }
    save(path, &recovery, true)?;
    let message = format!("Gitmun Quick Pull - {} - {}", recovery.branch, recovery.id);
    if let Err(error) = git(
        path,
        &[
            "stash",
            "push",
            "--include-untracked",
            "--message",
            &message,
        ],
    ) {
        if stash(path, &recovery)?.is_none() {
            remove(path)?;
        }
        return Err(error);
    }
    let Some((_, oid)) = stash(path, &recovery)? else {
        remove(path)?;
        return Err(GitError::InvalidInput(
            "GITMUN_QUICK_PULL_STASH_FAILED".into(),
        ));
    };
    recovery.stash_oid = Some(oid);
    recovery.phase = Phase::Stashed;
    save(path, &recovery, false)?;
    if !clean(path)? {
        return Err(GitError::InvalidInput(
            "GITMUN_QUICK_PULL_STASH_FAILED".into(),
        ));
    }
    Ok(recovery)
}

pub fn inspect(path: &Path) -> GitResult<Option<Recovery>> {
    let Some(mut recovery) = load(path)? else {
        return Ok(None);
    };
    if branch(path).ok().as_deref() != Some(recovery.branch.as_str())
        || operation_in_progress(path)?
    {
        return Ok(None);
    }
    let entry = stash(path, &recovery)?;
    if recovery.stash_oid.is_none() {
        recovery.stash_oid = entry.as_ref().map(|(_, oid)| oid.clone());
    }
    recovery.interrupted =
        matches!(recovery.phase, Phase::Applying | Phase::Applied) || entry.is_none();
    recovery.can_restore = !recovery.interrupted && clean(path)?;
    Ok(Some(recovery))
}

pub fn finish(
    path: &Path,
    record: &Recovery,
    require_original_head: bool,
) -> GitResult<RestoreOutcome> {
    let Some(mut current) = load(path)? else {
        return Ok(RestoreOutcome::Retained);
    };
    if current.id != record.id
        || current.phase != Phase::Stashed
        || branch(path).ok().as_deref() != Some(current.branch.as_str())
        || operation_in_progress(path)?
        || !clean(path)?
        || (require_original_head && head(path)? != current.head)
    {
        return Ok(RestoreOutcome::Retained);
    }
    let Some((_, oid)) = stash(path, &current)? else {
        return Ok(RestoreOutcome::Retained);
    };
    // Refusing before the phase changes leaves the saved changes restorable.
    CliGitHandler::check_ignored_files(path, Incoming::Stash, &oid)?;
    current.phase = Phase::Applying;
    save(path, &current, false)?;
    if git(path, &["stash", "apply", "--index", &oid]).is_err() {
        return Ok(RestoreOutcome::RestoreFailed);
    }
    if !git(path, &["diff", "--name-only", "--diff-filter=U"])?.is_empty() {
        return Ok(RestoreOutcome::RestoreFailed);
    }
    current.phase = Phase::Applied;
    save(path, &current, false)?;
    let dropped = match stash(path, &current)? {
        Some((reference, matching_oid)) if matching_oid == oid => {
            let before = CliGitHandler::stash_ids(path)?;
            before.lines().enumerate().any(|(slot, id)| {
                id == oid && reference == format!("stash@{{{slot}}}")
                    && CliGitHandler::remove_stash_entry(path, &before, slot).is_ok()
            })
        }
        _ => false,
    };
    if !dropped {
        remove(path)?;
        return Ok(RestoreOutcome::RestoredRetained);
    }
    remove(path)?;
    Ok(RestoreOutcome::Restored)
}

pub fn decide(path: &Path, id: &str, restore: bool) -> GitResult<RestoreOutcome> {
    let Some(mut recovery) = load(path)? else {
        return Ok(RestoreOutcome::Retained);
    };
    if recovery.id != id {
        return Ok(RestoreOutcome::Retained);
    }
    if !restore {
        remove(path)?;
        return Ok(RestoreOutcome::Kept);
    }
    if recovery.phase == Phase::Creating {
        let Some((_, oid)) = stash(path, &recovery)? else {
            return Ok(RestoreOutcome::Retained);
        };
        recovery.stash_oid = Some(oid);
        recovery.phase = Phase::Stashed;
        save(path, &recovery, false)?;
    }
    finish(path, &recovery, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn repository() -> TempDir {
        let directory = tempfile::tempdir().expect("temporary directory");
        git(directory.path(), &["init", "-b", "main"]).expect("initialise");
        git(directory.path(), &["config", "user.name", "Test"]).expect("name");
        git(
            directory.path(),
            &["config", "user.email", "test@example.com"],
        )
        .expect("email");
        fs::write(directory.path().join("tracked"), "original\n").expect("write");
        git(directory.path(), &["add", "tracked"]).expect("stage");
        git(directory.path(), &["commit", "-m", "initial"]).expect("commit");
        directory
    }

    #[test]
    fn failed_stash_creation_leaves_the_original_changes_and_no_pending_record() {
        let directory = repository();
        let path = directory.path();
        fs::write(path.join("tracked"), "local").unwrap();
        let lock = path.join(".git/index.lock");
        fs::write(lock, "").unwrap();
        assert!(begin(path, "main").is_err());
        assert_eq!(fs::read_to_string(path.join("tracked")).unwrap(), "local");
        assert!(load(path).unwrap().is_none());
    }

    #[test]
    fn interrupted_stash_creation_finds_the_saved_entry_by_its_marker() {
        let directory = repository();
        let path = directory.path();
        fs::write(path.join("tracked"), "local").unwrap();
        let mut recovery = begin(path, "main").unwrap();
        let oid = recovery.stash_oid.take();
        recovery.phase = Phase::Creating;
        save(path, &recovery, false).unwrap();
        let pending = inspect(path).unwrap().unwrap();
        assert!(pending.can_restore);
        assert_eq!(pending.stash_oid, oid);
        assert_eq!(
            decide(path, &pending.id, true).unwrap(),
            RestoreOutcome::Restored
        );
        assert_eq!(fs::read_to_string(path.join("tracked")).unwrap(), "local");
    }

    #[test]
    fn failed_drop_does_not_offer_to_apply_the_same_changes_twice() {
        let directory = repository();
        let path = directory.path();
        fs::write(path.join("tracked"), "local").unwrap();
        let recovery = begin(path, "main").unwrap();
        fs::write(path.join(".git/refs/stash.lock"), "").unwrap();
        assert_eq!(
            finish(path, &recovery, false).unwrap(),
            RestoreOutcome::RestoredRetained
        );
        assert_eq!(fs::read_to_string(path.join("tracked")).unwrap(), "local");
        assert!(inspect(path).unwrap().is_none());
        assert!(stash(path, &recovery).unwrap().is_some());
    }

    #[test]
    fn interrupted_application_is_never_reapplied() {
        let directory = repository();
        let path = directory.path();
        fs::write(path.join("tracked"), "changed\n").expect("write");
        let mut recovery = begin(path, "main").expect("begin");
        recovery.phase = Phase::Applying;
        save(path, &recovery, false).expect("save");
        let pending = inspect(path).expect("inspect").expect("pending");
        assert!(pending.interrupted);
        assert!(!pending.can_restore);
        assert_eq!(
            decide(path, &recovery.id, true).expect("decide"),
            RestoreOutcome::Retained
        );
        assert_eq!(
            decide(path, &recovery.id, false).expect("keep"),
            RestoreOutcome::Kept
        );
        assert!(!git(path, &["stash", "list"]).expect("list").is_empty());
    }

    #[test]
    fn refuses_to_restore_on_another_branch_or_dirty_worktree() {
        let directory = repository();
        let path = directory.path();
        fs::write(path.join("tracked"), "changed\n").expect("write");
        let recovery = begin(path, "main").expect("begin");
        git(path, &["checkout", "-b", "other"]).expect("checkout");
        assert!(inspect(path).expect("inspect").is_none());
        assert_eq!(
            finish(path, &recovery, false).expect("finish"),
            RestoreOutcome::Retained
        );
        git(path, &["checkout", "main"]).expect("checkout");
        fs::write(path.join("new"), "other change").expect("write");
        assert!(
            !inspect(path)
                .expect("inspect")
                .expect("pending")
                .can_restore
        );
        assert_eq!(
            finish(path, &recovery, false).expect("finish"),
            RestoreOutcome::Retained
        );
    }
}
