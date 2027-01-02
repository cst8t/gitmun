use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

use gitmun_lib::git::cli::{CliGitHandler, quick_pull};
use gitmun_lib::git::error_interpretation::GitErrorCategory;
use gitmun_lib::git::gix_handler::GixGitHandler;
use gitmun_lib::git::handler::GitOperationHandler;
use gitmun_lib::git::types::{
    BranchRequest, CommitAttemptResult, CommitDetailsRequest, CommitHistoryRequest, CommitLogScope,
    CommitProgressEvent, CommitRefKind, CommitRequest, CreateBranchRequest, DeleteBranchRequest,
    ExportCommitPatchRequest, ExportPatchFileSelection, ExportPatchRequest, ExportPatchScope,
    FileRequest, FileEntryKind, GitHookAttemptResult, IdentityField, IdentityRequest, IdentityScope, ImportPatchRequest,
    MergeRequest, PullOutcome, PullResult, PullStrategy, PullStrategyRequest, PushFailureKind, PushRequest, RebaseRequest,
    RepoRequest, RepoStatus, ResetMode, ResetRequest, SetBranchUpstreamRequest, SetIdentityRequest,
    SshAllowedSignerReason, StageFilesRequest, StashPushRequest, SubmoduleActionRequest, SubmoduleApplyRequest,
    SubmoduleRemotePreview, SubmoduleState, UnversionedItemKind,
};

fn init_repo() -> TempDir {
    let dir = TempDir::new().expect("create temp dir");
    let path = dir.path();
    git(path, &["init", "-b", "main"]);
    git(path, &["config", "user.email", "test@gitmun.test"]);
    git(path, &["config", "user.name", "Gitmun Test"]);
    git(path, &["config", "commit.gpgsign", "false"]);
    git(path, &["config", "core.autocrlf", "false"]);
    // Initial empty commit so HEAD exists
    git(path, &["commit", "--allow-empty", "-m", "init"]);
    dir
}

fn init_unborn_repo() -> TempDir {
    let dir = TempDir::new().expect("create temp dir");
    let path = dir.path();
    git(path, &["init", "-b", "main"]);
    git(path, &["config", "user.email", "test@gitmun.test"]);
    git(path, &["config", "user.name", "Gitmun Test"]);
    git(path, &["config", "commit.gpgsign", "false"]);
    dir
}

fn git(repo: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(repo)
        .status()
        .expect("git command");
    assert!(status.success(), "git {:?} failed", args);
}

fn git_stdout(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .expect("git command output");
    assert!(output.status.success(), "git {:?} failed", args);
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

fn git_stdout_with_env(repo: &Path, args: &[&str], envs: &[(&str, &str)]) -> String {
    let mut command = Command::new("git");
    command.args(args).current_dir(repo);
    for (key, value) in envs {
        command.env(key, value);
    }
    let output = command.output().expect("git command output with env");
    assert!(output.status.success(), "git {:?} failed", args);
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

fn git_with_env(repo: &Path, args: &[&str], envs: &[(&str, &str)]) {
    let mut command = Command::new("git");
    command.args(args).current_dir(repo);
    for (key, value) in envs {
        command.env(key, value);
    }
    let status = command.status().expect("git command with env");
    assert!(status.success(), "git {:?} failed", args);
}

fn write_file(repo: &Path, name: &str, content: &str) {
    fs::write(repo.join(name), content).expect("write file");
}

#[cfg(unix)]
fn install_hook(repo: &Path, hook_name: &str, script: &str) {
    use std::os::unix::fs::PermissionsExt;

    let hook_path = repo.join(".git/hooks").join(hook_name);
    fs::write(&hook_path, script).expect("write hook");
    let mut permissions = fs::metadata(&hook_path)
        .expect("hook metadata")
        .permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(hook_path, permissions).expect("make hook executable");
}

fn make_index_entry_stale(repo: &Path, file_path: &str) -> (std::path::PathBuf, Vec<u8>) {
    let raw_index_path = git_stdout(repo, &["rev-parse", "--git-path", "index"]);
    let index_path = {
        let path = std::path::PathBuf::from(raw_index_path);
        if path.is_absolute() {
            path
        } else {
            repo.join(path)
        }
    };
    let index_before = fs::read(&index_path).expect("read index");
    let tracked_file = fs::OpenOptions::new()
        .write(true)
        .open(repo.join(file_path))
        .expect("open tracked file");
    tracked_file
        .set_times(
            fs::FileTimes::new()
                .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1)),
        )
        .expect("set tracked file timestamp");
    (index_path, index_before)
}

fn read_file(repo: &Path, name: &str) -> String {
    fs::read_to_string(repo.join(name)).expect("read file")
}

fn repo_request(dir: &TempDir) -> RepoRequest {
    RepoRequest {
        repo_path: dir.path().to_str().unwrap().to_string(),
    }
}

fn file_request(dir: &TempDir, path: &str) -> FileRequest {
    FileRequest {
        repo_path: dir.path().to_str().unwrap().to_string(),
        file_path: path.to_string(),
    }
}

fn identity_request(dir: &TempDir) -> IdentityRequest {
    IdentityRequest {
        repo_path: dir.path().to_str().unwrap().to_string(),
        scope: IdentityScope::Local,
    }
}

fn set_local_identity(dir: &TempDir, email: Option<&str>, signing_key: Option<&str>, format: &str) {
    handler()
        .set_identity(&SetIdentityRequest {
            repo_path: dir.path().to_str().unwrap().to_string(),
            scope: IdentityScope::Local,
            name: Some("Gitmun Test".to_string()),
            email: email.map(str::to_string),
            signing_key: signing_key.map(str::to_string),
            signing_format: Some(format.to_string()),
            ssh_key_path: None,
            commit_signing_enabled: Some(true),
            clear_fields: Vec::new(),
        })
        .expect("set identity");
}

fn update_identity(request: SetIdentityRequest) {
    handler().set_identity(&request).expect("update identity");
}

fn empty_identity_update(dir: &TempDir, clear_fields: Vec<IdentityField>) -> SetIdentityRequest {
    SetIdentityRequest {
        repo_path: dir.path().to_str().unwrap().to_string(),
        scope: IdentityScope::Local,
        name: None,
        email: None,
        signing_key: None,
        signing_format: None,
        ssh_key_path: None,
        commit_signing_enabled: None,
        clear_fields,
    }
}

#[test]
fn clearing_identity_overrides_removes_duplicates_and_is_idempotent() {
    let dir = init_repo();
    git(dir.path(), &["config", "user.signingkey", "FIRST"]);
    git(dir.path(), &["config", "--add", "user.signingkey", "SECOND"]);
    git(dir.path(), &["config", "gpg.format", "ssh"]);
    git(dir.path(), &["config", "--add", "commit.gpgsign", "true"]);
    let allowed_signers = dir.path().join(".git/allowed-signers");
    fs::write(&allowed_signers, "test@gitmun.test ssh-ed25519 AAAA\n").expect("write allowed signers");
    let allowed_signers_before = fs::read(&allowed_signers).expect("read allowed signers");
    git(dir.path(), &["config", "gpg.ssh.allowedSignersFile", allowed_signers.to_str().unwrap()]);
    let all_fields = vec![
        IdentityField::Name,
        IdentityField::Email,
        IdentityField::SigningKey,
        IdentityField::SigningFormat,
        IdentityField::SshKeyPath,
        IdentityField::CommitSigningEnabled,
    ];
    update_identity(empty_identity_update(&dir, all_fields.clone()));
    update_identity(empty_identity_update(&dir, all_fields));

    let identity = handler().get_identity(&identity_request(&dir)).expect("read identity");
    assert!(identity.name.is_none());
    assert!(identity.email.is_none());
    assert!(identity.signing_key.is_none());
    assert!(identity.signing_format.is_none());
    assert!(identity.ssh_key_path.is_none());
    assert_eq!(identity.commit_signing_enabled, None);
    assert_eq!(fs::read(&allowed_signers).expect("read retained allowed signers"), allowed_signers_before);
    assert_eq!(git_stdout(dir.path(), &["config", "--local", "--get", "core.autocrlf"]), "false");
}

#[test]
fn clearing_identity_field_takes_precedence_over_supplied_values() {
    let dir = init_repo();
    let mut request = empty_identity_update(&dir, vec![IdentityField::Name, IdentityField::CommitSigningEnabled]);
    request.name = Some("Replacement".to_string());
    request.commit_signing_enabled = Some(true);
    update_identity(request);

    let identity = handler().get_identity(&identity_request(&dir)).expect("read identity");
    assert!(identity.name.is_none());
    assert_eq!(identity.commit_signing_enabled, None);
}

#[test]
fn signing_key_changes_do_not_change_commit_signing_override() {
    let dir = init_repo();
    git(dir.path(), &["config", "--unset-all", "commit.gpgsign"]);
    let mut request = empty_identity_update(&dir, Vec::new());
    request.signing_key = Some("ABC123".to_string());
    update_identity(request);

    assert_eq!(
        handler().get_identity(&identity_request(&dir)).expect("read identity").commit_signing_enabled,
        None
    );
}

#[test]
fn cli_and_gix_identity_reads_preserve_signing_override_state() {
    let dir = init_repo();
    for (value, expected) in [("true", Some(true)), ("false", Some(false)), ("", Some(false)), ("yes", Some(true)), ("0", Some(false))] {
        git(dir.path(), &["config", "commit.gpgsign", value]);
        assert_eq!(handler().get_identity(&identity_request(&dir)).expect("read CLI identity").commit_signing_enabled, expected);
        assert_eq!(gix_handler().get_identity(&identity_request(&dir)).expect("read gix identity").commit_signing_enabled, expected);
    }
    git(dir.path(), &["config", "--unset-all", "commit.gpgsign"]);
    assert_eq!(handler().get_identity(&identity_request(&dir)).expect("read identity").commit_signing_enabled, None);
    assert_eq!(gix_handler().get_identity(&identity_request(&dir)).expect("read gix identity").commit_signing_enabled, None);
}

#[test]
fn blank_identity_value_removes_all_entries_without_changing_signing() {
    let dir = init_repo();
    git(dir.path(), &["config", "--add", "user.email", "second@gitmun.test"]);
    let mut request = empty_identity_update(&dir, Vec::new());
    request.email = Some("  ".to_string());
    update_identity(request);
    let identity = handler().get_identity(&identity_request(&dir)).expect("read identity");
    assert!(identity.email.is_none());
    assert_eq!(identity.commit_signing_enabled, Some(false));
}

#[test]
fn identity_read_preserves_an_empty_local_override() {
    let dir = init_repo();
    git(dir.path(), &["config", "user.name", ""]);

    assert_eq!(
        handler().get_identity(&identity_request(&dir)).expect("read identity").name.as_deref(),
        Some("")
    );
}

#[test]
fn clearing_local_signing_override_restores_global_signing_without_mutating_global_files() {
    let dir = init_repo();
    let global_dir = TempDir::new().expect("create global config directory");
    let global_config = global_dir.path().join("gitconfig");
    fs::write(&global_config, "[commit]\n\tgpgsign = true\n").expect("write global config");
    let global_before = fs::read(&global_config).expect("read global config");
    let allowed_signers = global_dir.path().join("allowed-signers");
    fs::write(&allowed_signers, "test@example.test ssh-ed25519 AAAA\n").expect("write allowed signers");
    let allowed_signers_before = fs::read(&allowed_signers).expect("read allowed signers");
    let global_path = global_config.to_str().expect("global config path");
    let environment = [("GIT_CONFIG_GLOBAL", global_path), ("GIT_CONFIG_NOSYSTEM", "1")];

    git(dir.path(), &["config", "gpg.ssh.allowedSignersFile", allowed_signers.to_str().unwrap()]);
    assert_eq!(
        git_stdout_with_env(dir.path(), &["config", "--bool", "--get", "commit.gpgsign"], &environment),
        "false"
    );

    update_identity(empty_identity_update(&dir, vec![IdentityField::CommitSigningEnabled]));

    assert_eq!(
        git_stdout_with_env(dir.path(), &["config", "--bool", "--get", "commit.gpgsign"], &environment),
        "true"
    );
    assert_eq!(fs::read(&global_config).expect("read global config after clear"), global_before);
    assert_eq!(fs::read(&allowed_signers).expect("read allowed signers after clear"), allowed_signers_before);
}

#[test]
fn identity_update_reports_failure_and_exposes_any_completed_earlier_write() {
    let dir = init_repo();
    git(dir.path(), &["config", "--add", "user.email", "second@gitmun.test"]);
    let mut request = empty_identity_update(&dir, Vec::new());
    request.name = Some("Updated Name".to_string());
    request.email = Some("updated@gitmun.test".to_string());

    let error = handler().set_identity(&request).expect_err("duplicate email should fail");
    assert!(error.to_string().contains("GITMUN_ERROR_IDENTITY_SAVE_FAILED"));
    let identity = handler().get_identity(&identity_request(&dir)).expect("read partial identity");
    assert_eq!(identity.name.as_deref(), Some("Updated Name"));
    assert_eq!(identity.email.as_deref(), Some("second@gitmun.test"));
}

#[test]
fn local_identity_read_excludes_included_and_worktree_configuration() {
    let dir = init_repo();
    let included_config = dir.path().join("included.config");
    fs::write(&included_config, "[user]\n\tname = Included Name\n").expect("write included config");
    git(dir.path(), &["config", "--unset-all", "user.name"]);
    git(dir.path(), &["config", "include.path", included_config.to_str().unwrap()]);
    assert!(handler().get_identity(&identity_request(&dir)).expect("read direct local config").name.is_none());

    git(dir.path(), &["config", "extensions.worktreeConfig", "true"]);
    git(dir.path(), &["config", "--worktree", "user.name", "Worktree Name"]);
    assert!(handler().get_identity(&identity_request(&dir)).expect("read shared local config").name.is_none());
}

fn handler() -> CliGitHandler {
    CliGitHandler
}

fn stash_request(dir: &TempDir, include_untracked: bool, paths: &[&str]) -> StashPushRequest {
    StashPushRequest {
        repo_path: dir.path().to_str().expect("repository path").to_string(),
        message: Some("selected files".to_string()),
        include_untracked,
        paths: paths.iter().map(|path| (*path).to_string()).collect(),
    }
}

#[test]
fn stash_uses_only_selected_literal_paths_and_preserves_other_changes() {
    let dir = init_repo();
    write_file(dir.path(), "selected.txt", "base\n");
    write_file(dir.path(), "keep-staged.txt", "base\n");
    write_file(dir.path(), "keep-worktree.txt", "base\n");
    write_file(dir.path(), "rename-source.txt", "base\n");
    git(
        dir.path(),
        &[
            "add",
            "selected.txt",
            "keep-staged.txt",
            "keep-worktree.txt",
            "rename-source.txt",
        ],
    );
    git(dir.path(), &["commit", "-m", "add stash fixtures"]);

    write_file(dir.path(), "selected.txt", "staged\n");
    git(dir.path(), &["add", "selected.txt"]);
    write_file(dir.path(), "selected.txt", "staged and unstaged\n");
    write_file(dir.path(), "keep-staged.txt", "keep staged\n");
    git(dir.path(), &["add", "keep-staged.txt"]);
    write_file(dir.path(), "keep-worktree.txt", "keep worktree\n");
    git(dir.path(), &["mv", "rename-source.txt", "renamed.txt"]);
    fs::create_dir_all(dir.path().join("nested")).expect("create nested directory");
    write_file(dir.path(), "nested/include.txt", "include me\n");
    write_file(dir.path(), "nested/keep.txt", "keep me\n");
    write_file(dir.path(), "literal[set].txt", "literal pathspec\n");
    write_file(dir.path(), ".gitignore", "ignored.txt\n");
    write_file(dir.path(), "ignored.txt", "ignored\n");

    let untracked = handler()
        .list_stash_untracked_paths(&repo_request(&dir))
        .expect("list untracked stash candidates");
    assert!(untracked.contains(&"nested/include.txt".to_string()));
    assert!(untracked.contains(&"nested/keep.txt".to_string()));
    assert!(untracked.contains(&"literal[set].txt".to_string()));
    assert!(!untracked.contains(&"ignored.txt".to_string()));

    handler()
        .stash(&stash_request(
            &dir,
            true,
            &[
                "selected.txt",
                "renamed.txt",
                "nested/include.txt",
                "literal[set].txt",
                "selected.txt",
            ],
        ))
        .expect("stash selected files");

    assert_eq!(read_file(dir.path(), "selected.txt"), "base\n");
    assert!(!dir.path().join("renamed.txt").exists());
    assert_eq!(read_file(dir.path(), "rename-source.txt"), "base\n");
    assert!(!dir.path().join("nested/include.txt").exists());
    assert!(!dir.path().join("literal[set].txt").exists());
    assert_eq!(
        read_file(dir.path(), "keep-worktree.txt"),
        "keep worktree\n"
    );
    assert_eq!(read_file(dir.path(), "nested/keep.txt"), "keep me\n");
    assert_eq!(read_file(dir.path(), "ignored.txt"), "ignored\n");
    let staged_paths = git_stdout(dir.path(), &["diff", "--cached", "--name-only"]);
    assert!(staged_paths.contains("keep-staged.txt"));
    assert!(!staged_paths.contains("selected.txt"));

    let stashed_tracked_paths = git_stdout(
        dir.path(),
        &["diff", "--name-only", "stash@{0}^1", "stash@{0}"],
    );
    assert!(stashed_tracked_paths.contains("selected.txt"));
    assert!(stashed_tracked_paths.contains("renamed.txt"));
    assert!(!stashed_tracked_paths.contains("keep-staged.txt"));
    assert!(!stashed_tracked_paths.contains("keep-worktree.txt"));

    let stashed_untracked_paths =
        git_stdout(dir.path(), &["ls-tree", "-r", "--name-only", "stash@{0}^3"]);
    assert!(stashed_untracked_paths.contains("nested/include.txt"));
    assert!(stashed_untracked_paths.contains("literal[set].txt"));
    assert!(!stashed_untracked_paths.contains("nested/keep.txt"));
    assert!(!stashed_untracked_paths.contains("ignored.txt"));
}

#[test]
fn stash_all_selected_staged_changes_clears_the_index() {
    let dir = init_repo();
    write_file(dir.path(), "tracked.txt", "base\n");
    git(dir.path(), &["add", "tracked.txt"]);
    git(dir.path(), &["commit", "-m", "stash fixture"]);
    write_file(dir.path(), "tracked.txt", "staged\n");
    git(dir.path(), &["add", "tracked.txt"]);

    handler()
        .stash(&stash_request(&dir, false, &["tracked.txt"]))
        .expect("stash all selected changes");

    assert_eq!(read_file(dir.path(), "tracked.txt"), "base\n");
    assert!(git_stdout(dir.path(), &["diff", "--cached", "--name-only"]).is_empty());
    git(dir.path(), &["stash", "apply", "--index"]);
    assert_eq!(read_file(dir.path(), "tracked.txt"), "staged\n");
    assert_eq!(
        git_stdout(dir.path(), &["diff", "--cached", "--name-only"]),
        "tracked.txt"
    );
}

#[test]
fn stash_failure_preserves_index_bytes_and_worktree() {
    let dir = init_repo();
    write_file(dir.path(), "keep.txt", "staged\n");
    git(dir.path(), &["add", "keep.txt"]);
    let index_before = fs::read(dir.path().join(".git/index")).expect("read index");

    assert!(
        handler()
            .stash(&stash_request(&dir, false, &["missing.txt"]))
            .is_err()
    );

    assert_eq!(
        fs::read(dir.path().join(".git/index")).expect("read index"),
        index_before
    );
    assert_eq!(read_file(dir.path(), "keep.txt"), "staged\n");
    assert!(!dir.path().join(".git/index.lock").exists());
    assert!(git_stdout(dir.path(), &["stash", "list"]).is_empty());
}

#[test]
fn stash_literal_paths_preserve_binary_staging_and_unselected_rename() {
    let dir = init_repo();
    for path in ["report [draft].txt", "report d.txt", "old.txt"] {
        write_file(dir.path(), path, "base\n");
    }
    fs::write(dir.path().join("binary.dat"), [0, 1, 255]).expect("write binary");
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-m", "stash literal fixtures"]);
    write_file(dir.path(), "report [draft].txt", "selected\n");
    write_file(dir.path(), "report d.txt", "keep worktree\n");
    fs::write(dir.path().join("binary.dat"), [0, 2, 254]).expect("write binary");
    git(dir.path(), &["add", "binary.dat"]);
    fs::write(dir.path().join("binary.dat"), [0, 3, 253]).expect("write binary worktree");
    git(dir.path(), &["mv", "old.txt", "new.txt"]);
    let index_before = git_stdout(dir.path(), &["ls-files", "--stage"]);

    handler()
        .stash(&stash_request(&dir, false, &["report [draft].txt"]))
        .expect("stash literal filename");

    assert_eq!(
        git_stdout(dir.path(), &["ls-files", "--stage"]),
        index_before
    );
    assert_eq!(
        fs::read(dir.path().join("binary.dat")).expect("read binary"),
        [0, 3, 253]
    );
    assert_eq!(read_file(dir.path(), "report d.txt"), "keep worktree\n");
    assert_eq!(
        git_stdout(dir.path(), &["diff", "--name-only", "stash^1", "stash"]),
        "report [draft].txt"
    );
}

#[test]
fn stash_selected_deletion_and_added_file_round_trip_with_index() {
    let dir = init_repo();
    write_file(dir.path(), "remove.txt", "base\n");
    git(dir.path(), &["add", "remove.txt"]);
    git(dir.path(), &["commit", "-m", "deletion fixture"]);
    git(dir.path(), &["rm", "remove.txt"]);
    write_file(dir.path(), "added.txt", "added\n");
    git(dir.path(), &["add", "added.txt"]);
    handler()
        .stash(&stash_request(&dir, false, &["remove.txt", "added.txt"]))
        .expect("stash deletion and addition");
    assert_eq!(read_file(dir.path(), "remove.txt"), "base\n");
    assert!(!dir.path().join("added.txt").exists());
    assert!(git_stdout(dir.path(), &["status", "--porcelain"]).is_empty());
    git(dir.path(), &["stash", "apply", "--index"]);
    assert!(!dir.path().join("remove.txt").exists());
    assert_eq!(read_file(dir.path(), "added.txt"), "added\n");
    assert_eq!(
        git_stdout(dir.path(), &["diff", "--cached", "--name-only"]),
        "added.txt\nremove.txt"
    );
}

#[test]
fn stash_many_untracked_paths_uses_file_pathspecs_and_preserves_unselected_files() {
    let dir = init_repo();
    fs::create_dir_all(dir.path().join("notes")).expect("create notes");
    let paths: Vec<String> = (0..600)
        .map(|index| format!("notes/{}-{index}.txt", "long-file-name".repeat(8)))
        .collect();
    for path in &paths {
        write_file(dir.path(), path, "draft\n");
    }
    write_file(dir.path(), "notes/keep.txt", "keep\n");
    let selected: Vec<&str> = paths.iter().map(String::as_str).collect();
    handler()
        .stash(&stash_request(&dir, true, &selected))
        .expect("stash many paths");
    assert_eq!(
        git_stdout(dir.path(), &["ls-tree", "-r", "--name-only", "stash^3"])
            .lines()
            .count(),
        paths.len()
    );
    assert_eq!(read_file(dir.path(), "notes/keep.txt"), "keep\n");
    assert!(!dir.path().join(&paths[0]).exists());
    git(dir.path(), &["stash", "apply"]);
    assert_eq!(read_file(dir.path(), &paths[0]), "draft\n");
}

#[test]
fn stash_unchanged_selection_does_not_create_an_empty_stash() {
    let dir = init_repo();
    write_file(dir.path(), "unchanged.txt", "base\n");
    git(dir.path(), &["add", "unchanged.txt"]);
    git(dir.path(), &["commit", "-m", "unchanged fixture"]);
    let result = handler()
        .stash(&stash_request(&dir, false, &["unchanged.txt"]))
        .expect("handle unchanged selection");
    assert_eq!(result.output.as_deref(), Some("No local changes to save"));
    assert!(git_stdout(dir.path(), &["stash", "list"]).is_empty());
}

#[test]
fn stash_candidates_exclude_nested_repositories() {
    let dir = init_repo();
    fs::create_dir_all(dir.path().join("nested-repository")).expect("create nested repository");
    git(dir.path().join("nested-repository").as_path(), &["init"]);
    write_file(dir.path(), "nested-repository/inside.txt", "nested\n");
    write_file(dir.path(), "outside.txt", "outside\n");

    let candidates = handler()
        .list_stash_untracked_paths(&repo_request(&dir))
        .expect("list stash candidates");

    assert_eq!(candidates, vec!["outside.txt"]);
}

/// Runs a script when Git records the stash, which is after its contents were
/// captured and before Gitmun clears the worktree.
fn when_stash_is_stored(repo: &Path, script: &str) {
    let hook = repo.join(".git/hooks/reference-transaction");
    fs::create_dir_all(hook.parent().unwrap()).expect("create hooks");
    let root = repo.display();
    fs::write(
        &hook,
        format!("#!/bin/sh\n[ \"$1\" = committed ] && grep -q refs/stash || exit 0\ncd '{root}'\n{script}\n"),
    )
    .expect("write hook");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).expect("make hook executable");
    }
}

fn commit_file(repo: &Path, path: &str, contents: &str) {
    write_file(repo, path, contents);
    git(repo, &["add", "--", path]);
    git(repo, &["commit", "-m", "fixture"]);
}

fn stash_count(repo: &Path) -> usize {
    git_stdout(repo, &["stash", "list"]).lines().count()
}

fn stash_error(dir: &TempDir, include_untracked: bool, paths: &[&str]) -> String {
    handler()
        .stash(&stash_request(dir, include_untracked, paths))
        .expect_err("stash should report a problem")
        .to_string()
}

#[test]
fn stash_keeps_files_saved_while_it_was_stored() {
    let dir = init_repo();
    let repo = dir.path();
    commit_file(repo, "tracked.txt", "base\n");
    write_file(repo, "tracked.txt", "first\n");
    write_file(repo, "new.txt", "first\n");
    write_file(repo, "other.txt", "other\n");
    let index_before = git_stdout(repo, &["ls-files", "--stage"]);
    for (path, include_untracked, stashed) in
        [("tracked.txt", false, "stash:tracked.txt"), ("new.txt", true, "stash^3:new.txt")]
    {
        when_stash_is_stored(repo, &format!("printf 'latest\\n' > {path}"));
        let error = stash_error(&dir, include_untracked, &["other.txt", path][usize::from(!include_untracked)..]);

        assert!(error.contains("GITMUN_STASH_NOT_CLEARED"), "{error}");
        assert_eq!(read_file(repo, path), "latest\n");
        assert_eq!(read_file(repo, "other.txt"), "other\n");
        assert_eq!(git_stdout(repo, &["show", stashed]), "first");
        assert_eq!(git_stdout(repo, &["ls-files", "--stage"]), index_before);
        assert!(!repo.join(".git/index.lock").exists());
        assert_eq!(fs::read_dir(repo.join(".git/gitmun-recovery")).unwrap().count(), 0);
    }
}

#[test]
fn stash_keeps_a_file_that_reappears_where_a_deletion_was_stashed() {
    let dir = init_repo();
    let repo = dir.path();
    commit_file(repo, "deleted.txt", "base\n");
    commit_file(repo, "changed.txt", "base\n");
    fs::remove_file(repo.join("deleted.txt")).unwrap();
    write_file(repo, "changed.txt", "edit\n");
    when_stash_is_stored(repo, "printf 'latest\\n' > deleted.txt");

    let error = stash_error(&dir, false, &["changed.txt", "deleted.txt"]);

    assert!(error.contains("GITMUN_STASH_SAVED_NEWER"), "{error}");
    assert_eq!(read_file(repo, "deleted.txt"), "latest\n");
    assert_eq!(read_file(repo, "changed.txt"), "base\n");
    assert_eq!(git_stdout(repo, &["status", "--porcelain"]), "M deleted.txt");
    assert_eq!(stash_count(repo), 1);
}

#[test]
fn stash_includes_a_same_sized_edit_made_right_after_a_commit() {
    let dir = init_repo();
    let repo = dir.path();
    git(repo, &["config", "core.trustctime", "false"]);
    commit_file(repo, "quick.txt", "base\n");
    commit_file(repo, "other.txt", "base\n");
    write_file(repo, "other.txt", "longer edit\n");
    // Git compares contents when the index is no newer than the file it describes.
    let committed = repo.join("quick.txt").metadata().unwrap().modified().unwrap();
    write_file(repo, "quick.txt", "edit\n");
    for path in ["quick.txt", ".git/index"] {
        let file = fs::File::options().write(true).open(repo.join(path)).unwrap();
        file.set_modified(committed).unwrap();
    }
    std::thread::sleep(std::time::Duration::from_millis(1100));

    handler()
        .stash(&stash_request(&dir, false, &["quick.txt", "other.txt"]))
        .expect("stash quick edit");

    assert_eq!(git_stdout(repo, &["show", "stash:quick.txt"]), "edit");
    assert_eq!(read_file(repo, "quick.txt"), "base\n");
}

#[test]
fn stash_reports_recovery_copies_when_a_file_cannot_be_restored() {
    let dir = init_repo();
    let repo = dir.path();
    fs::create_dir(repo.join("folder")).unwrap();
    commit_file(repo, "folder/deleted.txt", "base\n");
    commit_file(repo, "changed.txt", "base\n");
    fs::remove_dir_all(repo.join("folder")).unwrap();
    write_file(repo, "changed.txt", "edit\n");
    when_stash_is_stored(repo, "printf 'latest\\n' > folder");

    let error = stash_error(&dir, false, &["changed.txt", "folder/deleted.txt"]);

    let (_, copies) = error.split_once("GITMUN_STASH_RECOVERY:").expect("recovery path");
    assert_eq!(read_file(Path::new(copies), "files/changed.txt"), "edit\n");
    assert!(Path::new(copies).join("keep").exists());
    assert_eq!(read_file(repo, "folder"), "latest\n");
    assert_eq!(stash_count(repo), 1);
}

#[test]
fn stash_keeps_recovery_copies_of_cleared_files() {
    let dir = init_repo();
    let repo = dir.path();
    fs::create_dir(repo.join("folder")).unwrap();
    commit_file(repo, "folder/tracked.txt", "base\n");
    write_file(repo, "folder/tracked.txt", "edit\n");
    handler()
        .stash(&stash_request(&dir, false, &["folder/tracked.txt"]))
        .expect("stash selection");
    let copies: Vec<_> = fs::read_dir(repo.join(".git/gitmun-recovery"))
        .unwrap()
        .map(|copy| copy.unwrap().path())
        .collect();
    assert_eq!(copies.len(), 1);
    assert_eq!(read_file(&copies[0], "files/folder/tracked.txt"), "edit\n");
    assert!(read_file(&copies[0], "recovery.json").contains("\"operation\": \"stash\""));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(copies[0].metadata().unwrap().permissions().mode() & 0o777, 0o700);
    }
}

#[test]
fn stash_stops_when_a_folder_replaced_a_selected_file() {
    for staged in [false, true] {
        for (child, contents) in [
            ("target/private.txt", "untracked"),
            ("target/deep/secret.env", "ignored"),
            ("target/nested/work.txt", "nested repository"),
        ] {
            let dir = init_repo();
            let repo = dir.path();
            commit_file(repo, "target", "base\n");
            commit_file(repo, ".gitignore", "*.env\n");
            commit_file(repo, "other.txt", "base\n");
            write_file(repo, "other.txt", "edit\n");
            fs::remove_file(repo.join("target")).unwrap();
            if staged {
                git(repo, &["rm", "--cached", "target"]);
            }
            fs::create_dir_all(repo.join(child).parent().unwrap()).unwrap();
            write_file(repo, child, contents);
            let blocker = if child.contains("nested") {
                git(&repo.join("target/nested"), &["init"]);
                "target/nested"
            } else {
                child
            };
            let index_before = git_stdout(repo, &["ls-files", "--stage"]);

            let error = stash_error(&dir, false, &["target", "other.txt"]);

            assert!(
                error.ends_with(&format!("GITMUN_STASH_PATH_BLOCKED:{blocker}")),
                "{child}: {error}"
            );
            assert_eq!(read_file(repo, child), contents);
            assert_eq!(read_file(repo, "other.txt"), "edit\n");
            assert_eq!(git_stdout(repo, &["ls-files", "--stage"]), index_before);
            assert_eq!(stash_count(repo), 0);
        }
    }
}

