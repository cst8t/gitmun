use std::fs::{File, OpenOptions};
use std::path::Path;
use std::sync::Arc;

use sha2::{Digest, Sha256};

use crate::commands::repo::stage_shell_paths_blocking;
use crate::git::cli::CliGitHandler;
use crate::git::handler::GitService;
use crate::git::types::{
    CommitAttemptResult, CommitProgressEvent, CommitRequest, FetchRequest, GitHookAttemptResult,
    PullState, PullStrategy, PullStrategyRequest, PushRequest, RepoRequest, UpstreamStatus,
};
use crate::shell::{ContextAction, cli::ShellStartupAction};

pub struct RepositoryLock(pub(crate) File);

impl Drop for RepositoryLock {
    fn drop(&mut self) {
        // A concurrent fork can keep the open file description alive until exec.
        drop(self.0.unlock());
    }
}

pub fn lock_repository(repo_path: &str) -> Result<RepositoryLock, String> {
    let git_dir =
        crate::git::cli::resolve_git_dir(Path::new(repo_path)).ok_or("shell.invalidRepository")?;
    // Windows cannot unlink the administrative directory while its lock file is open.
    #[cfg(windows)]
    let git_dir = if git_dir.join("commondir").is_file() {
        let locks = crate::git::cli::common_git_dir(&git_dir)
            .join("gitmun-operation-locks")
            .join(git_dir.file_name().ok_or("shell.invalidRepository")?);
        std::fs::create_dir_all(&locks).map_err(|e| e.to_string())?;
        locks
    } else {
        git_dir
    };
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(git_dir.join("gitmun-operation.lock"))
        .map_err(|error| error.to_string())?;
    lock.try_lock()
        .map_err(|_| "shell.repositoryBusy".to_string())?;
    Ok(RepositoryLock(lock))
}

pub fn index_snapshot(repo_path: &str) -> Result<String, String> {
    let root = crate::shell::cli::repository_root(Path::new(repo_path))?;
    let mut digest = Sha256::new();
    // An intent-to-add entry and a staged empty file have identical stage records.
    for args in [
        &["ls-files", "--stage", "-z"][..],
        &[
            "diff",
            "--cached",
            "--name-only",
            "--no-renames",
            "--no-ext-diff",
            "-z",
        ],
    ] {
        let output = crate::configured_git_command()
            .args(args)
            .current_dir(&root)
            .output()
            .map_err(|error| error.to_string())?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into_owned());
        }
        digest.update(output.stdout);
        digest.update([0]);
    }
    for args in [
        ["symbolic-ref", "-q", "HEAD"],
        ["rev-parse", "--verify", "HEAD"],
    ] {
        let head = crate::configured_git_command()
            .args(args)
            .current_dir(&root)
            .output()
            .map_err(|error| error.to_string())?;
        digest.update([u8::from(head.status.success())]);
        digest.update(head.stdout);
    }
    Ok(format!("{:x}", digest.finalize()))
}

struct PushDestination {
    branch: String,
    remote: String,
    target: String,
    urls: Vec<u8>,
}

impl PushDestination {
    fn read(root: &Path, branch: String) -> Result<Self, String> {
        let (remote, target) = CliGitHandler::tracked_push_destination(root, &branch)
            .map_err(|_| "shell.noUpstream")?;
        let urls = crate::configured_git_command()
            .args(["remote", "get-url", "--push", "--all", "--", &remote])
            .current_dir(root)
            .output()
            .map_err(|error| error.to_string())?;
        if !urls.status.success() {
            return Err("shell.noUpstream".into());
        }
        Ok(Self {
            branch,
            remote,
            target,
            urls: urls.stdout,
        })
    }

