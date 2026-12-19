use std::fs::{File, OpenOptions};
use std::path::Path;
use std::sync::Arc;

use sha2::{Digest, Sha256};

use crate::commands::repo::stage_shell_paths_blocking;
use crate::git::handler::GitService;
use crate::git::types::{
    CommitAttemptResult, CommitProgressEvent, CommitRequest, FetchRequest, GitHookAttemptResult,
    PullState, PullStrategy, PullStrategyRequest, PushRequest, RepoRequest, UpstreamStatus,
};
use crate::shell::{ContextAction, cli::ShellStartupAction};

pub fn lock_repository(repo_path: &str) -> Result<File, String> {
    let git_dir =
        crate::git::cli::resolve_git_dir(Path::new(repo_path)).ok_or("shell.invalidRepository")?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(git_dir.join("gitmun-operation.lock"))
        .map_err(|error| error.to_string())?;
    lock.try_lock()
        .map_err(|_| "shell.repositoryBusy".to_string())?;
    Ok(lock)
}

pub fn index_snapshot(repo_path: &str) -> Result<String, String> {
    let root = crate::shell::cli::repository_root(Path::new(repo_path))?;
    let output = crate::configured_git_command()
        .args(["ls-files", "--stage", "-z"])
        .current_dir(&root)
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    let mut digest = Sha256::new();
    digest.update(&output.stdout);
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

pub fn commit(
    service: &GitService,
    request: &CommitRequest,
    expected_snapshot: &str,
    on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
) -> Result<CommitAttemptResult, String> {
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
    std::fs::copy(&index, &locked).map_err(|error| error.to_string())?;
    let attempt = service
        .commit_reviewed_index(request, &locked, on_progress)
        .map_err(|error| error.to_string())?;
    if matches!(attempt, CommitAttemptResult::Committed { .. }) {
        locked
            .persist(&index)
            .map_err(|error| format!("shell.indexPublishFailed: {}", error.error))?;
    }
    Ok(attempt)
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
    expected_branch: Option<&str>,
) -> Result<String, String> {
    let branch = current_branch(service, repo_path)?;
    if expected_branch.is_some_and(|expected| expected != branch) {
        return Err("shell.branchChanged".into());
    }
    let result = service
        .push_changes_with_progress(
            PushRequest {
                repo_path: repo_path.to_owned(),
                branch_name: Some(branch),
                remote: None,
                remote_branch: None,
                set_upstream: false,
                force_with_lease: false,
                push_follow_tags: service.get_settings().push_follow_tags,
            },
            false,
            Arc::new(|_| {}),
        )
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
                        .map_err(|error| error.to_string())?
                    {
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
        let attempt = |snapshot: &str| commit(&service, &request, snapshot, Arc::new(|_| {}));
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
            attempt(&snapshot).unwrap(),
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
        let result = commit(&GitService::new(), &request, &snapshot, Arc::new(|_| {})).unwrap();
        assert!(
            matches!(result, CommitAttemptResult::Committed { .. }),
            "{result:?}"
        );
        assert_eq!(git(&root, &["status", "--porcelain"]), "?? competing.txt");
        assert_eq!(git(&root, &["show", "HEAD:hook.txt"]), "hook.txt");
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
    fn push_rejects_a_changed_branch_missing_upstream_and_detached_head() {
        let (_temp, root, _) = repository();
        let service = GitService::new();
        let path = root.to_str().unwrap();
        assert_eq!(
            push(&service, path, Some("other")).unwrap_err(),
            "shell.branchChanged"
        );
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
        assert!(lock_repository(path).is_err());
        drop(lock);
        assert!(lock_repository(path).is_ok());
    }

    #[test]
    fn update_fast_forwards_and_rejects_divergence() {
        let (temp, root, remote) = repository();
        let peer = temp.path().join("peer");
        git(
            temp.path(),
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
}