#[test]
fn stash_stops_when_a_file_replaced_the_folder_of_a_selected_file() {
    for ignored in [false, true] {
        let dir = init_repo();
        let repo = dir.path();
        fs::create_dir(repo.join("folder")).unwrap();
        commit_file(repo, "folder/a.txt", "base\n");
        if ignored {
            commit_file(repo, ".gitignore", "/folder\n");
        }
        fs::remove_dir_all(repo.join("folder")).unwrap();
        write_file(repo, "folder", "unselected\n");

        let error = stash_error(&dir, false, &["folder/a.txt"]);

        assert!(error.ends_with("GITMUN_STASH_PATH_BLOCKED:folder"), "{error}");
        assert_eq!(read_file(repo, "folder"), "unselected\n");
        assert_eq!(stash_count(repo), 0);
    }
}

#[test]
fn stash_refuses_the_same_replaced_paths_as_git() {
    for folder_became_file in [false, true] {
        let dir = init_repo();
        let repo = dir.path();
        let (selected, blocker) = if folder_became_file {
            fs::create_dir(repo.join("item")).unwrap();
            ("item/a.txt", "item")
        } else {
            ("item", "item/a.txt")
        };
        commit_file(repo, selected, "base\n");
        if folder_became_file {
            fs::remove_dir_all(repo.join("item")).unwrap();
        } else {
            fs::remove_file(repo.join("item")).unwrap();
            fs::create_dir(repo.join("item")).unwrap();
        }
        write_file(repo, blocker, "unselected\n");

        let output = std::process::Command::new("git")
            .args(["stash", "push", "--", selected])
            .current_dir(repo)
            .output()
            .unwrap();
        assert!(!output.status.success(), "{selected}");
        assert!(stash_error(&dir, false, &[selected]).contains("GITMUN_STASH_PATH_BLOCKED"));
        assert_eq!(read_file(repo, blocker), "unselected\n");
    }
}

#[test]
fn stash_restores_replaced_paths_when_every_part_is_selected() {
    let dir = init_repo();
    let repo = dir.path();
    fs::create_dir(repo.join("folder")).unwrap();
    write_file(repo, "file", "base\n");
    write_file(repo, "folder/a.txt", "base\n");
    git(repo, &["add", "."]);
    git(repo, &["commit", "-m", "fixture"]);
    fs::remove_file(repo.join("file")).unwrap();
    fs::create_dir_all(repo.join("file/empty")).unwrap();
    write_file(repo, "file/new.txt", "staged\n");
    git(repo, &["add", "-A", "file"]);
    fs::remove_dir_all(repo.join("folder")).unwrap();
    write_file(repo, "folder", "untracked\n");

    handler()
        .stash(&stash_request(&dir, true, &["file", "file/new.txt", "folder", "folder/a.txt"]))
        .expect("stash every part");

    assert_eq!(read_file(repo, "file"), "base\n");
    assert_eq!(read_file(repo, "folder/a.txt"), "base\n");
    assert_eq!(git_stdout(repo, &["status", "--porcelain"]), "");
    git(repo, &["stash", "pop", "--index"]);
    assert_eq!(read_file(repo, "file/new.txt"), "staged\n");
    assert_eq!(read_file(repo, "folder"), "untracked\n");
}

#[test]
fn stash_clears_staged_files_that_were_deleted_from_disk() {
    let dir = init_repo();
    let repo = dir.path();
    commit_file(repo, "old.txt", "one\ntwo\nthree\n");
    commit_file(repo, "other.txt", "base\n");
    git(repo, &["mv", "old.txt", "moved.txt"]);
    fs::remove_file(repo.join("moved.txt")).unwrap();
    write_file(repo, "added.txt", "staged only\n");
    git(repo, &["add", "added.txt"]);
    fs::remove_file(repo.join("added.txt")).unwrap();
    write_file(repo, "other.txt", "edit\n");
    let status_before = git_stdout(repo, &["status", "--porcelain"]);

    handler()
        .stash(&stash_request(&dir, false, &["added.txt", "moved.txt", "other.txt"]))
        .expect("stash staged files missing from disk");

    assert_eq!(git_stdout(repo, &["status", "--porcelain"]), "");
    assert_eq!(read_file(repo, "old.txt"), "one\ntwo\nthree\n");
    assert_eq!(stash_count(repo), 1);
    assert_eq!(git_stdout(repo, &["show", "stash^2:added.txt"]), "staged only");
    git(repo, &["stash", "pop", "--index"]);
    assert_eq!(git_stdout(repo, &["status", "--porcelain"]), status_before);
    assert_eq!(git_stdout(repo, &["show", ":added.txt"]), "staged only");
}

#[test]
fn stash_records_a_submodule_without_moving_its_folder() {
    let (dir, _source) = repo_with_submodule();
    let repo = dir.path();
    let advanced = advance_submodule(repo, "v2");
    let module = repo.join("deps/lib");
    write_file(&module, "draft.txt", "unsaved\n");
    commit_file(repo, "other.txt", "base\n");
    write_file(repo, "other.txt", "edit\n");

    handler()
        .stash(&stash_request(&dir, false, &["deps/lib", "other.txt"]))
        .expect("stash submodule commit");

    assert_eq!(git_stdout(repo, &["rev-parse", "stash:deps/lib"]), advanced);
    assert_eq!(git_stdout(&module, &["rev-parse", "HEAD"]), advanced);
    assert_eq!(read_file(&module, "draft.txt"), "unsaved\n");
    assert_eq!(read_file(repo, "other.txt"), "base\n");
}

#[test]
fn stash_restores_the_name_after_a_case_only_rename() {
    let dir = init_repo();
    let repo = dir.path();
    commit_file(repo, "README", "base\n");
    git(repo, &["mv", "README", "readme"]);
    write_file(repo, "readme", "edit\n");

    handler()
        .stash(&stash_request(&dir, false, &["readme"]))
        .expect("stash renamed file");

    let names: Vec<_> = fs::read_dir(repo)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name != ".git")
        .collect();
    assert_eq!(names, ["README"]);
    assert_eq!(read_file(repo, "README"), "base\n");
    assert_eq!(git_stdout(repo, &["status", "--porcelain"]), "");
    assert_eq!(git_stdout(repo, &["ls-tree", "--name-only", "stash"]), "readme");
}

fn repo_with_merge_tool_conflict(tool_command: &str) -> TempDir {
    let dir = init_repo();
    write_file(dir.path(), "report conflict.txt", "base\n");
    git(dir.path(), &["add", "report conflict.txt"]);
    git(dir.path(), &["commit", "-m", "base report"]);
    git(dir.path(), &["switch", "-c", "report-update"]);
    write_file(dir.path(), "report conflict.txt", "remote\n");
    git(dir.path(), &["commit", "-am", "remote report"]);
    git(dir.path(), &["switch", "main"]);
    write_file(dir.path(), "report conflict.txt", "local\n");
    git(dir.path(), &["commit", "-am", "local report"]);
    let merge = Command::new("git")
        .args(["merge", "--no-edit", "report-update"])
        .current_dir(dir.path())
        .output()
        .expect("create merge conflict");
    assert_eq!(merge.status.code(), Some(1));
    assert!(!git_stdout(dir.path(), &["ls-files", "-u"]).is_empty());
    git(dir.path(), &["config", "merge.tool", "gitmun-test"]);
    git(
        dir.path(),
        &["config", "mergetool.gitmun-test.cmd", tool_command],
    );
    git(
        dir.path(),
        &["config", "mergetool.gitmun-test.trustExitCode", "true"],
    );
    dir
}

#[test]
fn manual_conflict_missing_side_does_not_stage_delete_modify_conflict() {
    let dir = init_repo();
    let repo = dir.path();
    write_file(repo, "report.txt", "base");
    git(repo, &["add", "report.txt"]);
    git(repo, &["commit", "-m", "base"]);
    git(repo, &["switch", "-c", "change"]);
    write_file(repo, "report.txt", "changed");
    git(repo, &["commit", "-am", "change"]);
    git(repo, &["switch", "main"]);
    git(repo, &["rm", "report.txt"]);
    git(repo, &["commit", "-m", "delete"]);
    let merge = Command::new("git").current_dir(repo).args(["merge", "change"]).output().unwrap();
    assert_eq!(merge.status.code(), Some(1));
    let request = file_request(&dir, "report.txt");
    assert!(handler().conflict_accept_ours(&request).is_err());
    assert!(!git_stdout(repo, &["ls-files", "--unmerged", "--", "report.txt"]).is_empty());
    handler().conflict_accept_theirs(&request).expect("accept changed version");
    assert_eq!(read_file(repo, "report.txt"), "changed");
}

#[test]
fn manual_conflict_actions_handle_binary_and_missing_stage() {
    use std::io::Write;
    use std::process::Stdio;

    for (stage, action, succeeds) in [(2, "ours", true), (3, "theirs", true), (2, "theirs", false)] {
        let dir = init_repo();
        let path = "binary [é].dat";
        fs::write(dir.path().join(path), [0, 1, 2, 255]).unwrap();
        let output = Command::new("git").current_dir(dir.path())
            .args(["hash-object", "-w", path]).output().unwrap();
        assert!(output.status.success());
        let hash = String::from_utf8(output.stdout).unwrap();
        let mut child = Command::new("git").current_dir(dir.path())
            .args(["update-index", "--index-info"]).stdin(Stdio::piped()).spawn().unwrap();
        writeln!(child.stdin.take().unwrap(), "100644 {} {stage}\t{path}", hash.trim()).unwrap();
        assert!(child.wait().unwrap().success());
        let request = file_request(&dir, path);
        let result = if action == "ours" { handler().conflict_accept_ours(&request) }
            else { handler().conflict_accept_theirs(&request) };
        assert_eq!(result.is_ok(), succeeds);
        assert_eq!(fs::read(dir.path().join(path)).unwrap(), [0, 1, 2, 255]);
        let unmerged = git_stdout(dir.path(), &["ls-files", "--unmerged", "--", path]);
        assert_eq!(unmerged.is_empty(), succeeds);
    }
}

#[test]
fn manual_conflict_actions_follow_git_stages_during_replay() {
    for args in [
        ["rebase", "report-update"],
        ["cherry-pick", "report-update"],
        ["revert", "report-update"],
    ] {
        for ours in [true, false] {
            let dir = repo_with_merge_tool_conflict("true");
            let repo = dir.path();
            git(repo, &["merge", "--abort"]);
            let output = Command::new("git").current_dir(repo).args(args).output().unwrap();
            assert_eq!(output.status.code(), Some(1), "{args:?}");
            let path = "report conflict.txt";
            let stage = if ours { 2 } else { 3 };
            let expected = git_stdout(repo, &["show", &format!(":{stage}:{path}")]);
            let request = file_request(&dir, path);
            if ours {
                handler().conflict_accept_ours(&request).unwrap();
            } else {
                handler().conflict_accept_theirs(&request).unwrap();
            }
            assert_eq!(git_stdout(repo, &["show", &format!(":{path}")]), expected);
        }
    }
}

#[test]
fn manual_conflict_actions_leave_a_locked_index_unmerged() {
    let dir = repo_with_merge_tool_conflict("true");
    let repo = dir.path();
    let before = git_stdout(repo, &["ls-files", "-u"]);
    write_file(repo, ".git/index.lock", "another writer");
    let request = file_request(&dir, "report conflict.txt");
    assert!(handler().conflict_mark_resolved(&request).is_err());
    assert_eq!(git_stdout(repo, &["ls-files", "-u"]), before);
    assert_eq!(read_file(repo, ".git/index.lock"), "another writer");
}

#[test]
fn manual_conflict_actions_recheck_external_staging() {
    let dir = repo_with_merge_tool_conflict("true");
    let path = "report conflict.txt";
    let request = file_request(&dir, path);
    write_file(dir.path(), path, "external resolution");
    git(dir.path(), &["add", "--", path]);
    write_file(dir.path(), path, "new work");
    let error = handler().conflict_accept_theirs(&request).unwrap_err();
    assert!(error.to_string().contains("GITMUN_CONFLICT_NOT_UNMERGED"));
    assert_eq!(read_file(dir.path(), path), "new work");
    assert_eq!(
        git_stdout(dir.path(), &["show", ":report conflict.txt"]),
        "external resolution"
    );
}

#[test]
fn manual_conflict_actions_require_exact_unmerged_path() {
    for action in ["ours", "theirs", "resolved"] {
        let dir = repo_with_merge_tool_conflict("true");
        let request = file_request(&dir, "report conflict.txt");
        match action {
            "ours" => handler().conflict_accept_ours(&request),
            "theirs" => handler().conflict_accept_theirs(&request),
            _ => handler().conflict_mark_resolved(&request),
        }.expect("resolve conflict");
        let error = handler().conflict_mark_resolved(&request).unwrap_err();
        assert!(error.to_string().contains("GITMUN_CONFLICT_NOT_UNMERGED"));
    }
}

#[test]
fn open_merge_tool_reports_failure_and_preserves_conflict() {
    let dir = repo_with_merge_tool_conflict("echo merge-tool-launch-failed >&2; exit 1");
    let content_before = read_file(dir.path(), "report conflict.txt");
    let index_before = git_stdout(dir.path(), &["ls-files", "-u"]);

    let error = handler()
        .open_merge_tool(&file_request(&dir, "report conflict.txt"))
        .expect_err("merge tool failure must reach the caller");

    assert!(error.to_string().contains("merge-tool-launch-failed"));
    assert_eq!(read_file(dir.path(), "report conflict.txt"), content_before);
    assert_eq!(git_stdout(dir.path(), &["ls-files", "-u"]), index_before);
}

#[test]
fn open_merge_tool_resolves_file_with_spaces_and_stages_result() {
    let dir = repo_with_merge_tool_conflict("cp \"$REMOTE\" \"$MERGED\"");

    handler()
        .open_merge_tool(&file_request(&dir, "report conflict.txt"))
        .expect("open merge tool");

    assert_eq!(read_file(dir.path(), "report conflict.txt"), "remote\n");
    assert!(git_stdout(dir.path(), &["ls-files", "-u"]).is_empty());
    assert_eq!(
        git_stdout(dir.path(), &["show", ":report conflict.txt"]),
        "remote"
    );
    assert!(!dir.path().join("report conflict.txt.orig").exists());
}

fn gix_handler() -> GixGitHandler {
    GixGitHandler::new()
}

fn init_remote_with_clone() -> (TempDir, TempDir) {
    let remote = TempDir::new().expect("create remote dir");
    git(remote.path(), &["init", "--bare", "-b", "main"]);

    let local = TempDir::new().expect("create local dir");
    git(local.path(), &["init", "-b", "main"]);
    git(local.path(), &["config", "user.email", "test@gitmun.test"]);
    git(local.path(), &["config", "user.name", "Gitmun Test"]);
    git(local.path(), &["config", "commit.gpgsign", "false"]);
    git(local.path(), &["config", "core.autocrlf", "false"]);
    git(
        local.path(),
        &["remote", "add", "origin", remote.path().to_str().unwrap()],
    );
    write_file(local.path(), "seed.txt", "seed");
    git(local.path(), &["add", "seed.txt"]);
    git(local.path(), &["commit", "-m", "seed"]);
    git(local.path(), &["push", "-u", "origin", "main"]);
    (remote, local)
}

fn clone_test_remote(remote: &TempDir) -> TempDir {
    let clone = TempDir::new().expect("create clone dir");
    git(
        Path::new("."),
        &[
            "clone",
            remote.path().to_str().unwrap(),
            clone.path().to_str().unwrap(),
        ],
    );
    git(clone.path(), &["config", "user.email", "peer@gitmun.test"]);
    git(clone.path(), &["config", "user.name", "Gitmun Test Peer"]);
    git(clone.path(), &["config", "commit.gpgsign", "false"]);
    clone
}

fn init_submodule_source() -> TempDir {
    let dir = init_repo();
    write_file(dir.path(), "lib.txt", "v1");
    git(dir.path(), &["add", "lib.txt"]);
    git(dir.path(), &["commit", "-m", "add lib"]);
    dir
}

fn repo_with_submodule() -> (TempDir, TempDir) {
    let parent = init_repo();
    let submodule = init_submodule_source();
    let submodule_path = submodule.path().to_str().unwrap();
    git(
        parent.path(),
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            submodule_path,
            "deps/lib",
        ],
    );
    git(parent.path(), &["commit", "-m", "add submodule"]);
    (parent, submodule)
}

