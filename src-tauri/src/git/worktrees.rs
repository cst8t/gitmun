pub mod management;
use super::cli::CliGitHandler;
use super::error::{GitError, GitResult};
use super::handler::GitService;
use super::types::{CommitProgressEvent, GitHookAttemptResult, OperationResult};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeInfo {
    pub path: String,
    pub head: Option<String>,
    pub branch: Option<String>,
    pub is_main: bool,
    pub is_active: bool,
    pub is_detached: bool,
    pub is_bare: bool,
    pub is_locked: bool,
    pub lock_reason: Option<String>,
    pub registration_id: Option<String>,
    pub is_prunable: bool,
    pub prune_reason: Option<String>,
    pub is_available: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeList {
    pub common_dir: PathBuf,
    pub worktrees: Vec<WorktreeInfo>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateWorktreeRequest {
    pub repo_path: String,
    pub destination: String,
    pub branch: String,
    #[serde(flatten)]
    pub mode: Mode,
}

#[derive(Deserialize)]
#[serde(tag = "mode", rename_all = "camelCase")]
pub enum Mode {
    Existing,
    New {
        #[serde(rename = "startPoint")]
        start_point: String,
    },
}

fn invalid(code: &str) -> GitError {
    GitError::InvalidInput(format!("GITMUN_WORKTREE_{code}"))
}

fn parse(bytes: &[u8]) -> GitResult<Vec<WorktreeInfo>> {
    // Preserve spaces and newlines in names. Never navigate via a lossy path.
    let output = std::str::from_utf8(bytes).map_err(|_| invalid("ENCODING"))?;
    let mut trees = Vec::new();
    for field in output.split('\0').filter(|s| !s.is_empty()) {
        let (key, value) = field.split_once(' ').unwrap_or((field, ""));
        if key == "worktree" {
            trees.push(WorktreeInfo {
                path: value.to_owned(),
                is_main: trees.is_empty(),
                ..Default::default()
            });
            continue;
        }
        let tree = trees.last_mut().ok_or_else(|| invalid("LIST"))?;
        match key {
            "HEAD" if value.bytes().any(|b| b != b'0') => tree.head = Some(value.to_owned()),
            "branch" => tree.branch = value.strip_prefix("refs/heads/").map(str::to_owned),
            "detached" => tree.is_detached = true,
            "bare" => tree.is_bare = true,
            "locked" => {
                tree.is_locked = true;
                tree.lock_reason = (!value.is_empty()).then(|| value.to_owned());
            }
            "prunable" => {
                tree.is_prunable = true;
                tree.prune_reason = (!value.is_empty()).then(|| value.to_owned());
            }
            _ => {}
        }
    }
    if trees.is_empty() {
        return Err(invalid("LIST"));
    }
    Ok(trees)
}

pub(crate) fn registered(root: &Path) -> GitResult<Vec<WorktreeInfo>> {
    parse(&CliGitHandler::run_git_bytes(
        &["worktree", "list", "--porcelain", "-z"],
        Some(root),
    )?)
}

fn common_dir(root: &Path) -> GitResult<PathBuf> {
    let raw = CliGitHandler::run_git_bytes(
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        Some(root),
    )?;
    let path = std::str::from_utf8(&raw).map_err(|_| invalid("ENCODING"))?;
    Ok(dunce::canonicalize(
        path.strip_suffix('\n').unwrap_or(path),
    )?)
}

fn checked_path(path: &Path) -> GitResult<&str> {
    let text = path.to_str().ok_or_else(|| invalid("ENCODING"))?;
    if text.trim() != text
        || path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.trim_end() != name)
    {
        return Err(invalid("WHITESPACE"));
    }
    Ok(text)
}

fn checkout_path(path: &Path) -> GitResult<PathBuf> {
    checked_path(path)?;
    let resolved = dunce::canonicalize(path).map_err(|_| invalid("UNAVAILABLE"))?;
    checked_path(&resolved)?;
    Ok(resolved)
}

fn destination(path: &Path, common: &Path) -> GitResult<()> {
    checked_path(path)?;
    if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        return Err(invalid("PATH"));
    }
    if path.try_exists()? {
        checkout_path(path)?;
        if !path.is_dir() || path.is_symlink() || fs::read_dir(path)?.next().is_some() {
            return Err(invalid("NONEMPTY"));
        }
    }
    let existing = path
        .ancestors()
        .find(|p| p.exists())
        .ok_or_else(|| invalid("PATH"))?;
    let ancestor = dunce::canonicalize(existing)?;
    if !ancestor.is_dir()
        || ancestor.starts_with(common)
        || CliGitHandler::run_git_bytes(&["rev-parse", "--git-dir"], Some(&ancestor)).is_ok()
        || path
            .components()
            .any(|c| c.as_os_str().eq_ignore_ascii_case(".git"))
    {
        return Err(invalid("NESTED"));
    }
    Ok(())
}

