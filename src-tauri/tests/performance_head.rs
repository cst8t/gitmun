use gitmun_lib::git::{
    cli::CliGitHandler,
    handler::GitOperationHandler,
    types::{CommitAttemptResult, CommitRequest, StageFilesRequest},
};
use std::{fs, path::Path, process::Command, sync::Arc};
use tempfile::TempDir;

fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn repository() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-qb", "main"]);
    git(dir.path(), &["config", "user.name", "Gitmun Test"]);
    git(dir.path(), &["config", "user.email", "test@gitmun.test"]);
    git(dir.path(), &["config", "commit.gpgsign", "false"]);
    dir
}

fn unstage(repo: &Path) -> Result<(), String> {
    CliGitHandler::new()
        .unstage_files(&StageFilesRequest {
            repo_path: repo.to_string_lossy().into_owned(),
            files: vec!["notes.txt".into()],
        })
        .map(drop)
        .map_err(|error| error.to_string())
}

fn commit(repo: &Path, message: &str, amend: bool) {
    let result = CliGitHandler::new()
        .commit_changes_with_progress(
            &CommitRequest {
                repo_path: repo.to_string_lossy().into_owned(),
                message: message.into(),
                amend: Some(amend),
                skip_hooks: false,
            },
            Arc::new(|_| {}),
        )
        .unwrap();
    assert!(matches!(result, CommitAttemptResult::Committed { .. }));
}

#[test]
fn unstage_handles_unborn_normal_detached_and_missing_commit_head() {
    let dir = repository();
    let repo = dir.path();
    fs::write(repo.join("notes.txt"), "first").unwrap();
    git(repo, &["add", "notes.txt"]);
    unstage(repo).expect("unstage unborn");
    assert!(git(repo, &["ls-files", "--stage"]).is_empty());
    git(repo, &["add", "notes.txt"]);
    git(repo, &["commit", "-qm", "initial"]);
    git(repo, &["checkout", "--detach", "-q"]);
    fs::write(repo.join("notes.txt"), "second").unwrap();
    git(repo, &["add", "notes.txt"]);
    unstage(repo).expect("unstage detached");
    assert!(git(repo, &["diff", "--cached", "--name-only"]).is_empty());

    fs::write(
        repo.join(".git/HEAD"),
        "1111111111111111111111111111111111111111\n",
    )
    .unwrap();
    git(repo, &["add", "notes.txt"]);
    let before = fs::read(repo.join(".git/index")).unwrap();
    let error = unstage(repo).expect_err("missing HEAD object must fail");
    assert!(error.contains("broken HEAD"), "{error}");
    assert_eq!(before, fs::read(repo.join(".git/index")).unwrap());
}

#[test]
fn progress_commit_uses_linked_worktree_gitdir() {
    let dir = repository();
    let repo = dir.path();
    fs::write(repo.join("notes.txt"), "first").unwrap();
    git(repo, &["add", "notes.txt"]);
    commit(repo, "initial", false);
    let worktree = repo.join("linked");
    git(
        repo,
        &[
            "worktree",
            "add",
            "-qb",
            "linked",
            worktree.to_str().unwrap(),
        ],
    );
    fs::write(worktree.join("linked.txt"), "new").unwrap();
    git(&worktree, &["add", "linked.txt"]);
    commit(&worktree, "linked commit", false);
    commit(&worktree, "amended linked commit", true);
    assert_eq!(
        git(&worktree, &["log", "-1", "--format=%s"]).trim(),
        "amended linked commit"
    );
    assert_eq!(git(repo, &["log", "-1", "--format=%s"]).trim(), "initial");
}

#[cfg(unix)]
#[test]
fn signed_progress_commit_verifies_after_amend() {
    let dir = repository();
    let repo = dir.path();
    let key = repo.join("fixture-key");
    let status = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(&key)
        .status()
        .unwrap();
    assert!(status.success());
    fs::write(
        repo.join("allowed"),
        format!(
            "test@gitmun.test {}",
            fs::read_to_string(repo.join("fixture-key.pub")).unwrap()
        ),
    )
    .unwrap();
    git(repo, &["config", "gpg.format", "ssh"]);
    git(repo, &["config", "user.signingkey", key.to_str().unwrap()]);
    git(
        repo,
        &[
            "config",
            "gpg.ssh.allowedSignersFile",
            repo.join("allowed").to_str().unwrap(),
        ],
    );
    git(repo, &["config", "commit.gpgsign", "true"]);
    fs::write(repo.join("notes.txt"), "first").unwrap();
    git(repo, &["add", "notes.txt"]);
    commit(repo, "signed initial", false);
    commit(repo, "signed amend", true);
    git(repo, &["verify-commit", "HEAD"]);
}

#[test]
fn progress_commit_supports_separate_git_directory() {
    let parent = tempfile::tempdir().unwrap();
    let worktree = parent.path().join("worktree");
    fs::create_dir(&worktree).unwrap();
    let gitdir = parent.path().join("storage");
    git(
        &worktree,
        &[
            "init",
            "-qb",
            "main",
            "--separate-git-dir",
            gitdir.to_str().unwrap(),
        ],
    );
    git(&worktree, &["config", "user.name", "Gitmun Test"]);
    git(&worktree, &["config", "user.email", "test@gitmun.test"]);
    git(&worktree, &["config", "commit.gpgsign", "false"]);
    fs::write(worktree.join("notes.txt"), "first").unwrap();
    git(&worktree, &["add", "notes.txt"]);
    commit(&worktree, "separate gitdir", false);
    assert_eq!(
        git(&worktree, &["log", "-1", "--format=%s"]).trim(),
        "separate gitdir"
    );
}

#[test]
fn malformed_gitdir_does_not_create_trace_files() {
    let parent = tempfile::tempdir().unwrap();
    let worktree = parent.path().join("worktree");
    let outside = parent.path().join("outside");
    fs::create_dir(&worktree).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(
        worktree.join(".git"),
        format!("gitdir: {}\n", outside.display()),
    )
    .unwrap();
    let before = fs::read_dir(&outside).unwrap().count();
    let result = CliGitHandler::new().commit_changes_with_progress(
        &CommitRequest {
            repo_path: worktree.to_string_lossy().into_owned(),
            message: "invalid".into(),
            amend: None,
            skip_hooks: false,
        },
        Arc::new(|_| {}),
    );
    assert!(result.is_err());
    assert_eq!(before, fs::read_dir(&outside).unwrap().count());
}

#[test]
fn unstage_rejects_branch_ref_with_missing_commit_without_changing_index() {
    let dir = repository();
    let repo = dir.path();
    fs::write(repo.join("notes.txt"), "first").unwrap();
    git(repo, &["add", "notes.txt"]);
    fs::write(
        repo.join(".git/refs/heads/main"),
        "1111111111111111111111111111111111111111\n",
    )
    .unwrap();
    let before = fs::read(repo.join(".git/index")).unwrap();
    let error = unstage(repo).expect_err("missing branch commit must fail");
    assert!(error.contains("broken HEAD"), "{error}");
    assert_eq!(before, fs::read(repo.join(".git/index")).unwrap());
}