fn head_hash(repo: &Path) -> String {
    let output = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(repo)
        .output()
        .expect("rev-parse HEAD");
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

fn details_request(dir: &TempDir, hash: &str) -> CommitDetailsRequest {
    CommitDetailsRequest {
        repo_path: dir.path().to_str().unwrap().to_string(),
        commit_hash: hash.to_string(),
    }
}

fn history_request(dir: &TempDir) -> CommitHistoryRequest {
    CommitHistoryRequest {
        repo_path: dir.path().to_str().unwrap().to_string(),
        limit: Some(10),
        after_hash: None,
        offset: None,
        commit_date_mode: Default::default(),
        scope: Default::default(),
        topo_order: false,
    }
}

fn commit_with_identities(
    repo: &Path,
    file_name: &str,
    message: &str,
    author: (&str, &str),
    committer: (&str, &str),
) -> String {
    write_file(repo, file_name, message);
    git(repo, &["add", file_name]);
    git_with_env(
        repo,
        &["commit", "-m", message],
        &[
            ("GIT_AUTHOR_NAME", author.0),
            ("GIT_AUTHOR_EMAIL", author.1),
            ("GIT_COMMITTER_NAME", committer.0),
            ("GIT_COMMITTER_EMAIL", committer.1),
        ],
    );
    head_hash(repo)
}

fn push_request(repo: &TempDir) -> PushRequest {
    PushRequest {
        branch_name: None,
        repo_path: repo.path().to_str().unwrap().to_string(),
        remote: None,
        remote_branch: None,
        set_upstream: false,
        force_with_lease: false,
        review: None,
        push_follow_tags: false,
    }
}

fn configure_submodule_identity(path: &Path) {
    git(path, &["config", "user.email", "test@gitmun.test"]);
    git(path, &["config", "user.name", "Gitmun Test"]);
    git(path, &["config", "commit.gpgsign", "false"]);
}

fn advance_submodule(parent: &Path, content: &str) -> String {
    let submodule_path = parent.join("deps/lib");
    configure_submodule_identity(&submodule_path);
    write_file(&submodule_path, "lib.txt", content);
    git(&submodule_path, &["add", "lib.txt"]);
    git(&submodule_path, &["commit", "-m", content]);
    head_hash(&submodule_path)
}

fn apply_request(
    preview: &SubmoduleRemotePreview,
    recursive: bool,
) -> SubmoduleApplyRequest {
    SubmoduleApplyRequest {
        repo_path: preview.repo_path.clone(),
        path: preview.path.clone(),
        recursive,
        remote: preview.remote.clone(),
        branch: preview.branch.clone(),
        current_commit: preview.current_commit.clone(),
        index_commit: preview.index_commit.clone(),
        parent_head_commit: preview.parent_head_commit.clone(),
        target_commit: preview.target_commit.clone(),
        configuration_token: preview.configuration_token.clone(),
    }
}

fn submodule_action_request(repo: &TempDir, path: &str) -> SubmoduleActionRequest {
    SubmoduleActionRequest {
        repo_path: repo.path().to_str().unwrap().to_string(),
        path: path.to_string(),
        recursive: false,
    }
}

fn import_patch_request(repo: &TempDir, patch_path: &Path) -> ImportPatchRequest {
    ImportPatchRequest {
        repo_path: repo.path().to_str().unwrap().to_string(),
        patch_path: patch_path.to_str().unwrap().to_string(),
        three_way: false,
    }
}

fn import_patch_request_with_three_way(
    repo: &TempDir,
    patch_path: &Path,
    three_way: bool,
) -> ImportPatchRequest {
    ImportPatchRequest {
        repo_path: repo.path().to_str().unwrap().to_string(),
        patch_path: patch_path.to_str().unwrap().to_string(),
        three_way,
    }
}

fn export_patch_request(
    repo: &TempDir,
    patch_path: &Path,
    scope: ExportPatchScope,
    files: Vec<ExportPatchFileSelection>,
) -> ExportPatchRequest {
    ExportPatchRequest {
        repo_path: repo.path().to_str().unwrap().to_string(),
        patch_path: patch_path.to_str().unwrap().to_string(),
        scope,
        files,
    }
}

fn assert_patch_contains_full_index(output: &str) {
    let index_line = output
        .lines()
        .find(|line| line.starts_with("index "))
        .expect("patch has index line");
    let ids = index_line
        .trim_start_matches("index ")
        .split_whitespace()
        .next()
        .expect("index line has object ids");
    let (old, new) = ids
        .split_once("..")
        .expect("index line separates object ids");
    assert_eq!(old.len(), 40);
    assert_eq!(new.len(), 40);
}

fn export_commit_patch_request(
    repo: &TempDir,
    patch_path: &Path,
    commit_hashes: Vec<String>,
) -> ExportCommitPatchRequest {
    ExportCommitPatchRequest {
        repo_path: repo.path().to_str().unwrap().to_string(),
        patch_path: patch_path.to_str().unwrap().to_string(),
        commit_hashes,
    }
}

#[test]
fn status_clean_repo() {
    let dir = init_repo();
    let status = handler()
        .get_repo_status(&repo_request(&dir))
        .expect("get_repo_status");
    assert!(status.staged_files.is_empty());
    assert!(status.changed_files.is_empty());
    assert!(status.unversioned_files.is_empty());
    assert!(status.submodules.is_empty());
}

#[test]
fn status_read_does_not_rewrite_index() {
    let dir = init_repo();
    write_file(dir.path(), "inspection-record.txt", "stable");
    git(dir.path(), &["add", "inspection-record.txt"]);
    git(dir.path(), &["commit", "-m", "add inspection record"]);
    let (index_path, index_before) = make_index_entry_stale(dir.path(), "inspection-record.txt");

    let status = handler()
        .get_repo_status(&repo_request(&dir))
        .expect("get_repo_status");

    assert!(status.staged_files.is_empty());
    assert!(status.changed_files.is_empty());
    assert_eq!(
        fs::read(&index_path).expect("read index after status"),
        index_before
    );
    assert!(!index_path.with_file_name("index.lock").exists());
}

#[test]
fn status_detects_untracked_file() {
    let dir = init_repo();
    write_file(dir.path(), "new.txt", "hello");
    let status = handler()
        .get_repo_status(&repo_request(&dir))
        .expect("get_repo_status");
    assert!(status.unversioned_files.iter().any(|f| f == "new.txt"));
}

fn assert_unversioned_item(status: &RepoStatus, path: &str, kind: UnversionedItemKind) {
    assert!(
        status
            .unversioned_items
            .iter()
            .any(|item| item.path == path && item.kind == kind),
        "missing {kind:?} item for {path}: {:?}",
        status.unversioned_items
    );
}

#[test]
fn status_reports_untracked_item_kinds() {
    let dir = init_repo();
    fs::create_dir_all(dir.path().join("tracked")).expect("create tracked directory");
    write_file(dir.path(), "tracked/kept.txt", "kept");
    git(dir.path(), &["add", "tracked/kept.txt"]);
    git(dir.path(), &["commit", "-m", "track directory"]);

    write_file(dir.path(), "new.txt", "hello");
    write_file(dir.path(), "tracked/new.txt", "new");
    fs::create_dir_all(dir.path().join("notes")).expect("create notes directory");
    write_file(dir.path(), "notes/draft.txt", "draft");

    let cli_status = handler()
        .get_repo_status(&repo_request(&dir))
        .expect("cli get_repo_status");
    assert!(
        cli_status
            .unversioned_files
            .iter()
            .any(|path| path == "new.txt")
    );
    assert!(
        cli_status
            .unversioned_files
            .iter()
            .any(|path| path == "notes/")
    );
    assert_unversioned_item(&cli_status, "new.txt", UnversionedItemKind::File);
    assert_unversioned_item(&cli_status, "tracked/new.txt", UnversionedItemKind::File);
    assert_unversioned_item(&cli_status, "notes/", UnversionedItemKind::Directory);

    let gix_status = gix_handler()
        .get_repo_status(&repo_request(&dir))
        .expect("gix get_repo_status");
    assert!(
        gix_status
            .unversioned_files
            .iter()
            .any(|path| path == "new.txt")
    );
    assert!(
        gix_status
            .unversioned_files
            .iter()
            .any(|path| path == "notes/")
    );
    assert_unversioned_item(&gix_status, "new.txt", UnversionedItemKind::File);
    assert_unversioned_item(&gix_status, "tracked/new.txt", UnversionedItemKind::File);
    assert_unversioned_item(&gix_status, "notes/", UnversionedItemKind::Directory);
}

#[test]
fn status_detects_staged_file() {
    let dir = init_repo();
    write_file(dir.path(), "staged.txt", "content");
    git(dir.path(), &["add", "staged.txt"]);
    let status = handler()
        .get_repo_status(&repo_request(&dir))
        .expect("get_repo_status");
    assert!(status.staged_files.iter().any(|f| f.path == "staged.txt"));
    assert!(status.unversioned_files.is_empty());
}

#[test]
fn status_detects_modified_unstaged_file() {
    let dir = init_repo();
    write_file(dir.path(), "file.txt", "v1");
    git(dir.path(), &["add", "file.txt"]);
    git(dir.path(), &["commit", "-m", "add file"]);
    write_file(dir.path(), "file.txt", "v2");
    let status = handler()
        .get_repo_status(&repo_request(&dir))
        .expect("get_repo_status");
    assert!(status.changed_files.iter().any(|f| f.path == "file.txt"));
}

#[test]
fn import_patch_applies_to_working_tree() {
    let dir = init_repo();
    write_file(dir.path(), "calibration-report.txt", "baseline reading\n");
    git(dir.path(), &["add", "calibration-report.txt"]);
    git(dir.path(), &["commit", "-m", "add calibration report"]);

    let patch = dir.path().join("sonar-calibration.patch");
    fs::write(
        &patch,
        "diff --git a/calibration-report.txt b/calibration-report.txt\n\
         index 624785c..172491a 100644\n\
         --- a/calibration-report.txt\n\
         +++ b/calibration-report.txt\n\
         @@ -1 +1 @@\n\
         -baseline reading\n\
         +corrected reading\n",
    )
    .expect("write patch");

    handler()
        .import_patch_file(&import_patch_request(&dir, &patch))
        .expect("import patch");

    assert_eq!(
        read_file(dir.path(), "calibration-report.txt"),
        "corrected reading\n"
    );
    assert_eq!(
        git_stdout(dir.path(), &["diff", "--cached", "--name-only"]),
        ""
    );
}

#[test]
fn import_patch_rejects_non_applicable_patch_without_modifying_files() {
    let dir = init_repo();
    write_file(dir.path(), "calibration-report.txt", "manual reading\n");
    git(dir.path(), &["add", "calibration-report.txt"]);
    git(dir.path(), &["commit", "-m", "add calibration report"]);

    let patch = dir.path().join("sonar-calibration.patch");
    fs::write(
        &patch,
        "diff --git a/calibration-report.txt b/calibration-report.txt\n\
         index 624785c..172491a 100644\n\
         --- a/calibration-report.txt\n\
         +++ b/calibration-report.txt\n\
         @@ -1 +1 @@\n\
         -baseline reading\n\
         +corrected reading\n",
    )
    .expect("write patch");

    let result = handler().import_patch_file(&import_patch_request(&dir, &patch));

    assert!(result.is_err());
    assert_eq!(
        read_file(dir.path(), "calibration-report.txt"),
        "manual reading\n"
    );
}

#[test]
fn import_patch_three_way_returns_conflict_result_for_drifted_full_index_patch() {
    let dir = init_repo();
    write_file(dir.path(), "calibration-report.txt", "baseline reading\n");
    git(dir.path(), &["add", "calibration-report.txt"]);
    git(dir.path(), &["commit", "-m", "add calibration baseline"]);
    let base_hash = head_hash(dir.path());

    write_file(
        dir.path(),
        "calibration-report.txt",
        "incoming calibration\n",
    );
    git(dir.path(), &["add", "calibration-report.txt"]);
    git(dir.path(), &["commit", "-m", "record incoming calibration"]);
    let patch = dir.path().join("sonar-calibration.patch");
    let patch_content = git_stdout(
        dir.path(),
        &["diff", "--full-index", "--binary", &base_hash, "HEAD", "--"],
    );
    fs::write(&patch, format!("{patch_content}\n")).expect("write patch");

    git(dir.path(), &["reset", "--hard", &base_hash]);
    write_file(
        dir.path(),
        "calibration-report.txt",
        "operator correction\n",
    );
    git(dir.path(), &["add", "calibration-report.txt"]);
    git(dir.path(), &["commit", "-m", "record operator correction"]);

    let result = handler()
        .import_patch_file(&import_patch_request_with_three_way(&dir, &patch, true))
        .expect("three-way import result");

    assert_eq!(result.message, "GITMUN_PATCH_IMPORT_CONFLICTS");
    assert!(
        git_stdout(dir.path(), &["status", "--porcelain"])
            .lines()
            .any(|line| line.starts_with("UU calibration-report.txt"))
    );
    assert!(read_file(dir.path(), "calibration-report.txt").contains("<<<<<<<"));
}

#[test]
fn import_patch_three_way_failure_without_blob_data_leaves_files_unchanged() {
    let dir = init_repo();
    write_file(dir.path(), "calibration-report.txt", "manual reading\n");
    git(dir.path(), &["add", "calibration-report.txt"]);
    git(dir.path(), &["commit", "-m", "add calibration report"]);

    let patch = dir.path().join("sonar-calibration.patch");
    fs::write(
        &patch,
        "diff --git a/calibration-report.txt b/calibration-report.txt\n\
         index 624785c..172491a 100644\n\
         --- a/calibration-report.txt\n\
         +++ b/calibration-report.txt\n\
         @@ -1 +1 @@\n\
         -baseline reading\n\
         +corrected reading\n",
    )
    .expect("write patch");

    let result =
        handler().import_patch_file(&import_patch_request_with_three_way(&dir, &patch, true));

    assert!(result.is_err());
    assert_eq!(
        read_file(dir.path(), "calibration-report.txt"),
        "manual reading\n"
    );
    assert!(
        git_stdout(dir.path(), &["status", "--porcelain"])
            .lines()
            .all(|line| !line.starts_with("UU "))
    );
}

#[test]
fn import_patch_three_way_blocks_dirty_tracked_files() {
    let dir = init_repo();
    write_file(dir.path(), "calibration-report.txt", "baseline reading\n");
    git(dir.path(), &["add", "calibration-report.txt"]);
    git(dir.path(), &["commit", "-m", "add calibration baseline"]);
    let base_hash = head_hash(dir.path());

    write_file(
        dir.path(),
        "calibration-report.txt",
        "incoming calibration\n",
    );
    git(dir.path(), &["add", "calibration-report.txt"]);
    git(dir.path(), &["commit", "-m", "record incoming calibration"]);
    let patch = dir.path().join("sonar-calibration.patch");
    let patch_content = git_stdout(
        dir.path(),
        &["diff", "--full-index", "--binary", &base_hash, "HEAD", "--"],
    );
    fs::write(&patch, format!("{patch_content}\n")).expect("write patch");

    git(dir.path(), &["reset", "--hard", &base_hash]);
    write_file(dir.path(), "calibration-report.txt", "local reading\n");

    let error = handler()
        .import_patch_file(&import_patch_request_with_three_way(&dir, &patch, true))
        .expect_err("dirty files block three-way apply")
        .to_string();

    assert!(error.contains("GITMUN_ERROR_PATCH_IMPORT_THREE_WAY_BLOCKED"));
    assert_eq!(
        read_file(dir.path(), "calibration-report.txt"),
        "local reading\n"
    );
}

#[test]
fn export_staged_patch_contains_only_staged_changes() {
    let dir = init_repo();
    write_file(dir.path(), "staged.txt", "old\n");
    write_file(dir.path(), "unstaged.txt", "old\n");
    git(dir.path(), &["add", "staged.txt", "unstaged.txt"]);
    git(dir.path(), &["commit", "-m", "add files"]);
    write_file(dir.path(), "staged.txt", "new\n");
    write_file(dir.path(), "unstaged.txt", "new\n");
    git(dir.path(), &["add", "staged.txt"]);

    let patch = dir.path().join("staged.patch");
    handler()
        .export_patch_file(&export_patch_request(
            &dir,
            &patch,
            ExportPatchScope::Staged,
            vec![],
        ))
        .expect("export staged patch");
    let output = fs::read_to_string(patch).expect("read patch");

    assert!(output.contains("diff --git a/staged.txt b/staged.txt"));
    assert!(!output.contains("unstaged.txt"));
    assert_patch_contains_full_index(&output);
}

#[test]
fn export_unstaged_patch_contains_tracked_unstaged_and_untracked_files() {
    let dir = init_repo();
    write_file(dir.path(), "tracked.txt", "old\n");
    git(dir.path(), &["add", "tracked.txt"]);
    git(dir.path(), &["commit", "-m", "add tracked"]);
    write_file(dir.path(), "tracked.txt", "new\n");
    write_file(dir.path(), "new.txt", "new file\n");

    let patch = dir.path().join("unstaged.patch");
    handler()
        .export_patch_file(&export_patch_request(
            &dir,
            &patch,
            ExportPatchScope::Unstaged,
            vec![],
        ))
        .expect("export unstaged patch");
    let output = fs::read_to_string(patch).expect("read patch");

    assert!(output.contains("diff --git a/tracked.txt b/tracked.txt"));
    assert!(output.contains("diff --git a/new.txt b/new.txt"));
    assert!(output.contains("new file mode"));
    assert_patch_contains_full_index(&output);
}

#[test]
fn export_all_concatenates_staged_unstaged_and_untracked_changes() {
    let dir = init_repo();
    write_file(dir.path(), "staged.txt", "old\n");
    write_file(dir.path(), "unstaged.txt", "old\n");
    git(dir.path(), &["add", "staged.txt", "unstaged.txt"]);
    git(dir.path(), &["commit", "-m", "add files"]);
    write_file(dir.path(), "staged.txt", "new\n");
    write_file(dir.path(), "unstaged.txt", "new\n");
    write_file(dir.path(), "new.txt", "new file\n");
    git(dir.path(), &["add", "staged.txt"]);

    let patch = dir.path().join("all.patch");
    handler()
        .export_patch_file(&export_patch_request(
            &dir,
            &patch,
            ExportPatchScope::All,
            vec![],
        ))
        .expect("export all patch");
    let output = fs::read_to_string(patch).expect("read patch");

    assert!(output.contains("diff --git a/staged.txt b/staged.txt"));
    assert!(output.contains("diff --git a/unstaged.txt b/unstaged.txt"));
    assert!(output.contains("diff --git a/new.txt b/new.txt"));
    assert_patch_contains_full_index(&output);
}

#[test]
fn export_selected_honours_staged_and_unstaged_file_selections() {
    let dir = init_repo();
    for name in ["staged.txt", "unstaged.txt", "ignored.txt"] {
        write_file(dir.path(), name, "old\n");
    }
    git(
        dir.path(),
        &["add", "staged.txt", "unstaged.txt", "ignored.txt"],
    );
    git(dir.path(), &["commit", "-m", "add files"]);
    for name in ["staged.txt", "unstaged.txt", "ignored.txt"] {
        write_file(dir.path(), name, "new\n");
    }
    write_file(dir.path(), "new.txt", "new file\n");
    git(dir.path(), &["add", "staged.txt"]);

    let patch = dir.path().join("selected.patch");
    handler()
        .export_patch_file(&export_patch_request(
            &dir,
            &patch,
            ExportPatchScope::Selected,
            vec![
                ExportPatchFileSelection {
                    path: "staged.txt".to_string(),
                    staged: true,
                },
                ExportPatchFileSelection {
                    path: "unstaged.txt".to_string(),
                    staged: false,
                },
                ExportPatchFileSelection {
                    path: "new.txt".to_string(),
                    staged: false,
                },
            ],
        ))
        .expect("export selected patch");
    let output = fs::read_to_string(patch).expect("read patch");

    assert!(output.contains("diff --git a/staged.txt b/staged.txt"));
    assert!(output.contains("diff --git a/unstaged.txt b/unstaged.txt"));
    assert!(output.contains("diff --git a/new.txt b/new.txt"));
    assert!(!output.contains("ignored.txt"));
    assert_patch_contains_full_index(&output);
}

#[test]
fn export_commit_patch_contains_selected_commit_changes() {
    let dir = init_repo();
    write_file(dir.path(), "analysis-notes.txt", "sonar baseline\n");
    git(dir.path(), &["add", "analysis-notes.txt"]);
    git(dir.path(), &["commit", "-m", "add sonar analysis notes"]);
    let hash = head_hash(dir.path());

    let patch = dir.path().join("analysis-notes.patch");
    handler()
        .export_commit_patch_file(&export_commit_patch_request(&dir, &patch, vec![hash]))
        .expect("export commit patch");
    let output = fs::read_to_string(patch).expect("read patch");

    assert!(output.contains("diff --git a/analysis-notes.txt b/analysis-notes.txt"));
    assert!(output.contains("+sonar baseline"));
    assert_patch_contains_full_index(&output);
}

#[test]
fn export_commit_patch_preserves_final_blank_context_line() {
    let dir = init_repo();
    write_file(dir.path(), "sonde-record.txt", "alpha\nbeta\n\n");
    git(dir.path(), &["add", "sonde-record.txt"]);
    git(dir.path(), &["commit", "-m", "add sonde record"]);
    write_file(dir.path(), "sonde-record.txt", "gamma\nbeta\n\n");
    git(dir.path(), &["add", "sonde-record.txt"]);
    git(dir.path(), &["commit", "-m", "change sonde header"]);
    let hash = head_hash(dir.path());

    let patch = dir.path().join("sonde-record.patch");
    handler()
        .export_commit_patch_file(&export_commit_patch_request(&dir, &patch, vec![hash]))
        .expect("export commit patch");

    let output = fs::read_to_string(&patch).expect("read patch");
    assert!(
        output.ends_with(" \n"),
        "patch must end with a blank context line, got {:?}",
        output
    );

    // git must parse the exported patch without a corrupt-patch error.
    let status = Command::new("git")
        .args(["apply", "--stat", patch.to_str().unwrap()])
        .current_dir(dir.path())
        .output()
        .expect("git apply --stat");
    assert!(
        status.status.success(),
        "git apply --stat failed: {}",
        String::from_utf8_lossy(&status.stderr)
    );
}

#[test]
fn export_commit_patch_orders_multiple_commits_oldest_first() {
    let dir = init_repo();
    write_file(dir.path(), "survey-intake.txt", "morning survey\n");
    git(dir.path(), &["add", "survey-intake.txt"]);
    git(dir.path(), &["commit", "-m", "add morning survey"]);
    let first_hash = head_hash(dir.path());
    write_file(dir.path(), "survey-review.txt", "evening review\n");
    git(dir.path(), &["add", "survey-review.txt"]);
    git(dir.path(), &["commit", "-m", "add evening survey review"]);
    let second_hash = head_hash(dir.path());

    let patch = dir.path().join("survey-commits.patch");
    handler()
        .export_commit_patch_file(&export_commit_patch_request(
            &dir,
            &patch,
            vec![second_hash, first_hash],
        ))
        .expect("export commit patch");
    let output = fs::read_to_string(patch).expect("read patch");

    let first_index = output
        .find("diff --git a/survey-intake.txt b/survey-intake.txt")
        .unwrap();
    let second_index = output
        .find("diff --git a/survey-review.txt b/survey-review.txt")
        .unwrap();
    assert!(first_index < second_index);
}

#[test]
fn export_commit_patch_supports_root_commit() {
    let dir = init_unborn_repo();
    write_file(dir.path(), "baseline-report.txt", "initial survey\n");
    git(dir.path(), &["add", "baseline-report.txt"]);
    git(dir.path(), &["commit", "-m", "add baseline report"]);
    let hash = head_hash(dir.path());

    let patch = dir.path().join("baseline-root.patch");
    handler()
        .export_commit_patch_file(&export_commit_patch_request(&dir, &patch, vec![hash]))
        .expect("export root commit patch");
    let output = fs::read_to_string(patch).expect("read patch");

    assert!(output.contains("diff --git a/baseline-report.txt b/baseline-report.txt"));
    assert!(output.contains("new file mode"));
    assert!(output.contains("+initial survey"));
}

#[test]
fn export_commit_patch_rejects_empty_selection() {
    let dir = init_repo();
    let patch = dir.path().join("empty-selection.patch");
    let result =
        handler().export_commit_patch_file(&export_commit_patch_request(&dir, &patch, vec![]));

    assert!(result.is_err());
    assert!(!patch.exists());
}

#[test]
fn export_commit_patch_rejects_invalid_commit_hash() {
    let dir = init_repo();
    let patch = dir.path().join("invalid-selection.patch");
    let result = handler().export_commit_patch_file(&export_commit_patch_request(
        &dir,
        &patch,
        vec!["not-a-commit".to_string()],
    ));

    assert!(result.is_err());
    assert!(!patch.exists());
}

#[test]
fn discard_file_removes_untracked_directory() {
    let dir = init_repo();
    write_file(dir.path(), "inspection-record.txt", "stable");
    git(dir.path(), &["add", "inspection-record.txt"]);
    git(dir.path(), &["commit", "-m", "add inspection record"]);
    let (index_path, index_before) = make_index_entry_stale(dir.path(), "inspection-record.txt");
    fs::create_dir_all(dir.path().join("new-dir")).expect("create directory");
    write_file(dir.path(), "new-dir/file.txt", "new");

    handler()
        .discard_file(&file_request(&dir, "new-dir"))
        .expect("discard_file");

    assert!(!dir.path().join("new-dir").exists());
    assert_eq!(
        fs::read(&index_path).expect("read index after discard"),
        index_before
    );
    assert!(!index_path.with_file_name("index.lock").exists());
}

#[test]
fn discard_file_removes_untracked_ignored_directory() {
    let dir = init_repo();
    write_file(dir.path(), ".gitignore", "packaging/flatpak/repo/\n");
    git(dir.path(), &["add", ".gitignore"]);
    git(dir.path(), &["commit", "-m", "ignore generated repo"]);
    fs::create_dir_all(dir.path().join("packaging/flatpak/repo")).expect("create directory");
    write_file(
        dir.path(),
        "packaging/flatpak/repo/generated.txt",
        "generated",
    );

    handler()
        .discard_file(&file_request(&dir, "packaging/flatpak/repo"))
        .expect("discard_file");

    assert!(!dir.path().join("packaging/flatpak/repo").exists());
}

#[test]
fn discard_file_does_not_remove_clean_tracked_directory() {
    let dir = init_repo();
    fs::create_dir_all(dir.path().join("tracked")).expect("create directory");
    write_file(dir.path(), "tracked/file.txt", "tracked");
    git(dir.path(), &["add", "tracked/file.txt"]);
    git(dir.path(), &["commit", "-m", "add tracked directory"]);

    handler()
        .discard_file(&file_request(&dir, "tracked"))
        .expect("discard_file");

    assert!(dir.path().join("tracked/file.txt").exists());
}

#[cfg(unix)]
#[test]
fn discard_files_uses_literal_paths_from_status() {
    let dir = init_repo();
    let repo = dir.path();
    let names = [" report -> notes ", "line\nbreak", ":(glob)*", "notes"];
    for path in names {
        write_file(repo, path, "original");
    }
    git(repo, &["add", "."]);
    git(repo, &["commit", "-m", "add notes"]);
    for path in names {
        write_file(repo, path, "changed");
    }
    let status = handler().get_repo_status(&repo_request(&dir)).unwrap();
    let files: Vec<_> = status
        .changed_files
        .into_iter()
        .map(|file| file.path)
        .filter(|path| path != "notes")
        .collect();
    assert_eq!(files.len(), 3);
    handler()
        .discard_files(&StageFilesRequest {
            repo_path: repo.to_str().unwrap().to_string(),
            files,
        })
        .unwrap();
    assert_eq!(read_file(repo, "notes"), "changed");
    for path in &names[..3] {
        assert_eq!(read_file(repo, path), "original");
    }
}

#[test]
fn discard_files_rejects_nested_repositories_and_overlapping_paths() {
    let dir = init_repo();
    let repo = dir.path();
    write_file(repo, "keep.txt", "keep");
    fs::create_dir_all(repo.join("reports/nested")).unwrap();
    write_file(repo, "reports/data.txt", "keep");
    git(&repo.join("reports/nested"), &["init"]);
    for paths in [
        vec!["keep.txt", "reports"],
        vec!["reports", "reports/data.txt"],
    ] {
        assert!(
            handler()
                .discard_files(&StageFilesRequest {
                    repo_path: repo.to_str().unwrap().to_string(),
                    files: paths.into_iter().map(String::from).collect(),
                })
                .is_err()
        );
        assert_eq!(read_file(repo, "keep.txt"), "keep");
        assert_eq!(read_file(repo, "reports/data.txt"), "keep");
    }
}

#[test]
fn discard_files_preserves_index_and_unselected_changes() {
    let dir = init_repo();
    let repo = dir.path();
    let unusual = "report [draft] é.txt";
    for path in ["partly-staged.txt", "deleted.txt", unusual, "untouched.txt"] {
        write_file(repo, path, "original");
    }
    git(repo, &["add", "."]);
    git(repo, &["commit", "-m", "add reports"]);
    write_file(repo, "partly-staged.txt", "staged");
    git(repo, &["add", "partly-staged.txt"]);
    write_file(repo, "partly-staged.txt", "working");
    fs::remove_file(repo.join("deleted.txt")).expect("delete tracked file");
    write_file(repo, unusual, "working");
    write_file(repo, "untouched.txt", "keep this change");
    write_file(repo, "untracked.txt", "remove this file");
    let index_before = git_stdout(repo, &["write-tree"]);

    handler()
        .discard_files(&StageFilesRequest {
            repo_path: repo.to_str().unwrap().to_string(),
            files: [
                "partly-staged.txt",
                "deleted.txt",
                unusual,
                "untracked.txt",
                unusual,
            ]
            .iter()
            .map(|path| path.to_string())
            .collect(),
        })
        .expect("discard files");

    assert_eq!(read_file(repo, "partly-staged.txt"), "staged");
    assert_eq!(read_file(repo, "deleted.txt"), "original");
    assert_eq!(read_file(repo, unusual), "original");
    assert_eq!(read_file(repo, "untouched.txt"), "keep this change");
    assert!(!repo.join("untracked.txt").exists());
    assert_eq!(git_stdout(repo, &["write-tree"]), index_before);

    write_file(repo, "partly-staged.txt", "another edit");
    gix_handler()
        .discard_file(&file_request(&dir, "partly-staged.txt"))
        .expect("discard a single partially staged file");
    assert_eq!(read_file(repo, "partly-staged.txt"), "staged");
    assert_eq!(read_file(repo, "untouched.txt"), "keep this change");
    assert_eq!(git_stdout(repo, &["write-tree"]), index_before);
}

#[test]
fn gix_discard_files_restores_multiple_inspection_batches() {
    let dir = init_repo();
    let repo = dir.path();
    let files: Vec<_> = (0..500)
        .map(|i| format!("monthly-shipping-report-for-the-northern-harbour-{i}.txt"))
        .collect();
    for path in &files {
        write_file(repo, path, "original");
    }
    git(repo, &["add", "."]);
    git(repo, &["commit", "-qm", "add reports"]);
    for path in &files {
        write_file(repo, path, "changed");
    }
    GixGitHandler::new()
        .discard_files(&StageFilesRequest {
            repo_path: repo.to_str().unwrap().to_string(),
            files,
        })
        .expect("discard all batches");
    git(repo, &["diff", "--quiet"]);
}

#[test]
fn discard_files_restores_index_in_unborn_repository() {
    let dir = init_unborn_repo();
    write_file(dir.path(), "new-report.txt", "staged");
    git(dir.path(), &["add", "new-report.txt"]);
    write_file(dir.path(), "new-report.txt", "working");

    handler()
        .discard_files(&StageFilesRequest {
            repo_path: dir.path().to_str().unwrap().to_string(),
            files: vec!["new-report.txt".to_string()],
        })
        .expect("discard files in unborn repository");

    assert_eq!(read_file(dir.path(), "new-report.txt"), "staged");
    assert_eq!(
        git_stdout(dir.path(), &["show", ":new-report.txt"]),
        "staged"
    );
}

#[test]
fn discard_files_rejects_mixed_directory_before_modifying_selection() {
    let dir = init_repo();
    let repo = dir.path();
    fs::create_dir(repo.join("reports")).expect("create directory");
    write_file(repo, "reports/tracked.txt", "original");
    write_file(repo, "selected.txt", "original");
    git(repo, &["add", "."]);
    git(repo, &["commit", "-m", "add reports"]);
    write_file(repo, "reports/tracked.txt", "working");
    write_file(repo, "reports/untracked.txt", "keep");
    write_file(repo, "selected.txt", "working");

    let result = handler().discard_files(&StageFilesRequest {
        repo_path: repo.to_str().unwrap().to_string(),
        files: vec!["selected.txt".to_string(), "reports".to_string()],
    });

    assert!(result.is_err());
    assert_eq!(read_file(repo, "selected.txt"), "working");
    assert_eq!(read_file(repo, "reports/tracked.txt"), "working");
    assert_eq!(read_file(repo, "reports/untracked.txt"), "keep");
}

#[test]
fn discard_files_removes_explicit_untracked_and_ignored_directories() {
    let dir = init_repo();
    let repo = dir.path();
    write_file(repo, ".gitignore", "generated/\n");
    git(repo, &["add", ".gitignore"]);
    git(repo, &["commit", "-m", "ignore generated reports"]);
    for path in ["generated", "untracked"] {
        fs::create_dir(repo.join(path)).expect("create directory");
        write_file(repo, &format!("{path}/report.txt"), "remove");
    }
    handler()
        .discard_files(&StageFilesRequest {
            repo_path: repo.to_str().unwrap().to_string(),
            files: vec!["generated".to_string(), "untracked".to_string()],
        })
        .expect("discard directories");
    assert!(!repo.join("generated").exists());
    assert!(!repo.join("untracked").exists());
}

#[test]
fn discard_files_restores_tracked_directory() {
    let dir = init_repo();
    let repo = dir.path();
    fs::create_dir(repo.join("reports")).expect("create directory");
    write_file(repo, "reports/one.txt", "one");
    write_file(repo, "reports/two.txt", "two");
    git(repo, &["add", "."]);
    git(repo, &["commit", "-m", "add reports"]);
    write_file(repo, "reports/one.txt", "changed");
    fs::remove_file(repo.join("reports/two.txt")).expect("delete report");
    handler()
        .discard_files(&StageFilesRequest {
            repo_path: repo.to_str().unwrap().to_string(),
            files: vec!["reports".to_string()],
        })
        .expect("discard tracked directory");
    assert_eq!(read_file(repo, "reports/one.txt"), "one");
    assert_eq!(read_file(repo, "reports/two.txt"), "two");
}

#[cfg(unix)]
#[test]
fn discard_files_removes_untracked_symlink_without_following_it() {
    use std::os::unix::fs::symlink;
    let dir = init_repo();
    let outside = TempDir::new().expect("create outside directory");
    write_file(outside.path(), "keep.txt", "keep");
    symlink(outside.path(), dir.path().join("outside")).expect("create symlink");
    handler()
        .discard_files(&StageFilesRequest {
            repo_path: dir.path().to_str().unwrap().to_string(),
            files: vec!["outside".to_string()],
        })
        .expect("discard symlink");
    assert!(!dir.path().join("outside").exists());
    assert_eq!(read_file(outside.path(), "keep.txt"), "keep");
}

#[test]
fn discard_files_rejects_unsafe_path_before_modifying_selection() {
    let dir = init_repo();
    write_file(dir.path(), "selected.txt", "keep");
    for path in ["../outside", ".git/config", "", "/absolute/path"] {
        let result = handler().discard_files(&StageFilesRequest {
            repo_path: dir.path().to_str().unwrap().to_string(),
            files: vec!["selected.txt".to_string(), path.to_string()],
        });
        assert!(result.is_err(), "accepted unsafe path {path:?}");
        assert_eq!(read_file(dir.path(), "selected.txt"), "keep");
    }
}

#[test]
fn discard_files_rejects_submodule_before_modifying_selection() {
    let (dir, _submodule) = repo_with_submodule();
    write_file(dir.path(), "selected.txt", "untracked");
    let result = handler().discard_files(&StageFilesRequest {
        repo_path: dir.path().to_str().unwrap().to_string(),
        files: vec!["selected.txt".to_string(), "deps/lib".to_string()],
    });
    assert!(result.is_err());
    assert!(dir.path().join("selected.txt").exists());
    assert!(dir.path().join("deps/lib/lib.txt").exists());
}

#[cfg(unix)]
#[test]
fn discard_files_rejects_symlink_parent_escape() {
    use std::os::unix::fs::symlink;
    let dir = init_repo();
    let outside = TempDir::new().expect("create outside directory");
    write_file(outside.path(), "keep.txt", "keep");
    symlink(outside.path(), dir.path().join("outside")).expect("create symlink");
    let result = handler().discard_files(&StageFilesRequest {
        repo_path: dir.path().to_str().unwrap().to_string(),
        files: vec!["outside/keep.txt".to_string()],
    });
    assert!(result.is_err());
    assert_eq!(read_file(outside.path(), "keep.txt"), "keep");
}

#[test]
fn stage_files_moves_file_to_staged() {
    let dir = init_repo();
    write_file(dir.path(), "a.txt", "hello");
    handler()
        .stage_files(&StageFilesRequest {
            repo_path: dir.path().to_str().unwrap().to_string(),
            files: vec!["a.txt".to_string()],
        })
        .expect("stage_files");
    let status = handler()
        .get_repo_status(&repo_request(&dir))
        .expect("get_repo_status");
    assert!(status.staged_files.iter().any(|f| f.path == "a.txt"));
    assert!(status.unversioned_files.is_empty());
}

#[test]
fn stage_files_handles_large_selection_with_spaces() {
    let dir = init_repo();
    fs::create_dir_all(dir.path().join("bulk files")).expect("create bulk directory");

    let mut files = vec!["bulk files/root note.txt".to_string()];
    write_file(dir.path(), &files[0], "root");
    for index in 0..200 {
        let path = format!("bulk files/file {index}.txt");
        write_file(dir.path(), &path, "content");
        files.push(path);
    }

    handler()
        .stage_files(&StageFilesRequest {
            repo_path: dir.path().to_str().unwrap().to_string(),
            files: files.clone(),
        })
        .expect("stage_files");

    let staged = git_stdout(dir.path(), &["diff", "--cached", "--name-only"]);
    for path in files {
        assert!(staged.lines().any(|line| line == path), "missing {path}");
    }
}

#[test]
fn unstage_file_in_initial_commit_keeps_worktree_file() {
    let dir = init_unborn_repo();
    write_file(dir.path(), "PLAN.md", "draft v1");
    git(dir.path(), &["add", "PLAN.md"]);
    write_file(dir.path(), "PLAN.md", "draft v2");

    handler()
        .unstage_file(&file_request(&dir, "PLAN.md"))
        .expect("unstage_file");

    assert_eq!(
        fs::read_to_string(dir.path().join("PLAN.md")).expect("read PLAN.md"),
        "draft v2"
    );
    assert_eq!(
        git_stdout(dir.path(), &["diff", "--cached", "--name-only"]),
        ""
    );
    assert_eq!(
        git_stdout(dir.path(), &["status", "--porcelain"]),
        "?? PLAN.md"
    );
}

#[test]
fn unstage_files_preserves_unselected_staged_files() {
    let dir = init_repo();
    write_file(dir.path(), "first.txt", "first");
    write_file(dir.path(), "second.txt", "second");
    write_file(dir.path(), "retained.txt", "retained");
    git(dir.path(), &["add", "."]);

    handler()
        .unstage_files(&StageFilesRequest {
            repo_path: dir.path().to_str().unwrap().to_string(),
            files: vec!["first.txt".to_string(), "second.txt".to_string()],
        })
        .expect("unstage_files");

    assert_eq!(
        git_stdout(dir.path(), &["diff", "--cached", "--name-only"]),
        "retained.txt"
    );
    assert!(dir.path().join("first.txt").exists());
    assert!(dir.path().join("second.txt").exists());
}

#[test]
fn unstage_files_treats_pathspec_metacharacters_as_literal_paths() {
    let dir = init_repo();
    write_file(dir.path(), "record[1].txt", "literal");
    write_file(dir.path(), "record1.txt", "matched by glob");
    git(dir.path(), &["add", "-A"]);

    handler()
        .unstage_files(&StageFilesRequest {
            repo_path: dir.path().to_str().unwrap().to_string(),
            files: vec!["record[1].txt".to_string()],
        })
        .expect("unstage_files");

    assert_eq!(
        git_stdout(dir.path(), &["diff", "--cached", "--name-only"]),
        "record1.txt"
    );
    assert!(dir.path().join("record[1].txt").exists());
}

#[cfg(not(windows))]
#[test]
fn unstage_files_preserves_whitespace_in_paths() {
    let dir = init_repo();
    write_file(dir.path(), " document.txt ", "whitespace");
    write_file(dir.path(), "document.txt", "without whitespace");
    git(dir.path(), &["add", "-A"]);

    handler()
        .unstage_files(&StageFilesRequest {
            repo_path: dir.path().to_str().unwrap().to_string(),
            files: vec![" document.txt ".to_string()],
        })
        .expect("unstage_files");

    let output = Command::new("git")
        .args(["diff", "--cached", "--name-only", "-z"])
        .current_dir(dir.path())
        .output()
        .expect("list staged files");
    assert!(output.status.success());
    assert_eq!(output.stdout, b"document.txt\0");
}

#[test]
fn unstage_files_in_initial_commit_keeps_worktree_files() {
    let dir = init_unborn_repo();
    write_file(dir.path(), "PLAN.md", "plan");
    write_file(dir.path(), "notes.txt", "notes");
    write_file(dir.path(), "retained.txt", "retained");
    git(dir.path(), &["add", "."]);

    handler()
        .unstage_files(&StageFilesRequest {
            repo_path: dir.path().to_str().unwrap().to_string(),
            files: vec!["PLAN.md".to_string(), "notes.txt".to_string()],
        })
        .expect("unstage_files");

    assert_eq!(
        git_stdout(dir.path(), &["diff", "--cached", "--name-only"]),
        "retained.txt"
    );
    assert_eq!(read_file(dir.path(), "PLAN.md"), "plan");
    assert_eq!(read_file(dir.path(), "notes.txt"), "notes");
}

#[test]
fn unstage_files_rejects_empty_paths() {
    let dir = init_repo();
    let result = handler().unstage_files(&StageFilesRequest {
        repo_path: dir.path().to_str().unwrap().to_string(),
        files: vec!["".to_string()],
    });

    assert!(result.is_err());
}

#[test]
fn unstage_files_rejects_nul_paths() {
    let dir = init_repo();
    let result = handler().unstage_files(&StageFilesRequest {
        repo_path: dir.path().to_str().unwrap().to_string(),
        files: vec!["file\0name.txt".to_string()],
    });

    assert!(result.is_err());
}

#[test]
fn unstage_all_in_initial_commit_keeps_worktree_files() {
    let dir = init_unborn_repo();
    fs::create_dir_all(dir.path().join("notes")).expect("create notes dir");
    write_file(dir.path(), "PLAN.md", "plan");
    write_file(dir.path(), "notes/todo.txt", "todo v1");
    git(dir.path(), &["add", "."]);
    write_file(dir.path(), "notes/todo.txt", "todo v2");

    handler()
        .unstage_all(&repo_request(&dir))
        .expect("unstage_all");

    assert!(dir.path().join("PLAN.md").exists());
    assert_eq!(
        fs::read_to_string(dir.path().join("notes/todo.txt")).expect("read todo"),
        "todo v2"
    );
    assert_eq!(
        git_stdout(dir.path(), &["diff", "--cached", "--name-only"]),
        ""
    );
    assert_eq!(
        git_stdout(dir.path(), &["status", "--porcelain"]),
        "?? PLAN.md\n?? notes/"
    );
}

#[test]
fn unstage_file_in_repo_with_head_keeps_change_unstaged() {
    let dir = init_repo();
    write_file(dir.path(), "tracked.txt", "v1");
    git(dir.path(), &["add", "tracked.txt"]);
    git(dir.path(), &["commit", "-m", "add tracked file"]);
    write_file(dir.path(), "tracked.txt", "v2");
    git(dir.path(), &["add", "tracked.txt"]);

    handler()
        .unstage_file(&file_request(&dir, "tracked.txt"))
        .expect("unstage_file");

    assert_eq!(
        git_stdout(dir.path(), &["diff", "--cached", "--name-only"]),
        ""
    );
    assert_eq!(
        git_stdout(dir.path(), &["diff", "--name-only"]),
        "tracked.txt"
    );
}

#[test]
fn hard_reset_to_head_discards_tracked_changes_and_keeps_untracked_files() {
    let dir = init_repo();
    write_file(dir.path(), "tracked.txt", "v1");
    git(dir.path(), &["add", "tracked.txt"]);
    git(dir.path(), &["commit", "-m", "add tracked file"]);
    write_file(dir.path(), "tracked.txt", "v2");
    git(dir.path(), &["add", "tracked.txt"]);
    write_file(dir.path(), "untracked.txt", "new");

    let result = handler()
        .reset(&ResetRequest {
            repo_path: dir.path().to_str().unwrap().to_string(),
            target: "HEAD".to_string(),
            mode: ResetMode::Hard,
        })
        .expect("hard reset");

    assert_eq!(result.message, "Reset (hard) to HEAD");
    assert_eq!(read_file(dir.path(), "tracked.txt"), "v1");
    assert_eq!(read_file(dir.path(), "untracked.txt"), "new");
    assert_eq!(
        git_stdout(dir.path(), &["status", "--porcelain"]),
        "?? untracked.txt"
    );
}

#[test]
fn status_detects_clean_submodule() {
    let (parent, _submodule) = repo_with_submodule();
    let statuses = [
        handler()
            .get_repo_status(&repo_request(&parent))
            .expect("CLI get_repo_status"),
        gix_handler()
            .get_repo_status(&repo_request(&parent))
            .expect("gix get_repo_status"),
    ];

    for status in statuses {
        assert_eq!(status.submodules.len(), 1);
        let submodule = &status.submodules[0];
        assert_eq!(submodule.path, "deps/lib");
        assert_eq!(submodule.state, SubmoduleState::Clean);
        assert!(submodule.initialised);
        assert!(!submodule.dirty);
        assert!(!submodule.out_of_sync);
        assert!(submodule.expected_commit.is_some());
        assert_eq!(submodule.expected_commit, submodule.checked_out_commit);
    }
}

#[test]
fn status_detects_uninitialised_submodule() {
    let (parent, _submodule) = repo_with_submodule();
    git(
        parent.path(),
        &["submodule", "deinit", "-f", "--", "deps/lib"],
    );

    for status in [
        handler()
            .get_repo_status(&repo_request(&parent))
            .expect("CLI get_repo_status"),
        gix_handler()
            .get_repo_status(&repo_request(&parent))
            .expect("gix get_repo_status"),
    ] {
        let submodule = &status.submodules[0];
        assert_eq!(submodule.state, SubmoduleState::Uninitialised);
        assert!(!submodule.initialised);
        assert!(submodule.checked_out_commit.is_none());
        assert!(!submodule.unstaged_gitlink);
        assert!(!submodule.staged_gitlink);
        assert!(status
            .changed_files
            .iter()
            .all(|file| file.path != "deps/lib"));
        assert!(status
            .staged_files
            .iter()
            .all(|file| file.path != "deps/lib"));
    }
}

#[test]
fn status_detects_dirty_submodule_without_normal_file_entry() {
    let (parent, _submodule) = repo_with_submodule();
    let submodule_path = parent.path().join("deps/lib");
    let (submodule_index, index_before) = make_index_entry_stale(&submodule_path, "lib.txt");
    write_file(&submodule_path, "field-notes.txt", "dirty");

    let statuses = [
        handler()
            .get_repo_status(&repo_request(&parent))
            .expect("CLI get_repo_status"),
        gix_handler()
            .get_repo_status(&repo_request(&parent))
            .expect("gix get_repo_status"),
    ];

    for status in statuses {
        let submodule = &status.submodules[0];
        assert_eq!(submodule.state, SubmoduleState::Dirty);
        assert!(submodule.dirty);
        assert!(
            status
                .changed_files
                .iter()
                .all(|file| file.path != "deps/lib")
        );
        assert!(
            status
                .staged_files
                .iter()
                .all(|file| file.path != "deps/lib")
        );
        assert!(
            status
                .unversioned_files
                .iter()
                .all(|path| path != "deps/lib")
        );
    }

    assert_eq!(
        fs::read(&submodule_index).expect("read submodule index after status"),
        index_before
    );
    assert!(!submodule_index.with_file_name("index.lock").exists());
}

#[test]
fn status_detects_out_of_sync_submodule() {
    let (parent, _submodule) = repo_with_submodule();
    let submodule_path = parent.path().join("deps/lib");
    git(
        &submodule_path,
        &["config", "user.email", "test@gitmun.test"],
    );
    git(&submodule_path, &["config", "user.name", "Gitmun Test"]);
    git(&submodule_path, &["config", "commit.gpgsign", "false"]);
    write_file(&submodule_path, "lib.txt", "v2");
    git(&submodule_path, &["add", "lib.txt"]);
    git(&submodule_path, &["commit", "-m", "advance submodule"]);

    let statuses = [
        handler()
            .get_repo_status(&repo_request(&parent))
            .expect("CLI get_repo_status"),
        gix_handler()
            .get_repo_status(&repo_request(&parent))
            .expect("gix get_repo_status"),
    ];

    for status in statuses {
        let submodule = &status.submodules[0];
        assert_eq!(submodule.state, SubmoduleState::OutOfSync);
        assert!(submodule.out_of_sync);
        assert!(!submodule.dirty);
        assert_ne!(submodule.expected_commit, submodule.checked_out_commit);
        assert!(status
            .changed_files
            .iter()
            .any(|file| file.path == "deps/lib" && file.kind == FileEntryKind::Submodule));
        assert!(status.submodules[0].unstaged_gitlink);
        assert!(!status.submodules[0].staged_gitlink);
    }
}

#[test]
fn gix_status_detects_staged_submodule_change() {
    let (parent, _submodule) = repo_with_submodule();
    let submodule_path = parent.path().join("deps/lib");
    write_file(&submodule_path, "lib.txt", "staged");
    git(&submodule_path, &["add", "lib.txt"]);

    let status = gix_handler()
        .get_repo_status(&repo_request(&parent))
        .expect("gix get_repo_status");

    assert_eq!(status.submodules[0].state, SubmoduleState::Dirty);
    assert!(status.submodules[0].dirty);
}

#[test]
fn status_detects_untracked_submodule_change() {
    let (parent, _submodule) = repo_with_submodule();
    write_file(
        &parent.path().join("deps/lib"),
        "local-notes.txt",
        "untracked",
    );

    for status in [
        handler().get_repo_status(&repo_request(&parent)).unwrap(),
        gix_handler()
            .get_repo_status(&repo_request(&parent))
            .unwrap(),
    ] {
        assert_eq!(status.submodules[0].state, SubmoduleState::Dirty);
        assert!(status.submodules[0].dirty);
    }
}

#[test]
fn submodule_status_preserves_tracking_and_detached_heads_with_unusual_paths() {
    let parent = init_unborn_repo();
    let source = init_submodule_source();
    let path = "deps/field notes [é]";
    git(
        parent.path(),
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            source.path().to_str().unwrap(),
            path,
        ],
    );
    for detached in [false, true] {
        if detached {
            git(&parent.path().join(path), &["switch", "--detach"]);
        }
        for status in [
            handler().get_repo_status(&repo_request(&parent)).unwrap(),
            gix_handler()
                .get_repo_status(&repo_request(&parent))
                .unwrap(),
        ] {
            assert_eq!(status.submodules.len(), 1);
            let module = &status.submodules[0];
            assert_eq!(module.path, path);
            assert!(module.staged_gitlink);
            assert_eq!(module.parent_head_commit, None);
            assert_eq!(
                module.current_branch.as_deref(),
                (!detached).then_some("main")
            );
            assert_eq!(
                module.upstream_branch.as_deref(),
                (!detached).then_some("origin/main")
            );
            assert_eq!(module.expected_commit, module.checked_out_commit);
        }
    }
}