impl GitService {
    pub fn get_worktrees(&self, repo: &str) -> GitResult<WorktreeList> {
        let root = checkout_path(Path::new(repo))?;
        let common_dir = common_dir(&root)?;
        let mut worktrees = registered(&root)?;
        let mut registrations = None;
        for tree in &mut worktrees {
            if tree.is_locked {
                let dirs = registrations.get_or_insert_with(|| {
                    management::registrations(&common_dir).unwrap_or_default()
                });
                tree.registration_id = dirs
                    .iter()
                    .find(|(_, path)| path == Path::new(&tree.path))
                    .map(|(id, _)| id.clone());
            }
            let Ok(path) = checkout_path(Path::new(&tree.path)) else {
                continue;
            };
            tree.is_active = path == root;
            tree.is_available = !tree.is_bare && !tree.is_prunable && path.join(".git").exists();
        }
        Ok(WorktreeList {
            common_dir,
            worktrees,
        })
    }

    pub fn validate_worktree(&self, repo: &str, target: &str) -> GitResult<String> {
        let list = self.get_worktrees(repo)?;
        let path = checkout_path(Path::new(target))?;
        if !list.worktrees.iter().any(|t| {
            t.is_available
                && dunce::canonicalize(&t.path).is_ok_and(|registered| registered == path)
        }) || common_dir(&path)? != list.common_dir
        {
            return Err(invalid("UNAVAILABLE"));
        }
        let target = checked_path(&path)?;
        self.validate_repo_path(target)?;
        Ok(target.to_owned())
    }