    fn snapshot(&self, root: &Path) -> Result<(String, String), String> {
        let output = crate::configured_git_command()
            .args([
                "rev-parse",
                "--verify",
                &format!("refs/heads/{}", self.branch),
            ])
            .current_dir(root)
            .output()
            .map_err(|error| error.to_string())?;
        if !output.status.success() {
            return Err("shell.pushChanged".into());
        }
        let commit = String::from_utf8(output.stdout).map_err(|_| "shell.pushChanged")?;
        let mut digest = Sha256::new();
        for value in [&self.branch, &self.remote, &self.target, &commit] {
            digest.update(value.as_bytes());
            digest.update([0]);
        }
        digest.update(&self.urls);
        Ok((commit.trim().to_owned(), format!("{:x}", digest.finalize())))
    }
}

pub fn commit(
    service: &GitService,
    request: &CommitRequest,
    expected_snapshot: &str,
    push_after_commit: bool,
    on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
) -> Result<(CommitAttemptResult, Option<String>), String> {
    let _operation = lock_repository(&request.repo_path)?;
    let root = Path::new(&request.repo_path);
    let git_dir = crate::git::cli::resolve_git_dir(root).ok_or("shell.invalidRepository")?;
    if [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-merge",
        "rebase-apply",
        "sequencer",
    ]
    .iter()
    .any(|marker| git_dir.join(marker).exists())
    {
        return Err("shell.operationInProgress".into());
    }
    if std::env::var_os("GIT_INDEX_FILE").is_some() {
        return Err("shell.customIndex".into());
    }
    let index = git_dir.join("index");
    let path = git_dir.join("index.lock");
    // Use Git's lock as the private index for the commit and its hooks. Other
    // Git processes cannot replace the reviewed index during signing or hooks.
    File::create_new(&path).map_err(|error| match error.kind() {
        std::io::ErrorKind::AlreadyExists => "shell.repositoryBusy".to_string(),
        _ => error.to_string(),
    })?;
    let locked = tempfile::TempPath::try_from_path(path).map_err(|error| error.to_string())?;
    if index_snapshot(&request.repo_path)? != expected_snapshot {
        return Err("shell.indexChanged".into());
    }
    let destination = if push_after_commit {
        Some(PushDestination::read(
            root,
            current_branch(service, &request.repo_path)?,
        )?)
    } else {
        None
    };
    std::fs::copy(&index, &locked).map_err(|error| error.to_string())?;
    let attempt = service
        .commit_reviewed_index(request, &locked, on_progress)
        .map_err(|error| error.to_string())?;
    if matches!(attempt, CommitAttemptResult::Committed { .. }) {
        // A failure to read the new tip must never turn a completed commit into a retry.
        let push_snapshot = destination.and_then(|destination| {
            destination
                .snapshot(root)
                .ok()
                .map(|(_, snapshot)| snapshot)
        });
        locked
            .persist(&index)
            .map_err(|error| format!("shell.indexPublishFailed: {}", error.error))?;
        return Ok((attempt, push_snapshot));
    }
    Ok((attempt, None))
}

fn current_branch(service: &GitService, repo_path: &str) -> Result<String, String> {
    let branches = service
        .get_branches(RepoRequest {
            repo_path: repo_path.to_owned(),
        })
        .map_err(|error| error.to_string())?;
    let branch = branches
        .into_iter()
        .find(|branch| branch.is_current && !branch.is_remote)
        .ok_or("shell.detachedHead")?;
    if !matches!(branch.upstream_status, UpstreamStatus::Tracked) {
        return Err("shell.noUpstream".into());
    }
    Ok(branch.name)
}