#[test]
fn submodule_status_reads_linked_worktree_index() {
    let (parent, _source) = repo_with_submodule();
    let worktrees = TempDir::new().unwrap();
    let linked = worktrees.path().join("linked");
    git(
        parent.path(),
        &["worktree", "add", "--detach", linked.to_str().unwrap()],
    );
    let request = RepoRequest {
        repo_path: linked.to_str().unwrap().to_string(),
    };
    for status in [
        handler().get_repo_status(&request).unwrap(),
        gix_handler().get_repo_status(&request).unwrap(),
    ] {
        assert_eq!(status.submodules.len(), 1);
        let module = &status.submodules[0];
        assert_eq!(module.state, SubmoduleState::Uninitialised);
        assert_eq!(module.expected_commit, module.parent_head_commit);
        assert!(!module.initialised);
    }
}

#[test]
fn submodule_status_keeps_conflicts_known_only_to_the_index() {
    use std::io::Write;
    use std::process::Stdio;

    let parent = init_repo();
    let head = git_stdout(parent.path(), &["rev-parse", "HEAD"]);
    let mut command = Command::new("git")
        .current_dir(parent.path())
        .args(["update-index", "--index-info"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(command.stdin.take().unwrap(), "160000 {head} 2\tdeps/lib").unwrap();
    assert!(command.wait().unwrap().success());
    for status in [
        handler().get_repo_status(&repo_request(&parent)).unwrap(),
        gix_handler()
            .get_repo_status(&repo_request(&parent))
            .unwrap(),
    ] {
        assert_eq!(status.submodules[0].state, SubmoduleState::Conflict);
        assert_eq!(status.submodules[0].path, "deps/lib");
        assert!(
            status
                .conflicted_files
                .iter()
                .any(|file| file.path == "deps/lib")
        );
    }
}

#[test]
fn status_detects_sync_required_submodule() {
    let (parent, _submodule) = repo_with_submodule();
    git(
        parent.path(),
        &[
            "config",
            "--file",
            ".gitmodules",
            "submodule.deps/lib.url",
            "https://example.invalid/changed.git",
        ],
    );

    let status = handler()
        .get_repo_status(&repo_request(&parent))
        .expect("get_repo_status");

    let submodule = &status.submodules[0];
    assert_eq!(submodule.state, SubmoduleState::SyncRequired);
    assert!(submodule.sync_required);
    assert_ne!(submodule.configured_url, submodule.local_url);
}

#[test]
fn submodule_init_initialises_deinitialised_submodule() {
    let (parent, _submodule) = repo_with_submodule();
    git(
        parent.path(),
        &["submodule", "deinit", "-f", "--", "deps/lib"],
    );
    git(parent.path(), &["config", "protocol.file.allow", "always"]);

    handler()
        .submodule_init(&submodule_action_request(&parent, "deps/lib"))
        .expect("submodule_init");

    let status = handler()
        .get_repo_status(&repo_request(&parent))
        .expect("get_repo_status");
    assert_eq!(status.submodules[0].state, SubmoduleState::Clean);
    assert!(status.submodules[0].initialised);
}

#[test]
fn submodule_sync_clears_url_mismatch() {
    let (parent, _submodule) = repo_with_submodule();
    git(
        parent.path(),
        &[
            "config",
            "--file",
            ".gitmodules",
            "submodule.deps/lib.url",
            "https://example.invalid/changed.git",
        ],
    );

    handler()
        .submodule_sync(&submodule_action_request(&parent, "deps/lib"))
        .expect("submodule_sync");

    let status = handler()
        .get_repo_status(&repo_request(&parent))
        .expect("get_repo_status");
    assert!(!status.submodules[0].sync_required);
    assert_eq!(
        status.submodules[0].configured_url,
        status.submodules[0].local_url
    );
}

#[test]
fn submodule_action_rejects_unknown_path() {
    let (parent, _submodule) = repo_with_submodule();
    let error = handler()
        .submodule_update(&submodule_action_request(&parent, "../outside"))
        .expect_err("unknown submodule path should fail");

    assert!(error.to_string().contains("Invalid submodule path"));
}

#[test]
fn submodule_pull_rejects_dirty_submodule() {
    let (parent, _submodule) = repo_with_submodule();
    write_file(&parent.path().join("deps/lib"), "lib.txt", "dirty");

    let error = handler()
        .submodule_pull(&submodule_action_request(&parent, "deps/lib"))
        .expect_err("dirty submodule pull should fail");

    assert!(error.to_string().contains("local changes"));
}

#[test]
fn submodule_pull_keeps_ignored_files() {
    let (parent, source) = repo_with_submodule();
    let submodule = parent.path().join("deps/lib");
    git(&submodule, &["switch", "-C", "main", "--track", "origin/main"]);
    ignore_locally(&submodule, ".env");
    commit_env(source.path());
    let request = submodule_action_request(&parent, "deps/lib");

    assert_env_kept(&submodule, handler().submodule_pull(&request));

    fs::remove_file(submodule.join(".env")).expect("move .env aside");
    handler()
        .submodule_pull(&request)
        .expect("pull without a collision");
}

fn ignore_locally(repo: &Path, name: &str) {
    let exclude = git_stdout(repo, &["rev-parse", "--git-path", "info/exclude"]);
    fs::write(repo.join(exclude.trim()), format!("{name}\n")).expect("ignore file");
    write_file(repo, name, "local only");
}

fn commit_env(repo: &Path) -> String {
    write_file(repo, ".env", "tracked");
    git(repo, &["add", "-f", ".env"]);
    git(repo, &["commit", "-m", "track"]);
    head_hash(repo)
}

fn record_submodule(parent: &Path, commit: &str) {
    let entry = format!("160000,{commit},deps/lib");
    git(parent, &["update-index", "--cacheinfo", &entry]);
}

fn assert_env_kept<T: std::fmt::Debug>(submodule: &Path, result: Result<T, impl ToString>) {
    let content = fs::read_to_string(submodule.join(".env")).expect("read .env");
    assert_eq!(content, "local only");
    let error = result.err().expect("ignored file should stop the update");
    assert!(error.to_string().contains("SUBMODULE_COLLISION"));
}

#[test]
fn submodule_update_keeps_ignored_files() {
    let (parent, source) = repo_with_submodule();
    let submodule = parent.path().join("deps/lib");
    ignore_locally(&submodule, ".env");
    record_submodule(parent.path(), &commit_env(source.path()));
    let request = submodule_action_request(&parent, "deps/lib");

    assert_env_kept(&submodule, handler().submodule_update(&request));

    fs::remove_file(submodule.join(".env")).expect("move .env aside");
    handler()
        .submodule_update(&request)
        .expect("update without a collision");
    assert_eq!(head_hash(&submodule), head_hash(source.path()));
}

#[test]
fn recursive_submodule_updates_keep_ignored_files() {
    let nested = init_submodule_source();
    let (parent, child) = repo_with_submodule();
    let nested_url = nested.path().to_str().unwrap();
    let allow = "protocol.file.allow=always";
    git(child.path(), &["-c", allow, "submodule", "add", nested_url, "nested/lib"]);
    git(child.path(), &["commit", "-m", "add nested"]);
    record_submodule(parent.path(), &head_hash(child.path()));
    let mut request = submodule_action_request(&parent, "deps/lib");
    request.recursive = true;
    handler().submodule_update(&request).expect("check out nested submodule");
    let nested_checkout = parent.path().join("deps/lib/nested/lib");
    let before = head_hash(&parent.path().join("deps/lib"));
    ignore_locally(&nested_checkout, ".env");
    commit_env(nested.path());
    git(&child.path().join("nested/lib"), &["-c", allow, "pull"]);
    git(child.path(), &["commit", "-am", "update nested"]);

    let preview = handler().submodule_prepare_update(&request).expect("prepare update");
    let apply = apply_request(&preview, true);
    assert_env_kept(&nested_checkout, handler().submodule_apply_update(&apply));
    record_submodule(parent.path(), &head_hash(child.path()));
    assert_env_kept(&nested_checkout, handler().submodule_update(&request));
    assert_eq!(head_hash(&parent.path().join("deps/lib")), before);

    fs::remove_file(nested_checkout.join(".env")).expect("move .env aside");
    handler()
        .submodule_update(&request)
        .expect("update without a collision");
    assert_eq!(head_hash(&nested_checkout), head_hash(nested.path()));
}

#[test]
fn submodule_gitlink_can_be_staged_committed_and_unstaged() {
    let (parent, _submodule) = repo_with_submodule();
    let advanced = advance_submodule(parent.path(), "v2");
    let before = handler()
        .get_repo_status(&repo_request(&parent))
        .expect("status before stage");
    assert!(before.submodules[0].unstaged_gitlink);
    assert!(!before.submodules[0].staged_gitlink);
    assert!(before
        .changed_files
        .iter()
        .any(|file| file.path == "deps/lib" && file.kind == FileEntryKind::Submodule));

    handler()
        .stage_files(&StageFilesRequest {
            repo_path: parent.path().to_str().unwrap().to_string(),
            files: vec!["deps/lib".to_string()],
        })
        .expect("stage gitlink");
    let staged = handler()
        .get_repo_status(&repo_request(&parent))
        .expect("status after stage");
    assert!(staged.submodules[0].staged_gitlink);
    assert!(!staged.submodules[0].unstaged_gitlink);
    assert_eq!(staged.submodules[0].expected_commit.as_deref(), Some(advanced.as_str()));
    assert!(staged
        .staged_files
        .iter()
        .any(|file| file.path == "deps/lib" && file.kind == FileEntryKind::Submodule));
    assert!(staged.changed_files.iter().all(|file| file.path != "deps/lib"));

    write_file(&parent.path().join("deps/lib"), "local-only.txt", "dirty");
    let dirty_staged = handler()
        .get_repo_status(&repo_request(&parent))
        .expect("status with internal dirt");
    assert!(dirty_staged.submodules[0].dirty);
    assert!(dirty_staged.submodules[0].staged_gitlink);
    assert!(dirty_staged
        .changed_files
        .iter()
        .all(|file| file.path != "deps/lib" && file.path != "deps/lib/local-only.txt"));
    assert!(dirty_staged
        .staged_files
        .iter()
        .all(|file| file.path != "deps/lib/local-only.txt"));

    handler()
        .unstage_files(&StageFilesRequest {
            repo_path: parent.path().to_str().unwrap().to_string(),
            files: vec!["deps/lib".to_string()],
        })
        .expect("unstage gitlink");
    let unstaged = handler()
        .get_repo_status(&repo_request(&parent))
        .expect("status after unstage");
    assert!(unstaged.submodules[0].unstaged_gitlink);
    assert!(!unstaged.submodules[0].staged_gitlink);

    handler()
        .stage_all(&repo_request(&parent))
        .expect("stage all");
    let bulk = handler()
        .get_repo_status(&repo_request(&parent))
        .expect("status after stage all");
    assert!(bulk.submodules[0].staged_gitlink);
    assert!(bulk
        .staged_files
        .iter()
        .all(|file| file.path != "deps/lib/local-only.txt"));

    handler()
        .commit_changes(&CommitRequest {
            repo_path: parent.path().to_str().unwrap().to_string(),
            message: "advance submodule".to_string(),
            amend: None,
            skip_hooks: false,
        })
        .expect("commit gitlink");
    let committed = handler()
        .get_repo_status(&repo_request(&parent))
        .expect("status after commit");
    assert!(!committed.submodules[0].staged_gitlink);
    assert!(!committed.submodules[0].unstaged_gitlink);
    assert!(committed.submodules[0].dirty);
    assert!(committed.changed_files.iter().all(|file| file.path != "deps/lib"));
    assert!(committed.staged_files.is_empty());
}

#[test]
fn staged_gitlink_remains_staged_when_submodule_advances_again() {
    let (parent, _submodule) = repo_with_submodule();
    advance_submodule(parent.path(), "staged");
    git(parent.path(), &["add", "deps/lib"]);
    let advanced_again = advance_submodule(parent.path(), "advanced again");
    let status = handler()
        .get_repo_status(&repo_request(&parent))
        .expect("status");
    assert!(status.submodules[0].staged_gitlink);
    assert!(status.submodules[0].unstaged_gitlink);
    assert_ne!(
        status.submodules[0].expected_commit.as_deref(),
        Some(advanced_again.as_str())
    );
    assert_eq!(
        status.submodules[0].checked_out_commit.as_deref(),
        Some(advanced_again.as_str())
    );
}

#[test]
fn cli_and_gix_keep_gitlink_status_in_parity() {
    let (parent, _submodule) = repo_with_submodule();

    let assert_parity = |context: &str| {
        let cli_status = handler()
            .get_repo_status(&repo_request(&parent))
            .expect("CLI status");
        let gix_status = gix_handler()
            .get_repo_status(&repo_request(&parent))
            .expect("gix status");
        let cli_submodule = cli_status
            .submodules
            .iter()
            .find(|submodule| submodule.path == "deps/lib")
            .expect("CLI submodule");
        let gix_submodule = gix_status
            .submodules
            .iter()
            .find(|submodule| submodule.path == "deps/lib")
            .expect("gix submodule");

        assert_eq!(
            (
                cli_submodule.staged_gitlink,
                cli_submodule.unstaged_gitlink,
                cli_submodule.dirty,
                cli_submodule.expected_commit.as_deref(),
                cli_submodule.checked_out_commit.as_deref(),
            ),
            (
                gix_submodule.staged_gitlink,
                gix_submodule.unstaged_gitlink,
                gix_submodule.dirty,
                gix_submodule.expected_commit.as_deref(),
                gix_submodule.checked_out_commit.as_deref(),
            ),
            "{context}"
        );
        assert_eq!(
            cli_status
                .staged_files
                .iter()
                .any(|file| file.path == "deps/lib" && file.kind == FileEntryKind::Submodule),
            gix_status
                .staged_files
                .iter()
                .any(|file| file.path == "deps/lib" && file.kind == FileEntryKind::Submodule),
            "{context}"
        );
        assert_eq!(
            cli_status
                .changed_files
                .iter()
                .any(|file| file.path == "deps/lib" && file.kind == FileEntryKind::Submodule),
            gix_status
                .changed_files
                .iter()
                .any(|file| file.path == "deps/lib" && file.kind == FileEntryKind::Submodule),
            "{context}"
        );
    };

    assert_parity("clean");
    advance_submodule(parent.path(), "advanced");
    assert_parity("advanced");
    write_file(&parent.path().join("deps/lib"), "local-notes.txt", "dirty");
    assert_parity("advanced and internally dirty");
    fs::remove_file(parent.path().join("deps/lib/local-notes.txt")).expect("remove dirty file");
    git(parent.path(), &["add", "deps/lib"]);
    assert_parity("staged");
    advance_submodule(parent.path(), "advanced again");
    assert_parity("staged then advanced");
}

#[test]
fn conflicted_gitlinks_stay_in_conflict_workflow() {
    let (parent, _submodule) = repo_with_submodule();
    let initial_commit = git_stdout(&parent.path().join("deps/lib"), &["rev-parse", "HEAD"]);

    git(parent.path(), &["switch", "-c", "submodule-topic"]);
    advance_submodule(parent.path(), "topic commit");
    git(parent.path(), &["add", "deps/lib"]);
    git(parent.path(), &["commit", "-m", "advance topic submodule"]);

    git(parent.path(), &["switch", "main"]);
    git(
        &parent.path().join("deps/lib"),
        &["checkout", "--detach", initial_commit.as_str()],
    );
    advance_submodule(parent.path(), "main commit");
    git(parent.path(), &["add", "deps/lib"]);
    git(parent.path(), &["commit", "-m", "advance main submodule"]);

    let merge = Command::new("git")
        .args(["merge", "--no-edit", "submodule-topic"])
        .current_dir(parent.path())
        .output()
        .expect("merge conflicting gitlinks");
    assert_eq!(merge.status.code(), Some(1));

    for status in [
        handler()
            .get_repo_status(&repo_request(&parent))
            .expect("CLI status"),
        gix_handler()
            .get_repo_status(&repo_request(&parent))
            .expect("gix status"),
    ] {
        assert!(status
            .conflicted_files
            .iter()
            .any(|file| file.path == "deps/lib"));
        assert!(status
            .staged_files
            .iter()
            .all(|file| file.path != "deps/lib"));
        assert!(status
            .changed_files
            .iter()
            .all(|file| file.path != "deps/lib"));
    }
}

#[test]
fn conflicted_gitlinks_without_gitmodules_stay_in_conflict_workflow() {
    let (parent, _submodule) = repo_with_submodule();
    let initial_commit = git_stdout(&parent.path().join("deps/lib"), &["rev-parse", "HEAD"]);

    fs::write(parent.path().join(".gitmodules"), "").expect("remove submodule metadata");
    git(parent.path(), &["add", ".gitmodules"]);
    git(parent.path(), &["commit", "-m", "remove submodule metadata"]);

    git(parent.path(), &["switch", "-c", "submodule-topic"]);
    advance_submodule(parent.path(), "topic commit");
    git(parent.path(), &["add", "deps/lib"]);
    git(parent.path(), &["commit", "-m", "advance topic submodule"]);

    git(parent.path(), &["switch", "main"]);
    git(
        &parent.path().join("deps/lib"),
        &["checkout", "--detach", initial_commit.as_str()],
    );
    advance_submodule(parent.path(), "main commit");
    git(parent.path(), &["add", "deps/lib"]);
    git(parent.path(), &["commit", "-m", "advance main submodule"]);

    let merge = Command::new("git")
        .args(["merge", "--no-edit", "submodule-topic"])
        .current_dir(parent.path())
        .output()
        .expect("merge conflicting gitlinks");
    assert_eq!(merge.status.code(), Some(1));

    for status in [
        handler()
            .get_repo_status(&repo_request(&parent))
            .expect("CLI status"),
        gix_handler()
            .get_repo_status(&repo_request(&parent))
            .expect("gix status"),
    ] {
        assert!(status
            .conflicted_files
            .iter()
            .any(|file| file.path == "deps/lib"));
        assert!(status
            .staged_files
            .iter()
            .all(|file| file.path != "deps/lib"));
        assert!(status
            .changed_files
            .iter()
            .all(|file| file.path != "deps/lib"));
    }
}

#[test]
fn status_keeps_gitlinks_without_gitmodules() {
    let (parent, _submodule) = repo_with_submodule();
    let recorded = git_stdout(&parent.path().join("deps/lib"), &["rev-parse", "HEAD"]);
    git(
        parent.path(),
        &["update-index", "--force-remove", "deps/lib"],
    );
    git(
        parent.path(),
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{recorded},vendor/extra"),
        ],
    );
    fs::write(parent.path().join(".gitmodules"), "").expect("clear gitmodules");
    git(parent.path(), &["add", ".gitmodules"]);

    for status in [
        handler()
            .get_repo_status(&repo_request(&parent))
            .expect("CLI status"),
        gix_handler()
            .get_repo_status(&repo_request(&parent))
            .expect("gix status"),
    ] {
        assert!(status.submodules.iter().any(|submodule| submodule.path == "vendor/extra"));
        assert!(status.submodules.iter().any(|submodule| {
            submodule.path == "deps/lib" && submodule.staged_gitlink
        }));
        assert!(status.staged_files.iter().any(|file| {
            file.path == "vendor/extra" && file.kind == FileEntryKind::Submodule
        }));
        assert!(status.staged_files.iter().any(|file| {
            file.path == "deps/lib" && file.kind == FileEntryKind::Submodule
        }));
        assert!(status.unversioned_files.iter().all(|path| {
            !path.starts_with("deps/lib/") && !path.starts_with("vendor/extra/")
        }));
    }
}

#[test]
fn relative_submodule_url_is_not_sync_required_until_it_changes() {
    let (parent, _submodule) = repo_with_submodule();
    git(
        parent.path(),
        &[
            "remote",
            "add",
            "origin",
            "https://example.test/group/parent.git",
        ],
    );
    git(
        parent.path(),
        &[
            "config",
            "-f",
            ".gitmodules",
            "submodule.deps/lib.url",
            "../lib.git",
        ],
    );
    git(
        parent.path(),
        &[
            "config",
            "submodule.deps/lib.url",
            "https://example.test/group/lib.git",
        ],
    );

    let relative = handler()
        .get_repo_status(&repo_request(&parent))
        .expect("relative status");
    assert!(!relative.submodules[0].sync_required);

    git(
        parent.path(),
        &[
            "config",
            "-f",
            ".gitmodules",
            "submodule.deps/lib.url",
            "https://example.invalid/changed.git",
        ],
    );
    let changed = handler()
        .get_repo_status(&repo_request(&parent))
        .expect("changed status");
    assert!(changed.submodules[0].sync_required);

    git(
        parent.path(),
        &[
            "config",
            "-f",
            ".gitmodules",
            "submodule.deps/lib.url",
            "https://example.test/absolute.git",
        ],
    );
    git(
        parent.path(),
        &[
            "config",
            "submodule.deps/lib.url",
            "https://example.test/absolute.git",
        ],
    );
    let absolute = handler()
        .get_repo_status(&repo_request(&parent))
        .expect("absolute status");
    assert!(!absolute.submodules[0].sync_required);
}

#[test]
fn recorded_checkout_returns_to_index_commit_and_rejects_dirty_work() {
    let (parent, _submodule) = repo_with_submodule();
    let recorded = git_stdout(&parent.path().join("deps/lib"), &["rev-parse", "HEAD"]);
    advance_submodule(parent.path(), "moved");
    write_file(&parent.path().join("deps/lib"), "dirty.txt", "dirty");
    let dirty = handler()
        .submodule_update(&submodule_action_request(&parent, "deps/lib"))
        .expect_err("dirty checkout");
    assert!(dirty.to_string().contains("SUBMODULE_DIRTY"));
    assert_ne!(
        git_stdout(&parent.path().join("deps/lib"), &["rev-parse", "HEAD"]),
        recorded
    );

    fs::remove_file(parent.path().join("deps/lib/dirty.txt")).expect("remove dirty file");
    let updated = handler()
        .submodule_update(&submodule_action_request(&parent, "deps/lib"))
        .expect("checkout recorded");
    assert_eq!(
        git_stdout(&parent.path().join("deps/lib"), &["rev-parse", "HEAD"]),
        recorded
    );
    assert!(git_stdout(&parent.path().join("deps/lib"), &["branch", "--show-current"]).is_empty());
    assert_ne!(updated.message, "alreadyAtRecordedCommit");

    let again = handler()
        .submodule_update(&submodule_action_request(&parent, "deps/lib"))
        .expect("already recorded");
    assert_eq!(again.message, "alreadyAtRecordedCommit");
}

#[test]
fn remote_update_previews_without_mutation_and_rejects_stale_apply() {
    let (parent, source) = repo_with_submodule();
    configure_submodule_identity(source.path());
    write_file(source.path(), "lib.txt", "remote");
    git(source.path(), &["add", "lib.txt"]);
    git(source.path(), &["commit", "-m", "remote"]);
    let remote_commit = head_hash(source.path());
    let before = git_stdout(&parent.path().join("deps/lib"), &["rev-parse", "HEAD"]);
    let index_before = git_stdout(parent.path(), &["rev-parse", ":deps/lib"]);

    let preview = handler()
        .submodule_prepare_update(&submodule_action_request(&parent, "deps/lib"))
        .expect("prepare");
    assert_eq!(preview.target_commit, remote_commit);
    assert_eq!(preview.current_commit.as_deref(), Some(before.as_str()));
    assert_eq!(preview.index_commit.as_deref(), Some(index_before.as_str()));
    assert!(!preview.already_checked_out);
    assert_eq!(
        git_stdout(&parent.path().join("deps/lib"), &["rev-parse", "HEAD"]),
        before
    );
    assert_eq!(git_stdout(parent.path(), &["rev-parse", ":deps/lib"]), index_before);

    advance_submodule(parent.path(), "stale");
    let stale = handler()
        .submodule_apply_update(&apply_request(&preview, false))
        .expect_err("stale preview");
    assert!(stale.to_string().contains("SUBMODULE_STALE_PREVIEW"));

    let fresh = handler()
        .submodule_prepare_update(&submodule_action_request(&parent, "deps/lib"))
        .expect("fresh preview");
    write_file(&parent.path().join("deps/lib"), "blocked.txt", "blocked");
    let dirty = handler()
        .submodule_apply_update(&apply_request(&fresh, false))
        .expect_err("dirty apply");
    assert!(dirty.to_string().contains("SUBMODULE_DIRTY"));
    fs::remove_file(parent.path().join("deps/lib/blocked.txt")).expect("clear dirty file");

    let applied = handler()
        .submodule_apply_update(&apply_request(&fresh, false))
        .expect("apply");
    assert_ne!(applied.message, "alreadyAtRemoteCommit");
    assert_eq!(
        git_stdout(&parent.path().join("deps/lib"), &["rev-parse", "HEAD"]),
        fresh.target_commit
    );
    assert_eq!(git_stdout(parent.path(), &["rev-parse", ":deps/lib"]), index_before);
    let after = handler()
        .get_repo_status(&repo_request(&parent))
        .expect("status after apply");
    assert!(after.submodules[0].unstaged_gitlink);
    assert!(!after.submodules[0].staged_gitlink);
}

#[test]
fn remote_update_resolves_configured_local_and_default_branches() {
    let (parent, source) = repo_with_submodule();
    git(source.path(), &["branch", "configured"]);
    git(source.path(), &["branch", "override"]);
    let request = submodule_action_request(&parent, "deps/lib");

    git(
        &parent.path().join("deps/lib"),
        &["remote", "add", "aaa", "/definitely-missing-gitmun-remote"],
    );
    let tracking_remote = handler()
        .submodule_prepare_update(&request)
        .expect("tracking remote preview");
    assert_eq!(tracking_remote.remote, "origin");

    git(
        parent.path(),
        &[
            "config",
            "-f",
            ".gitmodules",
            "submodule.deps/lib.branch",
            "configured",
        ],
    );
    let configured = handler()
        .submodule_prepare_update(&request)
        .expect("configured branch preview");
    assert_eq!(configured.branch, "configured");

    git(
        parent.path(),
        &["config", "submodule.deps/lib.branch", "override"],
    );
    let overridden = handler()
        .submodule_prepare_update(&request)
        .expect("local override preview");
    assert_eq!(overridden.branch, "override");

    let stale = handler()
        .submodule_apply_update(&apply_request(&configured, false))
        .expect_err("configuration change must stale the preview");
    assert!(stale.to_string().contains("SUBMODULE_STALE_PREVIEW"));

    git(parent.path(), &["config", "submodule.deps/lib.branch", "."]);
    let matching_parent = handler()
        .submodule_prepare_update(&request)
        .expect("branch equals parent preview");
    assert_eq!(matching_parent.branch, "main");

    git(
        parent.path(),
        &["config", "--unset", "submodule.deps/lib.branch"],
    );
    git(
        parent.path(),
        &[
            "config",
            "-f",
            ".gitmodules",
            "--unset",
            "submodule.deps/lib.branch",
        ],
    );
    let default_branch = handler()
        .submodule_prepare_update(&request)
        .expect("default branch preview");
    assert_eq!(default_branch.branch, "main");

    let remote_url_preview = handler()
        .submodule_prepare_update(&request)
        .expect("preview before changing the child remote URL");
    git(
        &parent.path().join("deps/lib"),
        &[
            "remote",
            "set-url",
            "origin",
            "/definitely-missing-gitmun-reconfigured-remote",
        ],
    );
    let stale_remote_url = handler()
        .submodule_apply_update(&apply_request(&remote_url_preview, false))
        .expect_err("child remote URL change must stale the preview");
    assert!(stale_remote_url
        .to_string()
        .contains("SUBMODULE_STALE_PREVIEW"));

    git(parent.path(), &["config", "submodule.deps/lib.branch", "."]);
    git(parent.path(), &["checkout", "--detach"]);
    let detached_parent = handler()
        .submodule_prepare_update(&request)
        .expect_err("branch equals parent must reject a detached parent");
    assert!(detached_parent
        .to_string()
        .contains("SUBMODULE_REMOTE_UNAVAILABLE"));
}

#[test]
fn pull_rejects_detached_head_and_missing_upstream() {
    let (parent, _submodule) = repo_with_submodule();
    let submodule_path = parent.path().join("deps/lib");
    git(&submodule_path, &["checkout", "--detach"]);
    let detached = handler()
        .submodule_pull(&submodule_action_request(&parent, "deps/lib"))
        .expect_err("detached pull");
    assert!(detached.to_string().contains("SUBMODULE_DETACHED"));

    git(&submodule_path, &["checkout", "-b", "local-only"]);
    let missing = handler()
        .submodule_pull(&submodule_action_request(&parent, "deps/lib"))
        .expect_err("missing upstream");
    assert!(missing.to_string().contains("SUBMODULE_NO_UPSTREAM"));
}

#[test]
fn recursive_checkout_initialises_new_nested_submodule() {
    let nested = init_submodule_source();
    let child = init_repo();
    git(
        child.path(),
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            nested.path().to_str().unwrap(),
            "nested/lib",
        ],
    );
    git(child.path(), &["commit", "-m", "add nested"]);
    let parent = init_repo();
    git(
        parent.path(),
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            child.path().to_str().unwrap(),
            "deps/lib",
        ],
    );
    git(parent.path(), &["commit", "-m", "add child"]);
    git(parent.path(), &["config", "protocol.file.allow", "always"]);
    git(
        &parent.path().join("deps/lib"),
        &["config", "protocol.file.allow", "always"],
    );
    assert!(!parent.path().join("deps/lib/nested/lib/.git").exists());

    let mut non_recursive = submodule_action_request(&parent, "deps/lib");
    non_recursive.recursive = false;
    handler()
        .submodule_update(&non_recursive)
        .expect("non-recursive checkout");
    assert!(!parent.path().join("deps/lib/nested/lib/.git").exists());

    let mut recursive = non_recursive.clone();
    recursive.recursive = true;
    handler()
        .submodule_update(&recursive)
        .expect("recursive checkout");
    assert!(parent.path().join("deps/lib/nested/lib/.git").exists());
}