    pub fn create_worktree(
        &self,
        request: &CreateWorktreeRequest,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<GitHookAttemptResult<OperationResult>> {
        let root = checkout_path(Path::new(&request.repo_path))?;
        let root = root.as_path();
        let common = common_dir(root)?;
        let _lock = management::management_lock(&common)?;
        let path = Path::new(&request.destination);
        destination(path, &common)?;
        management::archives::check_destination(&common, path)?;
        let branch = request.branch.as_str();
        let git = |args: &[&str]| CliGitHandler::run_git_bytes(args, Some(root));
        let reference = format!("refs/heads/{branch}");
        if branch.starts_with('-')
            || branch == "HEAD"
            || git(&["check-ref-format", &reference]).is_err()
        {
            return Err(invalid("BRANCH"));
        }
        let trees = registered(root)?;
        if trees.iter().any(|t| Path::new(&t.path) == path) {
            return Err(invalid("REGISTERED"));
        }
        if trees.iter().any(|t| t.branch.as_deref() == Some(branch)) {
            return Err(invalid("OCCUPIED"));
        }
        let exists = git(&["show-ref", "--verify", "--quiet", &reference]).is_ok();
        let dest = request.destination.as_str();
        let args = match &request.mode {
            Mode::Existing => {
                if !exists {
                    return Err(invalid("BRANCH"));
                }
                vec!["worktree", "add", "--", dest, branch]
            }
            Mode::New { start_point } => {
                if exists {
                    return Err(invalid("EXISTS"));
                }
                let valid_ref = (start_point.starts_with("refs/heads/")
                    || start_point.starts_with("refs/remotes/"))
                    && git(&["check-ref-format", start_point]).is_ok();
                if (start_point != "HEAD" && !valid_ref)
                    || git(&[
                        "rev-parse",
                        "--verify",
                        "--end-of-options",
                        &format!("{start_point}^{{commit}}"),
                    ])
                    .is_err()
                {
                    return Err(invalid("START"));
                }
                vec![
                    "worktree",
                    "add",
                    "--no-track",
                    "-b",
                    branch,
                    "--",
                    dest,
                    start_point,
                ]
            }
        };
        let mut attempt = CliGitHandler::completed_hook_operation(
            root,
            args.into_iter().map(str::to_owned).collect(),
            "GITMUN_WORKTREE_CREATED".into(),
            Some("post-checkout"),
            on_progress,
        )?;
        if let GitHookAttemptResult::Completed { result, .. } = &mut attempt {
            result.repo_path = Some(dest.into());
        }
        Ok(attempt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn git(root: &Path, args: &[&str]) -> Vec<u8> {
        CliGitHandler::run_git_bytes(args, Some(root)).unwrap()
    }

    fn create(
        service: &GitService,
        request: &CreateWorktreeRequest,
    ) -> GitResult<GitHookAttemptResult<OperationResult>> {
        service.create_worktree(request, Arc::new(|_| {}))
    }

    fn fixture() -> (TempDir, CreateWorktreeRequest) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("main");
        fs::create_dir(&root).unwrap();
        git(&root, &["init", "-b", "main"]);
        git(&root, &["config", "commit.gpgsign", "false"]);
        git(
            &root,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.org",
                "commit",
                "--allow-empty",
                "-m",
                "initial",
            ],
        );
        let request = CreateWorktreeRequest {
            repo_path: root.to_str().unwrap().into(),
            destination: dir.path().join("feature ü").to_str().unwrap().into(),
            branch: "feature/new".into(),
            mode: Mode::New {
                start_point: "HEAD".into(),
            },
        };
        (dir, request)
    }

    #[test]
    fn preserves_unusual_paths_unborn_and_detached_states() {
        let trees=parse(b"worktree /a\n b\0HEAD 0000\0branch refs/heads/main\0\0worktree /c\0HEAD 1234\0detached\0locked away\0\0worktree /d\0prunable missing\0\0").unwrap();
        assert_eq!(trees[0].path, "/a\n b");
        assert!(trees[0].is_main && trees[0].head.is_none());
        assert!(trees[1].is_detached && trees[1].is_locked);
        assert_eq!(trees[1].lock_reason.as_deref(), Some("away"));
        assert!(trees[2].is_prunable);
        assert!(parse(b"worktree /bad\xff\0").is_err());
    }

    #[test]
    fn creation_and_navigation_leave_index_and_changes_alone() {
        let (dir, mut request) = fixture();
        let service = GitService::new();
        let main = PathBuf::from(&request.repo_path);
        fs::write(main.join("notes.txt"), "first").unwrap();
        git(&main, &["add", "notes.txt"]);
        fs::write(main.join("notes.txt"), "second").unwrap();
        let status = git(&main, &["status", "--porcelain"]);
        create(&service, &request).unwrap();
        let linked = request.destination.clone();
        service
            .validate_worktree(&request.repo_path, &linked)
            .unwrap();
        let list = service.get_worktrees(&linked).unwrap();
        assert_eq!(list.worktrees.len(), 2);
        assert!(list.worktrees[1].is_active && list.worktrees[0].is_main);
        assert_eq!(list.worktrees[1].branch.as_deref(), Some("feature/new"));
        assert!(!Path::new(&linked).join("notes.txt").exists());
        request.repo_path = linked.clone();
        request.destination = dir.path().join("next").to_str().unwrap().into();
        request.mode = Mode::Existing;
        assert!(create(&service, &request).is_err());
        git(&main, &["branch", "--track", "next", "main"]);
        request.branch = "next".into();
        create(&service, &request).unwrap();
        assert_eq!(
            git(
                &main,
                &["rev-parse", "--symbolic-full-name", "next@{upstream}"]
            ),
            b"refs/heads/main\n"
        );
        service
            .validate_worktree(&linked, main.to_str().unwrap())
            .unwrap();
        assert_eq!(status, git(&main, &["status", "--porcelain"]));
        assert_eq!(git(&main, &["show", ":notes.txt"]), b"first");
        assert_eq!(fs::read(main.join("notes.txt")).unwrap(), b"second");
    }

    #[test]
    fn creates_from_remote_ref_and_respects_shared_lock() {
        let (_dir, mut request) = fixture();
        let service = GitService::new();
        let root = Path::new(&request.repo_path);
        let remote = "refs/remotes/origin/stable";
        git(root, &["remote", "add", "origin", "."]);
        git(root, &["config", "branch.autoSetupMerge", "always"]);
        git(root, &["update-ref", remote, "HEAD"]);
        request.mode = Mode::New {
            start_point: remote.into(),
        };
        let lock = fs::File::create(root.join(".git/gitmun-worktrees.lock")).unwrap();
        lock.try_lock().unwrap();
        assert!(
            matches!(create(&service, &request), Err(GitError::InvalidInput(code)) if code.ends_with("BUSY"))
        );
        // A concurrently forked test process may briefly hold the file descriptor.
        lock.unlock().unwrap();
        drop(lock);
        create(&service, &request).unwrap();
        let target = Path::new(&request.destination);
        assert_eq!(
            git(target, &["rev-parse", "HEAD"]),
            git(root, &["rev-parse", remote])
        );
        assert_eq!(git(target, &["branch", "--show-current"]), b"feature/new\n");
        assert_eq!(
            git(
                target,
                &[
                    "for-each-ref",
                    "--format=%(upstream)",
                    "refs/heads/feature/new"
                ]
            ),
            b"\n"
        );
    }

    #[test]
    fn failing_post_checkout_warns_once_for_both_creation_modes() {
        let (dir, mut request) = fixture();
        let service = GitService::new();
        let root = PathBuf::from(&request.repo_path);
        git(&root, &["branch", "existing"]);
        let hook = root.join(".git/hooks/post-checkout");
        fs::write(
            &hook,
            "#!/bin/sh\necho ran >> hook-count.txt\necho setup-failed >&2\nexit 1\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(hook, fs::Permissions::from_mode(0o755)).unwrap();
        }
        for mode in [
            Mode::New {
                start_point: "HEAD".into(),
            },
            Mode::Existing,
        ] {
            request.mode = mode;
            let GitHookAttemptResult::Completed {
                result,
                hook_warning: Some(warning),
                ..
            } = create(&service, &request).unwrap()
            else {
                panic!("expected a checkout warning")
            };
            assert_eq!(warning.hook_name, "post-checkout");
            assert!(warning.output.unwrap().contains("setup-failed"));
            assert_eq!(result.repo_path.as_ref(), Some(&request.destination));
            let target = Path::new(&request.destination);
            assert_eq!(
                fs::read_to_string(target.join("hook-count.txt")).unwrap(),
                "ran\n"
            );
            assert_eq!(
                git(target, &["branch", "--show-current"]),
                format!("{}\n", request.branch).as_bytes()
            );
            request.branch = "existing".into();
            request.destination = dir.path().join("second").to_str().unwrap().into();
        }
    }

    #[cfg(unix)]
    #[test]
    fn trailing_space_checkout_and_its_alias_cannot_open_the_trimmed_repository() {
        let (dir, request) = fixture();
        let root = Path::new(&request.repo_path);
        let target = format!("{} ", request.repo_path);
        git(root, &["worktree", "add", "--detach", &target]);
        let alias = dir.path().join("alias");
        std::os::unix::fs::symlink(&target, &alias).unwrap();
        let service = GitService::new();
        let list = service.get_worktrees(&request.repo_path).unwrap();
        assert!(list.worktrees[0].is_available);
        assert!(!list.worktrees[1].is_available);
        for path in [target.as_str(), alias.to_str().unwrap()] {
            assert!(
                matches!(service.validate_worktree(&request.repo_path, path), Err(GitError::InvalidInput(code)) if code.ends_with("WHITESPACE"))
            );
        }
    }

    #[test]
    fn rejects_whitespace_before_creating_a_branch() {
        let (_dir, mut request) = fixture();
        request.destination.push(' ');
        assert!(
            matches!(create(&GitService::new(), &request), Err(GitError::InvalidInput(code)) if code.ends_with("WHITESPACE"))
        );
        assert_eq!(
            git(
                Path::new(&request.repo_path),
                &["branch", "--list", &request.branch]
            ),
            b""
        );
    }

    #[test]
    fn rejects_unsafe_destinations_and_invalid_refs() {
        let (dir, mut request) = fixture();
        let service = GitService::new();
        let root = PathBuf::from(&request.repo_path);
        for path in [
            root.join("nested"),
            root.join(".git/other"),
            dir.path().to_owned(),
        ] {
            request.destination = path.to_str().unwrap().into();
            assert!(create(&service, &request).is_err());
        }
        request.destination = dir.path().join("other").to_str().unwrap().into();
        for name in ["--force", "bad..name", "main"] {
            request.branch = name.into();
            assert!(create(&service, &request).is_err());
        }
        assert!(!Path::new(&request.destination).exists());
    }

    #[test]
    fn detects_external_locked_and_missing_checkouts_and_rejects_replacement() {
        let (_dir, request) = fixture();
        let service = GitService::new();
        let root = Path::new(&request.repo_path);
        let target = Path::new(&request.destination);
        git(
            root,
            &[
                "worktree",
                "add",
                "--detach",
                "--lock",
                &request.destination,
            ],
        );
        let list = service.get_worktrees(&request.repo_path).unwrap();
        assert!(list.worktrees[1].is_locked && list.worktrees[1].is_detached);
        fs::rename(target, target.with_extension("moved")).unwrap();
        assert!(!service.get_worktrees(&request.repo_path).unwrap().worktrees[1].is_available);
        fs::create_dir(target).unwrap();
        git(target, &["init"]);
        assert!(
            service
                .validate_worktree(&request.repo_path, &request.destination)
                .is_err()
        );
    }
}