pub fn push(
    service: &GitService,
    repo_path: &str,
    expected_snapshot: Option<&str>,
) -> Result<String, String> {
    let branch = current_branch(service, repo_path)?;
    let mut request = PushRequest {
        repo_path: repo_path.to_owned(),
        branch_name: Some(branch.clone()),
        remote: None,
        remote_branch: None,
        set_upstream: false,
        force_with_lease: false,
        review: None,
        push_follow_tags: service.get_settings().push_follow_tags,
    };
    let result = if let Some(expected) = expected_snapshot {
        let root = Path::new(repo_path);
        let destination = PushDestination::read(root, branch)?;
        let (commit, snapshot) = destination.snapshot(root)?;
        if snapshot != expected {
            return Err("shell.pushChanged".into());
        }
        request.remote = Some(destination.remote);
        request.remote_branch = Some(destination.target);
        CliGitHandler::new().push_with_source(&request, false, Arc::new(|_| {}), Some(&commit))
    } else {
        service.push_changes_with_progress(request, false, Arc::new(|_| {}))
    }
    .map_err(|error| error.to_string())?;
    match result {
        GitHookAttemptResult::Completed {
            result,
            hook_warning,
            ..
        } => {
            if result.success {
                let message = match hook_warning {
                    Some(warning) => format!(
                        "{}\n{}",
                        result.message,
                        warning.output.unwrap_or(warning.hook_name)
                    ),
                    None => result.message,
                };
                Ok(message)
            } else {
                Err(result.output.unwrap_or(result.message))
            }
        }
        GitHookAttemptResult::HookRejected {
            hook_name, output, ..
        } => Err(output.unwrap_or(hook_name)),
    }
}