#[test]
fn recursive_sync_updates_nested_urls_when_parent_url_is_current() {
    let nested = init_submodule_source();
    let child = init_repo();
    git(
        child.path(),
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            nested.path().to_str().unwrap(),
            "nested/lib",
        ],
    );
    git(child.path(), &["commit", "-m", "add nested"]);
    let parent = init_repo();
    git(
        parent.path(),
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            child.path().to_str().unwrap(),
            "deps/lib",
        ],
    );
    git(parent.path(), &["commit", "-m", "add child"]);
    git(parent.path(), &["config", "protocol.file.allow", "always"]);

    let mut request = submodule_action_request(&parent, "deps/lib");
    request.recursive = true;
    handler()
        .submodule_update(&request)
        .expect("initialise nested submodule");

    let child_path = parent.path().join("deps/lib");
    git(
        &child_path,
        &[
            "config",
            "-f",
            ".gitmodules",
            "submodule.nested/lib.url",
            "https://example.invalid/nested.git",
        ],
    );
    let before = git_stdout(
        &child_path,
        &["config", "--get", "submodule.nested/lib.url"],
    );
    assert_ne!(before, "https://example.invalid/nested.git");

    let result = handler()
        .submodule_sync(&request)
        .expect("recursive sync");
    assert_eq!(result.message, "submoduleSynced");
    assert_eq!(
        git_stdout(
            &child_path,
            &["config", "--get", "submodule.nested/lib.url"],
        ),
        "https://example.invalid/nested.git"
    );
}

#[test]
fn recursive_remote_update_refreshes_status_after_nested_initialisation_failure() {
    let (parent, child_source) = repo_with_submodule();
    let nested_source = init_submodule_source();
    configure_submodule_identity(child_source.path());
    git(
        child_source.path(),
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            nested_source.path().to_str().unwrap(),
            "nested/lib",
        ],
    );
    git(
        child_source.path(),
        &[
            "config",
            "-f",
            ".gitmodules",
            "submodule.nested/lib.url",
            "/definitely-missing-gitmun-nested-source",
        ],
    );
    git(child_source.path(), &["add", ".gitmodules", "nested/lib"]);
    git(child_source.path(), &["commit", "-m", "add unavailable nested module"]);
    let target_commit = head_hash(child_source.path());

    let mut request = submodule_action_request(&parent, "deps/lib");
    request.recursive = true;
    let preview = handler()
        .submodule_prepare_update(&request)
        .expect("prepare recursive update");
    assert_eq!(preview.target_commit, target_commit);

    let failure = handler()
        .submodule_apply_update(&apply_request(&preview, true))
        .expect_err("nested initialisation should fail");
    assert!(failure.to_string().contains("SUBMODULE_UPDATE_FAILED"));
    assert_eq!(
        git_stdout(&parent.path().join("deps/lib"), &["rev-parse", "HEAD"]),
        target_commit
    );

    for status in [
        handler()
            .get_repo_status(&repo_request(&parent))
            .expect("CLI status after partial recursive update"),
        gix_handler()
            .get_repo_status(&repo_request(&parent))
            .expect("gix status after partial recursive update"),
    ] {
        let submodule = status
            .submodules
            .iter()
            .find(|submodule| submodule.path == "deps/lib")
            .expect("parent submodule status");
        assert_eq!(submodule.checked_out_commit.as_deref(), Some(target_commit.as_str()));
        assert!(submodule.unstaged_gitlink);
        assert!(status.changed_files.iter().any(|file| {
            file.path == "deps/lib" && file.kind == FileEntryKind::Submodule
        }));
    }
}

#[test]
fn commit_creates_entry_in_log() {
    let dir = init_repo();
    write_file(dir.path(), "b.txt", "data");
    git(dir.path(), &["add", "b.txt"]);
    handler()
        .commit_changes(&CommitRequest {
            repo_path: dir.path().to_str().unwrap().to_string(),
            message: "add b.txt".to_string(),
            amend: None,
            skip_hooks: false,
        })
        .expect("commit_changes");
    let commits = handler()
        .get_commit_history(&CommitHistoryRequest {
            repo_path: dir.path().to_str().unwrap().to_string(),
            limit: Some(10),
            after_hash: None,
            offset: None,
            commit_date_mode: Default::default(),
            scope: Default::default(),
            topo_order: false,
        })
        .expect("get_commit_history");
    assert!(commits.iter().any(|c| c.message == "add b.txt"));
}

#[test]
fn commit_does_not_sign_when_gpgsign_is_unset() {
    let dir = init_repo();
    git(dir.path(), &["config", "--unset", "commit.gpgsign"]);
    write_file(dir.path(), "unsigned.txt", "data");
    git(dir.path(), &["add", "unsigned.txt"]);

    handler()
        .commit_changes(&CommitRequest {
            repo_path: dir.path().to_str().unwrap().to_string(),
            message: "commit without signing".to_string(),
            amend: None,
            skip_hooks: false,
        })
        .expect("commit_changes should not sign when commit.gpgsign is unset");

    assert_eq!(
        git_stdout(dir.path(), &["log", "-1", "--format=%s"]),
        "commit without signing"
    );
}

#[test]
fn commit_preserves_description_and_trailer_like_lines() {
    let dir = init_repo();
    write_file(dir.path(), "body.txt", "data");
    git(dir.path(), &["add", "body.txt"]);
    let message = "add body\n\nExplain the change\n\nCo-authored-by: Name <name@example.com>";

    handler()
        .commit_changes(&CommitRequest {
            repo_path: dir.path().to_str().unwrap().to_string(),
            message: message.to_string(),
            amend: None,
            skip_hooks: false,
        })
        .expect("commit_changes");

    let committed_message = git_stdout(dir.path(), &["log", "-1", "--format=%B"]);
    assert_eq!(committed_message, message);
}

#[cfg(unix)]
#[test]
fn commit_progress_reports_hook_rejection_and_bypasses_supported_hooks() {
    use std::os::unix::fs::PermissionsExt;

    let dir = init_repo();
    write_file(dir.path(), "checked.txt", "data");
    git(dir.path(), &["add", "checked.txt"]);
    let hook_path = dir.path().join(".git/hooks/pre-commit");
    fs::write(
        &hook_path,
        "#!/bin/sh\necho hook output\necho hook error >&2\nexit 1\n",
    )
    .expect("write hook");
    let mut permissions = fs::metadata(&hook_path)
        .expect("hook metadata")
        .permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&hook_path, permissions).expect("make hook executable");

    let events = Arc::new(Mutex::new(Vec::new()));
    let recorded_events = Arc::clone(&events);
    let request = CommitRequest {
        repo_path: dir.path().to_str().unwrap().to_string(),
        message: "checked commit".to_string(),
        amend: None,
        skip_hooks: false,
    };
    let result = handler()
        .commit_changes_with_progress(
            &request,
            Arc::new(move |event| {
                recorded_events.lock().expect("event lock").push(event);
            }),
        )
        .expect("hook rejection result");
    assert!(matches!(
        result,
        CommitAttemptResult::HookRejected {
            ref hook_name,
            bypass_supported: true,
            ..
        } if hook_name == "pre-commit"
    ));
    assert!(
        events
            .lock()
            .expect("event lock")
            .iter()
            .any(|event| matches!(
                event,
                CommitProgressEvent::Output { text, .. } if text.contains("hook output")
            ))
    );
    assert!(
        events
            .lock()
            .expect("event lock")
            .iter()
            .any(|event| matches!(
                event,
                CommitProgressEvent::HookStarted { hook_name } if hook_name == "pre-commit"
            ))
    );
    assert!(
        events
            .lock()
            .expect("event lock")
            .iter()
            .any(|event| matches!(
                event,
                CommitProgressEvent::HookFinished { hook_name, exit_status: Some(1) }
                    if hook_name == "pre-commit"
            ))
    );

    let bypass_result = handler()
        .commit_changes_with_progress(
            &CommitRequest {
                skip_hooks: true,
                ..request
            },
            Arc::new(|_| {}),
        )
        .expect("bypass result");
    assert!(matches!(
        bypass_result,
        CommitAttemptResult::Committed { .. }
    ));
}

#[cfg(unix)]
#[test]
fn commit_progress_classifies_commit_message_and_custom_hook_paths() {
    use std::os::unix::fs::PermissionsExt;

    let run_hook = |hook_name: &str, custom_hooks_path: bool| {
        let dir = init_repo();
        write_file(dir.path(), "checked.txt", "data");
        git(dir.path(), &["add", "checked.txt"]);
        let hooks_dir = if custom_hooks_path {
            let path = dir.path().join("custom-hooks");
            fs::create_dir(&path).expect("create custom hooks");
            git(
                dir.path(),
                &["config", "core.hooksPath", path.to_str().unwrap()],
            );
            path
        } else {
            dir.path().join(".git/hooks")
        };
        let hook_path = hooks_dir.join(hook_name);
        fs::write(&hook_path, "#!/bin/sh\nexit 1\n").expect("write hook");
        let mut permissions = fs::metadata(&hook_path)
            .expect("hook metadata")
            .permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&hook_path, permissions).expect("make hook executable");
        handler()
            .commit_changes_with_progress(
                &CommitRequest {
                    repo_path: dir.path().to_str().unwrap().to_string(),
                    message: "checked commit".to_string(),
                    amend: None,
                    skip_hooks: false,
                },
                Arc::new(|_| {}),
            )
            .expect("hook rejection result")
    };

    assert!(matches!(
        run_hook("commit-msg", false),
        CommitAttemptResult::HookRejected { ref hook_name, bypass_supported: true, .. }
            if hook_name == "commit-msg"
    ));
    assert!(matches!(
        run_hook("prepare-commit-msg", false),
        CommitAttemptResult::HookRejected { ref hook_name, bypass_supported: false, .. }
            if hook_name == "prepare-commit-msg"
    ));
    assert!(matches!(
        run_hook("pre-commit", true),
        CommitAttemptResult::HookRejected { ref hook_name, .. } if hook_name == "pre-commit"
    ));
}

#[cfg(unix)]
#[test]
fn commit_progress_truncates_successful_hook_output() {
    use std::os::unix::fs::PermissionsExt;

    let dir = init_repo();
    write_file(dir.path(), "large-output.txt", "data");
    git(dir.path(), &["add", "large-output.txt"]);
    let hook_path = dir.path().join(".git/hooks/pre-commit");
    fs::write(
        &hook_path,
        "#!/bin/sh\ndd if=/dev/zero bs=1048577 count=1 2>/dev/null | tr '\\000' x\n",
    )
    .expect("write hook");
    let mut permissions = fs::metadata(&hook_path)
        .expect("hook metadata")
        .permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&hook_path, permissions).expect("make hook executable");

    let events = Arc::new(Mutex::new(Vec::new()));
    let recorded_events = Arc::clone(&events);
    let result = handler()
        .commit_changes_with_progress(
            &CommitRequest {
                repo_path: dir.path().to_str().unwrap().to_string(),
                message: "large hook output".to_string(),
                amend: None,
                skip_hooks: false,
            },
            Arc::new(move |event| {
                recorded_events.lock().expect("event lock").push(event);
            }),
        )
        .expect("successful commit");

    assert!(matches!(
        result,
        CommitAttemptResult::Committed {
            output_truncated: true,
            ..
        }
    ));
    assert_eq!(
        events
            .lock()
            .expect("event lock")
            .iter()
            .filter(|event| matches!(
                event,
                CommitProgressEvent::Output {
                    truncated: true,
                    ..
                }
            ))
            .count(),
        1
    );
    assert_eq!(
        git_stdout(dir.path(), &["log", "-1", "--format=%s"]),
        "large hook output"
    );
}

#[cfg(unix)]
#[test]
fn pre_push_rejection_can_be_retried_without_hooks() {
    use std::os::unix::fs::PermissionsExt;

    let (remote, local) = init_remote_with_clone();
    write_file(local.path(), "push-check.txt", "checked");
    git(local.path(), &["add", "push-check.txt"]);
    git(local.path(), &["commit", "-m", "push check"]);
    let hook_path = local.path().join(".git/hooks/pre-push");
    fs::write(&hook_path, "#!/bin/sh\necho push hook output >&2\nexit 1\n")
        .expect("write pre-push hook");
    let mut permissions = fs::metadata(&hook_path)
        .expect("hook metadata")
        .permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&hook_path, permissions).expect("make hook executable");

    let request = push_request(&local);
    let rejected = handler()
        .push_changes_with_progress(&request, false, Arc::new(|_| {}))
        .expect("push result");
    assert!(
        matches!(rejected, GitHookAttemptResult::HookRejected { ref hook_name, bypass_supported: true, .. } if hook_name == "pre-push")
    );
    assert_ne!(head_hash(remote.path()), head_hash(local.path()));

    let bypassed = handler()
        .push_changes_with_progress(&request, true, Arc::new(|_| {}))
        .expect("bypassed push");
    assert!(
        matches!(bypassed, GitHookAttemptResult::Completed { ref result, .. } if result.success)
    );
    assert_eq!(head_hash(remote.path()), head_hash(local.path()));
}

#[cfg(unix)]
#[test]
fn post_checkout_failure_reports_warning_without_repeating_checkout() {
    use std::os::unix::fs::PermissionsExt;

    let dir = init_repo();
    git(dir.path(), &["branch", "feature/hook-warning"]);
    let hook_path = dir.path().join(".git/hooks/post-checkout");
    let count_path = dir.path().join("hook-count.txt");
    fs::write(
        &hook_path,
        format!(
            "#!/bin/sh\necho run >> '{}'\necho checkout hook output >&2\nexit 1\n",
            count_path.display()
        ),
    )
    .expect("write post-checkout hook");
    let mut permissions = fs::metadata(&hook_path)
        .expect("hook metadata")
        .permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&hook_path, permissions).expect("make hook executable");

    let result = handler()
        .switch_branch_with_progress(
            &BranchRequest {
                repo_path: dir.path().to_string_lossy().into_owned(),
                branch_name: "feature/hook-warning".to_string(),
            },
            Arc::new(|_| {}),
        )
        .expect("checkout warning result");
    assert!(
        matches!(result, GitHookAttemptResult::Completed { hook_warning: Some(ref warning), .. } if warning.hook_name == "post-checkout")
    );
    assert_eq!(
        git_stdout(dir.path(), &["branch", "--show-current"]),
        "feature/hook-warning"
    );
    assert_eq!(
        fs::read_to_string(count_path)
            .expect("read hook count")
            .lines()
            .count(),
        1
    );
}

#[cfg(unix)]
#[test]
fn merge_hook_rejections_roll_back_and_only_supported_hooks_can_be_bypassed() {
    for (installed_hook_name, bypass_supported) in [
        ("pre-merge-commit", true),
        ("prepare-commit-msg", false),
        ("commit-msg", true),
    ] {
        let dir = init_repo();
        git(dir.path(), &["switch", "-c", "feature/hook-check"]);
        write_file(dir.path(), "feature.txt", installed_hook_name);
        git(dir.path(), &["add", "feature.txt"]);
        git(dir.path(), &["commit", "-m", "feature change"]);
        git(dir.path(), &["switch", "main"]);
        install_hook(
            dir.path(),
            installed_hook_name,
            "#!/bin/sh\necho merge hook rejected >&2\nexit 1\n",
        );
        let head_before = head_hash(dir.path());
        let request = MergeRequest {
            repo_path: dir.path().to_string_lossy().into_owned(),
            branch_name: "feature/hook-check".to_string(),
            no_ff: Some(true),
            ff_only: None,
            message: None,
        };

        let rejected = handler()
            .merge_branch_with_progress(&request, false, Arc::new(|_| {}))
            .expect("merge hook rejection");
        assert!(matches!(
            rejected,
            GitHookAttemptResult::HookRejected {
                ref hook_name,
                bypass_supported: actual_bypass,
                ..
            } if hook_name == installed_hook_name && actual_bypass == bypass_supported
        ));
        assert_eq!(head_hash(dir.path()), head_before);
        assert!(!dir.path().join(".git/MERGE_HEAD").exists());
        assert!(git_stdout(dir.path(), &["status", "--porcelain"]).is_empty());

        if bypass_supported {
            let bypassed = handler()
                .merge_branch_with_progress(&request, true, Arc::new(|_| {}))
                .expect("merge hook bypass");
            assert!(matches!(
                bypassed,
                GitHookAttemptResult::Completed { ref result, .. } if result.success
            ));
            assert_ne!(head_hash(dir.path()), head_before);
        }
    }
}

#[cfg(unix)]
#[test]
fn clean_merge_emits_merge_message_and_post_merge_hook_progress() {
    let dir = init_repo();
    git(dir.path(), &["switch", "-c", "feature/hook-progress"]);
    write_file(dir.path(), "feature.txt", "feature change");
    git(dir.path(), &["add", "feature.txt"]);
    git(dir.path(), &["commit", "-m", "feature change"]);
    git(dir.path(), &["switch", "main"]);
    for hook_name in [
        "pre-merge-commit",
        "prepare-commit-msg",
        "commit-msg",
        "post-merge",
    ] {
        install_hook(dir.path(), hook_name, "#!/bin/sh\nexit 0\n");
    }
    let events = Arc::new(Mutex::new(Vec::new()));
    let recorded_events = Arc::clone(&events);

    let result = handler()
        .merge_branch_with_progress(
            &MergeRequest {
                repo_path: dir.path().to_string_lossy().into_owned(),
                branch_name: "feature/hook-progress".to_string(),
                no_ff: Some(true),
                ff_only: None,
                message: None,
            },
            false,
            Arc::new(move |event| {
                recorded_events.lock().expect("event lock").push(event);
            }),
        )
        .expect("clean merge");

    assert!(matches!(
        result,
        GitHookAttemptResult::Completed { ref result, hook_warning: None, .. } if result.success
    ));
    let events = events.lock().expect("event lock");
    for expected_hook in [
        "pre-merge-commit",
        "prepare-commit-msg",
        "commit-msg",
        "post-merge",
    ] {
        assert!(events.iter().any(|event| matches!(
            event,
            CommitProgressEvent::HookStarted { hook_name } if hook_name == expected_hook
        )));
    }
}

#[cfg(unix)]
#[test]
fn fast_forward_pull_reports_post_merge_failure_after_updating_head() {
    let (remote, local) = init_remote_with_clone();
    let peer = clone_test_remote(&remote);
    write_file(peer.path(), "remote.txt", "remote change");
    git(peer.path(), &["add", "remote.txt"]);
    git(peer.path(), &["commit", "-m", "remote change"]);
    git(peer.path(), &["push", "origin", "main"]);
    git(local.path(), &["fetch", "origin"]);
    install_hook(
        local.path(),
        "post-merge",
        "#!/bin/sh\necho post-merge warning >&2\nexit 1\n",
    );
    let events = Arc::new(Mutex::new(Vec::new()));
    let recorded_events = Arc::clone(&events);

    let result = handler()
        .pull_with_strategy_with_progress(
            &PullStrategyRequest {
                repo_path: local.path().to_string_lossy().into_owned(),
                strategy: PullStrategy::FfOnly,
            },
            false,
            Arc::new(move |event| {
                recorded_events.lock().expect("event lock").push(event);
            }),
        )
        .expect("fast-forward pull result");

    assert!(matches!(
        result,
        GitHookAttemptResult::Completed { hook_warning: Some(ref warning), .. }
            if warning.hook_name == "post-merge"
    ));
    assert_eq!(head_hash(local.path()), head_hash(peer.path()));
    assert!(
        events
            .lock()
            .expect("event lock")
            .iter()
            .any(|event| matches!(
                event,
                CommitProgressEvent::HookStarted { hook_name } if hook_name == "post-merge"
            ))
    );
}

#[cfg(unix)]
#[test]
fn merge_pull_rejection_rolls_back_before_bypass_retry() {
    let (remote, local) = init_remote_with_clone();
    let peer = clone_test_remote(&remote);
    write_file(local.path(), "local.txt", "local change");
    git(local.path(), &["add", "local.txt"]);
    git(local.path(), &["commit", "-m", "local change"]);
    write_file(peer.path(), "remote.txt", "remote change");
    git(peer.path(), &["add", "remote.txt"]);
    git(peer.path(), &["commit", "-m", "remote change"]);
    git(peer.path(), &["push", "origin", "main"]);
    git(local.path(), &["fetch", "origin"]);
    install_hook(
        local.path(),
        "pre-merge-commit",
        "#!/bin/sh\necho pull merge rejected >&2\nexit 1\n",
    );
    let head_before = head_hash(local.path());
    let request = PullStrategyRequest {
        repo_path: local.path().to_string_lossy().into_owned(),
        strategy: PullStrategy::Merge,
    };

    let rejected = handler()
        .pull_with_strategy_with_progress(&request, false, Arc::new(|_| {}))
        .expect("pull merge rejection");
    assert!(matches!(
        rejected,
        GitHookAttemptResult::HookRejected {
            bypass_supported: true,
            ..
        }
    ));
    assert_eq!(head_hash(local.path()), head_before);
    assert!(!local.path().join(".git/MERGE_HEAD").exists());

    let bypassed = handler()
        .pull_with_strategy_with_progress(&request, true, Arc::new(|_| {}))
        .expect("pull merge bypass");
    assert!(matches!(bypassed, GitHookAttemptResult::Completed { .. }));
    assert_ne!(head_hash(local.path()), head_before);
}

#[cfg(unix)]
#[test]
fn merge_hook_rollback_failure_reports_both_failures() {
    let dir = init_repo();
    git(dir.path(), &["switch", "-c", "feature/rollback-failure"]);
    write_file(dir.path(), "feature.txt", "feature change");
    git(dir.path(), &["add", "feature.txt"]);
    git(dir.path(), &["commit", "-m", "feature change"]);
    git(dir.path(), &["switch", "main"]);
    install_hook(
        dir.path(),
        "pre-merge-commit",
        "#!/bin/sh\ntouch .git/index.lock\necho merge hook rejected >&2\nexit 1\n",
    );

    let error = handler()
        .merge_branch_with_progress(
            &MergeRequest {
                repo_path: dir.path().to_string_lossy().into_owned(),
                branch_name: "feature/rollback-failure".to_string(),
                no_ff: Some(true),
                ff_only: None,
                message: None,
            },
            false,
            Arc::new(|_| {}),
        )
        .expect_err("rollback should fail while the index is locked");

    let error_message = error.to_string();
    assert!(error_message.contains("GITMUN_MERGE_HOOK_ROLLBACK_FAILED"));
    assert!(error_message.contains("pre-merge-commit"));
    assert!(dir.path().join(".git/MERGE_HEAD").exists());
    fs::remove_file(dir.path().join(".git/index.lock")).expect("remove index lock");
}

#[cfg(unix)]
#[test]
fn pre_rebase_rejects_pull_without_changing_head_or_offering_bypass() {
    let (remote, local) = init_remote_with_clone();
    let peer = clone_test_remote(&remote);
    write_file(local.path(), "local.txt", "local change");
    git(local.path(), &["add", "local.txt"]);
    git(local.path(), &["commit", "-m", "local change"]);
    write_file(peer.path(), "remote.txt", "remote change");
    git(peer.path(), &["add", "remote.txt"]);
    git(peer.path(), &["commit", "-m", "remote change"]);
    git(peer.path(), &["push", "origin", "main"]);
    git(local.path(), &["fetch", "origin"]);
    install_hook(
        local.path(),
        "pre-rebase",
        "#!/bin/sh\necho rebase rejected >&2\nexit 1\n",
    );
    let head_before = head_hash(local.path());

    let rejected = handler()
        .pull_with_strategy_with_progress(
            &PullStrategyRequest {
                repo_path: local.path().to_string_lossy().into_owned(),
                strategy: PullStrategy::Rebase,
            },
            false,
            Arc::new(|_| {}),
        )
        .expect("pre-rebase rejection");

    assert!(matches!(
        rejected,
        GitHookAttemptResult::HookRejected {
            ref hook_name,
            bypass_supported: false,
            ..
        } if hook_name == "pre-rebase"
    ));
    assert_eq!(head_hash(local.path()), head_before);
    assert!(!local.path().join(".git/rebase-merge").exists());
    assert!(!local.path().join(".git/rebase-apply").exists());
}

#[cfg(unix)]
#[test]
fn rebase_reports_post_rewrite_failure_after_rewriting_history() {
    let dir = init_repo();
    git(dir.path(), &["switch", "-c", "feature/rebase-hook"]);
    write_file(dir.path(), "feature.txt", "feature change");
    git(dir.path(), &["add", "feature.txt"]);
    git(dir.path(), &["commit", "-m", "feature change"]);
    let head_before = head_hash(dir.path());
    git(dir.path(), &["switch", "main"]);
    write_file(dir.path(), "main.txt", "main change");
    git(dir.path(), &["add", "main.txt"]);
    git(dir.path(), &["commit", "-m", "main change"]);
    git(dir.path(), &["switch", "feature/rebase-hook"]);
    install_hook(
        dir.path(),
        "post-rewrite",
        "#!/bin/sh\necho post-rewrite warning >&2\nexit 1\n",
    );

    let result = handler()
        .rebase_start_with_progress(
            &RebaseRequest {
                repo_path: dir.path().to_string_lossy().into_owned(),
                onto: "main".to_string(),
            },
            Arc::new(|_| {}),
        )
        .expect("rebase result");

    assert!(matches!(
        result,
        GitHookAttemptResult::Completed { hook_warning: Some(ref warning), ref result, .. }
            if warning.hook_name == "post-rewrite" && result.success
    ));
    assert_ne!(head_hash(dir.path()), head_before);
}

#[cfg(unix)]
#[test]
fn successful_rebase_emits_pre_rebase_and_post_rewrite_progress() {
    let dir = init_repo();
    git(dir.path(), &["switch", "-c", "feature/rebase-progress"]);
    write_file(dir.path(), "feature.txt", "feature change");
    git(dir.path(), &["add", "feature.txt"]);
    git(dir.path(), &["commit", "-m", "feature change"]);
    git(dir.path(), &["switch", "main"]);
    write_file(dir.path(), "main.txt", "main change");
    git(dir.path(), &["add", "main.txt"]);
    git(dir.path(), &["commit", "-m", "main change"]);
    git(dir.path(), &["switch", "feature/rebase-progress"]);
    install_hook(dir.path(), "pre-rebase", "#!/bin/sh\nexit 0\n");
    install_hook(dir.path(), "post-rewrite", "#!/bin/sh\nexit 0\n");
    let events = Arc::new(Mutex::new(Vec::new()));
    let recorded_events = Arc::clone(&events);

    let result = handler()
        .rebase_start_with_progress(
            &RebaseRequest {
                repo_path: dir.path().to_string_lossy().into_owned(),
                onto: "main".to_string(),
            },
            Arc::new(move |event| {
                recorded_events.lock().expect("event lock").push(event);
            }),
        )
        .expect("successful rebase");

    assert!(matches!(
        result,
        GitHookAttemptResult::Completed { ref result, hook_warning: None, .. } if result.success
    ));
    let events = events.lock().expect("event lock");
    for expected_hook in ["pre-rebase", "post-rewrite"] {
        assert!(events.iter().any(|event| matches!(
            event,
            CommitProgressEvent::HookStarted { hook_name } if hook_name == expected_hook
        )));
    }
}

#[cfg(unix)]
#[test]
fn rebase_continue_preserves_conflict_state_and_reports_final_post_rewrite() {
    let dir = init_repo();
    write_file(dir.path(), "shared.txt", "base");
    git(dir.path(), &["add", "shared.txt"]);
    git(dir.path(), &["commit", "-m", "shared base"]);
    git(dir.path(), &["switch", "-c", "feature/rebase-conflict"]);
    write_file(dir.path(), "shared.txt", "feature");
    git(dir.path(), &["add", "shared.txt"]);
    git(dir.path(), &["commit", "-m", "feature change"]);
    git(dir.path(), &["switch", "main"]);
    write_file(dir.path(), "shared.txt", "main");
    git(dir.path(), &["add", "shared.txt"]);
    git(dir.path(), &["commit", "-m", "main change"]);
    git(dir.path(), &["switch", "feature/rebase-conflict"]);
    install_hook(dir.path(), "post-rewrite", "#!/bin/sh\nexit 0\n");

    let started = handler()
        .rebase_start_with_progress(
            &RebaseRequest {
                repo_path: dir.path().to_string_lossy().into_owned(),
                onto: "main".to_string(),
            },
            Arc::new(|_| {}),
        )
        .expect("start conflicting rebase");
    assert!(matches!(
        started,
        GitHookAttemptResult::Completed { ref result, .. }
            if result.has_conflicts && result.rebase_in_progress
    ));

    write_file(dir.path(), "shared.txt", "resolved");
    git(dir.path(), &["add", "shared.txt"]);
    let events = Arc::new(Mutex::new(Vec::new()));
    let recorded_events = Arc::clone(&events);
    let continued = handler()
        .rebase_continue_with_progress(
            &repo_request(&dir),
            Arc::new(move |event| {
                recorded_events.lock().expect("event lock").push(event);
            }),
        )
        .expect("continue rebase");

    assert!(matches!(
        continued,
        GitHookAttemptResult::Completed { ref result, hook_warning: None, .. }
            if result.success && !result.has_conflicts && !result.rebase_in_progress
    ));
    assert!(
        events
            .lock()
            .expect("event lock")
            .iter()
            .any(|event| matches!(
                event,
                CommitProgressEvent::HookStarted { hook_name } if hook_name == "post-rewrite"
            ))
    );
}

#[test]
fn commit_message_recovery_reads_commit_editmsg() {
    let dir = init_repo();
    let commit_editmsg = git_stdout(dir.path(), &["rev-parse", "--git-path", "COMMIT_EDITMSG"]);
    fs::write(
        dir.path().join(commit_editmsg),
        "Restore buoy calibration\n\nRecovered after the interrupted commit.\n# ignored comment\n",
    )
    .expect("write COMMIT_EDITMSG");

    let recovery = handler()
        .get_commit_message_recovery(&repo_request(&dir))
        .expect("get_commit_message_recovery")
        .expect("recovery message");

    assert_eq!(
        recovery.message,
        "Restore buoy calibration\n\nRecovered after the interrupted commit."
    );
    assert!(recovery.updated_at > 0);
}

#[test]
fn commit_message_recovery_ignores_missing_or_comment_only_file() {
    let dir = init_repo();
    let commit_editmsg = git_stdout(dir.path(), &["rev-parse", "--git-path", "COMMIT_EDITMSG"]);
    let commit_editmsg_path = dir.path().join(commit_editmsg);
    fs::remove_file(&commit_editmsg_path).expect("remove COMMIT_EDITMSG");

    assert!(
        handler()
            .get_commit_message_recovery(&repo_request(&dir))
            .expect("missing COMMIT_EDITMSG")
            .is_none()
    );

    fs::write(commit_editmsg_path, "# comment only\n\n# still comment\n")
        .expect("write COMMIT_EDITMSG");

    assert!(
        handler()
            .get_commit_message_recovery(&repo_request(&dir))
            .expect("comment-only COMMIT_EDITMSG")
            .is_none()
    );
}

#[test]
fn ssh_allowed_signer_status_ignores_non_ssh_signing() {
    let dir = init_repo();
    set_local_identity(&dir, Some("test@gitmun.test"), Some("ABC123"), "openpgp");

    let status = handler()
        .get_ssh_allowed_signer_status(&identity_request(&dir))
        .expect("status");

    assert!(!status.setup_needed);
    assert_eq!(status.blocking_reason, None);
    assert_eq!(status.reason, Some(SshAllowedSignerReason::NotSsh));
}

#[test]
fn ssh_allowed_signer_status_requires_signing_key() {
    let dir = init_repo();
    set_local_identity(&dir, Some("test@gitmun.test"), None, "ssh");

    let status = handler()
        .get_ssh_allowed_signer_status(&identity_request(&dir))
        .expect("status");

    assert!(!status.setup_needed);
    assert_eq!(status.blocking_reason, None);
    assert_eq!(
        status.reason,
        Some(SshAllowedSignerReason::MissingSigningKey)
    );
    assert!(!status.signing_key_present);
}

#[test]
fn ssh_allowed_signer_adds_inline_key_to_local_default_file() {
    let dir = init_repo();
    let key = "key::ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITestKey test@gitmun.test";
    set_local_identity(&dir, Some("test@gitmun.test"), Some(key), "ssh");

    let status = handler()
        .get_ssh_allowed_signer_status(&identity_request(&dir))
        .expect("status");
    assert!(status.setup_needed);
    assert!(!status.allowed_signers_configured);
    assert!(!status.allowed_signers_exists);
    assert_eq!(
        status.reason,
        Some(SshAllowedSignerReason::UntrustedSigningKey)
    );
    assert!(status.signing_key_present);
    assert!(!status.signing_key_trusted);

    handler()
        .add_ssh_signing_key_to_allowed_signers(&identity_request(&dir))
        .expect("add allowed signer");

    let configured = git_stdout(
        dir.path(),
        &["config", "--local", "--get", "gpg.ssh.allowedSignersFile"],
    );
    let content = fs::read_to_string(&configured).expect("read allowed signers");
    assert_eq!(
        content,
        "test@gitmun.test ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITestKey test@gitmun.test\n"
    );
    assert!(!git_stdout(dir.path(), &["status", "--porcelain"]).contains("gitmun_allowed_signers"));
}

#[test]
fn ssh_allowed_signer_accepts_raw_public_key() {
    let dir = init_repo();
    let allowed = dir.path().join("allowed_signers");
    git(
        dir.path(),
        &[
            "config",
            "--local",
            "gpg.ssh.allowedSignersFile",
            allowed.to_str().unwrap(),
        ],
    );
    set_local_identity(
        &dir,
        Some("test@gitmun.test"),
        Some("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIRawKey"),
        "ssh",
    );

    handler()
        .add_ssh_signing_key_to_allowed_signers(&identity_request(&dir))
        .expect("add allowed signer");

    assert_eq!(
        fs::read_to_string(allowed).expect("read allowed signers"),
        "test@gitmun.test ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIRawKey\n"
    );
}

#[test]
fn ssh_allowed_signer_accepts_ecdsa_and_security_key_algorithms() {
    for algorithm in ["ecdsa-sha2-nistp256", "sk-ecdsa-sha2-nistp256@openssh.com", "sk-ssh-ed25519@openssh.com"] {
        let dir = init_repo();
        let key = format!("key::{algorithm} AAAATestPublicKey test@gitmun.test");
        set_local_identity(&dir, Some("test@gitmun.test"), Some(&key), "ssh");
        handler().add_ssh_signing_key_to_allowed_signers(&identity_request(&dir)).expect("add allowed signer");
        let path = git_stdout(dir.path(), &["config", "--local", "--get", "gpg.ssh.allowedSignersFile"]);
        let contents = fs::read_to_string(path).expect("read allowed signers");
        assert_eq!(contents, format!("test@gitmun.test {algorithm} AAAATestPublicKey test@gitmun.test\n"));
        assert!(handler().get_ssh_allowed_signer_status(&identity_request(&dir)).expect("read signer status").signing_key_trusted);
    }
}

#[test]
fn ssh_allowed_signer_reports_configured_missing_file() {
    let dir = init_repo();
    let allowed = dir.path().join("missing_allowed_signers");
    git(
        dir.path(),
        &[
            "config",
            "--local",
            "gpg.ssh.allowedSignersFile",
            allowed.to_str().unwrap(),
        ],
    );
    set_local_identity(
        &dir,
        Some("test@gitmun.test"),
        Some("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMissingFile"),
        "ssh",
    );

    let status = handler()
        .get_ssh_allowed_signer_status(&identity_request(&dir))
        .expect("status");

    assert!(status.setup_needed);
    assert!(status.allowed_signers_configured);
    assert!(!status.allowed_signers_exists);
    assert_eq!(
        status.reason,
        Some(SshAllowedSignerReason::MissingAllowedSignersFile)
    );
}

#[test]
fn ssh_allowed_signer_accepts_public_key_file() {
    let dir = init_repo();
    let public_key = dir.path().join("id_ed25519.pub");
    fs::write(
        &public_key,
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFileKey test@gitmun.test\n",
    )
    .expect("write public key");
    set_local_identity(
        &dir,
        Some("test@gitmun.test"),
        Some(public_key.to_str().unwrap()),
        "ssh",
    );

    handler()
        .add_ssh_signing_key_to_allowed_signers(&identity_request(&dir))
        .expect("add allowed signer");

    let configured = git_stdout(
        dir.path(),
        &["config", "--local", "--get", "gpg.ssh.allowedSignersFile"],
    );
    assert!(
        fs::read_to_string(configured)
            .expect("read allowed signers")
            .contains("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFileKey")
    );
}

#[test]
fn ssh_allowed_signer_accepts_private_key_path_with_public_pair() {
    let dir = init_repo();
    let private_key = dir.path().join("id_ed25519");
    fs::write(&private_key, "marine lab private key fixture\n").expect("write private key");
    fs::write(
        dir.path().join("id_ed25519.pub"),
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIPairedKey test@gitmun.test\n",
    )
    .expect("write public key");
    set_local_identity(
        &dir,
        Some("test@gitmun.test"),
        Some(private_key.to_str().unwrap()),
        "ssh",
    );

    handler()
        .add_ssh_signing_key_to_allowed_signers(&identity_request(&dir))
        .expect("add allowed signer");

    let configured = git_stdout(
        dir.path(),
        &["config", "--local", "--get", "gpg.ssh.allowedSignersFile"],
    );
    assert!(
        fs::read_to_string(configured)
            .expect("read allowed signers")
            .contains("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIPairedKey")
    );
}

#[test]
fn ssh_allowed_signer_does_not_duplicate_existing_key() {
    let dir = init_repo();
    let allowed = dir.path().join("allowed_signers");
    fs::write(
        &allowed,
        "other@example.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIDupeKey other\n",
    )
    .expect("write allowed signers");
    git(
        dir.path(),
        &[
            "config",
            "--local",
            "gpg.ssh.allowedSignersFile",
            allowed.to_str().unwrap(),
        ],
    );
    set_local_identity(
        &dir,
        Some("test@gitmun.test"),
        Some("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIDupeKey test"),
        "ssh",
    );

    let status = handler()
        .get_ssh_allowed_signer_status(&identity_request(&dir))
        .expect("status");
    assert!(!status.setup_needed);
    assert_eq!(status.reason, Some(SshAllowedSignerReason::Trusted));
    assert!(status.signing_key_trusted);

    handler()
        .add_ssh_signing_key_to_allowed_signers(&identity_request(&dir))
        .expect("add allowed signer");
    let content = fs::read_to_string(allowed).expect("read allowed signers");
    assert_eq!(content.lines().count(), 1);
}

#[test]
fn ssh_allowed_signer_requires_email() {
    let dir = init_repo();
    git(dir.path(), &["config", "--local", "--unset", "user.email"]);
    set_local_identity(
        &dir,
        None,
        Some("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAINoEmail"),
        "ssh",
    );

    let status = handler()
        .get_ssh_allowed_signer_status(&identity_request(&dir))
        .expect("status");

    assert!(!status.setup_needed);
    assert_eq!(
        status.blocking_reason.as_deref(),
        Some("GITMUN_ERROR_SSH_ALLOWED_SIGNERS_MISSING_EMAIL")
    );
    assert_eq!(status.reason, Some(SshAllowedSignerReason::MissingEmail));
}

#[test]
fn ssh_allowed_signer_reports_unresolved_signing_key() {
    let dir = init_repo();
    set_local_identity(
        &dir,
        Some("test@gitmun.test"),
        Some("missing_id_ed25519"),
        "ssh",
    );

    let status = handler()
        .get_ssh_allowed_signer_status(&identity_request(&dir))
        .expect("status");

    assert!(!status.setup_needed);
    assert_eq!(
        status.reason,
        Some(SshAllowedSignerReason::UnresolvedSigningKey)
    );
    assert!(
        status
            .blocking_reason
            .as_deref()
            .unwrap_or_default()
            .contains("GITMUN_ERROR_SSH_ALLOWED_SIGNERS_SIGNING_KEY_UNRESOLVED")
    );
}

#[test]
fn commit_history_all_refs_includes_branch_outside_detached_head() {
    let dir = init_repo();
    let init_hash = git_stdout(dir.path(), &["rev-parse", "HEAD"]);
    git(dir.path(), &["checkout", "-b", "side"]);
    write_file(dir.path(), "side.txt", "side");
    git(dir.path(), &["add", "side.txt"]);
    git(dir.path(), &["commit", "-m", "side branch commit"]);
    git(dir.path(), &["checkout", "main"]);
    write_file(dir.path(), "scratch.txt", "stash me");
    git(dir.path(), &["stash", "push", "-u", "-m", "hidden stash"]);
    git(dir.path(), &["checkout", "--detach"]);

    let current_commits = handler()
        .get_commit_history(&CommitHistoryRequest {
            repo_path: dir.path().to_str().unwrap().to_string(),
            limit: Some(10),
            after_hash: None,
            offset: None,
            commit_date_mode: Default::default(),
            scope: CommitLogScope::CurrentCheckout,
            topo_order: false,
        })
        .expect("get current checkout history");

    let all_ref_commits = handler()
        .get_commit_history(&CommitHistoryRequest {
            repo_path: dir.path().to_str().unwrap().to_string(),
            limit: Some(10),
            after_hash: None,
            offset: None,
            commit_date_mode: Default::default(),
            scope: CommitLogScope::AllRefs,
            topo_order: false,
        })
        .expect("get all refs history");

    assert!(
        !current_commits
            .iter()
            .any(|c| c.message == "side branch commit")
    );
    assert!(
        all_ref_commits
            .iter()
            .any(|c| c.message == "side branch commit")
    );
    assert!(
        !all_ref_commits
            .iter()
            .any(|c| c.message.contains("hidden stash")),
        "All refs history should not include refs/stash"
    );

    let side_commit = all_ref_commits
        .iter()
        .find(|c| c.message == "side branch commit")
        .expect("side branch commit in all refs");
    assert_eq!(side_commit.parent_hashes, vec![init_hash]);
}

fn assert_commit_history_includes_merge_parents(handler: impl GitOperationHandler) {
    let dir = init_repo();
    git(dir.path(), &["checkout", "-b", "side"]);
    write_file(dir.path(), "side.txt", "side");
    git(dir.path(), &["add", "side.txt"]);
    git(dir.path(), &["commit", "-m", "side commit"]);
    let side_hash = git_stdout(dir.path(), &["rev-parse", "HEAD"]);

    git(dir.path(), &["checkout", "main"]);
    write_file(dir.path(), "main.txt", "main");
    git(dir.path(), &["add", "main.txt"]);
    git(dir.path(), &["commit", "-m", "main commit"]);
    let main_hash = git_stdout(dir.path(), &["rev-parse", "HEAD"]);

    git(
        dir.path(),
        &["merge", "--no-ff", "side", "-m", "merge side"],
    );
    let merge_hash = git_stdout(dir.path(), &["rev-parse", "HEAD"]);

    let commits = handler
        .get_commit_history(&CommitHistoryRequest {
            repo_path: dir.path().to_str().unwrap().to_string(),
            limit: Some(10),
            after_hash: None,
            offset: None,
            commit_date_mode: Default::default(),
            scope: CommitLogScope::CurrentCheckout,
            topo_order: false,
        })
        .expect("get commit history");

    let merge_commit = commits
        .iter()
        .find(|commit| commit.hash == merge_hash)
        .expect("merge commit in history");
    assert_eq!(merge_commit.parent_hashes, vec![main_hash, side_hash]);
}

#[test]
fn cli_commit_history_includes_merge_parents() {
    assert_commit_history_includes_merge_parents(handler());
}

#[test]
fn gix_commit_history_includes_merge_parents() {
    assert_commit_history_includes_merge_parents(gix_handler());
}

fn assert_commit_history_includes_ref_decorations(handler: impl GitOperationHandler) {
    let dir = init_repo();
    let head_hash = git_stdout(dir.path(), &["rev-parse", "HEAD"]);
    git(dir.path(), &["branch", "topic"]);
    git(dir.path(), &["tag", "v-test"]);
    git(
        dir.path(),
        &["update-ref", "refs/remotes/origin/main", "HEAD"],
    );
    git(
        dir.path(),
        &["update-ref", "refs/remotes/origin/HEAD", "HEAD"],
    );

    let commits = handler
        .get_commit_history(&CommitHistoryRequest {
            repo_path: dir.path().to_str().unwrap().to_string(),
            limit: Some(10),
            after_hash: None,
            offset: None,
            commit_date_mode: Default::default(),
            scope: CommitLogScope::CurrentCheckout,
            topo_order: false,
        })
        .expect("get commit history");

    let head_commit = commits
        .iter()
        .find(|commit| commit.hash == head_hash)
        .expect("head commit in history");
    assert!(
        head_commit
            .ref_decorations
            .iter()
            .any(|decoration| decoration.kind == CommitRefKind::LocalBranch
                && decoration.name == "main")
    );
    assert!(
        head_commit
            .ref_decorations
            .iter()
            .any(|decoration| decoration.kind == CommitRefKind::LocalBranch
                && decoration.name == "topic")
    );
    assert!(
        head_commit
            .ref_decorations
            .iter()
            .any(|decoration| decoration.kind == CommitRefKind::RemoteBranch
                && decoration.name == "origin/main")
    );
    assert!(
        head_commit
            .ref_decorations
            .iter()
            .any(|decoration| decoration.kind == CommitRefKind::Tag && decoration.name == "v-test")
    );
    assert!(
        !head_commit
            .ref_decorations
            .iter()
            .any(|decoration| decoration.name == "origin/HEAD")
    );
}

#[test]
fn cli_commit_history_includes_ref_decorations() {
    assert_commit_history_includes_ref_decorations(handler());
}

#[test]
fn gix_commit_history_includes_ref_decorations() {
    assert_commit_history_includes_ref_decorations(gix_handler());
}

#[test]
fn branches_includes_default_branch() {
    let dir = init_repo();
    let branches = handler()
        .get_branches(&repo_request(&dir))
        .expect("get_branches");
    let names: Vec<&str> = branches.iter().map(|b| b.name.as_str()).collect();
    assert!(names.contains(&"main"), "expected main, got {:?}", names);
}

#[test]
fn create_branch_appears_in_branch_list() {
    let dir = init_repo();
    handler()
        .create_branch(&CreateBranchRequest {
            repo_path: dir.path().to_str().unwrap().to_string(),
            branch_name: "feature/test".to_string(),
            base_ref: None,
            checkout_after_creation: None,
            track_remote: None,
            match_tracking_branch: None,
        })
        .expect("create_branch");
    let branches = handler()
        .get_branches(&repo_request(&dir))
        .expect("get_branches");
    assert!(branches.iter().any(|b| b.name == "feature/test"));
}

#[test]
fn delete_unmerged_branch_suggests_force_delete() {
    let dir = init_repo();
    git(dir.path(), &["switch", "-c", "feature/unmerged"]);
    write_file(dir.path(), "feature.txt", "feature");
    git(dir.path(), &["add", "feature.txt"]);
    git(dir.path(), &["commit", "-m", "feature commit"]);
    git(dir.path(), &["switch", "main"]);

    let error = handler()
        .delete_branch(&DeleteBranchRequest {
            repo_path: dir.path().to_str().unwrap().to_string(),
            branch_name: "feature/unmerged".to_string(),
            force: None,
        })
        .expect_err("delete unmerged branch");
    let message = error.to_string();

    assert!(message.contains("GITMUN_ERROR_UNMERGED_BRANCH_DELETE"));
    assert!(message.contains("feature/unmerged"));
}

#[test]
fn commit_history_respects_limit() {
    let dir = init_repo();
    for i in 0..5 {
        write_file(dir.path(), &format!("f{i}.txt"), "x");
        git(dir.path(), &["add", &format!("f{i}.txt")]);
        git(dir.path(), &["commit", "-m", &format!("commit {i}")]);
    }
    let commits = handler()
        .get_commit_history(&CommitHistoryRequest {
            repo_path: dir.path().to_str().unwrap().to_string(),
            limit: Some(3),
            after_hash: None,
            offset: None,
            commit_date_mode: Default::default(),
            scope: Default::default(),
            topo_order: false,
        })
        .expect("get_commit_history");
    assert_eq!(commits.len(), 3);
}

#[test]
fn commit_history_returns_commits_newest_first() {
    let dir = init_repo();
    for msg in ["first", "second", "third"] {
        write_file(dir.path(), &format!("{msg}.txt"), msg);
        git(dir.path(), &["add", "."]);
        git(dir.path(), &["commit", "-m", msg]);
    }
    let commits = handler()
        .get_commit_history(&CommitHistoryRequest {
            repo_path: dir.path().to_str().unwrap().to_string(),
            limit: Some(10),
            after_hash: None,
            offset: None,
            commit_date_mode: Default::default(),
            scope: Default::default(),
            topo_order: false,
        })
        .expect("get_commit_history");
    assert_eq!(commits[0].message, "third");
}

fn assert_commit_history_honours_mailmap<H: GitOperationHandler>(handler: H) {
    let dir = init_repo();
    commit_with_identities(
        dir.path(),
        "mailmap-history.txt",
        "mailmap history",
        ("Old Name", "old@example.test"),
        ("Old Name", "old@example.test"),
    );
    write_file(
        dir.path(),
        ".mailmap",
        "Canonical Name <canonical@example.test> Old Name <old@example.test>\n",
    );

    let commits = handler
        .get_commit_history(&history_request(&dir))
        .expect("get_commit_history");
    let commit = commits
        .iter()
        .find(|commit| commit.message == "mailmap history")
        .expect("mailmap history commit");

    assert_eq!(commit.author, "Canonical Name");
    assert_eq!(commit.author_email, "canonical@example.test");
}

#[test]
fn cli_commit_history_honours_mailmap() {
    assert_commit_history_honours_mailmap(handler());
}

#[test]
fn gix_commit_history_honours_mailmap() {
    assert_commit_history_honours_mailmap(gix_handler());
}

fn assert_commit_history_without_mailmap_keeps_raw_identity<H: GitOperationHandler>(handler: H) {
    let dir = init_repo();
    commit_with_identities(
        dir.path(),
        "raw-history.txt",
        "raw history",
        ("Old Name", "old@example.test"),
        ("Old Name", "old@example.test"),
    );

    let commits = handler
        .get_commit_history(&history_request(&dir))
        .expect("get_commit_history");
    let commit = commits
        .iter()
        .find(|commit| commit.message == "raw history")
        .expect("raw history commit");

    assert_eq!(commit.author, "Old Name");
    assert_eq!(commit.author_email, "old@example.test");
}

#[test]
fn cli_commit_history_without_mailmap_keeps_raw_identity() {
    assert_commit_history_without_mailmap_keeps_raw_identity(handler());
}

#[test]
fn gix_commit_history_without_mailmap_keeps_raw_identity() {
    assert_commit_history_without_mailmap_keeps_raw_identity(gix_handler());
}

#[test]
fn gix_commit_history_matches_git_log_order_for_merge_commits() {
    let dir = init_repo();
    let initial_date = [
        ("GIT_AUTHOR_DATE", "2026-04-01T09:00:00+01:00"),
        ("GIT_COMMITTER_DATE", "2026-04-01T09:00:00+01:00"),
    ];
    git_with_env(
        dir.path(),
        &["commit", "--amend", "--no-edit", "--allow-empty"],
        &initial_date,
    );

    git(dir.path(), &["checkout", "-b", "feature"]);
    write_file(dir.path(), "feature-a.txt", "feature a");
    git(dir.path(), &["add", "feature-a.txt"]);
    let feature_first_date = [
        ("GIT_AUTHOR_DATE", "2026-05-06T16:40:00+01:00"),
        ("GIT_COMMITTER_DATE", "2026-05-06T16:40:00+01:00"),
    ];
    git_with_env(
        dir.path(),
        &["commit", "-m", "feature first"],
        &feature_first_date,
    );

    write_file(dir.path(), "feature-b.txt", "feature b");
    git(dir.path(), &["add", "feature-b.txt"]);
    let feature_second_date = [
        ("GIT_AUTHOR_DATE", "2026-05-06T16:50:00+01:00"),
        ("GIT_COMMITTER_DATE", "2026-05-06T16:50:00+01:00"),
    ];
    git_with_env(
        dir.path(),
        &["commit", "-m", "feature second"],
        &feature_second_date,
    );

    git(dir.path(), &["checkout", "main"]);
    write_file(dir.path(), "main-older.txt", "main older");
    git(dir.path(), &["add", "main-older.txt"]);
    let main_older_date = [
        ("GIT_AUTHOR_DATE", "2026-04-27T14:34:55+01:00"),
        ("GIT_COMMITTER_DATE", "2026-04-27T14:34:55+01:00"),
    ];
    git_with_env(
        dir.path(),
        &["commit", "-m", "main older"],
        &main_older_date,
    );

    let merge_date = [
        ("GIT_AUTHOR_DATE", "2026-05-06T16:51:09+01:00"),
        ("GIT_COMMITTER_DATE", "2026-05-06T16:51:09+01:00"),
    ];
    git_with_env(
        dir.path(),
        &["merge", "--no-ff", "feature", "-m", "merge feature"],
        &merge_date,
    );

    let expected_messages: Vec<String> = git_stdout(dir.path(), &["log", "-5", "--format=%s"])
        .lines()
        .map(ToString::to_string)
        .collect();

    let history_request = |topo_order| CommitHistoryRequest {
        repo_path: dir.path().to_str().unwrap().to_string(),
        limit: Some(5),
        after_hash: None,
        offset: None,
        commit_date_mode: Default::default(),
        scope: Default::default(),
        topo_order,
    };

    let commits = gix_handler()
        .get_commit_history(&history_request(false))
        .expect("get gix commit history");
    let actual_messages: Vec<String> = commits
        .iter()
        .map(|commit| commit.message.clone())
        .collect();

    assert_eq!(actual_messages, expected_messages);

    let expected_topo_messages: Vec<String> =
        git_stdout(dir.path(), &["log", "--topo-order", "-5", "--format=%s"])
            .lines()
            .map(ToString::to_string)
            .collect();

    let cli_topo_commits = handler()
        .get_commit_history(&history_request(true))
        .expect("get cli topo commit history");
    let cli_topo_messages: Vec<String> = cli_topo_commits
        .iter()
        .map(|commit| commit.message.clone())
        .collect();
    assert_eq!(cli_topo_messages, expected_topo_messages);

    let gix_topo_commits = gix_handler()
        .get_commit_history(&history_request(true))
        .expect("get gix topo commit history");
    let gix_topo_messages: Vec<String> = gix_topo_commits
        .iter()
        .map(|commit| commit.message.clone())
        .collect();
    assert_eq!(gix_topo_messages, expected_topo_messages);
}

// commit_details: CLI handler

#[test]
fn cli_commit_details_basic_fields() {
    let dir = init_repo();
    let hash = head_hash(dir.path());

    let details = handler()
        .get_commit_details(&details_request(&dir, &hash))
        .expect("get_commit_details");

    assert_eq!(details.hash, hash);
    assert_eq!(details.author, "Gitmun Test");
    assert_eq!(details.author_email, "test@gitmun.test");
    assert!(!details.author_date.is_empty());
    assert!(details.body.is_empty());
    assert!(details.trailers.is_empty());
    assert!(details.tags.is_empty());
}

fn assert_commit_details_honours_mailmap<H: GitOperationHandler>(handler: H) {
    let dir = init_repo();
    let hash = commit_with_identities(
        dir.path(),
        "mailmap-details.txt",
        "mailmap details",
        ("Old Author", "old-author@example.test"),
        ("Old Committer", "old-committer@example.test"),
    );
    write_file(
        dir.path(),
        ".mailmap",
        "Canonical Author <canonical-author@example.test> <old-author@example.test>\n\
         Canonical Committer <canonical-committer@example.test> Old Committer <old-committer@example.test>\n",
    );

    let details = handler
        .get_commit_details(&details_request(&dir, &hash))
        .expect("get_commit_details");

    assert_eq!(details.author, "Canonical Author");
    assert_eq!(details.author_email, "canonical-author@example.test");
    assert_eq!(details.committer, "Canonical Committer");
    assert_eq!(details.committer_email, "canonical-committer@example.test");
}

#[test]
fn cli_commit_details_honours_mailmap() {
    assert_commit_details_honours_mailmap(handler());
}

#[test]
fn gix_commit_details_honours_mailmap() {
    assert_commit_details_honours_mailmap(gix_handler());
}

fn assert_commit_details_without_mailmap_keeps_raw_identity<H: GitOperationHandler>(handler: H) {
    let dir = init_repo();
    let hash = commit_with_identities(
        dir.path(),
        "raw-details.txt",
        "raw details",
        ("Old Author", "old-author@example.test"),
        ("Old Committer", "old-committer@example.test"),
    );

    let details = handler
        .get_commit_details(&details_request(&dir, &hash))
        .expect("get_commit_details");

    assert_eq!(details.author, "Old Author");
    assert_eq!(details.author_email, "old-author@example.test");
    assert_eq!(details.committer, "Old Committer");
    assert_eq!(details.committer_email, "old-committer@example.test");
}

#[test]
fn cli_commit_details_without_mailmap_keeps_raw_identity() {
    assert_commit_details_without_mailmap_keeps_raw_identity(handler());
}

#[test]
fn gix_commit_details_without_mailmap_keeps_raw_identity() {
    assert_commit_details_without_mailmap_keeps_raw_identity(gix_handler());
}

#[test]
fn cli_commit_details_parent_hash() {
    let dir = init_repo();
    let first_hash = head_hash(dir.path());
    write_file(dir.path(), "a.txt", "hi");
    git(dir.path(), &["add", "a.txt"]);
    git(dir.path(), &["commit", "-m", "second"]);
    let second_hash = head_hash(dir.path());

    let details = handler()
        .get_commit_details(&details_request(&dir, &second_hash))
        .expect("get_commit_details");

    assert_eq!(details.parent_hashes.len(), 1);
    assert_eq!(details.parent_hashes[0], first_hash);
}

#[test]
fn analyze_pull_reports_up_to_date() {
    let (_remote, local) = init_remote_with_clone();
    let analysis = handler()
        .analyze_pull(&repo_request(&local))
        .expect("analyze_pull");

    assert_eq!(analysis.current_branch.as_deref(), Some("main"));
    assert_eq!(analysis.upstream_branch.as_deref(), Some("origin/main"));
    assert_eq!(analysis.ahead, 0);
    assert_eq!(analysis.behind, 0);
    assert!(matches!(
        analysis.state,
        gitmun_lib::git::types::PullState::UpToDate
    ));
}

#[test]
fn analyze_pull_reports_behind_only() {
    let (remote, local) = init_remote_with_clone();
    let peer = TempDir::new().expect("create peer dir");
    git(
        Path::new("."),
        &[
            "clone",
            remote.path().to_str().unwrap(),
            peer.path().to_str().unwrap(),
        ],
    );
    git(peer.path(), &["config", "user.email", "peer@gitmun.test"]);
    git(peer.path(), &["config", "user.name", "Peer"]);
    git(peer.path(), &["config", "commit.gpgsign", "false"]);
    write_file(peer.path(), "peer.txt", "remote");
    git(peer.path(), &["add", "peer.txt"]);
    git(peer.path(), &["commit", "-m", "remote commit"]);
    git(peer.path(), &["push", "origin", "main"]);
    git(local.path(), &["fetch", "origin"]);

    let analysis = handler()
        .analyze_pull(&repo_request(&local))
        .expect("analyze_pull");

    assert_eq!(analysis.ahead, 0);
    assert_eq!(analysis.behind, 1);
    assert!(matches!(
        analysis.state,
        gitmun_lib::git::types::PullState::BehindOnly
    ));
}

#[test]
fn analyze_pull_reports_divergent() {
    let (remote, local) = init_remote_with_clone();
    let peer = TempDir::new().expect("create peer dir");
    git(
        Path::new("."),
        &[
            "clone",
            remote.path().to_str().unwrap(),
            peer.path().to_str().unwrap(),
        ],
    );
    git(peer.path(), &["config", "user.email", "peer@gitmun.test"]);
    git(peer.path(), &["config", "user.name", "Peer"]);
    git(peer.path(), &["config", "commit.gpgsign", "false"]);
    write_file(peer.path(), "peer.txt", "remote");
    git(peer.path(), &["add", "peer.txt"]);
    git(peer.path(), &["commit", "-m", "remote commit"]);
    git(peer.path(), &["push", "origin", "main"]);

    write_file(local.path(), "local.txt", "local");
    git(local.path(), &["add", "local.txt"]);
    git(local.path(), &["commit", "-m", "local commit"]);
    git(local.path(), &["fetch", "origin"]);

    let analysis = handler()
        .analyze_pull(&repo_request(&local))
        .expect("analyze_pull");

    assert_eq!(analysis.ahead, 1);
    assert_eq!(analysis.behind, 1);
    assert!(matches!(
        analysis.state,
        gitmun_lib::git::types::PullState::Divergent
    ));
}

#[test]
fn analyze_pull_reports_dirty_worktree_without_hiding_branch_state() {
    let (_remote, local) = init_remote_with_clone();
    write_file(local.path(), "seed.txt", "changed");

    let analysis = handler()
        .analyze_pull(&repo_request(&local))
        .expect("analyze_pull");

    assert!(analysis.has_working_tree_changes);
    assert!(matches!(
        analysis.state,
        gitmun_lib::git::types::PullState::UpToDate
    ));
}

#[test]
fn push_changes_classifies_non_fast_forward() {
    let (remote, local) = init_remote_with_clone();
    let peer = TempDir::new().expect("create peer dir");
    git(
        Path::new("."),
        &[
            "clone",
            remote.path().to_str().unwrap(),
            peer.path().to_str().unwrap(),
        ],
    );
    git(peer.path(), &["config", "user.email", "peer@gitmun.test"]);
    git(peer.path(), &["config", "user.name", "Peer"]);
    git(peer.path(), &["config", "commit.gpgsign", "false"]);
    write_file(peer.path(), "peer.txt", "remote");
    git(peer.path(), &["add", "peer.txt"]);
    git(peer.path(), &["commit", "-m", "remote commit"]);
    git(peer.path(), &["push", "origin", "main"]);

    write_file(local.path(), "local.txt", "local");
    git(local.path(), &["add", "local.txt"]);
    git(local.path(), &["commit", "-m", "local commit"]);

    let result = handler()
        .push_changes(&push_request(&local))
        .expect("push_changes");

    assert!(!result.success);
    let interpreted = result.interpreted_error.expect("interpreted error");
    assert_eq!(interpreted.category, GitErrorCategory::NonFastForward);
    assert!(interpreted.confidence >= 0.9);
    assert!(
        result
            .output
            .as_deref()
            .is_some_and(|output| output.contains("[rejected]") || output.contains("fetch first")),
        "raw Git output is preserved"
    );
    let rejection = result.rejection.expect("push rejection");
    assert!(matches!(rejection.kind, PushFailureKind::NonFastForward));
}