pub fn execute(service: &GitService, action: &ShellStartupAction) -> Result<String, String> {
    let root = crate::shell::cli::repository_root(Path::new(&action.path))?;
    if dunce::simplified(&root) != dunce::simplified(Path::new(&action.path)) {
        return Err("shell.invalidRepository".into());
    }
    let _lock = lock_repository(&action.path)?;
    match action.action {
        ContextAction::Add => {
            let paths = action.paths.clone().ok_or("shell.stageFailed")?;
            stage_shell_paths_blocking(action.path.clone(), paths)?;
            Ok("shell.addComplete".into())
        }
        ContextAction::Push => push(service, &action.path, None),
        ContextAction::Update => {
            let branch = current_branch(service, &action.path)?;
            let output = crate::configured_git_command()
                .args(["config", "--get", &format!("branch.{branch}.remote")])
                .current_dir(&root)
                .output()
                .map_err(|error| error.to_string())?;
            if !output.status.success() {
                return Err("shell.noUpstream".into());
            }
            let remote = String::from_utf8(output.stdout)
                .map_err(|error| error.to_string())?
                .trim()
                .to_owned();
            service
                .fetch_remote(FetchRequest {
                    repo_path: action.path.clone(),
                    remote: Some(remote),
                })
                .map_err(|error| error.to_string())?;
            let analysis = service
                .analyze_pull(RepoRequest {
                    repo_path: action.path.clone(),
                })
                .map_err(|error| error.to_string())?;
            if analysis.current_branch.as_deref() != Some(&branch) {
                return Err("shell.branchChanged".into());
            }
            match analysis.state {
                PullState::UpToDate | PullState::AheadOnly => Ok("shell.upToDate".into()),
                PullState::BehindOnly => {
                    match service
                        .pull_with_strategy_with_progress(
                            PullStrategyRequest {
                                repo_path: action.path.clone(),
                                strategy: PullStrategy::FfOnly,
                            },
                            false,
                            Arc::new(|_| {}),
                        )
                        .map_err(|error| {
                            let detail = error.to_string();
                            if detail.contains("GITMUN_INTEGRATION_COLLISION") {
                                "shell.ignoredFile".into()
                            } else {
                                detail
                            }
                        })? {
                        GitHookAttemptResult::Completed {
                            result,
                            hook_warning: None,
                            ..
                        } => Ok(result.message),
                        GitHookAttemptResult::Completed {
                            result,
                            hook_warning: Some(warning),
                            ..
                        } => Ok(format!(
                            "{}\n{}",
                            result.message,
                            warning.output.unwrap_or(warning.hook_name)
                        )),
                        GitHookAttemptResult::HookRejected {
                            hook_name, output, ..
                        } => Err(output.unwrap_or(hook_name)),
                    }
                }
                PullState::Divergent => Err("shell.divergent".into()),
                PullState::OperationInProgress => Err("shell.operationInProgress".into()),
                PullState::NoUpstream => Err("shell.noUpstream".into()),
                PullState::DetachedHead => Err("shell.detachedHead".into()),
            }
        }
        _ => Err("shell.invalidAction".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn git(directory: &Path, args: &[&str]) -> String {
        let output = crate::configured_git_command()
            .current_dir(directory)
            .args(args)
            .env(
                "GIT_CONFIG_GLOBAL",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    fn repository() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("work");
        let remote = temp.path().join("remote.git");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&remote).unwrap();
        git(&root, &["init", "-b", "main"]);
        git(&remote, &["init", "--bare"]);
        git(&root, &["config", "user.name", "Test"]);
        git(&root, &["config", "user.email", "test@example.invalid"]);
        std::fs::write(root.join("first.txt"), "first\n").unwrap();
        git(&root, &["add", "first.txt"]);
        git(&root, &["commit", "-m", "Initial"]);
        git(
            &root,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        git(&root, &["push", "-u", "origin", "main"]);
        (temp, root.canonicalize().unwrap(), remote)
    }

    fn clone_peer(parent: &Path, remote: &Path) -> PathBuf {
        let peer = parent.join("peer");
        git(
            parent,
            &[
                "clone",
                "-b",
                "main",
                remote.to_str().unwrap(),
                peer.to_str().unwrap(),
            ],
        );
        git(&peer, &["config", "user.name", "Test"]);
        git(&peer, &["config", "user.email", "test@example.invalid"]);
        peer
    }

    fn action(
        root: &Path,
        action: ContextAction,
        paths: Option<Vec<String>>,
    ) -> ShellStartupAction {
        ShellStartupAction {
            action,
            path: root.to_string_lossy().into_owned(),
            paths,
            routing: None,
            window_options: None,
        }
    }

    #[test]
    fn reviewed_commit_rejects_stale_changes_and_preserves_foreign_locks() {
        let (_temp, root, _) = repository();
        let service = GitService::new();
        let request = CommitRequest {
            repo_path: root.to_string_lossy().into_owned(),
            message: "Reviewed".into(),
            amend: None,
            skip_hooks: false,
        };
        let attempt =
            |snapshot: &str| commit(&service, &request, snapshot, false, Arc::new(|_| {}));
        let old = index_snapshot(&request.repo_path).unwrap();
        std::fs::write(root.join("first.txt"), "reviewed").unwrap();
        git(&root, &["add", "first.txt"]);
        assert_eq!(attempt(&old).unwrap_err(), "shell.indexChanged");
        let lock = root.join(".git/index.lock");
        assert!(!lock.exists());
        let snapshot = index_snapshot(&request.repo_path).unwrap();
        std::fs::write(&lock, "foreign").unwrap();
        assert_eq!(attempt(&snapshot).unwrap_err(), "shell.repositoryBusy");
        assert_eq!(std::fs::read_to_string(&lock).unwrap(), "foreign");
        std::fs::remove_file(&lock).unwrap();
        assert!(matches!(
            attempt(&snapshot).unwrap().0,
            CommitAttemptResult::Committed { .. }
        ));
        assert!(!lock.exists());
        assert_eq!(git(&root, &["show", "HEAD:first.txt"]), "reviewed");
    }

    #[cfg(unix)]
    #[test]
    fn competing_git_add_is_blocked_while_hooks_can_edit_the_private_index() {
        use std::os::unix::fs::PermissionsExt;
        let (_temp, root, _) = repository();
        let hook = root.join(".git/hooks/pre-commit");
        std::fs::write(
            &hook,
            "#!/bin/sh
if (unset GIT_INDEX_FILE; git add competing.txt); then exit 1; fi
git add hook.txt
",
        )
        .unwrap();
        std::fs::set_permissions(hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        for file in ["first.txt", "hook.txt", "competing.txt"] {
            std::fs::write(root.join(file), file).unwrap();
        }
        git(&root, &["add", "first.txt"]);
        let request = CommitRequest {
            repo_path: root.to_string_lossy().into_owned(),
            message: "Reviewed".into(),
            amend: None,
            skip_hooks: false,
        };
        let snapshot = index_snapshot(&request.repo_path).unwrap();
        let result = commit(
            &GitService::new(),
            &request,
            &snapshot,
            false,
            Arc::new(|_| {}),
        )
        .unwrap();
        assert!(
            matches!(result.0, CommitAttemptResult::Committed { .. }),
            "{result:?}"
        );
        assert_eq!(git(&root, &["status", "--porcelain"]), "?? competing.txt");
        assert_eq!(git(&root, &["show", "HEAD:hook.txt"]), "hook.txt");
    }

    #[test]
    fn staging_an_empty_intent_to_add_file_invalidates_review() {
        let (_temp, root, _) = repository();
        let path = root.to_str().unwrap();
        std::fs::write(root.join("empty.txt"), "").unwrap();
        git(&root, &["add", "-N", "empty.txt"]);
        let before = index_snapshot(path).unwrap();
        git(&root, &["add", "empty.txt"]);
        assert_ne!(before, index_snapshot(path).unwrap());
    }

    #[test]
    fn reviewed_push_requires_the_same_tip_upstream_and_push_url() {
        let (_temp, root, remote) = repository();
        let service = GitService::new();
        let path = root.to_str().unwrap();
        let original = git(&root, &["rev-parse", "HEAD"]);
        git(&root, &["push", "origin", "main:other"]);
        std::fs::write(root.join("first.txt"), "reviewed").unwrap();
        git(&root, &["add", "first.txt"]);
        let request = CommitRequest {
            repo_path: path.into(),
            message: "Reviewed".into(),
            amend: None,
            skip_hooks: false,
        };
        let (_, snapshot) = commit(
            &service,
            &request,
            &index_snapshot(path).unwrap(),
            true,
            Arc::new(|_| {}),
        )
        .unwrap();
        let snapshot = snapshot.unwrap();
        let retry = || push(&service, path, Some(&snapshot));
        git(&remote, &["config", "receive.hideRefs", "refs/heads/main"]);
        assert!(retry().is_err());
        git(&remote, &["config", "--unset", "receive.hideRefs"]);
        git(&root, &["checkout", "-b", "second"]);
        git(&root, &["branch", "--set-upstream-to=origin/main"]);
        assert_eq!(retry().unwrap_err(), "shell.pushChanged");
        git(&root, &["checkout", "main"]);
        git(&root, &["branch", "--set-upstream-to=origin/other"]);
        assert_eq!(retry().unwrap_err(), "shell.pushChanged");
        git(&root, &["branch", "--set-upstream-to=origin/main"]);
        git(&root, &["config", "remote.origin.pushurl", "another.git"]);
        assert_eq!(retry().unwrap_err(), "shell.pushChanged");
        git(&root, &["config", "--unset", "remote.origin.pushurl"]);
        assert_eq!(git(&remote, &["rev-parse", "refs/heads/main"]), original);
        let reviewed = git(&root, &["rev-parse", "HEAD"]);
        retry().unwrap();
        git(&root, &["commit", "--allow-empty", "-m", "Later"]);
        assert_eq!(retry().unwrap_err(), "shell.pushChanged");
        assert_eq!(git(&remote, &["rev-parse", "refs/heads/main"]), reviewed);
    }

    #[test]
    fn standalone_add_push_and_snapshot() {
        let (_temp, root, remote) = repository();
        let service = GitService::new();
        let previous = index_snapshot(root.to_str().unwrap()).unwrap();
        let file = root.join("[notes].txt");
        std::fs::write(&file, "notes\n").unwrap();
        execute(
            &service,
            &action(
                &root,
                ContextAction::Add,
                Some(vec![file.to_string_lossy().into_owned()]),
            ),
        )
        .unwrap();
        assert_ne!(previous, index_snapshot(root.to_str().unwrap()).unwrap());
        git(&root, &["commit", "-m", "Add notes"]);
        let expected = git(&root, &["rev-parse", "HEAD"]);
        git(&root, &["config", "push.default", "matching"]);
        git(
            &root,
            &["config", "remote.origin.push", "+refs/heads/*:refs/heads/*"],
        );
        execute(&service, &action(&root, ContextAction::Push, None)).unwrap();
        assert_eq!(expected, git(&remote, &["rev-parse", "refs/heads/main"]));
        assert_ne!(previous, index_snapshot(root.to_str().unwrap()).unwrap());
    }

    #[test]
    fn push_rejects_missing_upstream_and_detached_head() {
        let (_temp, root, _) = repository();
        let service = GitService::new();
        let path = root.to_str().unwrap();
        git(&root, &["branch", "--unset-upstream"]);
        assert_eq!(push(&service, path, None).unwrap_err(), "shell.noUpstream");
        git(&root, &["checkout", "--detach"]);
        assert_eq!(
            push(&service, path, None).unwrap_err(),
            "shell.detachedHead"
        );
    }

    #[test]
    fn lock_is_per_worktree_and_released_on_drop() {
        let (_temp, root, _) = repository();
        let path = root.to_str().unwrap();
        let lock = lock_repository(path).unwrap();
        #[cfg(unix)]
        let _inherited = lock.0.try_clone().unwrap();
        assert!(lock_repository(path).is_err());
        drop(lock);
        assert!(lock_repository(path).is_ok());
    }

    #[test]
    fn update_fast_forwards_and_rejects_divergence() {
        let (temp, root, remote) = repository();
        let peer = clone_peer(temp.path(), &remote);
        std::fs::write(peer.join("peer.txt"), "peer\n").unwrap();
        git(&peer, &["add", "peer.txt"]);
        git(&peer, &["commit", "-m", "Peer"]);
        git(&peer, &["push"]);
        git(&root, &["config", "pull.rebase", "true"]);
        git(&root, &["config", "rebase.autoStash", "true"]);
        let service = GitService::new();
        let update = action(&root, ContextAction::Update, None);
        execute(&service, &update).unwrap();
        assert_eq!(
            git(&root, &["rev-parse", "HEAD"]),
            git(&peer, &["rev-parse", "HEAD"])
        );
        std::fs::write(root.join("local.txt"), "local\n").unwrap();
        git(&root, &["add", "local.txt"]);
        git(&root, &["commit", "-m", "Local"]);
        std::fs::write(peer.join("another.txt"), "another\n").unwrap();
        git(&peer, &["add", "another.txt"]);
        git(&peer, &["commit", "-m", "Another"]);
        git(&peer, &["push"]);
        let before = git(&root, &["rev-parse", "HEAD"]);
        assert!(execute(&service, &action(&root, ContextAction::Push, None)).is_err());
        assert_eq!(
            git(&remote, &["rev-parse", "refs/heads/main"]),
            git(&peer, &["rev-parse", "HEAD"])
        );
        assert_eq!(execute(&service, &update).unwrap_err(), "shell.divergent");
        assert_eq!(before, git(&root, &["rev-parse", "HEAD"]));
    }

    #[test]
    fn update_explains_an_ignored_file_that_would_be_overwritten() {
        let (temp, root, remote) = repository();
        let peer = clone_peer(temp.path(), &remote);
        std::fs::write(peer.join("local.cfg"), "tracked\n").unwrap();
        git(&peer, &["add", "local.cfg"]);
        git(&peer, &["commit", "-m", "Track configuration"]);
        git(&peer, &["push"]);
        std::fs::write(root.join(".git/info/exclude"), "local.cfg\n").unwrap();
        std::fs::write(root.join("local.cfg"), "private\n").unwrap();
        let update = action(&root, ContextAction::Update, None);
        assert_eq!(
            execute(&GitService::new(), &update).unwrap_err(),
            "shell.ignoredFile"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("local.cfg")).unwrap(),
            "private\n"
        );
    }
}