#[test]
fn publish_branch_sets_upstream() {
    let (_remote, local) = init_remote_with_clone();
    git(local.path(), &["switch", "-c", "feature/publish"]);
    write_file(local.path(), "publish.txt", "publish");
    git(local.path(), &["add", "publish.txt"]);
    git(local.path(), &["commit", "-m", "publish branch"]);

    let mut request = push_request(&local);
    request.remote = Some("origin".to_string());
    request.remote_branch = Some("feature/publish".to_string());
    request.set_upstream = true;

    let result = handler().push_changes(&request).expect("publish branch");

    assert!(result.success);
    assert_eq!(result.message, "Published branch to origin/feature/publish");
    assert_eq!(
        git_stdout(
            local.path(),
            &[
                "rev-parse",
                "--abbrev-ref",
                "--symbolic-full-name",
                "@{upstream}"
            ],
        ),
        "origin/feature/publish"
    );
}

#[test]
fn publish_branch_can_target_non_origin_remote() {
    let (_remote, local) = init_remote_with_clone();
    let backup = TempDir::new().expect("create backup remote");
    git(backup.path(), &["init", "--bare", "-b", "main"]);
    git(
        local.path(),
        &["remote", "add", "backup", backup.path().to_str().unwrap()],
    );
    git(local.path(), &["switch", "-c", "feature/backup"]);
    write_file(local.path(), "backup.txt", "backup");
    git(local.path(), &["add", "backup.txt"]);
    git(local.path(), &["commit", "-m", "backup branch"]);

    let mut request = push_request(&local);
    request.remote = Some("backup".to_string());
    request.remote_branch = Some("feature/backup".to_string());
    request.set_upstream = true;

    let result = handler().push_changes(&request).expect("publish branch");

    assert!(result.success);
    assert_eq!(
        git_stdout(
            local.path(),
            &[
                "rev-parse",
                "--abbrev-ref",
                "--symbolic-full-name",
                "@{upstream}"
            ],
        ),
        "backup/feature/backup"
    );
}

#[test]
fn set_branch_upstream_changes_tracking_without_push() {
    let (_remote, local) = init_remote_with_clone();
    let backup = TempDir::new().expect("create backup remote");
    git(backup.path(), &["init", "--bare", "-b", "main"]);
    git(
        local.path(),
        &["remote", "add", "backup", backup.path().to_str().unwrap()],
    );
    git(local.path(), &["push", "backup", "main"]);

    let result = handler()
        .set_branch_upstream(&SetBranchUpstreamRequest {
            repo_path: local.path().to_str().unwrap().to_string(),
            branch_name: "main".to_string(),
            remote: "backup".to_string(),
            remote_branch: "main".to_string(),
        })
        .expect("set_branch_upstream");

    assert_eq!(result.message, "Set upstream for 'main' to 'backup/main'");
    assert_eq!(
        git_stdout(
            local.path(),
            &[
                "rev-parse",
                "--abbrev-ref",
                "--symbolic-full-name",
                "@{upstream}"
            ],
        ),
        "backup/main"
    );
}

#[test]
fn get_branches_marks_missing_upstream() {
    let (_remote, local) = init_remote_with_clone();
    git(
        local.path(),
        &["update-ref", "-d", "refs/remotes/origin/main"],
    );

    let branches = handler()
        .get_branches(&repo_request(&local))
        .expect("get_branches");
    let main = branches
        .into_iter()
        .find(|branch| branch.name == "main")
        .expect("main branch");

    assert_eq!(main.upstream.as_deref(), Some("origin/main"));
    assert!(matches!(
        main.upstream_status,
        gitmun_lib::git::types::UpstreamStatus::Missing
    ));
}

#[test]
fn push_without_upstream_returns_publish_guidance() {
    let (_remote, local) = init_remote_with_clone();
    git(local.path(), &["switch", "-c", "feature/no-upstream"]);
    write_file(local.path(), "no-upstream.txt", "publish me");
    git(local.path(), &["add", "no-upstream.txt"]);
    git(local.path(), &["commit", "-m", "no upstream"]);

    let result = handler()
        .push_changes(&push_request(&local))
        .expect("push_changes");

    assert!(!result.success);
    let interpreted = result.interpreted_error.expect("interpreted error");
    assert_eq!(interpreted.category, GitErrorCategory::NoUpstream);
    assert_eq!(interpreted.suggested_actions, vec!["set-upstream"]);
    assert!(
        result
            .output
            .as_deref()
            .is_some_and(|output| output.contains("no upstream branch")),
        "raw Git output is preserved"
    );
    let rejection = result.rejection.expect("push rejection");
    assert!(matches!(rejection.kind, PushFailureKind::NoUpstream));
}

#[test]
fn push_with_mismatched_upstream_returns_repair_guidance() {
    let (_remote, local) = init_remote_with_clone();
    git(
        local.path(),
        &["config", "branch.main.merge", "refs/heads/missing"],
    );

    let result = handler()
        .push_changes(&push_request(&local))
        .expect("push_changes");

    assert!(!result.success);
    let interpreted = result.interpreted_error.expect("interpreted error");
    assert_eq!(interpreted.category, GitErrorCategory::UpstreamMissing);
    assert!(
        interpreted
            .suggested_actions
            .contains(&"repair-upstream".to_string())
    );
    let rejection = result.rejection.expect("push rejection");
    assert!(matches!(rejection.kind, PushFailureKind::UpstreamMissing));
    assert!(
        result
            .output
            .as_deref()
            .is_some_and(|output| output.contains("upstream branch")),
        "raw Git output is preserved"
    );
}

#[test]
fn push_to_unresolvable_remote_returns_network_guidance() {
    let (_remote, local) = init_remote_with_clone();
    write_file(local.path(), "network.txt", "network");
    git(local.path(), &["add", "network.txt"]);
    git(local.path(), &["commit", "-m", "network"]);
    git(
        local.path(),
        &[
            "config",
            "core.sshCommand",
            "sh -c 'echo \"ssh: Could not resolve hostname example.invalid: Name or service not known\" >&2; exit 255'",
        ],
    );
    git(
        local.path(),
        &[
            "remote",
            "set-url",
            "origin",
            "ssh://git@example.invalid/repo.git",
        ],
    );

    let result = handler()
        .push_changes(&push_request(&local))
        .expect("push_changes");

    assert!(!result.success);
    let interpreted = result.interpreted_error.expect("interpreted error");
    assert_eq!(interpreted.category, GitErrorCategory::Network);
    assert!(
        result
            .output
            .as_deref()
            .is_some_and(|output| output.contains("Could not resolve hostname")),
        "raw Git output is preserved"
    );
}

#[test]
fn force_with_lease_push_succeeds_when_plain_push_would_reject() {
    let (_remote, local) = init_remote_with_clone();
    write_file(local.path(), "seed.txt", "updated");
    git(local.path(), &["add", "seed.txt"]);
    git(local.path(), &["commit", "--amend", "-m", "seed updated"]);

    let rejected = handler()
        .push_changes(&push_request(&local))
        .expect("plain push");
    assert!(!rejected.success);

    let mut request = push_request(&local);
    request.force_with_lease = true;
    request.remote = Some("origin".into());
    request.remote_branch = Some("main".into());
    request.review = Some(CliGitHandler::review_remote(local.path(), "origin", "refs/heads/main", true).unwrap());

    let forced = handler()
        .push_changes(&request)
        .expect("force-with-lease push");

    assert!(forced.success);
}

#[test]
fn status_detects_remote_tracking_merge_branch_from_merge_msg() {
    let dir = init_repo();
    let git_dir = dir.path().join(".git");
    fs::write(
        git_dir.join("MERGE_HEAD"),
        format!("{}\n", head_hash(dir.path())),
    )
    .expect("write MERGE_HEAD");
    fs::write(
        git_dir.join("MERGE_MSG"),
        "Merge remote-tracking branch 'origin/main' into main\n",
    )
    .expect("write MERGE_MSG");

    let cli_status = handler()
        .get_repo_status(&repo_request(&dir))
        .expect("cli get_repo_status");
    assert!(cli_status.merge_in_progress);
    assert_eq!(cli_status.merge_head_branch.as_deref(), Some("origin/main"));

    let gix_status = gix_handler()
        .get_repo_status(&repo_request(&dir))
        .expect("gix get_repo_status");
    assert!(gix_status.merge_in_progress);
    assert_eq!(gix_status.merge_head_branch.as_deref(), Some("origin/main"));
}

#[test]
fn cli_commit_details_trailers_parsed() {
    let dir = init_repo();
    git(
        dir.path(),
        &[
            "commit",
            "--allow-empty",
            "-m",
            "subject",
            "-m",
            "Reviewed-by: Alice <a@b.com>",
        ],
    );
    let hash = head_hash(dir.path());

    let details = handler()
        .get_commit_details(&details_request(&dir, &hash))
        .expect("get_commit_details");

    assert!(details.body.is_empty());
    assert_eq!(details.trailers.len(), 1);
    assert_eq!(details.trailers[0].key, "Reviewed-by");
    assert_eq!(details.trailers[0].value, "Alice <a@b.com>");
}

#[test]
fn cli_commit_details_no_trailers() {
    let dir = init_repo();
    git(
        dir.path(),
        &["commit", "--allow-empty", "-m", "plain message"],
    );
    let hash = head_hash(dir.path());

    let details = handler()
        .get_commit_details(&details_request(&dir, &hash))
        .expect("get_commit_details");

    assert!(details.body.is_empty());
    assert!(details.trailers.is_empty());
}

#[test]
fn commit_details_backends_return_identical_body_and_trailers() {
    let dir = init_repo();
    git(
        dir.path(),
        &[
            "commit",
            "--allow-empty",
            "-m",
            "subject",
            "-m",
            "First paragraph.\n\nSecond paragraph.\n\nReviewed-by: Alice <a@b.com>\nSigned-off-by: Bob <b@example.com>",
        ],
    );
    let hash = head_hash(dir.path());
    let request = details_request(&dir, &hash);

    let cli_details = handler()
        .get_commit_details(&request)
        .expect("get CLI commit details");
    let gix_details = gix_handler()
        .get_commit_details(&request)
        .expect("get gix commit details");

    assert_eq!(cli_details.body, "First paragraph.\n\nSecond paragraph.");
    assert_eq!(gix_details.body, cli_details.body);
    assert_eq!(cli_details.trailers.len(), 2);
    assert_eq!(gix_details.trailers.len(), cli_details.trailers.len());
    for (cli_trailer, gix_trailer) in cli_details.trailers.iter().zip(gix_details.trailers.iter()) {
        assert_eq!(gix_trailer.key, cli_trailer.key);
        assert_eq!(gix_trailer.value, cli_trailer.value);
    }
}

#[test]
fn cli_commit_details_tagged_commit() {
    let dir = init_repo();
    let hash = head_hash(dir.path());
    git(dir.path(), &["tag", "v1.0", &hash]);

    let details = handler()
        .get_commit_details(&details_request(&dir, &hash))
        .expect("get_commit_details");

    assert!(details.tags.contains(&"v1.0".to_string()));
}

#[test]
fn cli_commit_details_merge_has_two_parents() {
    let dir = init_repo();
    git(dir.path(), &["checkout", "-b", "feature"]);
    write_file(dir.path(), "feature.txt", "x");
    git(dir.path(), &["add", "feature.txt"]);
    git(dir.path(), &["commit", "-m", "feature commit"]);
    git(dir.path(), &["checkout", "-"]);
    git(
        dir.path(),
        &["merge", "--no-ff", "feature", "-m", "merge feature"],
    );
    let merge_hash = head_hash(dir.path());

    let details = handler()
        .get_commit_details(&details_request(&dir, &merge_hash))
        .expect("get_commit_details");

    assert_eq!(details.parent_hashes.len(), 2);
}

#[test]
fn cli_commit_details_empty_hash_returns_error() {
    let dir = init_repo();
    let result = handler().get_commit_details(&CommitDetailsRequest {
        repo_path: dir.path().to_str().unwrap().to_string(),
        commit_hash: "".to_string(),
    });
    assert!(result.is_err());
}

// commit_details: gix handler

#[test]
fn gix_commit_details_basic_fields() {
    let dir = init_repo();
    let hash = head_hash(dir.path());

    let details = gix_handler()
        .get_commit_details(&details_request(&dir, &hash))
        .expect("get_commit_details");

    assert_eq!(details.hash, hash);
    assert_eq!(details.author, "Gitmun Test");
    assert_eq!(details.author_email, "test@gitmun.test");
    assert!(!details.author_date.is_empty());
    assert!(details.body.is_empty());
    assert!(details.trailers.is_empty());
    assert!(details.tags.is_empty());
}

#[test]
fn gix_commit_details_parent_hash() {
    let dir = init_repo();
    let first_hash = head_hash(dir.path());
    write_file(dir.path(), "a.txt", "hi");
    git(dir.path(), &["add", "a.txt"]);
    git(dir.path(), &["commit", "-m", "second"]);
    let second_hash = head_hash(dir.path());

    let details = gix_handler()
        .get_commit_details(&details_request(&dir, &second_hash))
        .expect("get_commit_details");

    assert_eq!(details.parent_hashes.len(), 1);
    assert_eq!(details.parent_hashes[0], first_hash);
}

#[test]
fn gix_commit_details_trailers_parsed() {
    let dir = init_repo();
    git(
        dir.path(),
        &[
            "commit",
            "--allow-empty",
            "-m",
            "subject",
            "-m",
            "Reviewed-by: Alice <a@b.com>",
        ],
    );
    let hash = head_hash(dir.path());

    let details = gix_handler()
        .get_commit_details(&details_request(&dir, &hash))
        .expect("get_commit_details");

    assert!(details.body.is_empty());
    assert_eq!(details.trailers.len(), 1);
    assert_eq!(details.trailers[0].key, "Reviewed-by");
    assert_eq!(details.trailers[0].value, "Alice <a@b.com>");
}

#[test]
fn gix_commit_details_no_trailers() {
    let dir = init_repo();
    git(
        dir.path(),
        &["commit", "--allow-empty", "-m", "plain message"],
    );
    let hash = head_hash(dir.path());

    let details = gix_handler()
        .get_commit_details(&details_request(&dir, &hash))
        .expect("get_commit_details");

    assert!(details.body.is_empty());
    assert!(details.trailers.is_empty());
}

#[test]
fn gix_commit_details_tagged_commit() {
    let dir = init_repo();
    let hash = head_hash(dir.path());
    git(dir.path(), &["tag", "v1.0", &hash]);

    let details = gix_handler()
        .get_commit_details(&details_request(&dir, &hash))
        .expect("get_commit_details");

    assert!(details.tags.contains(&"v1.0".to_string()));
}

#[test]
fn gix_commit_details_merge_has_two_parents() {
    let dir = init_repo();
    git(dir.path(), &["checkout", "-b", "feature"]);
    write_file(dir.path(), "feature.txt", "x");
    git(dir.path(), &["add", "feature.txt"]);
    git(dir.path(), &["commit", "-m", "feature commit"]);
    git(dir.path(), &["checkout", "-"]);
    git(
        dir.path(),
        &["merge", "--no-ff", "feature", "-m", "merge feature"],
    );
    let merge_hash = head_hash(dir.path());

    let details = gix_handler()
        .get_commit_details(&details_request(&dir, &merge_hash))
        .expect("get_commit_details");

    assert_eq!(details.parent_hashes.len(), 2);
}

#[test]
fn gix_commit_details_invalid_hash_returns_error() {
    let dir = init_repo();
    let result = gix_handler().get_commit_details(&CommitDetailsRequest {
        repo_path: dir.path().to_str().unwrap().to_string(),
        commit_hash: "notahash".to_string(),
    });
    assert!(result.is_err());
}

#[test]
fn inactive_branch_push_and_pull_preserve_current_worktree() {
    use gitmun_lib::git::types::{BranchPullState, PullBranchRequest};
    let remote = TempDir::new().unwrap();
    git(remote.path(), &["init", "--bare"]);
    let local = init_repo();
    let path = local.path();
    git(
        path,
        &["remote", "add", "origin", remote.path().to_str().unwrap()],
    );
    git(path, &["branch", "feature"]);
    let mut push = push_request(&local);
    push.branch_name = Some("feature".to_string());
    push.remote = Some("origin".to_string());
    push.remote_branch = Some("other-name".to_string());
    push.set_upstream = true;
    assert!(handler().push_changes(&push).unwrap().success);
    assert_eq!(
        git_stdout(path, &["rev-parse", "feature"]),
        git_stdout(remote.path(), &["rev-parse", "refs/heads/other-name"])
    );
    let pull = PullBranchRequest {
        repo_path: path.to_str().unwrap().to_string(),
        branch_name: "feature".to_string(),
    };
    assert!(matches!(
        handler().pull_branch(&pull).unwrap().state,
        BranchPullState::UpToDate
    ));
    let second = TempDir::new().unwrap();
    git(
        second.path(),
        &["clone", remote.path().to_str().unwrap(), "."],
    );
    git(second.path(), &["config", "user.email", "test@gitmun.test"]);
    git(second.path(), &["config", "user.name", "Gitmun Test"]);
    git(second.path(), &["checkout", "other-name"]);
    git(second.path(), &["commit", "--allow-empty", "-m", "advance"]);
    git(second.path(), &["push", "origin", "other-name"]);
    write_file(path, "staged.txt", "staged");
    git(path, &["add", "staged.txt"]);
    write_file(path, "staged.txt", "unstaged");
    write_file(path, "untracked.txt", "untracked");
    let head = git_stdout(path, &["rev-parse", "HEAD"]);
    let index = fs::read(path.join(".git/index")).unwrap();
    assert!(matches!(
        handler().pull_branch(&pull).unwrap().state,
        BranchPullState::Updated
    ));
    assert_eq!(head, git_stdout(path, &["rev-parse", "HEAD"]));
    assert_eq!(index, fs::read(path.join(".git/index")).unwrap());
    assert_eq!(read_file(path, "staged.txt"), "unstaged");
    assert_eq!(read_file(path, "untracked.txt"), "untracked");
    assert_eq!(
        git_stdout(path, &["rev-parse", "feature"]),
        git_stdout(second.path(), &["rev-parse", "HEAD"])
    );
    push.remote = None;
    push.remote_branch = None;
    push.set_upstream = false;
    assert!(handler().push_changes(&push).unwrap().success);
    let worktree = TempDir::new().unwrap();
    git(
        path,
        &[
            "worktree",
            "add",
            worktree.path().to_str().unwrap(),
            "feature",
        ],
    );
    assert!(
        handler()
            .pull_branch(&pull)
            .unwrap_err()
            .to_string()
            .contains("GITMUN_BRANCH_CHECKED_OUT")
    );
}

#[test]
fn inactive_branch_pull_reports_ahead_divergent_and_missing_upstream() {
    use gitmun_lib::git::types::{BranchPullState, PullBranchRequest};
    let remote = TempDir::new().unwrap();
    git(remote.path(), &["init", "--bare"]);
    let local = init_repo();
    let path = local.path();
    git(
        path,
        &["remote", "add", "origin", remote.path().to_str().unwrap()],
    );
    git(path, &["branch", "feature"]);
    git(path, &["push", "-u", "origin", "feature"]);
    let pull = PullBranchRequest {
        repo_path: path.to_str().unwrap().to_string(),
        branch_name: "feature".to_string(),
    };
    git(path, &["checkout", "feature"]);
    git(path, &["commit", "--allow-empty", "-m", "local"]);
    git(path, &["checkout", "main"]);
    assert!(matches!(
        handler().pull_branch(&pull).unwrap().state,
        BranchPullState::AheadOnly
    ));
    let second = TempDir::new().unwrap();
    git(
        second.path(),
        &["clone", remote.path().to_str().unwrap(), "."],
    );
    git(second.path(), &["config", "user.email", "test@gitmun.test"]);
    git(second.path(), &["config", "user.name", "Gitmun Test"]);
    git(second.path(), &["checkout", "feature"]);
    git(second.path(), &["commit", "--allow-empty", "-m", "remote"]);
    git(second.path(), &["push", "origin", "feature"]);
    write_file(path, "staged.txt", "staged");
    git(path, &["add", "staged.txt"]);
    write_file(path, "staged.txt", "unstaged");
    write_file(path, "untracked.txt", "untracked");
    let head = git_stdout(path, &["rev-parse", "HEAD"]);
    let index = fs::read(path.join(".git/index")).unwrap();
    assert!(
        handler()
            .pull_branch(&pull)
            .unwrap_err()
            .to_string()
            .contains("GITMUN_BRANCH_DIVERGENT")
    );
    let mut push = push_request(&local);
    push.branch_name = Some("feature".to_string());
    push.force_with_lease = true;
    let rejected = handler()
        .push_changes_with_progress(&push, false, Arc::new(|_| {}))
        .unwrap();
    match rejected {
        GitHookAttemptResult::Completed { result, .. } => {
            assert!(!result.success);
            assert_eq!(
                result.rejection.unwrap().current_branch.as_deref(),
                Some("feature")
            );
        }
        _ => panic!("expected rejected push result"),
    }
    assert_eq!(
        git_stdout(remote.path(), &["rev-parse", "refs/heads/feature"]),
        git_stdout(second.path(), &["rev-parse", "HEAD"])
    );
    assert_eq!(head, git_stdout(path, &["rev-parse", "HEAD"]));
    assert_eq!(index, fs::read(path.join(".git/index")).unwrap());
    assert_eq!(read_file(path, "staged.txt"), "unstaged");
    assert_eq!(read_file(path, "untracked.txt"), "untracked");
    git(path, &["push", "origin", "--delete", "feature"]);
    assert!(
        handler()
            .pull_branch(&pull)
            .unwrap_err()
            .to_string()
            .contains("GITMUN_BRANCH_UPSTREAM_MISSING")
    );
    git(path, &["config", "--unset", "branch.feature.remote"]);
    assert!(
        handler()
            .pull_branch(&pull)
            .unwrap_err()
            .to_string()
            .contains("GITMUN_BRANCH_NO_UPSTREAM")
    );
}

#[cfg(unix)]
#[test]
fn inactive_branch_progress_push_retries_hook_with_selected_source() {
    let remote = TempDir::new().unwrap();
    git(remote.path(), &["init", "--bare"]);
    let local = init_repo();
    let path = local.path();
    git(
        path,
        &["remote", "add", "origin", remote.path().to_str().unwrap()],
    );
    git(path, &["checkout", "-b", "feature"]);
    git(path, &["commit", "--allow-empty", "-m", "feature"]);
    let feature = git_stdout(path, &["rev-parse", "HEAD"]);
    git(path, &["checkout", "main"]);
    install_hook(path, "pre-push", "#!/bin/sh\nexit 1\n");
    let mut push = push_request(&local);
    push.branch_name = Some("feature".to_string());
    push.remote = Some("origin".to_string());
    push.remote_branch = Some("published-name".to_string());
    push.set_upstream = true;
    assert!(matches!(
        handler()
            .push_changes_with_progress(&push, false, Arc::new(|_| {}))
            .unwrap(),
        GitHookAttemptResult::HookRejected {
            bypass_supported: true,
            ..
        }
    ));
    assert!(
        matches!(handler().push_changes_with_progress(&push, true, Arc::new(|_| {})).unwrap(), GitHookAttemptResult::Completed { result, .. } if result.success)
    );
    assert_eq!(
        feature,
        git_stdout(remote.path(), &["rev-parse", "refs/heads/published-name"])
    );
    assert_ne!(feature, git_stdout(path, &["rev-parse", "HEAD"]));
}

#[test]
fn branch_operations_reject_invalid_and_checked_out_targets() {
    use gitmun_lib::git::types::PullBranchRequest;
    let local = init_repo();
    let mut push = push_request(&local);
    push.branch_name = Some("missing".to_string());
    assert!(
        handler()
            .push_changes_with_progress(&push, false, Arc::new(|_| {}))
            .unwrap_err()
            .to_string()
            .contains("GITMUN_BRANCH_INVALID")
    );
    let mut pull = PullBranchRequest {
        repo_path: local.path().to_str().unwrap().to_string(),
        branch_name: "missing".to_string(),
    };
    assert!(
        handler()
            .pull_branch(&pull)
            .unwrap_err()
            .to_string()
            .contains("GITMUN_BRANCH_INVALID")
    );
    pull.branch_name = "main".to_string();
    assert!(
        handler()
            .pull_branch(&pull)
            .unwrap_err()
            .to_string()
            .contains("GITMUN_BRANCH_CHECKED_OUT")
    );
}

fn quick_pull_request(local: &TempDir, strategy: PullStrategy) -> PullStrategyRequest {
    PullStrategyRequest {
        repo_path: local.path().to_string_lossy().into_owned(),
        strategy,
    }
}

fn run_current_pull(
    local: &TempDir,
    strategy: PullStrategy,
    quick: bool,
) -> gitmun_lib::git::error::GitResult<GitHookAttemptResult<PullResult>> {
    handler().quick_pull_with_progress(
        &quick_pull_request(local, strategy),
        quick,
        "main",
        "origin/main",
        false,
        Arc::new(|_| {}),
        &|_| {},
    )
}

fn quick_pull_fixture() -> (TempDir, TempDir, TempDir) {
    let (remote, local) = init_remote_with_clone();
    let peer = clone_test_remote(&remote);
    write_file(peer.path(), "incoming.txt", "incoming\n");
    git(peer.path(), &["add", "incoming.txt"]);
    git(peer.path(), &["commit", "-m", "incoming"]);
    git(peer.path(), &["push", "origin", "main"]);
    git(local.path(), &["fetch", "origin"]);
    (remote, local, peer)
}

#[test]
fn quick_pull_restores_index_worktree_and_untracked_files() {
    let (_remote, local, peer) = quick_pull_fixture();
    write_file(local.path(), "older.txt", "older stash\n");
    git(
        local.path(),
        &["stash", "push", "--include-untracked", "-m", "older"],
    );
    let older_stash = git_stdout(local.path(), &["rev-parse", "refs/stash"]);
    write_file(local.path(), "seed.txt", "staged\n");
    git(local.path(), &["add", "seed.txt"]);
    write_file(local.path(), "seed.txt", "staged and unstaged\n");
    write_file(local.path(), "untracked.txt", "untracked\n");
    fs::write(local.path().join(".git/info/exclude"), "ignored.txt\n").unwrap();
    write_file(local.path(), "ignored.txt", "ignored\n");

    let stages = Mutex::new(Vec::new());
    let result = handler()
        .quick_pull_with_progress(
            &quick_pull_request(&local, PullStrategy::FfOnly),
            true,
            "main",
            "origin/main",
            false,
            Arc::new(|_| {}),
            &|stage| stages.lock().unwrap().push(stage.to_owned()),
        )
        .expect("quick pull");
    assert_eq!(
        *stages.lock().unwrap(),
        ["stashing", "pulling", "restoring"]
    );
    let wire = serde_json::to_value(&result).unwrap();
    assert_eq!(wire["result"]["outcome"], "integrated");
    assert_eq!(wire["result"]["backendUsed"], "git-cli");
    assert_eq!(wire["result"]["restore"], "restored");
    assert!(wire["result"]["stashOid"].is_string());
    assert!(
        matches!(result, GitHookAttemptResult::Completed { ref result, .. }
        if result.outcome == PullOutcome::Integrated
            && result.restore == Some(quick_pull::RestoreOutcome::Restored))
    );
    assert_eq!(head_hash(local.path()), head_hash(peer.path()));
    assert_eq!(git_stdout(local.path(), &["show", ":seed.txt"]), "staged");
    assert_eq!(read_file(local.path(), "seed.txt"), "staged and unstaged\n");
    assert_eq!(read_file(local.path(), "untracked.txt"), "untracked\n");
    assert_eq!(read_file(local.path(), "ignored.txt"), "ignored\n");
    assert_eq!(
        git_stdout(local.path(), &["rev-parse", "refs/stash"]),
        older_stash
    );
    assert_eq!(
        git_stdout(local.path(), &["stash", "list", "--format=%H"])
            .lines()
            .count(),
        1
    );
    assert!(quick_pull::inspect(local.path()).unwrap().is_none());
}

#[test]
fn quick_pull_keeps_stash_when_restoration_conflicts() {
    let (remote, local) = init_remote_with_clone();
    let peer = clone_test_remote(&remote);
    write_file(peer.path(), "seed.txt", "remote\n");
    git(peer.path(), &["add", "seed.txt"]);
    git(peer.path(), &["commit", "-m", "remote"]);
    git(peer.path(), &["push", "origin", "main"]);
    git(local.path(), &["fetch", "origin"]);
    write_file(local.path(), "seed.txt", "local\n");

    let result = run_current_pull(&local, PullStrategy::FfOnly, true)
        .expect("quick pull with restoration conflict");
    assert!(
        matches!(result, GitHookAttemptResult::Completed { ref result, .. }
        if result.outcome == PullOutcome::Integrated
            && result.restore == Some(quick_pull::RestoreOutcome::RestoreFailed))
    );
    assert_eq!(head_hash(local.path()), head_hash(peer.path()));
    assert!(!git_stdout(local.path(), &["stash", "list", "--format=%H"]).is_empty());
    assert_eq!(
        handler()
            .get_repo_status(&repo_request(&local))
            .unwrap()
            .conflicted_files
            .len(),
        1
    );
    let pending = quick_pull::inspect(local.path())
        .unwrap()
        .expect("pending recovery");
    assert!(pending.interrupted);
    assert!(!pending.can_restore);
}

#[test]
fn quick_pull_keeps_an_ignored_file_created_while_changes_were_stashed() {
    let (_remote, local, peer) = quick_pull_fixture();
    fs::write(local.path().join(".git/info/exclude"), "local.cfg\n").unwrap();
    write_file(local.path(), "local.cfg", "stashed\n");
    git(local.path(), &["add", "-f", "local.cfg"]);

    let result = handler()
        .quick_pull_with_progress(
            &quick_pull_request(&local, PullStrategy::FfOnly),
            true,
            "main",
            "origin/main",
            false,
            Arc::new(|_| {}),
            &|stage| {
                if stage == "restoring" {
                    write_file(local.path(), "local.cfg", "private\n");
                }
            },
        )
        .expect("quick pull");

    assert_eq!(read_file(local.path(), "local.cfg"), "private\n");
    assert!(
        matches!(result, GitHookAttemptResult::Completed { ref result, .. }
        if result.outcome == PullOutcome::Integrated
            && result.restore == Some(quick_pull::RestoreOutcome::Retained))
    );
    assert_eq!(head_hash(local.path()), head_hash(peer.path()));

    let pending = quick_pull::inspect(local.path())
        .unwrap()
        .expect("pending recovery");
    assert!(pending.can_restore);
    let error = quick_pull::decide(local.path(), &pending.id, true)
        .expect_err("the ignored file is still in the way");
    assert!(
        error
            .to_string()
            .contains("GITMUN_INTEGRATION_COLLISION:local.cfg")
    );
    assert_eq!(read_file(local.path(), "local.cfg"), "private\n");

    fs::remove_file(local.path().join("local.cfg")).expect("move the file aside");
    assert_eq!(
        quick_pull::decide(local.path(), &pending.id, true).expect("restore"),
        quick_pull::RestoreOutcome::Restored
    );
    assert_eq!(read_file(local.path(), "local.cfg"), "stashed\n");
    assert!(quick_pull::inspect(local.path()).unwrap().is_none());
}

#[test]
fn normal_pull_accepts_non_overlapping_local_changes() {
    let (_remote, local, peer) = quick_pull_fixture();
    write_file(local.path(), "seed.txt", "local\n");
    let result = run_current_pull(&local, PullStrategy::FfOnly, false).expect("normal pull");
    assert!(
        matches!(result, GitHookAttemptResult::Completed { ref result, .. }
        if result.outcome == PullOutcome::Integrated && result.restore.is_none())
    );
    assert_eq!(head_hash(local.path()), head_hash(peer.path()));
    assert_eq!(read_file(local.path(), "seed.txt"), "local\n");
    assert!(git_stdout(local.path(), &["stash", "list"]).is_empty());
}

#[test]
fn quick_pull_preserves_changes_through_merge_and_rebase() {
    for strategy in [PullStrategy::Merge, PullStrategy::Rebase] {
        let (_remote, local, _peer) = quick_pull_fixture();
        write_file(local.path(), "local-commit.txt", "local commit\n");
        git(local.path(), &["add", "local-commit.txt"]);
        git(local.path(), &["commit", "-m", "local commit"]);
        write_file(local.path(), "seed.txt", "staged\n");
        git(local.path(), &["add", "seed.txt"]);
        write_file(local.path(), "seed.txt", "worktree\n");

        let result = run_current_pull(&local, strategy, true).expect("quick pull with divergence");
        assert!(
            matches!(result, GitHookAttemptResult::Completed { ref result, .. }
        if result.outcome == PullOutcome::Integrated
            && result.restore == Some(quick_pull::RestoreOutcome::Restored))
        );
        assert_eq!(read_file(local.path(), "incoming.txt"), "incoming\n");
        assert_eq!(
            read_file(local.path(), "local-commit.txt"),
            "local commit\n"
        );
        assert_eq!(git_stdout(local.path(), &["show", ":seed.txt"]), "staged");
        assert_eq!(read_file(local.path(), "seed.txt"), "worktree\n");
        assert!(git_stdout(local.path(), &["stash", "list"]).is_empty());
    }
}

#[test]
fn quick_pull_recovers_after_merge_abort_and_rebase_completion() {
    for strategy in [PullStrategy::Merge, PullStrategy::Rebase] {
        let rebase = matches!(strategy, PullStrategy::Rebase);
        let (remote, local) = init_remote_with_clone();
        let peer = clone_test_remote(&remote);
        write_file(local.path(), "seed.txt", "local commit\n");
        git(local.path(), &["add", "seed.txt"]);
        git(local.path(), &["commit", "-m", "local"]);
        write_file(peer.path(), "seed.txt", "remote commit\n");
        git(peer.path(), &["add", "seed.txt"]);
        git(peer.path(), &["commit", "-m", "remote"]);
        git(peer.path(), &["push", "origin", "main"]);
        git(local.path(), &["fetch", "origin"]);
        write_file(local.path(), "local-untracked.txt", "saved\n");

        let result = run_current_pull(&local, strategy, true).expect("quick pull conflict");
        assert!(
            matches!(result, GitHookAttemptResult::Completed { ref result, .. }
        if result.outcome == PullOutcome::Conflicts
            && result.restore == Some(quick_pull::RestoreOutcome::Retained))
        );
        assert!(quick_pull::inspect(local.path()).unwrap().is_none());
        assert!(!git_stdout(local.path(), &["stash", "list"]).is_empty());
        if rebase {
            write_file(local.path(), "seed.txt", "resolved\n");
            git(local.path(), &["add", "seed.txt"]);
            git(
                local.path(),
                &["-c", "core.editor=true", "rebase", "--continue"],
            );
        } else {
            handler()
                .merge_abort(&repo_request(&local))
                .expect("abort merge");
        }
        let pending = quick_pull::inspect(local.path())
            .unwrap()
            .expect("pending recovery");
        assert!(pending.can_restore);
        quick_pull::decide(local.path(), &pending.id, true)
            .expect("restore after integration ends");
        assert_eq!(read_file(local.path(), "local-untracked.txt"), "saved\n");
        assert!(git_stdout(local.path(), &["stash", "list"]).is_empty());
    }
}

#[test]
fn pull_analysis_fetches_the_configured_upstream_before_classifying() {
    let (remote, local) = init_remote_with_clone();
    let peer = clone_test_remote(&remote);
    write_file(peer.path(), "incoming.txt", "incoming\n");
    git(peer.path(), &["add", "incoming.txt"]);
    git(peer.path(), &["commit", "-m", "incoming"]);
    git(peer.path(), &["push", "origin", "main"]);
    git(local.path(), &["remote", "rename", "origin", "upstream"]);
    write_file(local.path(), "seed.txt", "local\n");
    let path = local.path().to_string_lossy();

    let cached = handler()
        .analyse_current_pull(&path, false)
        .expect("cached analysis");
    assert_eq!(cached.behind, 0);
    let fetched = handler()
        .analyse_current_pull(&path, true)
        .expect("fetched analysis");
    assert_eq!(fetched.behind, 1);
    assert!(fetched.has_working_tree_changes);
    assert!(matches!(
        fetched.state,
        gitmun_lib::git::types::PullState::BehindOnly
    ));
}

#[cfg(unix)]
#[test]
fn quick_pull_restores_changes_after_hook_rejection_before_retry() {
    let (_remote, local, _peer) = quick_pull_fixture();
    write_file(local.path(), "local-commit.txt", "local commit\n");
    git(local.path(), &["add", "local-commit.txt"]);
    git(local.path(), &["commit", "-m", "local commit"]);
    write_file(local.path(), "seed.txt", "local changes\n");
    install_hook(local.path(), "pre-merge-commit", "#!/bin/sh\nexit 1\n");
    let request = quick_pull_request(&local, PullStrategy::Merge);
    let result = handler()
        .quick_pull_with_progress(
            &request,
            true,
            "main",
            "origin/main",
            false,
            Arc::new(|_| {}),
            &|_| {},
        )
        .expect("rejected pull");
    assert!(matches!(
        result,
        GitHookAttemptResult::HookRejected {
            bypass_supported: true,
            ..
        }
    ));
    assert_eq!(read_file(local.path(), "seed.txt"), "local changes\n");
    assert!(git_stdout(local.path(), &["stash", "list"]).is_empty());
    let result = handler()
        .quick_pull_with_progress(
            &request,
            true,
            "main",
            "origin/main",
            true,
            Arc::new(|_| {}),
            &|_| {},
        )
        .expect("pull after bypass");
    assert!(
        matches!(result, GitHookAttemptResult::Completed { ref result, .. }
        if result.outcome == PullOutcome::Integrated
            && result.restore == Some(quick_pull::RestoreOutcome::Restored))
    );
    assert_eq!(read_file(local.path(), "seed.txt"), "local changes\n");
    assert!(git_stdout(local.path(), &["stash", "list"]).is_empty());
}

#[test]
fn quick_pull_recovery_is_scoped_to_linked_worktree() {
    let (_remote, local, _peer) = quick_pull_fixture();
    let parent = TempDir::new().expect("worktree parent");
    let worktree = parent.path().join("linked");
    git(
        local.path(),
        &[
            "worktree",
            "add",
            "-b",
            "linked",
            worktree.to_str().unwrap(),
            "origin/main",
        ],
    );
    write_file(&worktree, "seed.txt", "linked changes\n");
    let recovery = quick_pull::begin(&worktree, "linked").expect("stash in linked worktree");
    assert!(quick_pull::inspect(local.path()).unwrap().is_none());
    let pending = quick_pull::inspect(&worktree)
        .unwrap()
        .expect("linked recovery");
    assert_eq!(pending.id, recovery.id);
    assert!(pending.can_restore);
    quick_pull::decide(&worktree, &pending.id, true).expect("restore linked changes");
    assert_eq!(read_file(&worktree, "seed.txt"), "linked changes\n");
    assert!(quick_pull::inspect(&worktree).unwrap().is_none());
}

#[test]
fn quick_pull_revalidates_branch_before_stashing() {
    let (_remote, local, _peer) = quick_pull_fixture();
    write_file(local.path(), "seed.txt", "local changes\n");
    let original_head = head_hash(local.path());
    let result = handler().quick_pull_with_progress(
        &quick_pull_request(&local, PullStrategy::FfOnly),
        true,
        "other",
        "origin/main",
        false,
        Arc::new(|_| {}),
        &|_| {},
    );
    assert!(result.is_err());
    assert_eq!(head_hash(local.path()), original_head);
    assert_eq!(read_file(local.path(), "seed.txt"), "local changes\n");
    assert!(git_stdout(local.path(), &["stash", "list"]).is_empty());
}

#[test]
fn pull_analysis_does_not_change_local_files_when_fetch_fails() {
    let (_remote, local) = init_remote_with_clone();
    git(
        local.path(),
        &["remote", "set-url", "origin", "/nonexistent/gitmun-remote"],
    );
    write_file(local.path(), "seed.txt", "local changes\n");
    let original_head = head_hash(local.path());
    let result = handler().analyse_current_pull(&local.path().to_string_lossy(), true);
    assert!(result.is_err());
    assert_eq!(head_hash(local.path()), original_head);
    assert_eq!(read_file(local.path(), "seed.txt"), "local changes\n");
    assert!(git_stdout(local.path(), &["stash", "list"]).is_empty());
}

#[test]
fn quick_pull_restores_its_stash_after_another_stash_is_created() {
    let dir = init_repo();
    write_file(dir.path(), "first.txt", "quick pull changes\n");
    let recovery = quick_pull::begin(dir.path(), "main").expect("quick pull stash");
    write_file(dir.path(), "second.txt", "other changes\n");
    git(
        dir.path(),
        &["stash", "push", "--include-untracked", "-m", "other"],
    );
    let other_oid = git_stdout(dir.path(), &["rev-parse", "refs/stash"]);
    quick_pull::decide(dir.path(), &recovery.id, true).expect("restore quick pull stash");
    assert_eq!(read_file(dir.path(), "first.txt"), "quick pull changes\n");
    assert_eq!(
        git_stdout(dir.path(), &["rev-parse", "refs/stash"]),
        other_oid
    );
    assert_eq!(
        git_stdout(dir.path(), &["stash", "list", "--format=%H"])
            .lines()
            .count(),
        1
    );
}

#[test]
fn quick_pull_missing_stash_never_restores_or_drops_another_stash() {
    let dir = init_repo();
    write_file(dir.path(), "first.txt", "quick pull changes\n");
    let recovery = quick_pull::begin(dir.path(), "main").expect("quick pull stash");
    git(dir.path(), &["stash", "drop", "stash@{0}"]);
    write_file(dir.path(), "second.txt", "other changes\n");
    git(
        dir.path(),
        &["stash", "push", "--include-untracked", "-m", "other"],
    );
    let other_oid = git_stdout(dir.path(), &["rev-parse", "refs/stash"]);
    let pending = quick_pull::inspect(dir.path())
        .unwrap()
        .expect("pending recovery");
    assert!(!pending.can_restore);
    quick_pull::decide(dir.path(), &recovery.id, true).expect("refuse restore");
    assert_eq!(
        git_stdout(dir.path(), &["rev-parse", "refs/stash"]),
        other_oid
    );
    assert!(!dir.path().join("second.txt").exists());
}

#[test]
fn quick_pull_restores_deleted_renamed_and_binary_files() {
    let (remote, local) = init_remote_with_clone();
    write_file(local.path(), "deleted.txt", "delete me\n");
    write_file(local.path(), "rename-source.txt", "rename me\n");
    fs::write(local.path().join("binary.dat"), [0, 1, 2, 3]).unwrap();
    git(
        local.path(),
        &["add", "deleted.txt", "rename-source.txt", "binary.dat"],
    );
    git(local.path(), &["commit", "-m", "fixtures"]);
    git(local.path(), &["push", "origin", "main"]);
    let peer = clone_test_remote(&remote);
    write_file(peer.path(), "incoming.txt", "incoming\n");
    git(peer.path(), &["add", "incoming.txt"]);
    git(peer.path(), &["commit", "-m", "incoming"]);
    git(peer.path(), &["push", "origin", "main"]);
    git(local.path(), &["fetch", "origin"]);
    fs::remove_file(local.path().join("deleted.txt")).unwrap();
    git(local.path(), &["add", "deleted.txt"]);
    git(
        local.path(),
        &["mv", "rename-source.txt", "rename-target.txt"],
    );
    fs::write(local.path().join("binary.dat"), [0, 9, 8, 7]).unwrap();
    let result = run_current_pull(&local, PullStrategy::FfOnly, true).expect("quick pull");
    assert!(
        matches!(result, GitHookAttemptResult::Completed { ref result, .. }
        if result.outcome == PullOutcome::Integrated
            && result.restore == Some(quick_pull::RestoreOutcome::Restored))
    );
    assert!(!local.path().join("deleted.txt").exists());
    assert!(!local.path().join("rename-source.txt").exists());
    assert_eq!(read_file(local.path(), "rename-target.txt"), "rename me\n");
    assert_eq!(
        fs::read(local.path().join("binary.dat")).unwrap(),
        [0, 9, 8, 7]
    );
    assert_eq!(
        git_stdout(local.path(), &["diff", "--cached", "--name-status"]),
        "D\tdeleted.txt\nR100\trename-source.txt\trename-target.txt"
    );
}

#[test]
fn normal_pull_rejects_overlapping_changes_without_modifying_them() {
    let (remote, local) = init_remote_with_clone();
    let peer = clone_test_remote(&remote);
    write_file(peer.path(), "seed.txt", "remote\n");
    git(peer.path(), &["add", "seed.txt"]);
    git(peer.path(), &["commit", "-m", "remote"]);
    git(peer.path(), &["push", "origin", "main"]);
    git(local.path(), &["fetch", "origin"]);
    write_file(local.path(), "seed.txt", "local\n");
    let head = head_hash(local.path());
    let result = run_current_pull(&local, PullStrategy::FfOnly, false);
    assert!(result.is_err());
    assert_eq!(head_hash(local.path()), head);
    assert_eq!(read_file(local.path(), "seed.txt"), "local\n");
    assert!(git_stdout(local.path(), &["stash", "list"]).is_empty());
}

#[test]
fn quick_pull_leaves_changes_alone_when_the_fetch_fails() {
    let (_remote, local, _peer) = quick_pull_fixture();
    git(
        local.path(),
        &["remote", "set-url", "origin", "/nonexistent/gitmun-remote"],
    );
    write_file(local.path(), "seed.txt", "staged\n");
    git(local.path(), &["add", "seed.txt"]);
    write_file(local.path(), "seed.txt", "working\n");
    let head = head_hash(local.path());
    run_current_pull(&local, PullStrategy::FfOnly, true).expect_err("fetch should fail");
    assert_eq!(head_hash(local.path()), head);
    assert_eq!(git_stdout(local.path(), &["show", ":seed.txt"]), "staged");
    assert_eq!(read_file(local.path(), "seed.txt"), "working\n");
    assert!(git_stdout(local.path(), &["stash", "list"]).is_empty());
}

#[test]
fn quick_pull_restores_changes_when_the_upstream_was_rewritten() {
    let (_remote, local, peer) = quick_pull_fixture();
    git(peer.path(), &["checkout", "--orphan", "rewritten"]);
    git(peer.path(), &["commit", "-m", "rewritten"]);
    git(peer.path(), &["push", "--force", "origin", "HEAD:main"]);
    write_file(local.path(), "seed.txt", "staged\n");
    git(local.path(), &["add", "seed.txt"]);
    write_file(local.path(), "seed.txt", "working\n");
    let head = head_hash(local.path());
    let result = run_current_pull(&local, PullStrategy::FfOnly, true).expect("failed pull outcome");
    assert!(
        matches!(result, GitHookAttemptResult::Completed { ref result, .. }
        if result.outcome == PullOutcome::PullFailed
            && result.restore == Some(quick_pull::RestoreOutcome::Restored))
    );
    assert_eq!(head_hash(local.path()), head);
    assert_eq!(git_stdout(local.path(), &["show", ":seed.txt"]), "staged");
    assert_eq!(read_file(local.path(), "seed.txt"), "working\n");
    assert!(git_stdout(local.path(), &["stash", "list"]).is_empty());
}

#[test]
fn quick_pull_keeps_untracked_file_when_incoming_file_collides() {
    let (_remote, local, peer) = quick_pull_fixture();
    write_file(local.path(), "incoming.txt", "local untracked\n");
    let result = run_current_pull(&local, PullStrategy::FfOnly, true).expect("restoration outcome");
    assert!(
        matches!(result, GitHookAttemptResult::Completed { ref result, .. }
        if result.outcome == PullOutcome::Integrated
            && result.restore == Some(quick_pull::RestoreOutcome::RestoreFailed))
    );
    assert_eq!(head_hash(local.path()), head_hash(peer.path()));
    assert_eq!(read_file(local.path(), "incoming.txt"), "incoming\n");
    let stash = git_stdout(local.path(), &["rev-parse", "refs/stash"]);
    assert_eq!(
        git_stdout(local.path(), &["show", &format!("{stash}^3:incoming.txt")]),
        "local untracked"
    );
}

#[test]
fn quick_pull_rejects_unresolved_conflicts_before_stashing() {
    let (remote, local) = init_remote_with_clone();
    git(local.path(), &["switch", "-c", "conflicting"]);
    write_file(local.path(), "seed.txt", "other\n");
    git(local.path(), &["add", "seed.txt"]);
    git(local.path(), &["commit", "-m", "other"]);
    git(local.path(), &["switch", "main"]);
    write_file(local.path(), "seed.txt", "main\n");
    git(local.path(), &["add", "seed.txt"]);
    git(local.path(), &["commit", "-m", "main"]);
    let output = Command::new("git")
        .args(["merge", "conflicting"])
        .current_dir(local.path())
        .output()
        .unwrap();
    assert!(!output.status.success());
    fs::remove_file(local.path().join(".git/MERGE_HEAD")).unwrap();
    let peer = clone_test_remote(&remote);
    write_file(peer.path(), "incoming.txt", "incoming\n");
    git(peer.path(), &["add", "incoming.txt"]);
    git(peer.path(), &["commit", "-m", "incoming"]);
    git(peer.path(), &["push", "origin", "main"]);
    git(local.path(), &["fetch", "origin"]);
    let head = head_hash(local.path());
    let result = run_current_pull(&local, PullStrategy::Merge, true);
    assert!(result.is_err());
    assert_eq!(head_hash(local.path()), head);
    assert!(!git_stdout(local.path(), &["diff", "--name-only", "--diff-filter=U"]).is_empty());
    assert!(git_stdout(local.path(), &["stash", "list"]).is_empty());
}

#[test]
fn quick_pull_stops_when_dirty_submodule_cannot_be_stashed() {
    let submodule = init_repo();
    write_file(submodule.path(), "tracked.txt", "base\n");
    git(submodule.path(), &["add", "tracked.txt"]);
    git(submodule.path(), &["commit", "-m", "submodule fixture"]);
    let (remote, local) = init_remote_with_clone();
    git(
        local.path(),
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            submodule.path().to_str().unwrap(),
            "module",
        ],
    );
    git(local.path(), &["commit", "-m", "add submodule"]);
    git(local.path(), &["push", "origin", "main"]);
    let peer = clone_test_remote(&remote);
    write_file(peer.path(), "incoming.txt", "incoming\n");
    git(peer.path(), &["add", "incoming.txt"]);
    git(peer.path(), &["commit", "-m", "incoming"]);
    git(peer.path(), &["push", "origin", "main"]);
    git(local.path(), &["fetch", "origin"]);
    write_file(&local.path().join("module"), "tracked.txt", "dirty\n");
    let head = head_hash(local.path());
    let result = run_current_pull(&local, PullStrategy::FfOnly, true);
    assert!(result.is_err());
    assert_eq!(head_hash(local.path()), head);
    assert_eq!(
        read_file(&local.path().join("module"), "tracked.txt"),
        "dirty\n"
    );
}

#[test]
fn status_keeps_file_line_counts_with_dirty_and_staged_submodules() {
    let (parent, _source) = repo_with_submodule();
    let repo = parent.path();
    let report = "report [é] notes.txt";
    write_file(repo, report, "first\nsecond\nthird\n");
    write_file(repo, "removed.txt", "remove me\n");
    fs::write(repo.join("binary.dat"), [0, 1, 2]).unwrap();
    git(repo, &["add", "."]);
    git(repo, &["commit", "-m", "add ordinary files"]);
    write_file(repo, report, "first\nstaged replacement\nthird\n");
    git(repo, &["--literal-pathspecs", "add", report]);
    write_file(repo, report, "first\nstaged replacement\nthird\nnew line\n");
    fs::remove_file(repo.join("removed.txt")).unwrap();
    fs::write(repo.join("binary.dat"), [0, 3, 4]).unwrap();
    advance_submodule(repo, "new gitlink");
    git(repo, &["add", "deps/lib"]);
    write_file(&repo.join("deps/lib"), "local-notes.txt", "untracked\n");

    for status in [
        handler().get_repo_status(&repo_request(&parent)).unwrap(),
        gix_handler()
            .get_repo_status(&repo_request(&parent))
            .unwrap(),
    ] {
        let changed = status
            .changed_files
            .iter()
            .find(|file| file.path == report)
            .unwrap();
        assert_eq!((changed.additions, changed.deletions), (Some(1), Some(0)));
        let staged = status
            .staged_files
            .iter()
            .find(|file| file.path == report)
            .unwrap();
        assert_eq!((staged.additions, staged.deletions), (Some(1), Some(1)));
        let deleted = status
            .changed_files
            .iter()
            .find(|file| file.path == "removed.txt")
            .unwrap();
        assert_eq!((deleted.additions, deleted.deletions), (Some(0), Some(1)));
        let binary = status
            .changed_files
            .iter()
            .find(|file| file.path == "binary.dat")
            .unwrap();
        assert_eq!((binary.additions, binary.deletions), (Some(0), Some(0)));
        let module = status
            .submodules
            .iter()
            .find(|module| module.path == "deps/lib")
            .unwrap();
        assert!(module.dirty);
        assert!(module.staged_gitlink);
        assert!(
            status
                .staged_files
                .iter()
                .any(|file| file.path == "deps/lib" && file.kind == FileEntryKind::Submodule)
        );
        assert!(
            status
                .changed_files
                .iter()
                .all(|file| file.path != "deps/lib/local-notes.txt")
        );
    }
}

#[test]
fn status_finds_head_and_index_gitlinks_when_gitmodules_is_missing() {
    let (parent, _source) = repo_with_submodule();
    let recorded = git_stdout(&parent.path().join("deps/lib"), &["rev-parse", "HEAD"]);
    git(
        parent.path(),
        &["update-index", "--force-remove", "deps/lib"],
    );
    git(
        parent.path(),
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{recorded},vendor/field notes [é]"),
        ],
    );
    fs::remove_file(parent.path().join(".gitmodules")).unwrap();
    git(parent.path(), &["add", "-u", ".gitmodules"]);
    let cli = handler().get_repo_status(&repo_request(&parent)).unwrap();
    let gix = gix_handler()
        .get_repo_status(&repo_request(&parent))
        .unwrap();
    for status in [&cli, &gix] {
        let old = status
            .submodules
            .iter()
            .find(|module| module.path == "deps/lib")
            .unwrap();
        assert!(old.staged_gitlink);
        assert_eq!(old.parent_head_commit.as_deref(), Some(recorded.as_str()));
        assert_eq!(old.expected_commit, None);
        let new = status
            .submodules
            .iter()
            .find(|module| module.path == "vendor/field notes [é]")
            .unwrap();
        assert!(new.staged_gitlink);
        assert_eq!(new.expected_commit.as_deref(), Some(recorded.as_str()));
        assert_eq!(new.parent_head_commit, None);
    }
    let mut cli_modules: Vec<_> = cli
        .submodules
        .iter()
        .map(|module| serde_json::to_value(module).unwrap())
        .collect();
    let mut gix_modules: Vec<_> = gix
        .submodules
        .iter()
        .map(|module| serde_json::to_value(module).unwrap())
        .collect();
    cli_modules.sort_by_key(|module| module["path"].as_str().unwrap().to_owned());
    gix_modules.sort_by_key(|module| module["path"].as_str().unwrap().to_owned());
    assert_eq!(cli_modules, gix_modules);
}

#[cfg(unix)]
#[test]
fn status_keeps_line_counts_for_names_containing_tabs_and_newlines() {
    let (parent, _source) = repo_with_submodule();
    let repo = parent.path();
    let paths = [" leading\tname.txt ", "report\nnew line.txt"];
    for path in &paths {
        write_file(repo, path, "before\n");
    }
    git(repo, &["add", "."]);
    git(repo, &["commit", "-m", "add unusual files"]);
    for path in &paths {
        write_file(repo, path, "after\nmore\n");
    }
    write_file(&repo.join("deps/lib"), "lib.txt", "dirty module\n");
    for status in [
        handler().get_repo_status(&repo_request(&parent)).unwrap(),
        gix_handler()
            .get_repo_status(&repo_request(&parent))
            .unwrap(),
    ] {
        for path in &paths {
            let file = status
                .changed_files
                .iter()
                .find(|file| file.path == *path)
                .unwrap();
            assert_eq!(
                (file.additions, file.deletions),
                (Some(2), Some(1)),
                "{path:?}"
            );
        }
        assert!(status.submodules[0].dirty);
    }
}

#[test]
fn status_keeps_line_counts_for_staged_rename_with_dirty_submodule() {
    let (parent, _source) = repo_with_submodule();
    let repo = parent.path();
    write_file(repo, "old report.txt", "one\ntwo\nthree\nfour\n");
    git(repo, &["add", "old report.txt"]);
    git(repo, &["commit", "-m", "add report"]);
    git(repo, &["mv", "old report.txt", "new report [é].txt"]);
    write_file(&repo.join("deps/lib"), "lib.txt", "dirty module\n");
    for status in [
        handler().get_repo_status(&repo_request(&parent)).unwrap(),
        gix_handler()
            .get_repo_status(&repo_request(&parent))
            .unwrap(),
    ] {
        let file = status
            .staged_files
            .iter()
            .find(|file| file.path == "new report [é].txt")
            .unwrap();
        assert_eq!((file.additions, file.deletions), (Some(0), Some(0)));
        assert!(status.submodules[0].dirty);
    }
}

#[test]
fn linked_worktree_status_reads_its_staged_gitlinks() {
    let (parent, _source) = repo_with_submodule();
    let recorded = git_stdout(&parent.path().join("deps/lib"), &["rev-parse", "HEAD"]);
    let worktrees = TempDir::new().unwrap();
    let linked = worktrees.path().join("linked");
    git(
        parent.path(),
        &["worktree", "add", "--detach", linked.to_str().unwrap()],
    );
    git(&linked, &["update-index", "--force-remove", "deps/lib"]);
    git(
        &linked,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{recorded},vendor/field notes [é]"),
        ],
    );
    let request = RepoRequest {
        repo_path: linked.to_str().unwrap().to_string(),
    };
    let cli = handler().get_repo_status(&request).unwrap();
    let gix = gix_handler().get_repo_status(&request).unwrap();
    for status in [&cli, &gix] {
        let old = status
            .submodules
            .iter()
            .find(|module| module.path == "deps/lib")
            .unwrap();
        assert!(old.staged_gitlink);
        assert_eq!(old.parent_head_commit.as_deref(), Some(recorded.as_str()));
        assert_eq!(old.expected_commit, None);
        let new = status
            .submodules
            .iter()
            .find(|module| module.path == "vendor/field notes [é]")
            .unwrap();
        assert!(new.staged_gitlink);
        assert_eq!(new.expected_commit.as_deref(), Some(recorded.as_str()));
        assert_eq!(new.parent_head_commit, None);
    }
    assert_eq!(
        serde_json::to_value(&cli.submodules).unwrap(),
        serde_json::to_value(&gix.submodules).unwrap()
    );
    let parent_status = handler().get_repo_status(&repo_request(&parent)).unwrap();
    assert!(!parent_status.submodules[0].staged_gitlink);
    assert!(
        parent_status
            .submodules
            .iter()
            .all(|module| module.path != "vendor/field notes [é]")
    );
}

#[test]
fn pull_that_updates_submodules_keeps_their_ignored_files() {
    let (parent, source) = repo_with_submodule();
    let remote = tempfile::tempdir().expect("create remote");
    git(remote.path(), &["init", "--bare"]);
    let url = remote.path().to_str().unwrap();
    let submodule = parent.path().join("deps/lib");
    git(parent.path(), &["config", "protocol.file.allow", "always"]);
    git(parent.path(), &["remote", "add", "origin", url]);
    git(parent.path(), &["push", "-u", "origin", "HEAD"]);
    let base = head_hash(parent.path());
    let target = commit_env(source.path());
    record_submodule(parent.path(), &target);
    git(parent.path(), &["commit", "-m", "advance submodule"]);
    git(parent.path(), &["push"]);
    git(parent.path(), &["reset", "--soft", &base]);
    git(parent.path(), &["reset"]);
    git(parent.path(), &["config", "submodule.recurse", "true"]);
    ignore_locally(&submodule, ".env");
    let request = PullStrategyRequest {
        repo_path: parent.path().to_str().unwrap().to_string(),
        strategy: PullStrategy::FfOnly,
    };

    let error = handler()
        .pull_with_strategy(&request)
        .expect_err("ignored file should stop the pull");
    assert!(error
        .to_string()
        .ends_with("GITMUN_INTEGRATION_COLLISION:deps/lib/.env"));
    assert_eq!(
        fs::read_to_string(submodule.join(".env")).expect("read .env"),
        "local only"
    );
    assert_eq!(head_hash(parent.path()), base);

    fs::remove_file(submodule.join(".env")).expect("move .env aside");
    handler()
        .pull_with_strategy(&request)
        .expect("pull without a collision");
    assert_eq!(head_hash(&submodule), target);
}

#[test]
fn linked_worktree_supports_pull_staging_diff_commit_and_branch_switch() {
    use gitmun_lib::git::handler::GitService;
    use gitmun_lib::git::types::{DiffRequest, FetchRequest};
    use gitmun_lib::git::worktrees::{CreateWorktreeRequest, Mode};

    let remote = init_repo();
    let parent = TempDir::new().unwrap();
    git(parent.path(), &["clone", remote.path().to_str().unwrap(), "main"]);
    let main = parent.path().join("main");
    git(&main, &["config", "user.name", "Gitmun Test"]);
    git(&main, &["config", "user.email", "test@gitmun.test"]);
    git(&main, &["config", "commit.gpgsign", "false"]);
    let service = GitService::new();
    let linked = parent.path().join("linked");
    let path = linked.to_str().unwrap().to_string();
    service.create_worktree(&CreateWorktreeRequest {
        repo_path: main.to_str().unwrap().to_string(),
        destination: path.clone(),
        branch: "feature".into(),
        mode: Mode::New { start_point: "refs/remotes/origin/main".into() },
    }, Arc::new(|_| {})).unwrap();

    assert_eq!(git_stdout(&linked, &["for-each-ref", "--format=%(upstream)", "refs/heads/feature"]), "");
    git(&linked, &["branch", "--set-upstream-to=origin/main"]);
    fs::write(remote.path().join("notes.txt"), "from upstream\n").unwrap();
    git(remote.path(), &["add", "notes.txt"]);
    git(remote.path(), &["commit", "-m", "update"]);
    service.fetch_remote(FetchRequest { repo_path: path.clone(), remote: Some("origin".into()) }).unwrap();
    service.pull_changes(RepoRequest { repo_path: path.clone() }).unwrap();
    assert!(linked.join("notes.txt").exists());
    fs::write(linked.join("notes.txt"), "local changes\n").unwrap();
    service.stage_files(StageFilesRequest { repo_path: path.clone(), files: vec!["notes.txt".into()] }).unwrap();
    let status = service.get_repo_status(RepoRequest { repo_path: path.clone() }).unwrap();
    assert_eq!(status.current_branch.as_deref(), Some("feature"));
    assert_eq!(status.staged_files.len(), 1);
    let diff = service.get_diff(DiffRequest { repo_path: path.clone(), file_path: "notes.txt".into(), staged: true }).unwrap();
    assert!(!diff.hunks.is_empty());
    service.commit_changes(CommitRequest { repo_path: path.clone(), message: "edit".into(), amend: None, skip_hooks: false }).unwrap();
    git(&linked, &["branch", "other"]);
    service.switch_branch(BranchRequest { repo_path: path, branch_name: "other".into() }).unwrap();
    assert_eq!(git_stdout(&linked, &["branch", "--show-current"]).trim(), "other");
    assert_eq!(git_stdout(&main, &["branch", "--show-current"]).trim(), "main");
    assert!(!main.join("notes.txt").exists());
}
