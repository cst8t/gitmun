use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use super::error::{GitError, GitResult};
use super::error_interpretation::{GitErrorCategory, InterpretedGitError, interpret_cli_error};
use super::handler::GitOperationHandler;
use super::types::{
    AddRemoteRequest, BranchInfo, BranchRequest, BranchPullResult, BranchPullState, PullBranchRequest, CherryPickRequest, CherryPickResult, CloneRequest,
    CommitAttemptResult, CommitDateMode, CommitDetails, CommitDetailsRequest, CommitFileItem,
    CommitFilesRequest, CommitHistoryItem, CommitHistoryRequest, CommitLogScope, CommitMarkers,
    CommitMessageRecovery, CommitOutputStream, CommitProgressEvent, CommitRefDecoration,
    CommitRefKind, CommitRequest, ConflictFileItem, CreateBranchRequest, CreateTagRequest,
    DeleteBranchRequest, DeleteRemoteBranchRequest, DeleteRemoteTagRequest, DeleteTagRequest,
    DiffHunk, DiffLine, DiffLineKind, DiffRequest, ExportCommitPatchRequest,
    ExportPatchFileSelection, ExportPatchRequest, ExportPatchScope, ExternalDiffRequest,
    FetchRequest, FileDiff, FileEntryKind, FileRequest, FileStatusItem, GitHookAttemptResult, GitHookFailure,
    GitIdentity, HunkStageRequest, IdentityField, IdentityRequest, IdentityScope, ImportPatchRequest,
    LineEndingStyle, MergeRequest, MergeResult, NumstatRequest, NumstatResult, OperationResult,
    PruneRemoteRequest, PullAnalysis, PullRecommendedAction, PullState, PullStrategy,
    PullStrategyRequest, PushFailureKind, PushRejectionAnalysis, PushRequest, PushResult,
    PushTagRequest, RebaseRequest, RebaseResult, RemoteInfo, RemoveRemoteRequest,
    RenameBranchRequest, RenameRemoteRequest, RepoRequest, RepoStatus, ResetMode, ResetRequest,
    RevertCommitRequest, SetBranchUpstreamRequest, SetIdentityRequest, SetRemoteUrlRequest,
    SignatureStatus, SshAllowedSignerReason, SshAllowedSignerStatus, StageFilesRequest, StashEntry,
    StashPushRequest, StashRequest, SubmoduleActionRequest, SubmoduleApplyRequest,
    SubmoduleRemotePreview, SubmoduleState, SubmoduleStatus,
    TagInfo, UnversionedItem, UnversionedItemKind, UpstreamStatus,
};

mod current_pull;
pub mod quick_pull;

pub struct CliGitHandler;

pub(crate) fn resolve_git_dir(repo_path: &Path) -> Option<PathBuf> {
    let dot_git = repo_path.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }
    if !dot_git.is_file() {
        return None;
    }

    let gitdir = std::fs::read_to_string(&dot_git).ok()?;
    let path = gitdir.trim().strip_prefix("gitdir:")?.trim();
    if path.is_empty() {
        return None;
    }

    let path = PathBuf::from(path);
    if path.is_absolute() {
        Some(path)
    } else {
        Some(repo_path.join(path))
    }
}

struct HookCommandOutput {
    status: std::process::ExitStatus,
    output: Option<String>,
    output_truncated: bool,
    hooks: Vec<(String, String, Option<i32>)>,
}

#[derive(Clone, Copy)]
enum PullIntegrationKind {
    Auto,
    Merge,
    Rebase,
}

#[derive(Debug, Clone)]
struct ConfiguredSubmodule {
    name: String,
    path: String,
    configured_url: Option<String>,
    branch: Option<String>,
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

impl CliGitHandler {
    const EMPTY_TREE_HASH: &'static str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
    const SSH_ALLOWED_SIGNERS_ADDED: &'static str = "GITMUN_SSH_ALLOWED_SIGNERS_ADDED";
    const SSH_ALLOWED_SIGNERS_HOME_UNAVAILABLE: &'static str =
        "GITMUN_ERROR_SSH_ALLOWED_SIGNERS_HOME_UNAVAILABLE";
    const SSH_ALLOWED_SIGNERS_MISSING_EMAIL: &'static str =
        "GITMUN_ERROR_SSH_ALLOWED_SIGNERS_MISSING_EMAIL";
    const SSH_ALLOWED_SIGNERS_NO_TARGET: &'static str =
        "GITMUN_ERROR_SSH_ALLOWED_SIGNERS_NO_TARGET";
    const SSH_ALLOWED_SIGNERS_SIGNING_KEY_MISSING: &'static str =
        "GITMUN_ERROR_SSH_ALLOWED_SIGNERS_SIGNING_KEY_MISSING";
    const SSH_ALLOWED_SIGNERS_SIGNING_KEY_UNRESOLVED: &'static str =
        "GITMUN_ERROR_SSH_ALLOWED_SIGNERS_SIGNING_KEY_UNRESOLVED";
    const PATCH_EXPORT_COMMIT_HASH_EMPTY: &'static str =
        "GITMUN_ERROR_PATCH_EXPORT_COMMIT_HASH_EMPTY";
    const PATCH_EXPORT_COMMIT_HASH_INVALID: &'static str =
        "GITMUN_ERROR_PATCH_EXPORT_COMMIT_HASH_INVALID";
    const PATCH_EXPORT_COMMIT_HASH_INVALID_CHARACTER: &'static str =
        "GITMUN_ERROR_PATCH_EXPORT_COMMIT_HASH_INVALID_CHARACTER";
    const PATCH_EXPORT_NO_CHANGES: &'static str = "GITMUN_ERROR_PATCH_EXPORT_NO_CHANGES";
    const PATCH_EXPORT_NO_COMMITS_SELECTED: &'static str =
        "GITMUN_ERROR_PATCH_EXPORT_NO_COMMITS_SELECTED";
    const PATCH_EXPORT_WRITTEN: &'static str = "GITMUN_PATCH_EXPORT_WRITTEN";
    const PATCH_IMPORT_APPLIED: &'static str = "GITMUN_PATCH_IMPORT_APPLIED";
    const PATCH_IMPORT_CONFLICTS: &'static str = "GITMUN_PATCH_IMPORT_CONFLICTS";
    const PATCH_IMPORT_THREE_WAY_BLOCKED: &'static str =
        "GITMUN_ERROR_PATCH_IMPORT_THREE_WAY_BLOCKED";

    fn preferred_mime_from_path(file_path: &str) -> Option<String> {
        let mut first: Option<String> = None;
        for mime in mime_guess::from_path(file_path) {
            let essence = mime.essence_str().to_ascii_lowercase();
            if first.is_none() {
                first = Some(essence.clone());
            }
            if essence.starts_with("text/") {
                return Some(essence);
            }
        }

        first
    }

    fn generic_label_from_path_extension(file_path: &str) -> Option<String> {
        let ext = Path::new(file_path).extension()?.to_str()?.trim();
        if ext.is_empty() {
            return None;
        }

        let normalised: String = ext
            .chars()
            .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '_' | '.'))
            .collect();
        if normalised.is_empty() {
            return None;
        }

        if normalised.len() <= 4 && normalised.chars().all(|ch| ch.is_ascii_alphanumeric()) {
            return Some(normalised.to_ascii_uppercase());
        }

        Self::mime_token_to_label(&normalised)
    }

    pub fn new() -> Self {
        Self
    }

    fn configure_command(_command: &mut Command) {
        #[cfg(windows)]
        {
            _command.creation_flags(CREATE_NO_WINDOW);
        }
    }

    fn normalise_repo_path(repo_path: &str) -> GitResult<PathBuf> {
        let path = PathBuf::from(repo_path.trim());

        if repo_path.trim().is_empty() {
            return Err(GitError::InvalidInput(
                "Repository path cannot be empty".to_string(),
            ));
        }

        if !path.exists() {
            return Err(GitError::InvalidInput(format!(
                "Repository path does not exist: {}",
                path.display()
            )));
        }

        Ok(path)
    }

    pub(crate) fn identity_working_directory(
        repo_path: &str,
        scope: &IdentityScope,
    ) -> GitResult<PathBuf> {
        if repo_path.trim().is_empty() && matches!(scope, IdentityScope::Global) {
            return Ok(std::env::current_dir()?);
        }
        Self::normalise_repo_path(repo_path)
    }

    fn identity_scope_flag(scope: &IdentityScope) -> &'static str {
        match scope {
            IdentityScope::Local => "--local",
            IdentityScope::Global => "--global",
        }
    }

    fn scoped_config_get(
        repo_path: &Path,
        scope: &IdentityScope,
        key: &str,
    ) -> GitResult<Option<String>> {
        let output = Self::run_git_allow_exit_codes(
            &["config", Self::identity_scope_flag(scope), "--get", key],
            Some(repo_path),
            &[1],
        )?;
        let trimmed = output.trim();
        Ok((!trimmed.is_empty()).then(|| trimmed.to_string()))
    }

    fn scoped_identity_config_get(
        repo_path: &Path,
        scope: &IdentityScope,
        key: &str,
    ) -> GitResult<Option<String>> {
        let result = Self::run_git(
            &["config", Self::identity_scope_flag(scope), "--no-includes", "--get", key],
            Some(repo_path),
        );

        match result {
            Ok(value) => Ok(Some(value)),
            Err(GitError::CommandFailed {
                exit_code: Some(1),
                ..
            }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn expand_user_path(path: &str) -> PathBuf {
        if path == "~" || path.starts_with("~/") || path.starts_with("~\\") {
            if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
            {
                return PathBuf::from(home).join(
                    path.trim_start_matches('~')
                        .trim_start_matches(|ch| ch == '/' || ch == '\\'),
                );
            }
        }
        PathBuf::from(path)
    }

    fn default_global_allowed_signers_path() -> GitResult<PathBuf> {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .ok_or_else(|| {
                GitError::InvalidInput(Self::SSH_ALLOWED_SIGNERS_HOME_UNAVAILABLE.to_string())
            })?;
        Ok(PathBuf::from(home)
            .join(".config")
            .join("git")
            .join("gitmun_allowed_signers"))
    }

    fn default_allowed_signers_path(repo_path: &Path, scope: &IdentityScope) -> GitResult<PathBuf> {
        match scope {
            IdentityScope::Local => {
                let output = Self::run_git(
                    &["rev-parse", "--git-path", "gitmun_allowed_signers"],
                    Some(repo_path),
                )?;
                let path = PathBuf::from(output.trim());
                Ok(if path.is_absolute() {
                    path
                } else {
                    repo_path.join(path)
                })
            }
            IdentityScope::Global => Self::default_global_allowed_signers_path(),
        }
    }

    fn resolve_allowed_signers_path(
        repo_path: &Path,
        scope: &IdentityScope,
        configured: Option<&str>,
    ) -> GitResult<(PathBuf, bool)> {
        let Some(configured) = configured.map(str::trim).filter(|value| !value.is_empty()) else {
            return Ok((Self::default_allowed_signers_path(repo_path, scope)?, false));
        };
        let path = Self::expand_user_path(configured);
        Ok((
            if path.is_absolute() {
                path
            } else {
                repo_path.join(path)
            },
            true,
        ))
    }

    fn public_key_identity(key: &str) -> Option<(&str, &str)> {
        let mut parts = key.split_whitespace();
        let key_type = parts.next()?;
        let key_body = parts.next()?;
        if !(key_type.starts_with("ssh-") || key_type.starts_with("sk-ssh-")
            || key_type.starts_with("ecdsa-") || key_type.starts_with("sk-ecdsa-")) {
            return None;
        }
        Some((key_type, key_body))
    }

    fn normalise_ssh_public_key(value: &str) -> Option<String> {
        let trimmed = value.trim();
        let key = trimmed.strip_prefix("key::").unwrap_or(trimmed).trim();
        Self::public_key_identity(key)?;
        Some(key.to_string())
    }

    fn path_with_pub_suffix(path: &Path) -> PathBuf {
        let mut value = path.as_os_str().to_os_string();
        value.push(".pub");
        PathBuf::from(value)
    }

    fn resolve_ssh_signing_public_key(signing_key: &str) -> GitResult<String> {
        if let Some(key) = Self::normalise_ssh_public_key(signing_key) {
            return Ok(key);
        }

        let path = Self::expand_user_path(signing_key.trim());
        if path.exists() {
            let content = fs::read_to_string(&path)?;
            if let Some(key) = content.lines().find_map(Self::normalise_ssh_public_key) {
                return Ok(key);
            }
        }

        let pub_path = Self::path_with_pub_suffix(&path);
        if pub_path.exists() {
            let content = fs::read_to_string(&pub_path)?;
            if let Some(key) = content.lines().find_map(Self::normalise_ssh_public_key) {
                return Ok(key);
            }
        }

        Err(GitError::InvalidInput(
            Self::SSH_ALLOWED_SIGNERS_SIGNING_KEY_UNRESOLVED.to_string(),
        ))
    }

    fn allowed_signers_contains_key(content: &str, public_key: &str) -> bool {
        let Some(expected) = Self::public_key_identity(public_key) else {
            return false;
        };
        content.lines().any(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                return false;
            }
            let mut parts = line.split_whitespace();
            let _principals = parts.next();
            matches!((parts.next(), parts.next()), (Some(kind), Some(body)) if (kind, body) == expected)
        })
    }

    fn ssh_allowed_signer_status(
        setup_needed: bool,
        target_path: Option<&Path>,
        blocking_reason: Option<String>,
        allowed_signers_configured: bool,
        allowed_signers_exists: bool,
        signing_key_present: bool,
        signing_key_trusted: bool,
        reason: SshAllowedSignerReason,
    ) -> SshAllowedSignerStatus {
        SshAllowedSignerStatus {
            setup_needed,
            target_path: target_path.map(Self::path_to_string),
            blocking_reason,
            allowed_signers_configured,
            allowed_signers_exists,
            signing_key_present,
            signing_key_trusted,
            resolved_public_key_fingerprint: None,
            reason: Some(reason),
        }
    }

    fn run_git(args: &[&str], current_dir: Option<&Path>) -> GitResult<String> {
        Self::run_git_allow_exit_codes(args, current_dir, &[])
    }

    fn run_git_without_optional_locks(
        args: &[&str],
        current_dir: Option<&Path>,
    ) -> GitResult<String> {
        Self::run_git_allow_exit_codes_without_optional_locks(args, current_dir, &[])
    }

    fn run_git_allow_exit_codes_without_optional_locks(
        args: &[&str],
        current_dir: Option<&Path>,
        extra_ok_codes: &[i32],
    ) -> GitResult<String> {
        Self::run_git_allow_exit_codes_with_optional_locks(args, current_dir, extra_ok_codes, false)
    }

    fn run_git_bytes(args: &[&str], current_dir: Option<&Path>) -> GitResult<Vec<u8>> {
        let mut command = crate::git_command();
        Self::configure_command(&mut command);
        command.args(args);

        if let Some(path) = current_dir {
            command.current_dir(path);
        }

        let output = command.output()?;
        if !output.status.success() {
            let stderr =
                Self::append_auth_help(String::from_utf8_lossy(&output.stderr).trim().to_string());
            let joined = format!("git {}", args.join(" "));
            return Err(GitError::CommandFailed {
                command: joined,
                stderr,
                exit_code: output.status.code(),
            });
        }

        Ok(output.stdout)
    }

    /// Returns `-c key=value` override args for tools that git doesn't know
    /// natively (VS Code, VS Codium). Prepend to any `git difftool` call.
    fn difftool_cmd_overrides(tool_name: &str) -> Vec<String> {
        match tool_name {
            "vscode" => vec![
                "-c".to_string(),
                "difftool.vscode.cmd=code --wait --diff $LOCAL $REMOTE".to_string(),
            ],
            "vscodium" => vec![
                "-c".to_string(),
                "difftool.vscodium.cmd=codium --wait --diff $LOCAL $REMOTE".to_string(),
            ],
            _ => vec![],
        }
    }

    /// Returns `-c key=value` override args for tools that git doesn't know
    /// natively (VS Code, VS Codium). Prepend to any `git mergetool` call.
    fn mergetool_cmd_overrides(tool_name: &str) -> Vec<String> {
        match tool_name {
            "vscode" => vec![
                "-c".to_string(),
                "mergetool.vscode.cmd=code --wait --merge $REMOTE $LOCAL $BASE $MERGED".to_string(),
            ],
            "vscodium" => vec![
                "-c".to_string(),
                "mergetool.vscodium.cmd=codium --wait --merge $REMOTE $LOCAL $BASE $MERGED"
                    .to_string(),
            ],
            _ => vec![],
        }
    }

    fn bundled_git_external_tool_error(tool_name: &str) -> GitError {
        GitError::InvalidInput(format!(
            "GITMUN_BUNDLED_GIT_EXTERNAL_TOOL_UNSUPPORTED::{tool_name}"
        ))
    }

    fn map_bundled_git_external_tool_error<T>(
        result: GitResult<T>,
        tool_name: &str,
    ) -> GitResult<T> {
        if !crate::is_using_bundled_git_runtime() {
            return result;
        }

        result.map_err(|error| match error {
            GitError::CommandFailed { .. } | GitError::GitUnavailable | GitError::IoError(_) => {
                Self::bundled_git_external_tool_error(tool_name)
            }
            other => other,
        })
    }

    /// Spawns a command asynchronously and waits for completion on a background thread.
    /// This prevents long-running GUI tools from blocking the Tauri command handler.
    fn spawn_command_and_reap(mut command: Command, command_label: String) -> GitResult<()> {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = command.spawn()?;
        std::thread::spawn(move || {
            if let Err(error) = child.wait() {
                eprintln!("Failed waiting for spawned command `{command_label}`: {error}");
            }
        });
        Ok(())
    }

    /// Like `run_git_with_overrides` but launches git asynchronously.
    fn spawn_git_with_overrides(
        overrides: &[String],
        args: &[&str],
        current_dir: Option<&Path>,
    ) -> GitResult<()> {
        #[cfg(windows)]
        if matches!(args.first().copied(), Some("difftool" | "mergetool")) {
            if let Some(command) = Self::git_bash_command_for_args(overrides, args, current_dir) {
                let joined_args = args.join(" ");
                return Self::spawn_command_and_reap(command, format!("git {joined_args}"));
            }
        }

        let mut command = crate::git_command();
        Self::configure_command(&mut command);
        command
            .args(overrides.iter().map(String::as_str))
            .args(args);
        if let Some(path) = current_dir {
            command.current_dir(path);
        }
        let joined_args = args.join(" ");
        Self::spawn_command_and_reap(command, format!("git {joined_args}"))
    }

    /// Like `run_git_allow_exit_codes` but prepends owned override strings.
    fn run_git_with_overrides_allow_exit_codes(
        overrides: &[String],
        args: &[&str],
        current_dir: Option<&Path>,
        extra_ok_codes: &[i32],
    ) -> GitResult<String> {
        #[cfg(windows)]
        if matches!(args.first().copied(), Some("difftool" | "mergetool")) {
            if let Some(mut command) = Self::git_bash_command_for_args(overrides, args, current_dir)
            {
                let output = command.output()?;
                let exit_ok = output.status.success()
                    || output
                        .status
                        .code()
                        .map(|c| extra_ok_codes.contains(&c))
                        .unwrap_or(false);

                if !exit_ok {
                    let stderr = Self::append_auth_help(
                        String::from_utf8_lossy(&output.stderr).trim().to_string(),
                    );
                    let joined = format!("git {}", args.join(" "));
                    return Err(GitError::CommandFailed {
                        command: joined,
                        stderr,
                        exit_code: output.status.code(),
                    });
                }

                return Ok(String::from_utf8_lossy(&output.stdout).trim().to_string());
            }
        }

        let prefix: Vec<&str> = overrides.iter().map(String::as_str).collect();
        let mut all: Vec<&str> = prefix;
        all.extend_from_slice(args);
        Self::run_git_allow_exit_codes(&all, current_dir, extra_ok_codes)
    }

    /// Like `run_git` but treats the given extra exit codes as success (stdout is returned).
    /// Useful for commands like `git diff --no-index` which exits with 1 when differences exist.
    fn run_git_allow_exit_codes(
        args: &[&str],
        current_dir: Option<&Path>,
        extra_ok_codes: &[i32],
    ) -> GitResult<String> {
        Self::run_git_allow_exit_codes_with_optional_locks(args, current_dir, extra_ok_codes, true)
    }

    fn run_git_allow_exit_codes_with_optional_locks(
        args: &[&str],
        current_dir: Option<&Path>,
        extra_ok_codes: &[i32],
        optional_locks: bool,
    ) -> GitResult<String> {
        let mut command = crate::git_command();
        Self::configure_command(&mut command);
        if !optional_locks {
            command.env("GIT_OPTIONAL_LOCKS", "0");
        }
        command.args(args);

        if let Some(path) = current_dir {
            command.current_dir(path);
        }

        let output = command.output()?;

        let exit_ok = output.status.success()
            || output
                .status
                .code()
                .map(|c| extra_ok_codes.contains(&c))
                .unwrap_or(false);

        if !exit_ok {
            let stderr =
                Self::append_auth_help(String::from_utf8_lossy(&output.stderr).trim().to_string());
            let joined = format!("git {}", args.join(" "));
            return Err(GitError::CommandFailed {
                command: joined,
                stderr,
                exit_code: output.status.code(),
            });
        }

        let stdout = String::from_utf8_lossy(&output.stdout)
            .trim_end_matches(['\n', '\r'])
            .to_string();
        Ok(stdout)
    }

    fn path_to_string(path: &Path) -> String {
        path.to_string_lossy().to_string()
    }

    fn split_config_entry(line: &str) -> Option<(&str, &str)> {
        let split_at = line.char_indices().find_map(|(index, ch)| {
            if ch.is_whitespace() {
                Some(index)
            } else {
                None
            }
        })?;
        let key = line[..split_at].trim();
        let value = line[split_at..].trim();
        if key.is_empty() || value.is_empty() {
            return None;
        }
        Some((key, value))
    }

    fn submodule_name_from_key<'a>(key: &'a str, suffix: &str) -> Option<&'a str> {
        key.strip_prefix("submodule.")?.strip_suffix(suffix)
    }

    fn get_gitmodules_value(repo_path: &Path, name: &str, field: &str) -> Option<String> {
        let key = format!("submodule.{name}.{field}");
        Self::run_git_allow_exit_codes(
            &["config", "--file", ".gitmodules", "--get", key.as_str()],
            Some(repo_path),
            &[1],
        )
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    }

    fn get_submodule_local_url(repo_path: &Path, name: &str) -> Option<String> {
        let key = format!("submodule.{name}.url");
        Self::run_git_allow_exit_codes(&["config", "--get", key.as_str()], Some(repo_path), &[1])
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    }

    fn default_remote_name(repo_path: &Path) -> String {
        if let Some(branch) = Self::current_branch_name(repo_path) {
            if branch != "HEAD" {
                let key = format!("branch.{branch}.remote");
                if let Some(remote) = Self::run_git_allow_exit_codes(
                    &["config", "--get", key.as_str()],
                    Some(repo_path),
                    &[1],
                )
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                {
                    return remote;
                }
            }
        }
        "origin".to_string()
    }

    fn superproject_base_url(repo_path: &Path) -> String {
        let remote = Self::default_remote_name(repo_path);
        Self::run_git_allow_exit_codes(
            &["remote", "get-url", remote.as_str()],
            Some(repo_path),
            &[2],
        )
        .ok()
        .map(|url| url.trim().trim_end_matches('/').to_string())
        .filter(|url| !url.is_empty())
        .unwrap_or_else(|| repo_path.to_string_lossy().trim_end_matches('/').to_string())
    }

    fn is_relative_submodule_url(url: &str) -> bool {
        url == "." || url == ".." || url.starts_with("./") || url.starts_with("../")
    }

    fn chop_last_url_component(url: &mut String) -> bool {
        let Some(index) = url.rfind(['/', ':']) else {
            url.clear();
            return false;
        };
        let separator = url.as_bytes()[index] as char;
        url.truncate(index);
        separator == ':'
    }

    fn join_relative_submodule_url(base_url: &str, configured_url: &str) -> String {
        let mut base = base_url.trim_end_matches('/').to_string();
        let mut rest = configured_url;
        let mut colon_separator = false;
        while let Some(next) = rest.strip_prefix("../") {
            rest = next;
            colon_separator = Self::chop_last_url_component(&mut base) || colon_separator;
        }
        if rest == ".." {
            colon_separator = Self::chop_last_url_component(&mut base) || colon_separator;
            rest = "";
        }
        while let Some(next) = rest.strip_prefix("./") {
            rest = next;
        }
        if rest == "." {
            rest = "";
        }
        let separator = if colon_separator { ":" } else { "/" };
        if rest.is_empty() {
            base
        } else if base.is_empty() {
            rest.to_string()
        } else {
            format!("{base}{separator}{rest}")
        }
    }

    fn resolved_submodule_url(repo_path: &Path, configured_url: &str) -> String {
        if !Self::is_relative_submodule_url(configured_url) {
            return configured_url.to_string();
        }
        Self::join_relative_submodule_url(&Self::superproject_base_url(repo_path), configured_url)
    }

    fn collect_configured_submodules(repo_path: &Path) -> GitResult<Vec<ConfiguredSubmodule>> {
        if !repo_path.join(".gitmodules").exists() {
            return Ok(vec![]);
        }

        let output = Self::run_git_allow_exit_codes(
            &[
                "config",
                "--file",
                ".gitmodules",
                "--get-regexp",
                r"^submodule\..*\.path$",
            ],
            Some(repo_path),
            &[1],
        )?;

        let mut submodules = Vec::new();
        for line in output.lines() {
            let Some((key, path)) = Self::split_config_entry(line) else {
                continue;
            };
            let Some(name) = Self::submodule_name_from_key(key, ".path") else {
                continue;
            };
            submodules.push(ConfiguredSubmodule {
                name: name.to_string(),
                path: path.to_string(),
                configured_url: Self::get_gitmodules_value(repo_path, name, "url"),
                branch: Self::get_gitmodules_value(repo_path, name, "branch"),
            });
        }

        submodules.sort_by(|left, right| left.path.cmp(&right.path));
        Ok(submodules)
    }

    fn validate_submodule_action(
        request: &SubmoduleActionRequest,
    ) -> GitResult<(PathBuf, ConfiguredSubmodule)> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let path = request.path.trim();
        if path.is_empty() {
            return Err(GitError::InvalidInput(
                "Submodule path cannot be empty".to_string(),
            ));
        }
        if path.contains('\0') {
            return Err(GitError::InvalidInput(
                "Submodule path contains an invalid character".to_string(),
            ));
        }
        let requested_path = Path::new(path);
        if requested_path.is_absolute()
            || requested_path.components().any(|component| {
                matches!(
                    component,
                    std::path::Component::ParentDir
                        | std::path::Component::RootDir
                        | std::path::Component::Prefix(_)
                )
            })
        {
            return Err(GitError::InvalidInput(format!(
                "Invalid submodule path: {path}"
            )));
        }

        let submodule = Self::collect_configured_submodules(&repo_path)?
            .into_iter()
            .find(|submodule| submodule.path == path)
            .ok_or_else(|| {
                GitError::InvalidInput(format!("No configured submodule found at {path}"))
            })?;

        Ok((repo_path, submodule))
    }

    fn submodule_input_error(code: &str, message: impl std::fmt::Display) -> GitError {
        GitError::InvalidInput(format!("{code}: {message}"))
    }

    fn ensure_submodule_initialised(
        repo_path: &Path,
        submodule: &ConfiguredSubmodule,
    ) -> GitResult<PathBuf> {
        let submodule_path = repo_path.join(&submodule.path);
        if !submodule_path.join(".git").exists() {
            return Err(Self::submodule_input_error(
                "SUBMODULE_UNINITIALISED",
                format!("Submodule {} is not initialised", submodule.path),
            ));
        }
        Ok(submodule_path)
    }

    fn operation_result(message: String, output: String, repo_path: &Path) -> OperationResult {
        OperationResult {
            message,
            output: (!output.trim().is_empty()).then_some(output),
            repo_path: Some(Self::path_to_string(repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        }
    }

    fn write_commit_message_file(message: &str) -> GitResult<PathBuf> {
        let temp_dir = std::env::temp_dir();
        let process_id = std::process::id();
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);

        for attempt in 0..100 {
            let path = temp_dir.join(format!(
                "gitmun-commit-message-{process_id}-{timestamp}-{attempt}.txt"
            ));
            let mut file = match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            };
            file.write_all(message.as_bytes())?;
            file.write_all(b"\n")?;
            return Ok(path);
        }

        Err(GitError::IoError(
            "Could not create a temporary commit message file".to_string(),
        ))
    }

    fn strip_terminal_controls(text: &str) -> String {
        let mut cleaned = String::with_capacity(text.len());
        let mut chars = text.chars();
        while let Some(character) = chars.next() {
            if character != '\u{1b}' {
                cleaned.push(character);
                continue;
            }

            match chars.next() {
                Some('[') => {
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    let mut previous_was_escape = false;
                    for next in chars.by_ref() {
                        if next == '\u{7}' || (previous_was_escape && next == '\\') {
                            break;
                        }
                        previous_was_escape = next == '\u{1b}';
                    }
                }
                Some(_) | None => {}
            }
        }
        cleaned
    }

    fn hooks_from_trace(trace_path: &Path) -> Vec<(String, String, Option<i32>)> {
        let Ok(trace) = fs::read_to_string(trace_path) else {
            return Vec::new();
        };
        let root_session_id = trace.lines().find_map(|line| {
            serde_json::from_str::<serde_json::Value>(line)
                .ok()?
                .get("sid")?
                .as_str()
                .map(str::to_string)
        });
        let Some(root_session_id) = root_session_id else {
            return Vec::new();
        };
        let mut hooks = Vec::new();
        let mut exit_codes = HashMap::new();
        for line in trace.lines() {
            let Ok(event) = serde_json::from_str::<serde_json::Value>(line) else {
                continue;
            };
            let Some(session_id) = event.get("sid").and_then(serde_json::Value::as_str) else {
                continue;
            };
            if session_id != root_session_id
                && !session_id
                    .strip_prefix(root_session_id.as_str())
                    .is_some_and(|suffix| suffix.starts_with('/'))
            {
                continue;
            }
            let child_id = event.get("child_id").and_then(serde_json::Value::as_u64);
            match event.get("event").and_then(serde_json::Value::as_str) {
                Some("child_start")
                    if event.get("child_class").and_then(serde_json::Value::as_str)
                        == Some("hook") =>
                {
                    if let (Some(child_id), Some(hook_name)) = (
                        child_id,
                        event.get("hook_name").and_then(serde_json::Value::as_str),
                    ) {
                        hooks.push((format!("{session_id}:{child_id}"), hook_name.to_string()));
                    }
                }
                Some("child_exit") => {
                    if let (Some(child_id), Some(code)) = (
                        child_id,
                        event.get("code").and_then(serde_json::Value::as_i64),
                    ) {
                        exit_codes.insert(format!("{session_id}:{child_id}"), code as i32);
                    }
                }
                _ => {}
            }
        }
        hooks
            .into_iter()
            .map(|(key, hook_name)| (key.clone(), hook_name, exit_codes.get(&key).copied()))
            .collect()
    }

    fn run_git_with_hook_progress(
        repo_path: &Path,
        args: &[String],
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<HookCommandOutput> {
        Self::run_git_with_index_progress(repo_path, args, on_progress, None)
    }

    fn run_git_with_index_progress(
        repo_path: &Path,
        args: &[String],
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
        index: Option<&Path>,
    ) -> GitResult<HookCommandOutput> {
        const MAX_CAPTURED_OUTPUT_BYTES: usize = 1024 * 1024;

        let git_dir = Self::run_git(&["rev-parse", "--absolute-git-dir"], Some(repo_path))?;
        let trace = tempfile::NamedTempFile::new_in(Path::new(&git_dir))?;
        let mut environment = vec![("GIT_TRACE2_EVENT", trace.path().as_os_str())];
        if let Some(index) = index {
            environment.push(("GIT_INDEX_FILE", index.as_os_str()));
        }
        let mut command = crate::git_command_with_environment(&environment);
        Self::configure_command(&mut command);
        command
            .args(args)
            .current_dir(repo_path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = command.spawn()?;
        let stdout = child.stdout.take().expect("Git command stdout is piped");
        let stderr = child.stderr.take().expect("Git command stderr is piped");
        let captured = Arc::new(Mutex::new((String::new(), false)));
        let spawn_reader = |reader: Box<dyn Read + Send>, stream: CommitOutputStream| {
            let captured = Arc::clone(&captured);
            let on_progress = Arc::clone(&on_progress);
            std::thread::spawn(move || {
                let mut reader = std::io::BufReader::new(reader);
                let mut buffer = [0_u8; 4096];
                loop {
                    let bytes_read = match reader.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(bytes_read) => bytes_read,
                    };
                    let text = Self::strip_terminal_controls(&String::from_utf8_lossy(
                        &buffer[..bytes_read],
                    ));
                    if text.is_empty() {
                        continue;
                    }
                    let mut emitted = None;
                    let mut truncation_marker = false;
                    if let Ok(mut output) = captured.lock() {
                        let remaining = MAX_CAPTURED_OUTPUT_BYTES.saturating_sub(output.0.len());
                        if remaining == 0 {
                            truncation_marker = !output.1;
                            output.1 = true;
                        } else if text.len() > remaining {
                            let mut end = remaining;
                            while end > 0 && !text.is_char_boundary(end) {
                                end -= 1;
                            }
                            let accepted = text[..end].to_string();
                            output.0.push_str(&accepted);
                            emitted = Some(accepted);
                            truncation_marker = !output.1;
                            output.1 = true;
                        } else {
                            output.0.push_str(&text);
                            emitted = Some(text);
                        }
                    }
                    if let Some(text) = emitted {
                        on_progress(CommitProgressEvent::Output {
                            stream: stream.clone(),
                            text,
                            truncated: false,
                        });
                    }
                    if truncation_marker {
                        on_progress(CommitProgressEvent::Output {
                            stream: stream.clone(),
                            text: String::new(),
                            truncated: true,
                        });
                    }
                }
            })
        };
        let stdout_reader = spawn_reader(Box::new(stdout), CommitOutputStream::Stdout);
        let stderr_reader = spawn_reader(Box::new(stderr), CommitOutputStream::Stderr);
        let mut announced_hooks = HashSet::new();
        let mut finished_hooks = HashSet::new();
        let status = loop {
            for (key, hook_name, hook_exit_status) in Self::hooks_from_trace(trace.path()) {
                if announced_hooks.insert(key.clone()) {
                    on_progress(CommitProgressEvent::HookStarted {
                        hook_name: hook_name.clone(),
                    });
                }
                if let Some(exit_status) = hook_exit_status
                    && finished_hooks.insert(key)
                {
                    on_progress(CommitProgressEvent::HookFinished {
                        hook_name,
                        exit_status: Some(exit_status),
                    });
                }
            }
            if let Some(status) = child.try_wait()? {
                break status;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        };
        drop(stdout_reader.join());
        drop(stderr_reader.join());
        let hooks = Self::hooks_from_trace(trace.path());
        for (key, hook_name, hook_exit_status) in &hooks {
            if announced_hooks.insert(key.clone()) {
                on_progress(CommitProgressEvent::HookStarted {
                    hook_name: hook_name.clone(),
                });
            }
            if let Some(exit_status) = hook_exit_status
                && finished_hooks.insert(key.clone())
            {
                on_progress(CommitProgressEvent::HookFinished {
                    hook_name: hook_name.clone(),
                    exit_status: Some(*exit_status),
                });
            }
        }
        let (output, output_truncated) = captured
            .lock()
            .map(|output| output.clone())
            .unwrap_or_default();
        Ok(HookCommandOutput {
            status,
            output: (!output.trim().is_empty()).then_some(output),
            output_truncated,
            hooks,
        })
    }

    pub fn commit_changes_with_progress(
        &self,
        request: &CommitRequest,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<CommitAttemptResult> {
        self.commit_with_index(request, on_progress, None)
    }

    pub(crate) fn commit_with_index(
        &self,
        request: &CommitRequest,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
        index: Option<&Path>,
    ) -> GitResult<CommitAttemptResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let message = request.message.trim();
        if message.is_empty() {
            return Err(GitError::InvalidInput(
                "Commit message cannot be empty".to_string(),
            ));
        }

        let message_file_path = Self::write_commit_message_file(message)?;
        let message_file = Self::path_to_string(&message_file_path);
        let mut args = vec!["commit".to_string(), "--file".to_string(), message_file];
        if request.skip_hooks {
            args.push("--no-verify".to_string());
        }
        if request.amend == Some(true) {
            args.push("--amend".to_string());
        }
        let commit_gpgsign = Self::run_git_allow_exit_codes(
            &["config", "--get", "commit.gpgsign"],
            Some(&repo_path),
            &[1],
        )
        .ok()
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty());
        let should_sign = match commit_gpgsign.as_deref() {
            Some("false") | Some("0") | Some("no") | Some("off") => false,
            Some("true") | Some("1") | Some("yes") | Some("on") => true,
            Some(_) => true,
            None => false,
        };
        if should_sign {
            #[cfg(windows)]
            {
                let signing_format = Self::run_git_allow_exit_codes(
                    &["config", "--get", "gpg.format"],
                    Some(&repo_path),
                    &[1],
                )
                .ok()
                .map(|value| value.trim().to_ascii_lowercase());
                if !matches!(signing_format.as_deref(), Some("ssh")) {
                    crate::ensure_windows_gpg_program_configured(Some(&repo_path))
                        .map_err(GitError::InvalidInput)?;
                }
            }
            args.push("-S".to_string());
        }
        let outcome = Self::run_git_with_index_progress(&repo_path, &args, on_progress, index)?;
        drop(fs::remove_file(&message_file_path));
        if outcome.status.success() {
            return Ok(CommitAttemptResult::Committed {
                result: OperationResult {
                    message: format!("Committed changes in {}", repo_path.display()),
                    output: outcome.output,
                    repo_path: Some(Self::path_to_string(&repo_path)),
                    backend_used: "git-cli".to_string(),
                    interpreted_error: None,
                },
                output_truncated: outcome.output_truncated,
            });
        }

        let rejected_hook = outcome
            .hooks
            .into_iter()
            .rev()
            .find(|(_, _, hook_exit_status)| hook_exit_status.is_some_and(|code| code != 0));
        if let Some((_, hook_name, hook_exit_status)) = rejected_hook {
            let bypass_supported = matches!(hook_name.as_str(), "pre-commit" | "commit-msg");
            return Ok(CommitAttemptResult::HookRejected {
                hook_name,
                exit_status: hook_exit_status,
                output: outcome.output,
                output_truncated: outcome.output_truncated,
                bypass_supported,
            });
        }

        Err(GitError::CommandFailed {
            command: "git commit".to_string(),
            stderr: outcome.output.unwrap_or_default(),
            exit_code: outcome.status.code(),
        })
    }

    fn clean_commit_edit_message(message: &str) -> String {
        message
            .lines()
            .filter(|line| !line.starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_string()
    }

    fn validate_repo_relative_path(path: &str) -> GitResult<String> {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return Err(GitError::InvalidInput(
                "File path cannot be empty".to_string(),
            ));
        }
        if trimmed.contains('\0') {
            return Err(GitError::InvalidInput(
                "File path contains an invalid character".to_string(),
            ));
        }

        let candidate = Path::new(trimmed);
        if candidate.is_absolute()
            || candidate.components().any(|component| {
                matches!(
                    component,
                    std::path::Component::ParentDir
                        | std::path::Component::RootDir
                        | std::path::Component::Prefix(_)
                )
            })
        {
            return Err(GitError::InvalidInput(format!(
                "Invalid file path: {trimmed}"
            )));
        }

        Ok(trimmed.replace('\\', "/"))
    }

    fn validate_patch_path(patch_path: &str) -> GitResult<PathBuf> {
        let trimmed = patch_path.trim();
        if trimmed.is_empty() {
            return Err(GitError::InvalidInput(
                "Patch path cannot be empty".to_string(),
            ));
        }
        if trimmed.contains('\0') {
            return Err(GitError::InvalidInput(
                "Patch path contains an invalid character".to_string(),
            ));
        }

        Ok(PathBuf::from(trimmed))
    }

    fn validate_commit_hash(repo_path: &Path, commit_hash: &str) -> GitResult<String> {
        let trimmed = commit_hash.trim();
        if trimmed.is_empty() {
            return Err(GitError::InvalidInput(
                Self::PATCH_EXPORT_COMMIT_HASH_EMPTY.to_string(),
            ));
        }
        if trimmed.contains('\0') {
            return Err(GitError::InvalidInput(
                Self::PATCH_EXPORT_COMMIT_HASH_INVALID_CHARACTER.to_string(),
            ));
        }

        let commit_ref = format!("{trimmed}^{{commit}}");
        let output = Self::run_git_allow_exit_codes(
            &["rev-parse", "--verify", "--quiet", &commit_ref],
            Some(repo_path),
            &[1],
        )?;
        let resolved = output.trim();
        if resolved.is_empty() {
            return Err(GitError::InvalidInput(format!(
                "{}::{trimmed}",
                Self::PATCH_EXPORT_COMMIT_HASH_INVALID
            )));
        }

        Ok(resolved.to_string())
    }

    fn git_diff_for_paths(repo_path: &Path, staged: bool, paths: &[String]) -> GitResult<String> {
        if paths.is_empty() {
            return Ok(String::new());
        }

        let mut args: Vec<&str> = vec!["diff"];
        if staged {
            args.push("--cached");
        }
        args.push("--full-index");
        args.push("--binary");
        args.push("--");
        args.extend(paths.iter().map(String::as_str));
        Self::run_git_allow_exit_codes_without_optional_locks(&args, Some(repo_path), &[1])
    }

    fn git_diff_for_all(repo_path: &Path, staged: bool) -> GitResult<String> {
        let mut args = vec!["diff"];
        if staged {
            args.push("--cached");
        }
        args.push("--full-index");
        args.push("--binary");
        args.push("--");
        Self::run_git_allow_exit_codes_without_optional_locks(&args, Some(repo_path), &[1])
    }

    fn git_untracked_patch(repo_path: &Path, path: &str) -> GitResult<String> {
        let null_device = if cfg!(windows) { "NUL" } else { "/dev/null" };
        let output = Self::run_git_allow_exit_codes(
            &[
                "diff",
                "--no-index",
                "--full-index",
                "--binary",
                "--",
                null_device,
                path,
            ],
            Some(repo_path),
            &[1],
        )?;

        Ok(output
            .replace("a/dev/null", "/dev/null")
            .replace("a/NUL", "/dev/null"))
    }

    fn tracked_paths(repo_path: &Path, paths: &[String]) -> GitResult<HashSet<String>> {
        if paths.is_empty() {
            return Ok(HashSet::new());
        }

        let mut args: Vec<&str> = vec!["ls-files", "--"];
        args.extend(paths.iter().map(String::as_str));
        let output = Self::run_git_allow_exit_codes(&args, Some(repo_path), &[1])?;
        Ok(output.lines().map(|line| line.to_string()).collect())
    }

    fn untracked_paths(repo_path: &Path) -> GitResult<Vec<String>> {
        let output = Self::run_git_bytes(
            &["ls-files", "--others", "--exclude-standard", "-z"],
            Some(repo_path),
        )?;
        Ok(output
            .split(|byte| *byte == b'\0')
            .filter(|path| !path.is_empty() && !path.ends_with(b"/"))
            .map(|path| String::from_utf8_lossy(path).into_owned())
            .collect())
    }

    fn literal_pathspec(path: &str) -> String {
        format!(":(literal){path}")
    }

    fn selected_literal_pathspecs(paths: &[String]) -> Vec<String> {
        let mut seen = HashSet::new();
        paths
            .iter()
            .filter(|path| seen.insert(path.as_str()))
            .map(|path| Self::literal_pathspec(path))
            .collect()
    }

    fn staged_paths_excluding(
        repo_path: &Path,
        selected_paths: &HashSet<&str>,
    ) -> GitResult<Vec<String>> {
        let output = Self::run_git_bytes(
            &[
                "diff",
                "--cached",
                "--name-only",
                "--no-renames",
                "-z",
                "--",
            ],
            Some(repo_path),
        )?;
        Ok(output
            .split(|byte| *byte == b'\0')
            .filter(|path| !path.is_empty())
            .map(|path| String::from_utf8_lossy(path).into_owned())
            .filter(|path| !selected_paths.contains(path.as_str()))
            .collect())
    }

    fn run_git_with_index(repo_path: &Path, index_path: &Path, args: &[&str]) -> GitResult<String> {
        let mut command = crate::git_command();
        Self::configure_command(&mut command);
        let output = command
            .current_dir(repo_path)
            .env("GIT_INDEX_FILE", index_path)
            .args(args)
            .output()?;
        if !output.status.success() {
            return Err(GitError::CommandFailed {
                command: format!("git {}", args.join(" ")),
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
                exit_code: output.status.code(),
            });
        }
        Ok(String::from_utf8_lossy(&output.stdout)
            .trim_end()
            .to_string())
    }

    fn run_git_index_paths(
        repo_path: &Path,
        index_path: &Path,
        args: &[&str],
        paths: &[String],
    ) -> GitResult<String> {
        let mut pathspec_file = tempfile::NamedTempFile::new()?;
        for pathspec in Self::selected_literal_pathspecs(paths) {
            pathspec_file.write_all(pathspec.as_bytes())?;
            pathspec_file.write_all(&[0])?;
        }
        pathspec_file.flush()?;
        let pathspec_arg = format!("--pathspec-from-file={}", pathspec_file.path().display());
        let mut args = args.to_vec();
        args.extend([pathspec_arg.as_str(), "--pathspec-file-nul"]);
        Self::run_git_with_index(repo_path, index_path, &args)
    }

    fn stash_selected_paths(repo_path: &Path, paths: &[String]) -> GitResult<Vec<String>> {
        let mut selected: HashSet<String> = paths.iter().cloned().collect();
        let output = Self::run_git_bytes(
            &[
                "diff",
                "--cached",
                "--name-status",
                "-z",
                "--find-renames",
                "--",
            ],
            Some(repo_path),
        )?;
        let mut fields = output
            .split(|byte| *byte == b'\0')
            .filter(|field| !field.is_empty());
        while let Some(status) = fields.next() {
            let Some(source) = fields.next() else { break };
            if status.starts_with(b"R") || status.starts_with(b"C") {
                let Some(destination) = fields.next() else {
                    break;
                };
                if status.starts_with(b"R") {
                    let source = String::from_utf8_lossy(source).into_owned();
                    let destination = String::from_utf8_lossy(destination).into_owned();
                    if selected.contains(&source) || selected.contains(&destination) {
                        selected.insert(source);
                        selected.insert(destination);
                    }
                }
            }
        }
        let mut selected: Vec<String> = selected.into_iter().collect();
        selected.sort();
        Ok(selected)
    }

    fn changed_unstaged_paths(repo_path: &Path) -> GitResult<Vec<String>> {
        let output = Self::run_git_allow_exit_codes_without_optional_locks(
            &["diff", "--name-only", "--"],
            Some(repo_path),
            &[1],
        )?;
        Ok(output
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(ToString::to_string)
            .collect())
    }

    fn append_patch(target: &mut String, patch: &str) {
        // Strip trailing newlines only: a final blank context line is a single
        // space that must survive so git can parse the hunk.
        let patch = patch.trim_end_matches(['\n', '\r']);
        if patch.is_empty() {
            return;
        }
        if !target.is_empty() {
            target.push('\n');
        }
        target.push_str(patch);
        target.push('\n');
    }

    fn git_plain_patch_for_commit(repo_path: &Path, commit_hash: &str) -> GitResult<String> {
        let parents_output = Self::run_git(
            &["rev-list", "--parents", "-n", "1", commit_hash],
            Some(repo_path),
        )?;
        let mut parts = parents_output.split_whitespace();
        let resolved_hash = parts.next().unwrap_or(commit_hash);
        let base_hash = parts.next().unwrap_or(Self::EMPTY_TREE_HASH);

        Self::run_git_allow_exit_codes(
            &[
                "diff",
                "--full-index",
                "--binary",
                base_hash,
                resolved_hash,
                "--",
            ],
            Some(repo_path),
            &[1],
        )
    }

    fn build_commit_patch(
        request: &ExportCommitPatchRequest,
        repo_path: &Path,
    ) -> GitResult<String> {
        if request.commit_hashes.is_empty() {
            return Err(GitError::InvalidInput(
                Self::PATCH_EXPORT_NO_COMMITS_SELECTED.to_string(),
            ));
        }

        let mut output = String::new();
        for commit_hash in request.commit_hashes.iter().rev() {
            let resolved_hash = Self::validate_commit_hash(repo_path, commit_hash)?;
            Self::append_patch(
                &mut output,
                &Self::git_plain_patch_for_commit(repo_path, &resolved_hash)?,
            );
        }

        Ok(output)
    }

    fn selected_paths(files: &[ExportPatchFileSelection], staged: bool) -> GitResult<Vec<String>> {
        let mut paths = Vec::new();
        let mut seen = HashSet::new();
        for file in files.iter().filter(|file| file.staged == staged) {
            let path = Self::validate_repo_relative_path(&file.path)?;
            if seen.insert(path.clone()) {
                paths.push(path);
            }
        }
        Ok(paths)
    }

    fn build_unstaged_patch(repo_path: &Path, paths: &[String]) -> GitResult<String> {
        let mut output = String::new();
        let tracked = Self::tracked_paths(repo_path, paths)?;
        let tracked_paths: Vec<String> = paths
            .iter()
            .filter(|path| tracked.contains(*path))
            .cloned()
            .collect();

        Self::append_patch(
            &mut output,
            &Self::git_diff_for_paths(repo_path, false, &tracked_paths)?,
        );

        for path in paths.iter().filter(|path| !tracked.contains(*path)) {
            Self::append_patch(&mut output, &Self::git_untracked_patch(repo_path, path)?);
        }

        Ok(output)
    }

    fn build_patch(request: &ExportPatchRequest, repo_path: &Path) -> GitResult<String> {
        let mut output = String::new();

        match request.scope {
            ExportPatchScope::Staged => {
                Self::append_patch(&mut output, &Self::git_diff_for_all(repo_path, true)?);
            }
            ExportPatchScope::Unstaged => {
                let mut paths = Self::changed_unstaged_paths(repo_path)?;
                paths.extend(Self::untracked_paths(repo_path)?);
                Self::append_patch(&mut output, &Self::build_unstaged_patch(repo_path, &paths)?);
            }
            ExportPatchScope::All => {
                Self::append_patch(&mut output, &Self::git_diff_for_all(repo_path, true)?);
                let mut paths = Self::changed_unstaged_paths(repo_path)?;
                paths.extend(Self::untracked_paths(repo_path)?);
                Self::append_patch(&mut output, &Self::build_unstaged_patch(repo_path, &paths)?);
            }
            ExportPatchScope::Selected => {
                let staged_paths = Self::selected_paths(&request.files, true)?;
                let unstaged_paths = Self::selected_paths(&request.files, false)?;
                Self::append_patch(
                    &mut output,
                    &Self::git_diff_for_paths(repo_path, true, &staged_paths)?,
                );
                Self::append_patch(
                    &mut output,
                    &Self::build_unstaged_patch(repo_path, &unstaged_paths)?,
                );
            }
        }

        Ok(output)
    }

    fn patch_three_way_blocked_message() -> String {
        Self::PATCH_IMPORT_THREE_WAY_BLOCKED.to_string()
    }

    fn status_has_tracked_changes(output: &str) -> bool {
        output
            .lines()
            .map(str::trim)
            .any(|line| !line.is_empty() && !line.starts_with("?? "))
    }

    fn status_has_unmerged_files(output: &str) -> bool {
        output.lines().any(|line| {
            let Some(status) = line.get(0..2) else {
                return false;
            };
            matches!(status, "DD" | "AU" | "UD" | "UA" | "DU" | "AA" | "UU")
        })
    }

    fn ensure_clean_for_three_way_patch(repo_path: &Path) -> GitResult<()> {
        let output = Self::run_git_without_optional_locks(
            &["status", "--porcelain=v1", "--untracked-files=no"],
            Some(repo_path),
        )?;
        if Self::status_has_tracked_changes(&output) {
            return Err(GitError::InvalidInput(
                Self::patch_three_way_blocked_message(),
            ));
        }
        Ok(())
    }

    fn apply_patch_three_way(repo_path: &Path, patch_path: &str) -> GitResult<OperationResult> {
        Self::ensure_clean_for_three_way_patch(repo_path)?;

        match Self::run_git(
            &["apply", "--3way", "--binary", patch_path],
            Some(repo_path),
        ) {
            Ok(output) => Ok(Self::operation_result(
                Self::PATCH_IMPORT_APPLIED.to_string(),
                output,
                repo_path,
            )),
            Err(GitError::CommandFailed {
                command,
                stderr,
                exit_code,
            }) => {
                let status_output = Self::run_git_without_optional_locks(
                    &["status", "--porcelain=v1"],
                    Some(repo_path),
                )?;
                if Self::status_has_unmerged_files(&status_output) {
                    return Ok(Self::operation_result(
                        Self::PATCH_IMPORT_CONFLICTS.to_string(),
                        stderr,
                        repo_path,
                    ));
                }

                if stderr.contains("does not match index") {
                    return Err(GitError::InvalidInput(
                        Self::patch_three_way_blocked_message(),
                    ));
                }

                Err(GitError::CommandFailed {
                    command,
                    stderr,
                    exit_code,
                })
            }
            Err(error) => Err(error),
        }
    }

    fn submodule_index_commit(repo_path: &Path, path: &str) -> Option<String> {
        let output = Self::run_git_allow_exit_codes(
            &["ls-files", "--stage", "--", path],
            Some(repo_path),
            &[1],
        )
        .ok()?;
        output.lines().find_map(|entry| {
            let mut parts = entry.split_whitespace();
            let mode = parts.next()?;
            let commit = parts.next()?;
            let stage = parts.next()?;
            (mode == "160000" && stage == "0").then(|| commit.to_string())
        })
    }

    fn submodule_head_commit(repo_path: &Path, path: &str) -> Option<String> {
        let output = Self::run_git_allow_exit_codes(
            &["ls-tree", "HEAD", "--", path],
            Some(repo_path),
            &[128],
        )
        .ok()?;
        let mut parts = output.split_whitespace();
        let mode = parts.next()?;
        let _kind = parts.next()?;
        let commit = parts.next()?;
        (mode == "160000").then(|| commit.to_string())
    }

    fn is_gitlink_path(repo_path: &Path, path: &str) -> bool {
        Self::submodule_index_commit(repo_path, path).is_some()
            || Self::submodule_head_commit(repo_path, path).is_some()
    }

    fn reject_gitlink_file_operation(repo_path: &Path, path: &str) -> GitResult<()> {
        if Self::is_gitlink_path(repo_path, path) {
            return Err(GitError::InvalidInput(
                "Submodule commit references cannot be edited, diffed, discarded, or hunk-staged as files"
                    .to_string(),
            ));
        }
        Ok(())
    }

    fn submodule_status_prefix(repo_path: &Path, path: &str) -> Option<char> {
        Self::run_git_allow_exit_codes(&["submodule", "status", "--", path], Some(repo_path), &[1])
            .ok()
            .and_then(|output| output.chars().next())
    }

    fn submodule_checked_out_commit(repo_path: &Path, path: &str) -> Option<String> {
        let submodule_path = repo_path.join(path);
        if !submodule_path.join(".git").exists() {
            return None;
        }
        Self::run_git_allow_exit_codes(&["rev-parse", "HEAD"], Some(&submodule_path), &[128])
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    }

    fn submodule_current_branch(repo_path: &Path, path: &str) -> Option<String> {
        let submodule_path = repo_path.join(path);
        Self::run_git_allow_exit_codes(&["branch", "--show-current"], Some(&submodule_path), &[128])
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    }

    fn submodule_is_dirty(repo_path: &Path, path: &str) -> bool {
        let submodule_path = repo_path.join(path);
        Self::run_git_allow_exit_codes_without_optional_locks(
            &["-c", "core.quotepath=false", "status", "--porcelain=v1"],
            Some(&submodule_path),
            &[128],
        )
        .map(|output| !output.trim().is_empty())
        .unwrap_or(false)
    }

    fn classify_submodule(
        conflict: bool,
        missing: bool,
        uninitialised: bool,
        sync_required: bool,
        dirty: bool,
        out_of_sync: bool,
    ) -> SubmoduleState {
        if conflict {
            SubmoduleState::Conflict
        } else if missing {
            SubmoduleState::Missing
        } else if uninitialised {
            SubmoduleState::Uninitialised
        } else if sync_required {
            SubmoduleState::SyncRequired
        } else if dirty {
            SubmoduleState::Dirty
        } else if out_of_sync {
            SubmoduleState::OutOfSync
        } else {
            SubmoduleState::Clean
        }
    }

    fn collect_gitlink_paths(repo_path: &Path) -> HashSet<String> {
        let mut paths = HashSet::new();
        if let Ok(output) = Self::run_git_allow_exit_codes_without_optional_locks(
            &[
                "-c",
                "core.quotepath=false",
                "-c",
                "submodule.recurse=false",
                "ls-files",
                "--stage",
            ],
            Some(repo_path),
            &[1],
        ) {
            for line in output.lines() {
                if !line.starts_with("160000 ") {
                    continue;
                }
                if let Some(path) = line.split_once('\t').map(|(_, path)| path.trim()) {
                    if !path.is_empty() {
                        paths.insert(path.to_string());
                    }
                }
            }
        }
        if let Ok(output) = Self::run_git_allow_exit_codes_without_optional_locks(
            &[
                "-c",
                "core.quotepath=false",
                "-c",
                "submodule.recurse=false",
                "ls-tree",
                "-r",
                "-z",
                "HEAD",
            ],
            Some(repo_path),
            &[1, 128],
        ) {
            for record in output.split('\0') {
                if !record.starts_with("160000 ") {
                    continue;
                }
                if let Some(path) = record.split_once('\t').map(|(_, path)| path.trim()) {
                    if !path.is_empty() {
                        paths.insert(path.to_string());
                    }
                }
            }
        }
        paths
    }

    pub(crate) fn collect_submodules_for_status(
        repo_path: &Path,
        dirty_submodule_paths: Option<&HashSet<String>>,
    ) -> Vec<SubmoduleStatus> {
        let mut configured = Self::collect_configured_submodules(repo_path).unwrap_or_default();
        let unmerged = Self::run_git(&["ls-files", "--unmerged", "-z"], Some(repo_path))
            .unwrap_or_default();
        let conflicted_paths: HashSet<&str> = unmerged
            .split('\0')
            .filter_map(|entry| entry.split_once('\t').map(|(_, path)| path))
            .collect();
        let known_paths: HashSet<String> = configured.iter().map(|submodule| submodule.path.clone()).collect();
        for path in Self::collect_gitlink_paths(repo_path) {
            if known_paths.contains(&path) {
                continue;
            }
            configured.push(ConfiguredSubmodule {
                name: path.clone(),
                path,
                configured_url: None,
                branch: None,
            });
        }
        configured.sort_by(|left, right| left.path.cmp(&right.path));
        configured
            .into_iter()
            .map(|submodule| {
                let worktree_path = repo_path.join(&submodule.path);
                let expected_commit = Self::submodule_index_commit(repo_path, &submodule.path);
                let parent_head_commit = Self::submodule_head_commit(repo_path, &submodule.path);
                let checked_out_commit =
                    Self::submodule_checked_out_commit(repo_path, &submodule.path);
                let initialised = checked_out_commit.is_some();
                let status_prefix = Self::submodule_status_prefix(repo_path, &submodule.path);
                let conflict = conflicted_paths.contains(submodule.path.as_str());
                let uninitialised = status_prefix == Some('-')
                    || (!initialised && expected_commit.is_some() && status_prefix != Some('U'));
                let missing = !worktree_path.exists() && !uninitialised;
                let dirty = initialised
                    && dirty_submodule_paths
                        .map(|paths| paths.contains(&submodule.path))
                        .unwrap_or_else(|| Self::submodule_is_dirty(repo_path, &submodule.path));
                let out_of_sync = status_prefix == Some('+')
                    || expected_commit
                        .as_ref()
                        .zip(checked_out_commit.as_ref())
                        .map(|(expected, checked_out)| expected != checked_out)
                        .unwrap_or(false);
                let staged_gitlink = !conflict && parent_head_commit != expected_commit;
                let unstaged_gitlink = !conflict && initialised && expected_commit != checked_out_commit;
                let local_url = Self::get_submodule_local_url(repo_path, &submodule.name);
                let sync_required = submodule
                    .configured_url
                    .as_ref()
                    .zip(local_url.as_ref())
                    .map(|(configured_url, local_url)| {
                        Self::resolved_submodule_url(repo_path, configured_url) != *local_url
                    })
                    .unwrap_or(false);
                let state = Self::classify_submodule(
                    conflict,
                    missing,
                    uninitialised,
                    sync_required,
                    dirty,
                    out_of_sync,
                );
                let current_branch = if initialised {
                    Self::submodule_current_branch(repo_path, &submodule.path)
                } else {
                    None
                };

                SubmoduleStatus {
                    path: submodule.path,
                    name: submodule.name,
                    configured_url: submodule.configured_url,
                    local_url,
                    branch: submodule.branch,
                    current_branch,
                    expected_commit,
                    parent_head_commit,
                    checked_out_commit,
                    staged_gitlink,
                    unstaged_gitlink,
                    upstream_branch: if initialised {
                        Self::upstream_branch_name(&worktree_path)
                    } else {
                        None
                    },
                    initialised,
                    missing,
                    dirty,
                    out_of_sync,
                    sync_required,
                    state,
                }
            })
            .collect()
    }

    fn is_submodule_status_path(path: &str, submodule_paths: &HashSet<String>) -> bool {
        submodule_paths.iter().any(|submodule_path| {
            path == submodule_path
                || path
                    .strip_prefix(submodule_path)
                    .map(|rest| rest.starts_with('/'))
                    .unwrap_or(false)
        })
    }

    pub(crate) fn remove_submodule_file_entries(status: &mut RepoStatus) {
        let submodule_paths: HashSet<String> = status
            .submodules
            .iter()
            .map(|submodule| submodule.path.clone())
            .collect();
        if submodule_paths.is_empty() {
            return;
        }

        let unstaged_gitlinks: HashSet<String> = status
            .submodules
            .iter()
            .filter(|submodule| {
                submodule.state != SubmoduleState::Conflict && submodule.unstaged_gitlink
            })
            .map(|submodule| submodule.path.clone())
            .collect();
        let staged_gitlinks: HashSet<String> = status
            .submodules
            .iter()
            .filter(|submodule| {
                submodule.state != SubmoduleState::Conflict && submodule.staged_gitlink
            })
            .map(|submodule| submodule.path.clone())
            .collect();
        status.changed_files.retain(|file| {
            !Self::is_submodule_status_path(&file.path, &submodule_paths)
                || unstaged_gitlinks.contains(&file.path)
        });
        status.staged_files.retain(|file| {
            !Self::is_submodule_status_path(&file.path, &submodule_paths)
                || staged_gitlinks.contains(&file.path)
        });
        Self::normalise_gitlink_entries(
            &mut status.changed_files,
            &status.submodules,
            false,
        );
        Self::normalise_gitlink_entries(
            &mut status.staged_files,
            &status.submodules,
            true,
        );
        status
            .unversioned_files
            .retain(|path| !Self::is_submodule_status_path(path, &submodule_paths));
        status
            .unversioned_items
            .retain(|item| !Self::is_submodule_status_path(&item.path, &submodule_paths));
    }

    fn normalise_gitlink_entries(
        files: &mut Vec<FileStatusItem>,
        submodules: &[SubmoduleStatus],
        staged: bool,
    ) {
        for submodule in submodules {
            if submodule.state == SubmoduleState::Conflict
                || if staged {
                    !submodule.staged_gitlink
                } else {
                    !submodule.unstaged_gitlink
                }
            {
                continue;
            }

            let (before, after) = if staged {
                (&submodule.parent_head_commit, &submodule.expected_commit)
            } else {
                (&submodule.expected_commit, &submodule.checked_out_commit)
            };
            let status = Self::gitlink_status(before.as_deref(), after.as_deref());

            if let Some(file) = files.iter_mut().find(|file| file.path == submodule.path) {
                file.status = status;
                file.kind = FileEntryKind::Submodule;
            } else {
                files.push(FileStatusItem {
                    path: submodule.path.clone(),
                    status,
                    additions: None,
                    deletions: None,
                    kind: FileEntryKind::Submodule,
                });
            }
        }
        files.sort_by(|left, right| left.path.cmp(&right.path));
    }

    fn gitlink_status(before: Option<&str>, after: Option<&str>) -> String {
        match (before, after) {
            (None, Some(_)) => "A",
            (Some(_), None) => "D",
            _ => "M",
        }
        .to_string()
    }

    pub(crate) fn refresh_unversioned_items(status: &mut RepoStatus, repo_path: &Path) {
        status.unversioned_items = status
            .unversioned_files
            .iter()
            .map(|path| UnversionedItem {
                path: path.clone(),
                kind: if repo_path.join(path).is_dir() {
                    UnversionedItemKind::Directory
                } else {
                    UnversionedItemKind::File
                },
            })
            .collect();
    }

    fn current_branch_name(repo_path: &Path) -> Option<String> {
        Self::run_git_allow_exit_codes(
            &["rev-parse", "--abbrev-ref", "HEAD"],
            Some(repo_path),
            &[128],
        )
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    }

    fn upstream_branch_name(repo_path: &Path) -> Option<String> {
        Self::run_git_allow_exit_codes(
            &[
                "rev-parse",
                "--abbrev-ref",
                "--symbolic-full-name",
                "@{upstream}",
            ],
            Some(repo_path),
            &[128],
        )
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    }

    fn remote_tracking_ref_exists(repo_path: &Path, upstream: &str) -> bool {
        let trimmed = upstream.trim();
        if trimmed.is_empty() {
            return false;
        }

        let full_ref = format!("refs/remotes/{trimmed}");
        Self::run_git(
            &["rev-parse", "--verify", "--quiet", &full_ref],
            Some(repo_path),
        )
        .is_ok()
    }

    fn branch_upstream_status(repo_path: &Path, upstream: Option<&str>) -> UpstreamStatus {
        match upstream {
            Some(upstream_name) if Self::remote_tracking_ref_exists(repo_path, upstream_name) => {
                UpstreamStatus::Tracked
            }
            Some(_) => UpstreamStatus::Missing,
            None => UpstreamStatus::None,
        }
    }

    fn repo_request(repo_path: &Path) -> RepoRequest {
        RepoRequest {
            repo_path: Self::path_to_string(repo_path),
        }
    }

    fn is_detached_head(branch_name: Option<&str>) -> bool {
        matches!(branch_name, Some("HEAD"))
    }

    pub(crate) fn repo_is_shallow(repo_path: &Path) -> bool {
        Self::run_git_allow_exit_codes(
            &["rev-parse", "--is-shallow-repository"],
            Some(repo_path),
            &[128],
        )
        .map(|value| value.trim() == "true")
        .unwrap_or(false)
    }

    fn has_active_operation(status: &RepoStatus) -> bool {
        status.merge_in_progress
            || status.rebase_in_progress
            || status.cherry_pick_in_progress
            || status.revert_in_progress
    }

    fn classify_pull_state(
        current_branch: Option<&str>,
        upstream_branch: Option<&str>,
        ahead: u32,
        behind: u32,
        status: &RepoStatus,
    ) -> (PullState, PullRecommendedAction, String) {
        if Self::is_detached_head(current_branch) {
            return (
                PullState::DetachedHead,
                PullRecommendedAction::None,
                "Pull is unavailable while HEAD is detached.".to_string(),
            );
        }

        if Self::has_active_operation(status) || !status.conflicted_files.is_empty() {
            return (
                PullState::OperationInProgress,
                PullRecommendedAction::None,
                "Finish or abort the current merge, rebase, cherry-pick, or revert before pulling."
                    .to_string(),
            );
        }

        if upstream_branch.is_none() {
            return (
                PullState::NoUpstream,
                PullRecommendedAction::None,
                "This branch does not have an upstream configured.".to_string(),
            );
        }

        match (ahead, behind) {
            (0, 0) => (
                PullState::UpToDate,
                PullRecommendedAction::None,
                "This branch is already up to date with its upstream.".to_string(),
            ),
            (0, _) => (
                PullState::BehindOnly,
                PullRecommendedAction::FfOnlyPull,
                "Remote changes are available and can be fast-forwarded into this branch."
                    .to_string(),
            ),
            (_, 0) => (
                PullState::AheadOnly,
                PullRecommendedAction::Push,
                "This branch only has local commits. Push it instead of pulling.".to_string(),
            ),
            _ => (
                PullState::Divergent,
                PullRecommendedAction::Rebase,
                "This branch and its upstream both have unique commits. Choose rebase or merge before integrating."
                    .to_string(),
            ),
        }
    }

    fn build_pull_analysis(&self, repo_path: &Path) -> GitResult<PullAnalysis> {
        let status = self.get_repo_status(&Self::repo_request(repo_path))?;
        let current_branch = status
            .current_branch
            .clone()
            .or_else(|| Self::current_branch_name(repo_path));
        let upstream_branch = Self::upstream_branch_name(repo_path);
        let (ahead, behind) = match (&current_branch, &upstream_branch) {
            (Some(branch), Some(upstream)) if !Self::is_detached_head(Some(branch)) => {
                Self::get_ahead_behind(repo_path, branch, upstream)
            }
            _ => (0, 0),
        };
        let has_staged_changes = !status.staged_files.is_empty()
            || status.submodules.iter().any(|module| module.staged_gitlink);
        let has_working_tree_changes = has_staged_changes
            || !status.changed_files.is_empty()
            || !status.unversioned_files.is_empty()
            || status.submodules.iter().any(|module| module.dirty || module.unstaged_gitlink);
        let (state, recommended_action, message) = Self::classify_pull_state(
            current_branch.as_deref(),
            upstream_branch.as_deref(),
            ahead,
            behind,
            &status,
        );

        Ok(PullAnalysis {
            repo_path: Self::path_to_string(repo_path),
            current_branch,
            upstream_branch,
            ahead,
            behind,
            has_working_tree_changes,
            has_staged_changes,
            merge_in_progress: status.merge_in_progress,
            rebase_in_progress: status.rebase_in_progress,
            cherry_pick_in_progress: status.cherry_pick_in_progress,
            revert_in_progress: status.revert_in_progress,
            state,
            recommended_action,
            message,
        })
    }

    fn push_failure_branch_context(repo_path: &Path) -> (Option<String>, Option<String>) {
        (
            Self::current_branch_name(repo_path)
                .filter(|branch| !Self::is_detached_head(Some(branch))),
            Self::upstream_branch_name(repo_path),
        )
    }

    fn classify_push_failure(
        repo_path: &Path,
        stderr: &str,
        branch: Option<&str>,
    ) -> PushRejectionAnalysis {
        let (mut current_branch, mut upstream_branch) =
            Self::push_failure_branch_context(repo_path);
        if let Some(branch) = branch {
            current_branch = Some(branch.to_string());
            upstream_branch = Self::run_git(
                &[
                    "rev-parse",
                    "--abbrev-ref",
                    &format!("{branch}@{{upstream}}"),
                ],
                Some(repo_path),
            )
            .ok()
            .map(|value| value.trim().to_string());
        }
        let interpreted = Self::interpret_push_failure(stderr, None);
        let kind = Self::push_failure_kind(interpreted.category);
        let suggested_next_actions = if matches!(kind, PushFailureKind::NoUpstream) {
            vec!["publish".to_string()]
        } else {
            interpreted.suggested_actions
        };

        PushRejectionAnalysis {
            repo_path: Self::path_to_string(repo_path),
            current_branch,
            upstream_branch,
            kind,
            message: interpreted.summary,
            suggested_next_actions,
        }
    }

    fn interpret_push_failure(stderr: &str, exit_code: Option<i32>) -> InterpretedGitError {
        interpret_cli_error(Some("push"), stderr, exit_code)
    }

    fn push_failure_kind(category: GitErrorCategory) -> PushFailureKind {
        match category {
            GitErrorCategory::NonFastForward => PushFailureKind::NonFastForward,
            GitErrorCategory::NoUpstream => PushFailureKind::NoUpstream,
            GitErrorCategory::UpstreamMissing => PushFailureKind::UpstreamMissing,
            GitErrorCategory::Auth => PushFailureKind::Auth,
            GitErrorCategory::Network => PushFailureKind::Network,
            _ => PushFailureKind::Other,
        }
    }

    fn execute_pull_command(
        &self,
        repo_path: &Path,
        args: &[&str],
        success_message: &str,
        conflict_message: &str,
    ) -> GitResult<OperationResult> {
        match Self::run_git(args, Some(repo_path)) {
            Ok(output) => Ok(OperationResult {
                message: success_message.to_string(),
                output: (!output.is_empty()).then_some(output),
                repo_path: Some(Self::path_to_string(repo_path)),
                backend_used: "git-cli".to_string(),
                interpreted_error: None,
            }),
            Err(GitError::CommandFailed { stderr, .. }) => {
                let status = self.get_repo_status(&Self::repo_request(repo_path))?;
                if status.merge_in_progress || status.rebase_in_progress {
                    return Ok(OperationResult {
                        message: conflict_message.to_string(),
                        output: (!stderr.is_empty()).then_some(stderr),
                        repo_path: Some(Self::path_to_string(repo_path)),
                        backend_used: "git-cli".to_string(),
                        interpreted_error: None,
                    });
                }

                Err(GitError::CommandFailed {
                    command: format!("git {}", args.join(" ")),
                    stderr,
                    exit_code: None,
                })
            }
            Err(error) => Err(error),
        }
    }

    fn execute_pull_command_with_progress(
        &self,
        repo_path: &Path,
        mut args: Vec<String>,
        success_message: &str,
        conflict_message: &str,
        integration_kind: PullIntegrationKind,
        skip_hooks: bool,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<GitHookAttemptResult<OperationResult>> {
        if skip_hooks {
            args.push("--no-verify".to_string());
        }

        let outcome = Self::run_git_with_hook_progress(repo_path, &args, on_progress)?;
        let is_rebase_pull = matches!(integration_kind, PullIntegrationKind::Rebase)
            || matches!(integration_kind, PullIntegrationKind::Auto)
                && (outcome
                    .hooks
                    .iter()
                    .any(|(name, _, _)| name == "pre-rebase")
                    || Self::is_rebase_in_progress(repo_path));

        if !is_rebase_pull
            && let Some(failure) = Self::latest_hook_failure(
                &outcome,
                &["pre-merge-commit", "prepare-commit-msg", "commit-msg"],
                &["pre-merge-commit", "commit-msg"],
            )
        {
            Self::rollback_merge_after_hook_failure(repo_path, &failure)?;
            return Ok(GitHookAttemptResult::HookRejected {
                hook_name: failure.hook_name,
                exit_status: failure.exit_status,
                output: failure.output,
                output_truncated: failure.output_truncated,
                bypass_supported: failure.bypass_supported,
            });
        }

        if is_rebase_pull
            && !outcome.status.success()
            && let Some(failure) = Self::latest_hook_failure(
                &outcome,
                &[
                    "pre-rebase",
                    "prepare-commit-msg",
                    "commit-msg",
                    "applypatch-msg",
                    "pre-applypatch",
                ],
                &[],
            )
        {
            return Ok(GitHookAttemptResult::HookRejected {
                hook_name: failure.hook_name,
                exit_status: failure.exit_status,
                output: failure.output,
                output_truncated: failure.output_truncated,
                bypass_supported: false,
            });
        }

        let hook_warning =
            Self::latest_hook_failure(&outcome, &["post-merge", "post-rewrite"], &[]);
        if outcome.status.success() || hook_warning.is_some() {
            return Ok(GitHookAttemptResult::Completed {
                result: OperationResult {
                    message: success_message.to_string(),
                    output: outcome.output,
                    repo_path: Some(Self::path_to_string(repo_path)),
                    backend_used: "git-cli".to_string(),
                    interpreted_error: None,
                },
                hook_warning,
                output_truncated: outcome.output_truncated,
            });
        }

        let status = self.get_repo_status(&Self::repo_request(repo_path))?;
        if status.merge_in_progress || status.rebase_in_progress {
            return Ok(GitHookAttemptResult::Completed {
                result: OperationResult {
                    message: conflict_message.to_string(),
                    output: outcome.output,
                    repo_path: Some(Self::path_to_string(repo_path)),
                    backend_used: "git-cli".to_string(),
                    interpreted_error: None,
                },
                hook_warning: None,
                output_truncated: outcome.output_truncated,
            });
        }

        Err(GitError::CommandFailed {
            command: format!("git {}", args.join(" ")),
            stderr: outcome.output.unwrap_or_default(),
            exit_code: outcome.status.code(),
        })
    }

    fn try_rev_parse(repo_path: &Path, rev: &str) -> Option<String> {
        Self::run_git(&["rev-parse", rev], Some(repo_path))
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    }

    fn resolve_remote_tracking_ref(repo_path: &Path, base_ref: &str) -> Option<String> {
        let trimmed = base_ref.trim();
        if trimmed.is_empty() {
            return None;
        }

        let candidate = trimmed
            .strip_prefix("refs/remotes/")
            .or_else(|| trimmed.strip_prefix("remotes/"))
            .unwrap_or(trimmed);

        if !candidate.contains('/') {
            return None;
        }

        let full_ref = format!("refs/remotes/{candidate}");
        if Self::run_git(
            &["rev-parse", "--verify", "--quiet", &full_ref],
            Some(repo_path),
        )
        .is_ok()
        {
            Some(candidate.to_string())
        } else {
            None
        }
    }

    fn derive_local_branch_from_remote_ref(remote_ref: &str) -> Option<String> {
        let (_, branch_name) = remote_ref.split_once('/')?;
        let branch_name = branch_name.trim();

        if branch_name.is_empty() || branch_name == "HEAD" {
            return None;
        }

        Some(branch_name.to_string())
    }

    fn ensure_valid_branch_name(repo_path: &Path, branch_name: &str) -> GitResult<()> {
        if branch_name.trim().is_empty() {
            return Err(GitError::InvalidInput(
                "Branch name cannot be empty".to_string(),
            ));
        }

        if let Err(GitError::CommandFailed { .. }) = Self::run_git(
            &["check-ref-format", "--branch", branch_name],
            Some(repo_path),
        ) {
            return Err(GitError::InvalidInput(
                "Invalid branch name format".to_string(),
            ));
        }

        Ok(())
    }

    fn has_control_characters(value: &str) -> bool {
        value.chars().any(char::is_control)
    }

    fn validate_git_location(value: &str, field_name: &str) -> GitResult<()> {
        let trimmed = value.trim();

        if trimmed.is_empty() {
            return Err(GitError::InvalidInput(format!(
                "{field_name} cannot be empty"
            )));
        }

        if trimmed.starts_with('-') {
            return Err(GitError::InvalidInput(format!(
                "{field_name} cannot start with '-'"
            )));
        }

        if Self::has_control_characters(trimmed) {
            return Err(GitError::InvalidInput(format!(
                "{field_name} contains invalid control characters"
            )));
        }

        Ok(())
    }

    pub fn validate_clone_repo_url(repo_url: &str) -> GitResult<()> {
        Self::validate_git_location(repo_url, "Repository URL")
    }

    pub fn normalise_clone_branch(branch: Option<&str>) -> GitResult<Option<String>> {
        let Some(raw) = branch else {
            return Ok(None);
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }

        if trimmed.starts_with('-') {
            return Err(GitError::InvalidInput(
                "Invalid branch name format".to_string(),
            ));
        }

        if let Err(GitError::CommandFailed { .. }) =
            Self::run_git(&["check-ref-format", "--branch", trimmed], None)
        {
            return Err(GitError::InvalidInput(
                "Invalid branch name format".to_string(),
            ));
        }

        Ok(Some(trimmed.to_string()))
    }

    fn validate_remote_url(remote_url: &str) -> GitResult<()> {
        Self::validate_git_location(remote_url, "Remote URL")
    }

    fn ensure_valid_remote_name(repo_path: &Path, remote_name: &str) -> GitResult<()> {
        let trimmed = remote_name.trim();

        if trimmed.is_empty() {
            return Err(GitError::InvalidInput(
                "Remote name cannot be empty".to_string(),
            ));
        }

        if trimmed.starts_with('-') {
            return Err(GitError::InvalidInput(
                "Remote name cannot start with '-'".to_string(),
            ));
        }

        if trimmed.chars().any(char::is_whitespace) {
            return Err(GitError::InvalidInput(
                "Remote name cannot contain whitespace".to_string(),
            ));
        }

        if Self::has_control_characters(trimmed) {
            return Err(GitError::InvalidInput(
                "Remote name contains invalid control characters".to_string(),
            ));
        }

        let remote_ref = format!("refs/remotes/{trimmed}");
        if let Err(GitError::CommandFailed { .. }) = Self::run_git(
            &["check-ref-format", "--normalize", &remote_ref],
            Some(repo_path),
        ) {
            return Err(GitError::InvalidInput(
                "Invalid remote name format".to_string(),
            ));
        }

        Ok(())
    }

    fn ensure_valid_tag_name(repo_path: &Path, tag_name: &str) -> GitResult<()> {
        let trimmed = tag_name.trim();

        if trimmed.is_empty() {
            return Err(GitError::InvalidInput(
                "Tag name cannot be empty".to_string(),
            ));
        }

        if trimmed.starts_with('-') {
            return Err(GitError::InvalidInput(
                "Tag name cannot start with '-'".to_string(),
            ));
        }

        if trimmed.chars().any(char::is_whitespace) {
            return Err(GitError::InvalidInput(
                "Tag name cannot contain whitespace".to_string(),
            ));
        }

        if Self::has_control_characters(trimmed) {
            return Err(GitError::InvalidInput(
                "Tag name contains invalid control characters".to_string(),
            ));
        }

        let tag_ref = format!("refs/tags/{trimmed}");
        if let Err(GitError::CommandFailed { .. }) = Self::run_git(
            &["check-ref-format", "--normalize", &tag_ref],
            Some(repo_path),
        ) {
            return Err(GitError::InvalidInput(
                "Invalid tag name format".to_string(),
            ));
        }

        Ok(())
    }

    fn ensure_no_active_branch_operation(repo_path: &Path, action: &str) -> GitResult<()> {
        if Self::is_merge_in_progress(repo_path) {
            return Err(GitError::InvalidInput(format!(
                "Cannot {action} while a merge is in progress"
            )));
        }
        if Self::is_rebase_in_progress(repo_path) {
            return Err(GitError::InvalidInput(format!(
                "Cannot {action} while a rebase is in progress"
            )));
        }
        if Self::is_cherry_pick_in_progress(repo_path) {
            return Err(GitError::InvalidInput(format!(
                "Cannot {action} while a cherry-pick is in progress"
            )));
        }
        if Self::is_revert_in_progress(repo_path) {
            return Err(GitError::InvalidInput(format!(
                "Cannot {action} while a revert is in progress"
            )));
        }

        Ok(())
    }

    fn run_git_with_stdin(
        args: &[&str],
        current_dir: &Path,
        stdin_data: &[u8],
    ) -> GitResult<String> {
        let mut command = crate::git_command();
        Self::configure_command(&mut command);
        command
            .args(args)
            .current_dir(current_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = command.spawn()?;

        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(stdin_data)
                .map_err(|e| GitError::IoError(e.to_string()))?;
        }

        let output = child.wait_with_output()?;

        if !output.status.success() {
            let stderr =
                Self::append_auth_help(String::from_utf8_lossy(&output.stderr).trim().to_string());
            let joined = format!("git {}", args.join(" "));
            return Err(GitError::CommandFailed {
                command: joined,
                stderr,
                exit_code: output.status.code(),
            });
        }

        let stdout = String::from_utf8_lossy(&output.stdout)
            .trim_end()
            .to_string();
        Ok(stdout)
    }

    fn run_git_bytes_with_stdin(
        args: &[&str],
        current_dir: &Path,
        stdin_data: &[u8],
    ) -> GitResult<Vec<u8>> {
        let mut command = crate::git_command();
        Self::configure_command(&mut command);
        command
            .args(args)
            .current_dir(current_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = command.spawn()?;

        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(stdin_data)
                .map_err(|e| GitError::IoError(e.to_string()))?;
        }

        let output = child.wait_with_output()?;

        if !output.status.success() {
            let stderr =
                Self::append_auth_help(String::from_utf8_lossy(&output.stderr).trim().to_string());
            let joined = format!("git {}", args.join(" "));
            return Err(GitError::CommandFailed {
                command: joined,
                stderr,
                exit_code: output.status.code(),
            });
        }

        Ok(output.stdout)
    }

    fn detect_commit_signature_headers(
        repo_path: &Path,
        hashes: &[String],
    ) -> GitResult<HashMap<String, String>> {
        if hashes.is_empty() {
            return Ok(HashMap::new());
        }

        let mut stdin_data = hashes.join("\n").into_bytes();
        stdin_data.push(b'\n');
        let output =
            Self::run_git_bytes_with_stdin(&["cat-file", "--batch"], repo_path, &stdin_data)?;

        let mut signatures = HashMap::new();
        let mut cursor = 0usize;
        while cursor < output.len() {
            let header_end = output[cursor..]
                .iter()
                .position(|b| *b == b'\n')
                .map(|offset| cursor + offset)
                .ok_or_else(|| {
                    GitError::IoError("Invalid git cat-file batch output".to_string())
                })?;
            let header = std::str::from_utf8(&output[cursor..header_end])
                .map_err(|e| GitError::IoError(e.to_string()))?;
            cursor = header_end + 1;

            if header.ends_with(" missing") {
                continue;
            }

            let mut parts = header.split_whitespace();
            let hash = parts.next().unwrap_or_default();
            let object_type = parts.next().unwrap_or_default();
            let size = parts
                .next()
                .unwrap_or_default()
                .parse::<usize>()
                .map_err(|e| GitError::IoError(e.to_string()))?;
            if object_type != "commit" {
                cursor = cursor.saturating_add(size + 1);
                continue;
            }
            if cursor + size > output.len() {
                return Err(GitError::IoError(
                    "Invalid git cat-file batch object payload".to_string(),
                ));
            }

            let payload = &output[cursor..cursor + size];
            cursor += size;
            if cursor < output.len() && output[cursor] == b'\n' {
                cursor += 1;
            }

            let headers_end = payload
                .windows(2)
                .position(|window| window == b"\n\n")
                .unwrap_or(payload.len());
            let header_block = &payload[..headers_end];
            for line in header_block.split(|b| *b == b'\n') {
                if let Some(signature_start) = line.strip_prefix(b"gpgsig ") {
                    let key_type = if signature_start.starts_with(b"-----BEGIN SSH SIGNATURE-----")
                    {
                        "ssh"
                    } else {
                        "gpg"
                    };
                    signatures.insert(hash.to_string(), key_type.to_string());
                    break;
                }
            }
        }

        Ok(signatures)
    }

    pub(crate) fn collect_commit_ref_decorations(
        repo_path: &Path,
    ) -> GitResult<HashMap<String, Vec<CommitRefDecoration>>> {
        let output = Self::run_git(
            &[
                "for-each-ref",
                "--format=%(objectname)%1f%(*objectname)%1f%(refname)",
                "refs/heads",
                "refs/remotes",
                "refs/tags",
            ],
            Some(repo_path),
        )?;

        let mut decorations: HashMap<String, Vec<CommitRefDecoration>> = HashMap::new();
        for line in output.lines().filter(|line| !line.trim().is_empty()) {
            let mut parts = line.splitn(3, '\u{1f}');
            let object_hash = parts.next().unwrap_or_default().trim();
            let peeled_hash = parts.next().unwrap_or_default().trim();
            let ref_name = parts.next().unwrap_or_default().trim();

            let Some((kind, name)) = Self::commit_ref_decoration(ref_name) else {
                continue;
            };
            let target_hash = if matches!(kind, CommitRefKind::Tag) && !peeled_hash.is_empty() {
                peeled_hash
            } else {
                object_hash
            };
            if target_hash.is_empty() {
                continue;
            }

            decorations
                .entry(target_hash.to_string())
                .or_default()
                .push(CommitRefDecoration { name, kind });
        }

        for refs in decorations.values_mut() {
            Self::sort_commit_ref_decorations(refs);
        }

        Ok(decorations)
    }

    fn commit_ref_decoration(ref_name: &str) -> Option<(CommitRefKind, String)> {
        if let Some(name) = ref_name.strip_prefix("refs/heads/") {
            return Some((CommitRefKind::LocalBranch, name.to_string()));
        }
        if let Some(name) = ref_name.strip_prefix("refs/remotes/") {
            if name.ends_with("/HEAD") {
                return None;
            }
            return Some((CommitRefKind::RemoteBranch, name.to_string()));
        }
        ref_name
            .strip_prefix("refs/tags/")
            .map(|name| (CommitRefKind::Tag, name.to_string()))
    }

    fn sort_commit_ref_decorations(refs: &mut [CommitRefDecoration]) {
        refs.sort_by(|a, b| {
            Self::commit_ref_kind_order(&a.kind)
                .cmp(&Self::commit_ref_kind_order(&b.kind))
                .then_with(|| a.name.cmp(&b.name))
        });
    }

    fn commit_ref_kind_order(kind: &CommitRefKind) -> u8 {
        match kind {
            CommitRefKind::LocalBranch => 0,
            CommitRefKind::RemoteBranch => 1,
            CommitRefKind::Tag => 2,
        }
    }

    fn append_auth_help(stderr: String) -> String {
        let lower = stderr.to_lowercase();

        let hint = if lower.contains("permission denied (publickey)")
            || lower.contains("could not read from remote repository")
            || lower.contains("ssh") && lower.contains("permission denied")
        {
            Some(
                "Authentication hint: SSH auth failed. Check your key setup (`ssh-add -l`), SSH agent, and remote URL.".to_string(),
            )
        } else if lower.contains("could not read username")
            || lower.contains("authentication failed")
            || lower.contains("http basic")
            || lower.contains("access denied")
            || lower.contains("403")
        {
            Some(
                "Authentication hint: HTTPS auth failed. Check your credential helper/token (`git config --global credential.helper`, `gh auth status`).".to_string(),
            )
        } else if lower.contains("no such device or address") || lower.contains("credential") {
            Some(
                "Authentication hint: Credential helper may be missing or misconfigured. Verify `git config --show-origin --get-all credential.helper`.".to_string(),
            )
        } else {
            None
        };

        match hint {
            Some(h) if !stderr.is_empty() => format!("{stderr}\n{h}"),
            Some(h) => h,
            None => stderr,
        }
    }

    fn is_added_file_in_commit(
        repo_path: &Path,
        commit_hash: &str,
        file_path: &str,
    ) -> GitResult<bool> {
        let output = Self::run_git(
            &[
                "show",
                "--name-status",
                "--format=",
                "--no-renames",
                commit_hash,
                "--",
                file_path,
            ],
            Some(repo_path),
        )?;

        for line in output.lines() {
            let mut parts = line.splitn(2, '\t');
            let status = parts.next().unwrap_or_default().trim();
            let path = parts.next().unwrap_or_default().trim();
            if path == file_path {
                return Ok(status.starts_with('A'));
            }
        }

        Ok(false)
    }

    fn open_in_system_default(path: &Path) -> GitResult<()> {
        let mut command = if cfg!(target_os = "windows") {
            let mut cmd = Command::new("cmd");
            Self::configure_command(&mut cmd);
            cmd.args(["/C", "start", ""]).arg(path);
            cmd
        } else if cfg!(target_os = "macos") {
            let mut cmd = Command::new("open");
            Self::configure_command(&mut cmd);
            cmd.arg(path);
            cmd
        } else {
            let mut cmd = Command::new("xdg-open");
            Self::configure_command(&mut cmd);
            cmd.arg(path);
            cmd
        };

        let output = command.output()?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(GitError::CommandFailed {
                command: format!("open {}", path.display()),
                stderr,
                exit_code: output.status.code(),
            });
        }

        Ok(())
    }

    fn materialize_commit_file_for_open(
        repo_path: &Path,
        commit_hash: &str,
        file_path: &str,
    ) -> GitResult<PathBuf> {
        let blob_spec = format!("{commit_hash}:{file_path}");
        let content = Self::run_git(&["show", &blob_spec], Some(repo_path))?;

        let mut out_path = std::env::temp_dir();
        out_path.push("gitmun-opened-files");
        out_path.push(commit_hash);
        out_path.push(file_path);

        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }

        fs::write(&out_path, content.as_bytes())?;
        Ok(out_path)
    }

    fn get_diff_tool_name(repo_path: &Path) -> Option<String> {
        let mut command = crate::git_command();
        Self::configure_command(&mut command);
        let output = command
            .args(["config", "--get", "diff.tool"])
            .current_dir(repo_path)
            .output()
            .ok()?;

        if !output.status.success() {
            return None;
        }

        let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if value.is_empty() { None } else { Some(value) }
    }

    #[cfg(windows)]
    fn get_git_config_value(repo_path: &Path, key: &str) -> Option<String> {
        let mut command = crate::git_command();
        Self::configure_command(&mut command);
        let output = command
            .args(["config", "--get", key])
            .current_dir(repo_path)
            .output()
            .ok()?;

        if !output.status.success() {
            return None;
        }

        let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if value.is_empty() { None } else { Some(value) }
    }

    #[cfg(windows)]
    fn resolved_windows_diff_tool_path(repo_path: &Path, tool_name: &str) -> Option<PathBuf> {
        let configured =
            Self::get_git_config_value(repo_path, &format!("difftool.{tool_name}.path"))
                .map(PathBuf::from)
                .filter(|path| path.exists());
        configured.or_else(|| crate::resolve_known_diff_tool_path(tool_name))
    }

    #[cfg(windows)]
    fn ensure_windows_diff_tool_available(repo_path: &Path, tool_name: &str) -> GitResult<()> {
        if matches!(tool_name, "meld" | "winmerge")
            && Self::resolved_windows_diff_tool_path(repo_path, tool_name).is_none()
        {
            return Err(GitError::InvalidInput(format!(
                "Could not find selected diff tool '{tool_name}'. Search PATH and common install locations failed. Select its executable in Settings."
            )));
        }
        Ok(())
    }

    #[cfg(not(windows))]
    fn ensure_windows_diff_tool_available(_repo_path: &Path, _tool_name: &str) -> GitResult<()> {
        Ok(())
    }

    #[cfg(windows)]
    fn difftool_path_overrides(repo_path: &Path, tool_name: &str) -> Vec<String> {
        let Some(path) = Self::resolved_windows_diff_tool_path(repo_path, tool_name) else {
            return vec![];
        };

        let path = path.to_string_lossy().into_owned();
        vec![
            "-c".to_string(),
            format!("difftool.{tool_name}.path={path}"),
            "-c".to_string(),
            format!("mergetool.{tool_name}.path={path}"),
        ]
    }

    #[cfg(not(windows))]
    fn difftool_path_overrides(_repo_path: &Path, _tool_name: &str) -> Vec<String> {
        vec![]
    }

    fn require_configured_diff_tool(repo_path: &Path) -> GitResult<String> {
        Self::get_diff_tool_name(repo_path).ok_or_else(|| {
            GitError::InvalidInput(
                "No external diff tool is configured. Configure one in Settings before using external diff."
                    .to_string(),
            )
        })
    }

    fn get_merge_tool_name(repo_path: &Path) -> Option<String> {
        let mut command = crate::git_command();
        Self::configure_command(&mut command);
        let output = command
            .args(["config", "--get", "merge.tool"])
            .current_dir(repo_path)
            .output()
            .ok()?;

        if !output.status.success() {
            return None;
        }

        let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if value.is_empty() { None } else { Some(value) }
    }

    fn require_configured_merge_tool(repo_path: &Path) -> GitResult<String> {
        Self::get_merge_tool_name(repo_path)
            .or_else(|| Self::get_diff_tool_name(repo_path))
            .ok_or_else(|| {
                GitError::InvalidInput(
                    "No merge tool is configured. Set merge.tool or diff.tool in git config before using the merge tool."
                        .to_string(),
                )
            })
    }

    fn materialize_index_file_for_diff(repo_path: &Path, file_path: &str) -> GitResult<PathBuf> {
        let spec = format!(":{file_path}");
        let content = Self::run_git(&["show", &spec], Some(repo_path))?;

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis())
            .unwrap_or(0);

        let mut out_path = std::env::temp_dir();
        out_path.push("gitmun-difftool");
        out_path.push(format!("index-{now}-{}", std::process::id()));
        out_path.push(file_path);

        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }

        fs::write(&out_path, content.as_bytes())?;
        Ok(out_path)
    }

    fn launch_tool_for_two_paths(
        repo_path: &Path,
        tool_name: &str,
        left_path: &Path,
        right_path: &Path,
    ) -> GitResult<()> {
        Self::ensure_windows_diff_tool_available(repo_path, tool_name)?;
        let mut command = crate::git_command();
        Self::configure_command(&mut command);
        command
            .args(Self::difftool_cmd_overrides(tool_name))
            .args(Self::difftool_path_overrides(repo_path, tool_name))
            .args(["difftool", "-y", "--tool", tool_name, "--no-index", "--"])
            .arg(left_path)
            .arg(right_path)
            .current_dir(repo_path);

        Self::map_bundled_git_external_tool_error(
            Self::spawn_command_and_reap(command, "external diff tool".to_string()),
            tool_name,
        )
    }

    #[cfg(windows)]
    fn git_bash_command_for_args(
        overrides: &[String],
        args: &[&str],
        current_dir: Option<&Path>,
    ) -> Option<Command> {
        let repo_path = current_dir
            .unwrap_or_else(|| Path::new("."))
            .to_string_lossy()
            .replace('\\', "/");
        let mut command = crate::git_bash_command()?;
        Self::configure_command(&mut command);
        command
            .arg("-lc")
            .arg("repo=$1; shift; git -C \"$repo\" \"$@\"")
            .arg("gitmun")
            .arg(repo_path);
        for override_arg in overrides {
            command.arg(override_arg);
        }
        for arg in args {
            command.arg(arg);
        }
        Some(command)
    }

    /// Returns an error if the repository's HEAD ref is broken (e.g. from an
    /// interrupted clone), or `None` if HEAD is valid or simply unborn (empty repo).
    pub fn check_head_broken(repo_path: &Path) -> Option<GitError> {
        match Self::run_git(&["rev-parse", "HEAD"], Some(repo_path)) {
            Err(GitError::CommandFailed { stderr, .. })
                if stderr.contains("appears to be broken") =>
            {
                Some(GitError::InvalidInput(
                    "This repository has a broken HEAD ref - the clone was likely interrupted. \
                     Delete the directory and re-clone."
                        .to_string(),
                ))
            }
            _ => None,
        }
    }

    fn has_head_commit(repo_path: &Path) -> GitResult<bool> {
        if let Some(error) = Self::check_head_broken(repo_path) {
            return Err(error);
        }

        let output = Self::run_git_allow_exit_codes(
            &["rev-parse", "--verify", "--quiet", "HEAD"],
            Some(repo_path),
            &[1],
        )?;
        Ok(!output.trim().is_empty())
    }

    fn hook_failure(
        outcome: &HookCommandOutput,
        hook_name: &str,
        bypass_supported: bool,
    ) -> Option<GitHookFailure> {
        outcome
            .hooks
            .iter()
            .rev()
            .find(|(_, name, status)| name == hook_name && status.is_some_and(|code| code != 0))
            .map(|(_, name, status)| GitHookFailure {
                hook_name: name.clone(),
                exit_status: *status,
                output: outcome.output.clone(),
                output_truncated: outcome.output_truncated,
                bypass_supported,
            })
    }

    fn latest_hook_failure(
        outcome: &HookCommandOutput,
        hook_names: &[&str],
        bypassable_hook_names: &[&str],
    ) -> Option<GitHookFailure> {
        outcome
            .hooks
            .iter()
            .rev()
            .find(|(_, name, status)| {
                hook_names.contains(&name.as_str()) && status.is_some_and(|code| code != 0)
            })
            .map(|(_, name, status)| GitHookFailure {
                hook_name: name.clone(),
                exit_status: *status,
                output: outcome.output.clone(),
                output_truncated: outcome.output_truncated,
                bypass_supported: bypassable_hook_names.contains(&name.as_str()),
            })
    }

    fn rollback_merge_after_hook_failure(
        repo_path: &Path,
        failure: &GitHookFailure,
    ) -> GitResult<()> {
        if !Self::is_merge_in_progress(repo_path) {
            return Ok(());
        }

        if let Err(rollback_error) = Self::run_git(&["merge", "--abort"], Some(repo_path)) {
            return Err(GitError::CommandFailed {
                command: "git merge --abort".to_string(),
                stderr: format!(
                    "GITMUN_MERGE_HOOK_ROLLBACK_FAILED: {}\nHook output:\n{}\nRollback failure:\n{}",
                    failure.hook_name,
                    failure
                        .output
                        .as_deref()
                        .unwrap_or("No hook output was captured."),
                    rollback_error
                ),
                exit_code: None,
            });
        }

        if Self::is_merge_in_progress(repo_path) {
            return Err(GitError::CommandFailed {
                command: "git merge --abort".to_string(),
                stderr: format!(
                    "GITMUN_MERGE_HOOK_ROLLBACK_INCOMPLETE: {}",
                    failure.hook_name
                ),
                exit_code: None,
            });
        }

        Ok(())
    }

    fn completed_hook_operation(
        repo_path: &Path,
        args: Vec<String>,
        message: String,
        warning_hook: Option<&str>,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<GitHookAttemptResult<OperationResult>> {
        let outcome = Self::run_git_with_hook_progress(repo_path, &args, on_progress)?;
        let hook_warning = warning_hook.and_then(|name| Self::hook_failure(&outcome, name, false));
        if !outcome.status.success() && hook_warning.is_none() {
            return Err(GitError::CommandFailed {
                command: args.join(" "),
                stderr: outcome.output.unwrap_or_default(),
                exit_code: outcome.status.code(),
            });
        }
        Ok(GitHookAttemptResult::Completed {
            result: OperationResult {
                message,
                output: outcome.output,
                repo_path: Some(Self::path_to_string(repo_path)),
                backend_used: "git-cli".to_string(),
                interpreted_error: None,
            },
            hook_warning,
            output_truncated: outcome.output_truncated,
        })
    }

    fn push_hook_operation(
        repo_path: &Path,
        mut args: Vec<String>,
        message: String,
        skip_hooks: bool,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<GitHookAttemptResult<OperationResult>> {
        if skip_hooks {
            args.insert(1, "--no-verify".to_string());
        }
        let outcome = Self::run_git_with_hook_progress(repo_path, &args, on_progress)?;
        if let Some(failure) = Self::hook_failure(&outcome, "pre-push", true) {
            return Ok(GitHookAttemptResult::HookRejected {
                hook_name: failure.hook_name,
                exit_status: failure.exit_status,
                output: failure.output,
                output_truncated: failure.output_truncated,
                bypass_supported: failure.bypass_supported,
            });
        }
        if !outcome.status.success() {
            return Err(GitError::CommandFailed {
                command: args.join(" "),
                stderr: outcome.output.unwrap_or_default(),
                exit_code: outcome.status.code(),
            });
        }
        Ok(GitHookAttemptResult::Completed {
            result: OperationResult {
                message,
                output: outcome.output,
                repo_path: Some(Self::path_to_string(repo_path)),
                backend_used: "git-cli".to_string(),
                interpreted_error: None,
            },
            hook_warning: None,
            output_truncated: outcome.output_truncated,
        })
    }

    pub fn push_tag_with_progress(
        &self,
        request: &PushTagRequest,
        skip_hooks: bool,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<GitHookAttemptResult<OperationResult>> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let remote = request.remote.trim();
        let tag_name = request.tag_name.trim();
        Self::ensure_valid_remote_name(&repo_path, remote)?;
        Self::ensure_valid_tag_name(&repo_path, tag_name)?;
        Self::push_hook_operation(
            &repo_path,
            vec!["push".to_string(), remote.to_string(), tag_name.to_string()],
            format!("Pushed tag '{tag_name}' to '{remote}'"),
            skip_hooks,
            on_progress,
        )
    }

    pub fn delete_remote_tag_with_progress(
        &self,
        request: &DeleteRemoteTagRequest,
        skip_hooks: bool,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<GitHookAttemptResult<OperationResult>> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let remote = request.remote.trim();
        let tag_name = request.tag_name.trim();
        Self::ensure_valid_remote_name(&repo_path, remote)?;
        Self::ensure_valid_tag_name(&repo_path, tag_name)?;
        Self::push_hook_operation(
            &repo_path,
            vec!["push".to_string(), remote.to_string(), "--delete".to_string(), tag_name.to_string()],
            format!("Deleted tag '{tag_name}' from remote '{remote}'"),
            skip_hooks,
            on_progress,
        )
    }

    pub fn delete_remote_branch_with_progress(
        &self,
        request: &DeleteRemoteBranchRequest,
        skip_hooks: bool,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<GitHookAttemptResult<OperationResult>> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let remote = request.remote.trim();
        let branch = request.branch.trim();
        if branch.is_empty() {
            return Err(GitError::InvalidInput("Branch name cannot be empty".to_string()));
        }
        Self::ensure_valid_remote_name(&repo_path, remote)?;
        match Self::push_hook_operation(
            &repo_path,
            vec!["push".to_string(), remote.to_string(), format!(":{branch}")],
            format!("Deleted remote branch '{remote}/{branch}'"),
            skip_hooks,
            on_progress,
        ) {
            Err(GitError::CommandFailed { ref stderr, .. })
                if stderr.contains("remote ref does not exist") =>
            {
                Err(GitError::InvalidInput(format!(
                    "Branch '{branch}' no longer exists on remote '{remote}'. Try fetching to refresh the branch list."
                )))
            }
            result => result,
        }
    }

    pub fn switch_branch_with_progress(
        &self,
        request: &BranchRequest,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<GitHookAttemptResult<OperationResult>> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let branch_name = request.branch_name.trim();
        if branch_name.is_empty() {
            return Err(GitError::InvalidInput("Branch name cannot be empty".to_string()));
        }
        Self::ensure_no_active_branch_operation(&repo_path, "switch branches")?;
        let args = vec!["switch".to_string(), branch_name.to_string()];
        let outcome = Self::run_git_with_hook_progress(&repo_path, &args, Arc::clone(&on_progress))?;
        let unavailable = !outcome.status.success()
            && outcome.hooks.is_empty()
            && outcome.output.as_deref().is_some_and(|output| output.contains("'switch' is not a git command"));
        if unavailable {
            return Self::completed_hook_operation(
                &repo_path,
                vec!["checkout".to_string(), branch_name.to_string()],
                format!("Switched to branch '{branch_name}'"),
                Some("post-checkout"),
                on_progress,
            );
        }
        let hook_warning = Self::hook_failure(&outcome, "post-checkout", false);
        if !outcome.status.success() && hook_warning.is_none() {
            return Err(GitError::CommandFailed {
                command: args.join(" "),
                stderr: outcome.output.unwrap_or_default(),
                exit_code: outcome.status.code(),
            });
        }
        Ok(GitHookAttemptResult::Completed {
            result: OperationResult {
                message: format!("Switched to branch '{branch_name}'"),
                output: outcome.output,
                repo_path: Some(Self::path_to_string(&repo_path)),
                backend_used: "git-cli".to_string(),
                interpreted_error: None,
            },
            hook_warning,
            output_truncated: outcome.output_truncated,
        })
    }

    fn selected_push_branch(repo_path: &Path, request: &PushRequest) -> GitResult<String> {
        if let Some(branch) = request.branch_name.as_deref() {
            let reference = format!("refs/heads/{branch}");
            if Self::ensure_valid_branch_name(repo_path, branch).is_err()
                || Self::run_git(
                    &["show-ref", "--verify", "--quiet", &reference],
                    Some(repo_path),
                )
                .is_err()
            {
                return Err(GitError::InvalidInput("GITMUN_BRANCH_INVALID".to_string()));
            }
            return Ok(branch.to_string());
        }
        Self::current_branch_name(repo_path)
            .filter(|branch| !Self::is_detached_head(Some(branch)))
            .ok_or_else(|| {
                GitError::InvalidInput("Push is unavailable while HEAD is detached.".to_string())
            })
    }

    pub fn pull_branch(&self, request: &PullBranchRequest) -> GitResult<BranchPullResult> {
        let path = Self::normalise_repo_path(&request.repo_path)?;
        let branch = request.branch_name.as_str();
        let reference = format!("refs/heads/{branch}");
        if Self::ensure_valid_branch_name(&path, branch).is_err()
            || Self::run_git(
                &["show-ref", "--verify", "--quiet", &reference],
                Some(&path),
            )
            .is_err()
        {
            return Err(GitError::InvalidInput("GITMUN_BRANCH_INVALID".to_string()));
        }
        let worktrees = Self::run_git(&["worktree", "list", "--porcelain"], Some(&path))?;
        if worktrees
            .lines()
            .any(|line| line.strip_prefix("branch ") == Some(reference.as_str()))
        {
            return Err(GitError::InvalidInput(
                "GITMUN_BRANCH_CHECKED_OUT".to_string(),
            ));
        }
        let remote_key = format!("branch.{branch}.remote");
        let merge_key = format!("branch.{branch}.merge");
        let remote = Self::run_git(&["config", "--get", &remote_key], Some(&path))
            .map_err(|_| GitError::InvalidInput("GITMUN_BRANCH_NO_UPSTREAM".to_string()))?;
        let merge = Self::run_git(&["config", "--get", &merge_key], Some(&path))
            .map_err(|_| GitError::InvalidInput("GITMUN_BRANCH_NO_UPSTREAM".to_string()))?;
        let remote = remote.trim();
        let merge = merge.trim();
        if remote.is_empty() || !merge.starts_with("refs/heads/") || merge.contains('\n') {
            return Err(GitError::InvalidInput(
                "GITMUN_BRANCH_NO_UPSTREAM".to_string(),
            ));
        }
        if remote != "." && Self::run_git(&["remote", "get-url", remote], Some(&path)).is_err() {
            return Err(GitError::InvalidInput(
                "GITMUN_BRANCH_UPSTREAM_MISSING".to_string(),
            ));
        }
        let upstream = Self::run_git(
            &["for-each-ref", "--format=%(upstream)", &reference],
            Some(&path),
        )?;
        let upstream = upstream.trim();
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let temporary_ref = format!("refs/gitmun/fetch/{}-{nonce}", std::process::id());
        let temporary_refspec = format!("+{merge}:{temporary_ref}");
        let upstream_refspec = format!("+{merge}:{upstream}");
        let mut fetch_args = vec![
            "fetch",
            "--no-tags",
            "--no-write-fetch-head",
            "--refmap=",
            remote,
            temporary_refspec.as_str(),
        ];
        if remote != "." && upstream.starts_with("refs/remotes/") {
            fetch_args.push(&upstream_refspec);
        }
        if let Err(error) = Self::run_git(&fetch_args, Some(&path)) {
            drop(Self::run_git(
                &["update-ref", "-d", &temporary_ref],
                Some(&path),
            ));
            if let GitError::CommandFailed { ref stderr, .. } = error {
                if stderr.contains("couldn't find remote ref") || stderr.contains("not our ref") {
                    return Err(GitError::InvalidInput(
                        "GITMUN_BRANCH_UPSTREAM_MISSING".to_string(),
                    ));
                }
            }
            return Err(error);
        }
        let fetched = Self::run_git(
            &[
                "rev-parse",
                "--verify",
                &format!("{temporary_ref}^{{commit}}"),
            ],
            Some(&path),
        );
        let cleanup = Self::run_git(&["update-ref", "-d", &temporary_ref], Some(&path));
        let fetched = fetched?;
        cleanup?;
        let fetched = fetched.trim();
        let local = Self::run_git(
            &["rev-parse", "--verify", &format!("{reference}^{{commit}}")],
            Some(&path),
        )?;
        let local = local.trim();
        let state = if local == fetched {
            BranchPullState::UpToDate
        } else if Self::run_git(
            &["merge-base", "--is-ancestor", local, fetched],
            Some(&path),
        )
        .is_ok()
        {
            let refspec = format!("{fetched}:{reference}");
            match Self::run_git(
                &["fetch", "--no-tags", "--no-write-fetch-head", ".", &refspec],
                Some(&path),
            ) {
                Ok(_) => BranchPullState::Updated,
                Err(GitError::CommandFailed { stderr, .. })
                    if stderr.contains("checked out") || stderr.contains("current branch") =>
                {
                    return Err(GitError::InvalidInput(
                        "GITMUN_BRANCH_CHECKED_OUT".to_string(),
                    ));
                }
                Err(error) => return Err(error),
            }
        } else if Self::run_git(
            &["merge-base", "--is-ancestor", fetched, local],
            Some(&path),
        )
        .is_ok()
        {
            BranchPullState::AheadOnly
        } else {
            return Err(GitError::InvalidInput(
                "GITMUN_BRANCH_DIVERGENT".to_string(),
            ));
        };
        Ok(BranchPullResult {
            state,
            backend_used: "git-cli".to_string(),
        })
    }

    pub(crate) fn tracked_push_destination(
        repo_path: &Path,
        branch: &str,
    ) -> GitResult<(String, String)> {
        let remote = Self::run_git(
            &["config", "--get", &format!("branch.{branch}.remote")],
            Some(repo_path),
        )
        .map_err(|_| GitError::InvalidInput("GITMUN_BRANCH_NO_UPSTREAM".to_string()))?;
        let merge = Self::run_git(
            &["config", "--get", &format!("branch.{branch}.merge")],
            Some(repo_path),
        )
        .map_err(|_| GitError::InvalidInput("GITMUN_BRANCH_NO_UPSTREAM".to_string()))?;
        let target = merge
            .trim()
            .strip_prefix("refs/heads/")
            .filter(|value| !value.is_empty())
            .ok_or_else(|| GitError::InvalidInput("GITMUN_BRANCH_NO_UPSTREAM".to_string()))?;
        Ok((remote.trim().to_string(), target.to_string()))
    }

    fn push_destination(
        repo_path: &Path,
        request: &PushRequest,
        branch: &str,
    ) -> GitResult<(Option<String>, Option<String>)> {
        if request.branch_name.is_some() && request.remote.is_none() {
            let (remote, target) = Self::tracked_push_destination(repo_path, branch)?;
            return Ok((Some(remote), Some(target)));
        }
        Ok((request.remote.clone(), request.remote_branch.clone()))
    }

    pub fn push_changes_with_progress(
        &self,
        request: &PushRequest,
        skip_hooks: bool,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<GitHookAttemptResult<PushResult>> {
        self.push_with_source(request, skip_hooks, on_progress, None)
    }

    pub(crate) fn push_with_source(
        &self,
        request: &PushRequest,
        skip_hooks: bool,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
        commit: Option<&str>,
    ) -> GitResult<GitHookAttemptResult<PushResult>> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let current_branch = Self::selected_push_branch(&repo_path, request)?;
        let (remote_value, target_value) =
            Self::push_destination(&repo_path, request, &current_branch)?;
        let remote = remote_value
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let explicit_remote_branch = target_value
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if remote.is_none() && (request.set_upstream || explicit_remote_branch.is_some()) {
            return Err(GitError::InvalidInput(
                "Publishing requires an explicit remote selection.".to_string(),
            ));
        }
        let target_remote_branch = match (remote, explicit_remote_branch) {
            (Some(_), Some(branch)) => Some(branch.to_string()),
            (Some(_), None) => Some(current_branch.clone()),
            (None, Some(_)) => unreachable!(),
            (None, None) => None,
        };
        let mut args = vec!["push".to_string()];
        if skip_hooks {
            args.push("--no-verify".to_string());
        }
        if request.force_with_lease && request.branch_name.is_none() {
            args.push("--force-with-lease".to_string());
        }
        if request.push_follow_tags {
            args.push("--follow-tags".to_string());
        }
        if request.set_upstream {
            args.push("--set-upstream".to_string());
        }
        let source = commit.map_or_else(|| format!("refs/heads/{current_branch}"), str::to_owned);
        let refspec = match (remote, target_remote_branch.as_deref()) {
            (Some(_), Some(target_branch)) => Some(format!("{source}:refs/heads/{target_branch}")),
            _ => None,
        };
        if let Some(remote_name) = remote {
            args.push(remote_name.to_string());
            if let Some(target_refspec) = refspec {
                args.push(target_refspec);
            }
        }
        let outcome = Self::run_git_with_hook_progress(&repo_path, &args, on_progress)?;
        if let Some(failure) = Self::hook_failure(&outcome, "pre-push", true) {
            return Ok(GitHookAttemptResult::HookRejected {
                hook_name: failure.hook_name,
                exit_status: failure.exit_status,
                output: failure.output,
                output_truncated: failure.output_truncated,
                bypass_supported: true,
            });
        }
        let message = match (
            remote,
            target_remote_branch.as_deref(),
            request.set_upstream,
        ) {
            (Some(remote_name), Some(target_branch), true) => {
                format!("Published branch to {remote_name}/{target_branch}")
            }
            (Some(remote_name), Some(target_branch), false) => {
                format!("Pushed changes to {remote_name}/{target_branch}")
            }
            _ => "Pushed changes".to_string(),
        };
        let result = if outcome.status.success() {
            PushResult {
                message,
                output: outcome.output,
                repo_path: Some(Self::path_to_string(&repo_path)),
                backend_used: "git-cli".to_string(),
                interpreted_error: None,
                success: true,
                rejection: None,
            }
        } else {
            let stderr = outcome.output.unwrap_or_default();
            let interpreted = Self::interpret_push_failure(&stderr, outcome.status.code());
            let rejection =
                Self::classify_push_failure(&repo_path, &stderr, request.branch_name.as_deref());
            PushResult {
                message: rejection.message.clone(),
                output: (!stderr.is_empty()).then_some(stderr),
                repo_path: Some(Self::path_to_string(&repo_path)),
                backend_used: "git-cli".to_string(),
                interpreted_error: Some(interpreted),
                success: false,
                rejection: Some(rejection),
            }
        };
        Ok(GitHookAttemptResult::Completed {
            result,
            hook_warning: None,
            output_truncated: outcome.output_truncated,
        })
    }

    pub fn create_branch_with_progress(
        &self,
        request: &CreateBranchRequest,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<GitHookAttemptResult<OperationResult>> {
        if request.checkout_after_creation != Some(true) {
            return self.create_branch(request).map(|result| GitHookAttemptResult::Completed {
                result,
                hook_warning: None,
                output_truncated: false,
            });
        }
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let mut branch_name = request.branch_name.trim().to_string();
        let base_ref = request.base_ref.as_deref().map(str::trim).filter(|value| !value.is_empty());
        let remote_tracking_ref = base_ref.and_then(|reference| Self::resolve_remote_tracking_ref(&repo_path, reference));
        if request.match_tracking_branch.unwrap_or(false) {
            let remote_ref = remote_tracking_ref.as_deref().ok_or_else(|| GitError::InvalidInput(
                "Match tracking branch name requires a remote branch base reference".to_string(),
            ))?;
            branch_name = Self::derive_local_branch_from_remote_ref(remote_ref).ok_or_else(|| GitError::InvalidInput(
                "Cannot derive a local branch name from this remote reference".to_string(),
            ))?;
        }
        if branch_name.trim().is_empty() {
            return Err(GitError::InvalidInput("Branch name cannot be empty".to_string()));
        }
        Self::ensure_valid_branch_name(&repo_path, &branch_name)?;
        let mut args = vec!["checkout".to_string(), "-b".to_string(), branch_name.clone()];
        if let Some(base_ref) = base_ref { args.push(base_ref.to_string()); }
        let outcome = Self::run_git_with_hook_progress(&repo_path, &args, on_progress)?;
        let hook_warning = Self::hook_failure(&outcome, "post-checkout", false);
        if !outcome.status.success() && hook_warning.is_none() {
            return Err(GitError::CommandFailed {
                command: args.join(" "),
                stderr: outcome.output.unwrap_or_default(),
                exit_code: outcome.status.code(),
            });
        }
        let mut message = format!("Created branch '{branch_name}'");
        if request.track_remote.unwrap_or(false) {
            let remote_branch = remote_tracking_ref.as_deref().ok_or_else(|| GitError::InvalidInput(
                "Tracking requires a valid remote branch base reference".to_string(),
            ))?;
            Self::run_git(&["branch", "--set-upstream-to", remote_branch, &branch_name], Some(&repo_path))?;
            message.push_str(&format!(" and set to track '{remote_branch}'"));
        }
        message.push_str(" and checked out");
        Ok(GitHookAttemptResult::Completed {
            result: OperationResult {
                message,
                output: outcome.output,
                repo_path: Some(Self::path_to_string(&repo_path)),
                backend_used: "git-cli".to_string(),
                interpreted_error: None,
            },
            hook_warning,
            output_truncated: outcome.output_truncated,
        })
    }

    pub fn pull_changes_with_progress(
        &self,
        request: &RepoRequest,
        skip_hooks: bool,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<GitHookAttemptResult<OperationResult>> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        self.execute_pull_command_with_progress(
            &repo_path,
            vec!["pull".to_string()],
            &format!("Pulled latest changes in {}", repo_path.display()),
            "Pull started a conflict resolution flow. Resolve the conflicts, then continue or complete the operation.",
            PullIntegrationKind::Auto,
            skip_hooks,
            on_progress,
        )
    }

    pub fn pull_with_strategy_with_progress(
        &self,
        request: &PullStrategyRequest,
        skip_hooks: bool,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<GitHookAttemptResult<OperationResult>> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let analysis = self.build_pull_analysis(&repo_path)?;
        let (args, success_message, conflict_message, integration_kind) = match request.strategy {
            PullStrategy::FfOnly => {
                if !matches!(analysis.state, PullState::BehindOnly) {
                    return Err(GitError::InvalidInput(
                        "Fast-forward pull is only available when the branch is behind its upstream."
                            .to_string(),
                    ));
                }
                (
                    vec![
                        "pull".to_string(),
                        "--ff-only".to_string(),
                        "--no-rebase".to_string(),
                        "--no-autostash".to_string(),
                    ],
                    "Fast-forward pull complete.",
                    "Pull started a conflict resolution flow. Resolve the conflicts, then continue or complete the operation.",
                    PullIntegrationKind::Merge,
                )
            }
            PullStrategy::Rebase => {
                if !matches!(analysis.state, PullState::BehindOnly | PullState::Divergent) {
                    return Err(GitError::InvalidInput(
                        "Rebase pull is only available when remote changes need to be integrated."
                            .to_string(),
                    ));
                }
                (
                    vec!["pull".to_string(), "--rebase".to_string()],
                    "Rebase pull complete.",
                    "Rebase started and needs conflict resolution. Resolve the conflicts, then continue the rebase.",
                    PullIntegrationKind::Rebase,
                )
            }
            PullStrategy::Merge => {
                if !matches!(analysis.state, PullState::BehindOnly | PullState::Divergent) {
                    return Err(GitError::InvalidInput(
                        "Merge pull is only available when remote changes need to be integrated."
                            .to_string(),
                    ));
                }
                (
                    vec!["pull".to_string(), "--no-rebase".to_string()],
                    "Merge pull complete.",
                    "Merge started and needs conflict resolution. Resolve the conflicts, then complete or abort the merge.",
                    PullIntegrationKind::Merge,
                )
            }
        };
        self.execute_pull_command_with_progress(
            &repo_path,
            args,
            success_message,
            conflict_message,
            integration_kind,
            skip_hooks,
            on_progress,
        )
    }

    pub fn merge_branch_with_progress(
        &self,
        request: &MergeRequest,
        skip_hooks: bool,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<GitHookAttemptResult<MergeResult>> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        if Self::is_merge_in_progress(&repo_path) {
            return Err(GitError::InvalidInput(
                "Cannot start merge while another merge is in progress".to_string(),
            ));
        }
        if Self::is_rebase_in_progress(&repo_path) {
            return Err(GitError::InvalidInput(
                "Cannot start merge while a rebase is in progress".to_string(),
            ));
        }
        if Self::is_cherry_pick_in_progress(&repo_path) {
            return Err(GitError::InvalidInput(
                "Cannot start merge while a cherry-pick is in progress".to_string(),
            ));
        }
        let mut args = vec!["merge".to_string()];
        if skip_hooks {
            args.push("--no-verify".to_string());
        }
        if request.no_ff == Some(true) {
            args.push("--no-ff".to_string());
        }
        if request.ff_only == Some(true) {
            args.push("--ff-only".to_string());
        }
        if let Some(message) = &request.message {
            args.push("-m".to_string());
            args.push(message.clone());
        }
        args.push(request.branch_name.clone());
        let outcome = Self::run_git_with_hook_progress(&repo_path, &args, on_progress)?;
        if let Some(failure) = Self::latest_hook_failure(
            &outcome,
            &["pre-merge-commit", "prepare-commit-msg", "commit-msg"],
            &["pre-merge-commit", "commit-msg"],
        ) {
            Self::rollback_merge_after_hook_failure(&repo_path, &failure)?;
            return Ok(GitHookAttemptResult::HookRejected {
                hook_name: failure.hook_name,
                exit_status: failure.exit_status,
                output: failure.output,
                output_truncated: failure.output_truncated,
                bypass_supported: failure.bypass_supported,
            });
        }
        let hook_warning = Self::hook_failure(&outcome, "post-merge", false);
        let has_conflicts = Self::is_merge_in_progress(&repo_path);
        if !outcome.status.success() && !has_conflicts && hook_warning.is_none() {
            return Err(GitError::CommandFailed {
                command: format!("git {}", args.join(" ")),
                stderr: outcome.output.unwrap_or_default(),
                exit_code: outcome.status.code(),
            });
        }
        let conflicted_files = if has_conflicts {
            Self::get_conflicted_files(&repo_path)
        } else {
            vec![]
        };
        let result = MergeResult {
            message: if has_conflicts {
                format!(
                    "Merge conflicts in {} file(s) - resolve and commit",
                    conflicted_files.len()
                )
            } else {
                format!("Merged '{}' into current branch", request.branch_name)
            },
            output: outcome.output.clone(),
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
            success: !has_conflicts,
            has_conflicts,
            conflicted_files,
        };
        Ok(GitHookAttemptResult::Completed {
            result,
            hook_warning,
            output_truncated: outcome.output_truncated,
        })
    }

    fn rebase_hook_attempt_result(
        repo_path: &Path,
        args: &[String],
        outcome: HookCommandOutput,
        complete_message: String,
        in_progress_message: &str,
    ) -> GitResult<GitHookAttemptResult<RebaseResult>> {
        if !outcome.status.success()
            && let Some(failure) = Self::latest_hook_failure(
                &outcome,
                &[
                    "pre-rebase",
                    "pre-commit",
                    "prepare-commit-msg",
                    "commit-msg",
                    "applypatch-msg",
                    "pre-applypatch",
                ],
                &[],
            )
        {
            return Ok(GitHookAttemptResult::HookRejected {
                hook_name: failure.hook_name,
                exit_status: failure.exit_status,
                output: failure.output,
                output_truncated: failure.output_truncated,
                bypass_supported: false,
            });
        }
        let hook_warning = Self::hook_failure(&outcome, "post-rewrite", false);
        let rebase_in_progress = Self::is_rebase_in_progress(repo_path);
        if !outcome.status.success() && outcome.status.code() != Some(1) && hook_warning.is_none() {
            return Err(GitError::CommandFailed {
                command: format!("git {}", args.join(" ")),
                stderr: outcome.output.unwrap_or_default(),
                exit_code: outcome.status.code(),
            });
        }
        let conflicted_files = if rebase_in_progress {
            Self::get_conflicted_files(repo_path)
        } else {
            vec![]
        };
        let has_conflicts = !conflicted_files.is_empty();
        let result = RebaseResult {
            message: if has_conflicts {
                format!(
                    "Rebase conflicts in {} file(s) - resolve and continue",
                    conflicted_files.len()
                )
            } else if rebase_in_progress {
                in_progress_message.to_string()
            } else {
                complete_message
            },
            output: outcome.output,
            repo_path: Some(Self::path_to_string(repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
            success: !has_conflicts,
            has_conflicts,
            conflicted_files,
            rebase_in_progress,
        };
        Ok(GitHookAttemptResult::Completed {
            result,
            hook_warning,
            output_truncated: outcome.output_truncated,
        })
    }

    pub fn rebase_start_with_progress(
        &self,
        request: &RebaseRequest,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<GitHookAttemptResult<RebaseResult>> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        Self::ensure_no_active_branch_operation(&repo_path, "start a rebase")?;
        let onto = request.onto.trim();
        if onto.is_empty() {
            return Err(GitError::InvalidInput(
                "Rebase target cannot be empty".to_string(),
            ));
        }
        let args = vec!["rebase".to_string(), onto.to_string()];
        let outcome = Self::run_git_with_hook_progress(&repo_path, &args, on_progress)?;
        Self::rebase_hook_attempt_result(
            &repo_path,
            &args,
            outcome,
            format!("Rebased current branch onto '{onto}'"),
            "Rebase continued",
        )
    }

    pub fn rebase_continue_with_progress(
        &self,
        request: &RepoRequest,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<GitHookAttemptResult<RebaseResult>> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        if !Self::is_rebase_in_progress(&repo_path) {
            return Err(GitError::InvalidInput(
                "No rebase in progress to continue".to_string(),
            ));
        }
        let args = vec![
            "-c".to_string(),
            "core.editor=true".to_string(),
            "rebase".to_string(),
            "--continue".to_string(),
        ];
        let outcome = Self::run_git_with_hook_progress(&repo_path, &args, on_progress)?;
        Self::rebase_hook_attempt_result(
            &repo_path,
            &args,
            outcome,
            "Rebase complete".to_string(),
            "Rebase continued",
        )
    }
    fn remote_ref_snapshot(repo_path: &Path) -> String {
        Self::run_git_allow_exit_codes(
            &[
                "for-each-ref",
                "--format=%(objectname) %(refname)",
                "refs/remotes",
            ],
            Some(repo_path),
            &[0],
        )
        .unwrap_or_default()
    }

    fn reject_dirty_submodule(repo_path: &Path, path: &str, recursive: bool) -> GitResult<()> {
        if Self::submodule_is_dirty(repo_path, path) {
            return Err(Self::submodule_input_error(
                "SUBMODULE_DIRTY",
                format!("Submodule {path} has local changes"),
            ));
        }
        if !recursive {
            return Ok(());
        }
        let output = Self::run_git_allow_exit_codes(
            &[
                "submodule",
                "foreach",
                "--recursive",
                "--quiet",
                "git status --porcelain",
            ],
            Some(&repo_path.join(path)),
            &[1, 128],
        )?;
        if output.trim().is_empty() {
            return Ok(());
        }
        Err(Self::submodule_input_error(
            "SUBMODULE_DIRTY",
            format!("Submodule {path} or a nested submodule has local changes\n{output}"),
        ))
    }

    fn submodule_configuration_token(
        current_commit: Option<&str>,
        index_commit: Option<&str>,
        parent_head_commit: Option<&str>,
        remote: &str,
        branch: &str,
        target_commit: &str,
        local_url: &str,
        configured_url: &str,
        configured_branch: &str,
        remote_url: &str,
    ) -> String {
        [
            current_commit.unwrap_or(""),
            index_commit.unwrap_or(""),
            parent_head_commit.unwrap_or(""),
            remote,
            branch,
            target_commit,
            local_url,
            configured_url,
            configured_branch,
            remote_url,
        ]
        .join("\u{1f}")
    }

    fn resolve_submodule_remote(
        repo_path: &Path,
        submodule: &ConfiguredSubmodule,
        submodule_path: &Path,
    ) -> GitResult<(String, String, String)> {
        let remote = Self::default_remote_name(submodule_path);
        let branch_key = format!("submodule.{}.branch", submodule.name);
        let configured_branch = Self::run_git_allow_exit_codes(
            &["config", "--get", branch_key.as_str()],
            Some(repo_path),
            &[1],
        )
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .or(submodule.branch.clone());
        let branch = match configured_branch.as_deref() {
            Some(".") => Self::current_branch_name(repo_path).filter(|branch| branch != "HEAD").ok_or_else(|| {
                Self::submodule_input_error(
                    "SUBMODULE_REMOTE_UNAVAILABLE",
                    "The parent repository is detached, so branch = . cannot be resolved",
                )
            })?,
            Some(branch) => branch.to_string(),
            None => {
                let head_ref = format!("refs/remotes/{remote}/HEAD");
                let symbolic = Self::run_git_allow_exit_codes(
                    &["symbolic-ref", "--quiet", "--short", head_ref.as_str()],
                    Some(submodule_path),
                    &[1, 128],
                )?;
                symbolic
                    .trim()
                    .strip_prefix(&format!("{remote}/"))
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| {
                        Self::submodule_input_error(
                            "SUBMODULE_REMOTE_UNAVAILABLE",
                            format!(
                                "Cannot determine the default branch for submodule {} remote {remote}",
                                submodule.path
                            ),
                        )
                    })?
                    .to_string()
            }
        };
        let target_ref = format!("refs/remotes/{remote}/{branch}");
        let target_commit = Self::run_git_allow_exit_codes(
            &["rev-parse", "--verify", target_ref.as_str()],
            Some(submodule_path),
            &[128],
        )
        .map_err(|_| {
            Self::submodule_input_error(
                "SUBMODULE_REMOTE_UNAVAILABLE",
                format!(
                    "Remote branch {remote}/{branch} is unavailable for submodule {}",
                    submodule.path
                ),
            )
        })?
        .trim()
        .to_string();
        if target_commit.is_empty() {
            return Err(Self::submodule_input_error(
                "SUBMODULE_REMOTE_UNAVAILABLE",
                format!(
                    "Remote branch {remote}/{branch} is unavailable for submodule {}",
                    submodule.path
                ),
            ));
        }
        Ok((remote, branch, target_commit))
    }

    fn submodule_remote_preview(
        repo_path: &Path,
        submodule: &ConfiguredSubmodule,
        recursive: bool,
    ) -> GitResult<SubmoduleRemotePreview> {
        let submodule_path = Self::ensure_submodule_initialised(repo_path, submodule)?;
        let (remote, branch, target_commit) =
            Self::resolve_submodule_remote(repo_path, submodule, &submodule_path)?;
        let current_commit = Self::submodule_checked_out_commit(repo_path, &submodule.path);
        let index_commit = Self::submodule_index_commit(repo_path, &submodule.path);
        let parent_head_commit = Self::submodule_head_commit(repo_path, &submodule.path);
        let local_url =
            Self::get_submodule_local_url(repo_path, &submodule.name).unwrap_or_default();
        let configured_url = submodule.configured_url.clone().unwrap_or_default();
        let configured_branch = submodule.branch.clone().unwrap_or_default();
        let remote_url = Self::run_git(
            &["remote", "get-url", remote.as_str()], Some(&submodule_path),
        )?;
        Ok(SubmoduleRemotePreview {
            repo_path: Self::path_to_string(repo_path),
            path: submodule.path.clone(),
            recursive,
            remote: remote.clone(),
            branch: branch.clone(),
            already_checked_out: current_commit.as_deref() == Some(target_commit.as_str()),
            will_detach_head: Self::submodule_current_branch(repo_path, &submodule.path).is_some(),
            current_commit: current_commit.clone(),
            index_commit: index_commit.clone(),
            parent_head_commit: parent_head_commit.clone(),
            target_commit: target_commit.clone(),
            configuration_token: Self::submodule_configuration_token(
                current_commit.as_deref(),
                index_commit.as_deref(),
                parent_head_commit.as_deref(),
                &remote,
                &branch,
                &target_commit,
                &local_url,
                &configured_url,
                &configured_branch,
                remote_url.trim(),
            ),
        })
    }

}

impl GitOperationHandler for CliGitHandler {
    fn validate_repo_path(&self, repo_path: &str) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(repo_path)?;
        let output = Self::run_git(&["rev-parse", "--show-toplevel"], Some(&repo_path))?;
        let resolved_path = if output.is_empty() {
            repo_path
        } else {
            PathBuf::from(output.trim())
        };

        if let Some(err) = Self::check_head_broken(&resolved_path) {
            return Err(err);
        }

        Ok(OperationResult {
            message: format!("Opened repository {}", resolved_path.display()),
            output: None,
            repo_path: Some(Self::path_to_string(&resolved_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn get_numstat(&self, request: &NumstatRequest) -> GitResult<NumstatResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let file_path = request.file_path.trim();
        if file_path.is_empty() {
            return Err(GitError::InvalidInput("File path is required".to_string()));
        }

        let output = if request.staged {
            Self::run_git_without_optional_locks(
                &["diff", "--cached", "--numstat", "--", file_path],
                Some(&repo_path),
            )?
        } else {
            Self::run_git_without_optional_locks(
                &["diff-files", "--numstat", "--", file_path],
                Some(&repo_path),
            )?
        };

        let (additions, deletions) = Self::parse_numstat_totals(&output);
        Ok(NumstatResult {
            file_path: file_path.to_string(),
            additions,
            deletions,
        })
    }

    fn clone_repo(&self, request: &CloneRequest) -> GitResult<OperationResult> {
        let repo_url = request.repo_url.trim();
        let destination = request.destination.trim();

        Self::validate_clone_repo_url(repo_url)?;

        let branch = Self::normalise_clone_branch(request.branch.as_deref())?;
        let final_destination = Self::resolve_clone_destination(repo_url, destination)?;
        let final_destination_str = final_destination.to_string_lossy().to_string();
        let mut args: Vec<&str> = vec!["clone", "--progress"];
        if let Some(branch) = branch.as_deref() {
            args.push("--branch");
            args.push(branch);
        }
        args.push(repo_url);
        args.push(&final_destination_str);
        let output = Self::run_git(&args, None)?;
        Ok(OperationResult {
            message: format!("Cloned repository to {}", final_destination.display()),
            output: (!output.is_empty()).then_some(output),
            repo_path: Some(final_destination_str),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn analyze_pull(&self, request: &RepoRequest) -> GitResult<PullAnalysis> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        self.build_pull_analysis(&repo_path)
    }

    fn pull_changes(&self, request: &RepoRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        self.execute_pull_command(
            &repo_path,
            &["pull"],
            &format!("Pulled latest changes in {}", repo_path.display()),
            "Pull started a conflict resolution flow. Resolve the conflicts, then continue or complete the operation.",
        )
    }

    fn pull_with_strategy(&self, request: &PullStrategyRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let analysis = self.build_pull_analysis(&repo_path)?;

        match request.strategy {
            PullStrategy::FfOnly => {
                if !matches!(analysis.state, PullState::BehindOnly) {
                    return Err(GitError::InvalidInput(
                        "Fast-forward pull is only available when the branch is behind its upstream."
                            .to_string(),
                    ));
                }

                self.execute_pull_command(
                    &repo_path,
                    &["pull", "--ff-only"],
                    "Fast-forward pull complete.",
                    "Pull started a conflict resolution flow. Resolve the conflicts, then continue or complete the operation.",
                )
            }
            PullStrategy::Rebase => {
                if !matches!(analysis.state, PullState::BehindOnly | PullState::Divergent) {
                    return Err(GitError::InvalidInput(
                        "Rebase pull is only available when remote changes need to be integrated."
                            .to_string(),
                    ));
                }

                self.execute_pull_command(
                    &repo_path,
                    &["pull", "--rebase"],
                    "Rebase pull complete.",
                    "Rebase started and needs conflict resolution. Resolve the conflicts, then continue the rebase.",
                )
            }
            PullStrategy::Merge => {
                if !matches!(analysis.state, PullState::BehindOnly | PullState::Divergent) {
                    return Err(GitError::InvalidInput(
                        "Merge pull is only available when remote changes need to be integrated."
                            .to_string(),
                    ));
                }

                self.execute_pull_command(
                    &repo_path,
                    &["pull", "--no-rebase"],
                    "Merge pull complete.",
                    "Merge started and needs conflict resolution. Resolve the conflicts, then complete or abort the merge.",
                )
            }
        }
    }

    fn commit_changes(&self, request: &CommitRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let message = request.message.trim();

        if message.is_empty() {
            return Err(GitError::InvalidInput(
                "Commit message cannot be empty".to_string(),
            ));
        }

        let message_file_path = Self::write_commit_message_file(message)?;
        let message_file = Self::path_to_string(&message_file_path);
        let mut args = vec!["commit", "--file", message_file.as_str()];
        let commit_gpgsign = Self::run_git_allow_exit_codes(
            &["config", "--get", "commit.gpgsign"],
            Some(&repo_path),
            &[1],
        )
        .ok()
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty());
        let should_sign = match commit_gpgsign.as_deref() {
            Some("false") | Some("0") | Some("no") | Some("off") => false,
            Some("true") | Some("1") | Some("yes") | Some("on") => true,
            Some(_) => true,
            None => false,
        };
        if should_sign {
            #[cfg(windows)]
            {
                let signing_format = Self::run_git_allow_exit_codes(
                    &["config", "--get", "gpg.format"],
                    Some(&repo_path),
                    &[1],
                )
                .ok()
                .map(|value| value.trim().to_ascii_lowercase());
                if !matches!(signing_format.as_deref(), Some("ssh")) {
                    crate::ensure_windows_gpg_program_configured(Some(&repo_path))
                        .map_err(GitError::InvalidInput)?;
                }
            }
            args.push("-S");
        }
        if request.amend == Some(true) {
            args.push("--amend");
        }
        if request.skip_hooks {
            args.push("--no-verify");
        }
        let output = Self::run_git(&args, Some(&repo_path));
        let _ = fs::remove_file(&message_file_path);
        let output = output?;

        Ok(OperationResult {
            message: format!("Committed changes in {}", repo_path.display()),
            output: (!output.is_empty()).then_some(output),
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn get_commit_message_recovery(
        &self,
        request: &RepoRequest,
    ) -> GitResult<Option<CommitMessageRecovery>> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let path = Self::run_git(
            &["rev-parse", "--git-path", "COMMIT_EDITMSG"],
            Some(&repo_path),
        )?;
        let path = PathBuf::from(path.trim());
        let path = if path.is_absolute() {
            path
        } else {
            repo_path.join(path)
        };
        if !path.exists() {
            return Ok(None);
        }

        let content = fs::read_to_string(&path)?;
        let message = Self::clean_commit_edit_message(&content);
        if message.is_empty() {
            return Ok(None);
        }

        let updated_at = fs::metadata(&path)
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0);

        Ok(Some(CommitMessageRecovery {
            message,
            updated_at,
        }))
    }

    fn stage_files(&self, request: &StageFilesRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let files: Vec<&str> = request
            .files
            .iter()
            .map(|file| file.trim())
            .filter(|file| !file.is_empty())
            .collect();

        if files.is_empty() {
            return Err(GitError::InvalidInput(
                "No files selected for staging".to_string(),
            ));
        }

        let mut pathspecs = Vec::new();
        for file in &files {
            pathspecs.extend_from_slice(file.as_bytes());
            pathspecs.push(0);
        }
        Self::run_git_with_stdin(
            &["add", "--pathspec-from-file=-", "--pathspec-file-nul"],
            &repo_path,
            &pathspecs,
        )?;

        Ok(OperationResult {
            message: format!("Staged {} file(s) in {}", files.len(), repo_path.display()),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn get_configured_diff_tool(&self, request: &RepoRequest) -> GitResult<Option<String>> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        Ok(Self::get_diff_tool_name(&repo_path))
    }

    fn open_external_diff(&self, request: &ExternalDiffRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let commit_hash = request.commit_hash.trim();
        let file_path = request.file_path.trim();

        if commit_hash.is_empty() || file_path.is_empty() {
            return Err(GitError::InvalidInput(
                "Commit hash and file path are required".to_string(),
            ));
        }
        Self::reject_gitlink_file_operation(&repo_path, file_path)?;

        if Self::is_added_file_in_commit(&repo_path, commit_hash, file_path)? {
            let working_tree_file = repo_path.join(file_path);
            let path_to_open = if working_tree_file.exists() {
                working_tree_file
            } else {
                Self::materialize_commit_file_for_open(&repo_path, commit_hash, file_path)?
            };

            Self::open_in_system_default(&path_to_open)?;

            return Ok(OperationResult {
                message: format!("Opened new file {file_path} in system editor"),
                output: None,
                repo_path: Some(Self::path_to_string(&repo_path)),
                backend_used: "git-cli".to_string(),
                interpreted_error: None,
            });
        }

        let tool_name = Self::require_configured_diff_tool(&repo_path)?;
        Self::ensure_windows_diff_tool_available(&repo_path, &tool_name)?;
        let parent = format!("{commit_hash}^");
        let mut overrides = Self::difftool_cmd_overrides(&tool_name);
        overrides.extend(Self::difftool_path_overrides(&repo_path, &tool_name));
        let args = [
            "difftool",
            "-y",
            "--tool",
            tool_name.as_str(),
            parent.as_str(),
            commit_hash,
            "--",
            file_path,
        ];
        Self::map_bundled_git_external_tool_error(
            Self::spawn_git_with_overrides(&overrides, &args, Some(&repo_path)),
            &tool_name,
        )?;

        Ok(OperationResult {
            message: format!("Opened external diff for {file_path}"),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn open_working_tree_diff(&self, request: &DiffRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let file_path = request.file_path.trim();

        if file_path.is_empty() {
            return Err(GitError::InvalidInput("File path is required".to_string()));
        }
        Self::reject_gitlink_file_operation(&repo_path, file_path)?;

        if request.staged {
            let tool_name = Self::require_configured_diff_tool(&repo_path)?;
            Self::ensure_windows_diff_tool_available(&repo_path, &tool_name)?;
            let mut overrides = Self::difftool_cmd_overrides(&tool_name);
            overrides.extend(Self::difftool_path_overrides(&repo_path, &tool_name));
            let args = [
                "difftool",
                "-y",
                "--tool",
                tool_name.as_str(),
                "--cached",
                "--",
                file_path,
            ];
            Self::map_bundled_git_external_tool_error(
                Self::spawn_git_with_overrides(&overrides, &args, Some(&repo_path)),
                &tool_name,
            )?;
        } else {
            let working_tree_path = repo_path.join(file_path);
            if !working_tree_path.exists() {
                return Err(GitError::InvalidInput(format!(
                    "Working tree file does not exist: {}",
                    working_tree_path.display()
                )));
            }

            match Self::materialize_index_file_for_diff(&repo_path, file_path) {
                Ok(index_copy) => {
                    let tool_name = Self::require_configured_diff_tool(&repo_path)?;
                    Self::map_bundled_git_external_tool_error(
                        Self::launch_tool_for_two_paths(
                            &repo_path,
                            tool_name.as_str(),
                            &index_copy,
                            &working_tree_path,
                        ),
                        &tool_name,
                    )?;
                }
                Err(_) => {
                    // Likely untracked file: open directly in system editor
                    Self::open_in_system_default(&working_tree_path)?;
                }
            }
        }

        Ok(OperationResult {
            message: format!("Opened diff for {file_path}"),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn check_patch_file(&self, request: &ImportPatchRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let patch_path = Self::validate_patch_path(&request.patch_path)?;
        let patch_path_string = patch_path.to_string_lossy().to_string();
        let output = Self::run_git(
            &["apply", "--check", "--binary", &patch_path_string],
            Some(&repo_path),
        )?;

        Ok(Self::operation_result(
            format!("Patch file can be applied to {}", repo_path.display()),
            output,
            &repo_path,
        ))
    }

    fn import_patch_file(&self, request: &ImportPatchRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let patch_path = Self::validate_patch_path(&request.patch_path)?;
        let patch_path_string = patch_path.to_string_lossy().to_string();

        if request.three_way {
            return Self::apply_patch_three_way(&repo_path, &patch_path_string);
        }

        self.check_patch_file(request)?;
        let output = Self::run_git(&["apply", "--binary", &patch_path_string], Some(&repo_path))?;

        Ok(Self::operation_result(
            format!("Applied patch file to {}", repo_path.display()),
            output,
            &repo_path,
        ))
    }

    fn export_patch_file(&self, request: &ExportPatchRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let patch_path = Self::validate_patch_path(&request.patch_path)?;
        let output = Self::build_patch(request, &repo_path)?;

        if output.trim().is_empty() {
            return Err(GitError::InvalidInput(
                Self::PATCH_EXPORT_NO_CHANGES.to_string(),
            ));
        }

        fs::write(&patch_path, output.as_bytes())?;

        Ok(OperationResult {
            message: Self::PATCH_EXPORT_WRITTEN.to_string(),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn export_commit_patch_file(
        &self,
        request: &ExportCommitPatchRequest,
    ) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let patch_path = Self::validate_patch_path(&request.patch_path)?;
        let output = Self::build_commit_patch(request, &repo_path)?;

        if output.trim().is_empty() {
            return Err(GitError::InvalidInput(
                Self::PATCH_EXPORT_NO_CHANGES.to_string(),
            ));
        }

        fs::write(&patch_path, output.as_bytes())?;

        Ok(OperationResult {
            message: Self::PATCH_EXPORT_WRITTEN.to_string(),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn get_repo_status(&self, request: &RepoRequest) -> GitResult<RepoStatus> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let output = Self::run_git_without_optional_locks(
            &["-c", "core.quotepath=false", "status", "--porcelain=v1"],
            Some(&repo_path),
        )?;
        let mut status = Self::parse_repo_status(&output);
        Self::refresh_unversioned_items(&mut status, &repo_path);
        status.submodules = Self::collect_submodules_for_status(&repo_path, None);
        Self::remove_submodule_file_entries(&mut status);
        status.current_branch = Self::detect_current_branch(&repo_path);
        status.detached_head = status
            .current_branch
            .as_deref()
            .map(|branch| branch.starts_with("detached@"))
            .unwrap_or(false);
        status.shallow = Self::repo_is_shallow(&repo_path);

        status.conflicted_files = Self::parse_conflicted_files(&output);
        status.merge_in_progress = Self::is_merge_in_progress(&repo_path);
        if status.merge_in_progress {
            status.merge_head_branch = Self::detect_merge_branch(&repo_path);
            status.merge_message = resolve_git_dir(&repo_path)
                .and_then(|dir| fs::read_to_string(dir.join("MERGE_MSG")).ok());
        }

        status.rebase_in_progress = Self::is_rebase_in_progress(&repo_path);
        if status.rebase_in_progress {
            status.rebase_onto = Self::detect_rebase_onto(&repo_path);
        }

        status.cherry_pick_in_progress = Self::is_cherry_pick_in_progress(&repo_path);
        if status.cherry_pick_in_progress {
            status.cherry_pick_head = Self::detect_cherry_pick_head(&repo_path);
        }

        status.revert_in_progress = Self::is_revert_in_progress(&repo_path);
        if status.revert_in_progress {
            status.revert_head = Self::detect_revert_head(&repo_path);
        }

        // Gather numstat for unstaged changes
        let unstaged_numstat =
            Self::run_git_without_optional_locks(&["diff-files", "--numstat"], Some(&repo_path))
                .unwrap_or_default();
        let unstaged_stats = Self::parse_numstat(&unstaged_numstat);

        // Gather numstat for staged changes
        let staged_numstat = Self::run_git_without_optional_locks(
            &["diff", "--cached", "--numstat"],
            Some(&repo_path),
        )
        .unwrap_or_default();
        let staged_stats = Self::parse_numstat(&staged_numstat);

        for file in &mut status.changed_files {
            if let Some((add, del)) = unstaged_stats.get(file.path.as_str()) {
                file.additions = Some(*add);
                file.deletions = Some(*del);
            }
        }

        for file in &mut status.staged_files {
            if let Some((add, del)) = staged_stats.get(file.path.as_str()) {
                file.additions = Some(*add);
                file.deletions = Some(*del);
            }
        }

        Ok(status)
    }

    fn get_commit_history(
        &self,
        request: &CommitHistoryRequest,
    ) -> GitResult<Vec<CommitHistoryItem>> {
        let date_placeholder = match request.commit_date_mode {
            CommitDateMode::AuthorDate => "%ad",
            CommitDateMode::CommitterDate => "%cd",
        };
        let log_format = format!("%H%x1f%h%x1f%aN%x1f%aE%x1f{date_placeholder}%x1f%P%x1f%s");
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let limit = request.limit.unwrap_or(100).clamp(1, 5000).to_string();
        let skip = format!("--skip={}", request.offset.unwrap_or(0));
        let pretty = format!("--pretty=format:{log_format}");

        let mut args = vec![
            "log",
            "--abbrev=7",
            "-n",
            limit.as_str(),
            skip.as_str(),
            "--date=iso-strict",
            pretty.as_str(),
        ];
        if request.topo_order || request.scope == CommitLogScope::AllRefs {
            args.push("--topo-order");
        }
        if request.scope == CommitLogScope::AllRefs {
            args.push("--branches");
            args.push("--tags");
            args.push("--remotes");
        }

        let output = match Self::run_git(args.as_slice(), Some(&repo_path)) {
            Ok(stdout) => stdout,
            Err(GitError::CommandFailed {
                command: _, stderr, ..
            }) if stderr.contains("does not have any commits yet")
                || stderr.contains("appears to be broken") =>
            {
                return Ok(Vec::new());
            }
            Err(error) => return Err(error),
        };

        let mut commits = Vec::new();
        let mut hashes = Vec::new();

        for line in output.lines().filter(|line| !line.trim().is_empty()) {
            let mut parts = line.splitn(7, '\u{1f}');
            let hash = parts.next().unwrap_or_default().trim().to_string();
            let short_hash = parts.next().unwrap_or_default().trim().to_string();
            let author = parts.next().unwrap_or_default().trim().to_string();
            let author_email = parts.next().unwrap_or_default().trim().to_string();
            let date = parts.next().unwrap_or_default().trim().to_string();
            let parent_hashes = parts
                .next()
                .unwrap_or_default()
                .split_whitespace()
                .map(str::to_string)
                .collect();
            let message = parts.next().unwrap_or_default().trim().to_string();

            if hash.is_empty() || short_hash.is_empty() {
                continue;
            }

            hashes.push(hash.clone());

            commits.push(CommitHistoryItem {
                hash,
                short_hash,
                author,
                author_email,
                date,
                message,
                parent_hashes,
                ref_decorations: Vec::new(),
                signature_status: SignatureStatus::None,
                key_type: None,
            });
        }

        // Avoid eager signature verification in the history list. The UI already
        // upgrades visible `signed` commits lazily via `verify_commits`, which
        // keeps `All refs` responsive even when signature verification is slow.
        let signature_headers =
            Self::detect_commit_signature_headers(&repo_path, &hashes).unwrap_or_default();
        for commit in &mut commits {
            if let Some(key_type) = signature_headers.get(&commit.hash) {
                commit.signature_status = SignatureStatus::Signed;
                commit.key_type = Some(key_type.clone());
            }
        }

        let mut ref_decorations =
            Self::collect_commit_ref_decorations(&repo_path).unwrap_or_default();
        for commit in &mut commits {
            commit.ref_decorations = ref_decorations.remove(&commit.hash).unwrap_or_default();
        }

        Ok(commits)
    }

    fn get_commit_markers(&self, request: &RepoRequest) -> GitResult<CommitMarkers> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;

        let local_head = Self::try_rev_parse(&repo_path, "HEAD");
        let upstream_ref = Self::run_git(
            &[
                "rev-parse",
                "--abbrev-ref",
                "--symbolic-full-name",
                "@{upstream}",
            ],
            Some(&repo_path),
        )
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
        let upstream_head = upstream_ref
            .as_deref()
            .and_then(|upstream| Self::try_rev_parse(&repo_path, upstream));

        Ok(CommitMarkers {
            local_head,
            upstream_head,
            upstream_ref,
        })
    }

    fn get_commit_files(&self, request: &CommitFilesRequest) -> GitResult<Vec<CommitFileItem>> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let commit_hash = request.commit_hash.trim();

        if commit_hash.is_empty() {
            return Ok(Vec::new());
        }

        let output = Self::run_git(
            &[
                "show",
                "--name-status",
                "--format=",
                "--no-renames",
                commit_hash,
            ],
            Some(&repo_path),
        )?;

        let mut files = Vec::new();
        for line in output.lines().filter(|l| !l.trim().is_empty()) {
            let mut parts = line.splitn(2, '\t');
            let status_raw = parts.next().unwrap_or_default().trim();
            let path = parts.next().unwrap_or_default().trim();

            if path.is_empty() {
                continue;
            }

            let status = match status_raw.chars().next().unwrap_or('M') {
                'A' => "added",
                'D' => "deleted",
                'R' => "renamed",
                'C' => "copied",
                _ => "modified",
            }
            .to_string();

            files.push(CommitFileItem {
                path: path.to_string(),
                status,
            });
        }

        Ok(files)
    }

    fn get_commit_details(&self, request: &CommitDetailsRequest) -> GitResult<CommitDetails> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let hash = request.commit_hash.trim();

        if hash.is_empty() {
            return Err(GitError::InvalidInput(
                "Commit hash is required".to_string(),
            ));
        }

        // Single call: fields separated by \x1f (unit separator), record ends with \x1e
        let format = "%H\x1f%aN\x1f%aE\x1f%aI\x1f%cN\x1f%cE\x1f%cI\x1f%P\x1f%b\x1e";
        let output = Self::run_git(
            &["log", "-1", &format!("--format={}", format), hash],
            Some(&repo_path),
        )?;

        // Split on record separator; take the first record
        let record = output.split('\x1e').next().unwrap_or_default();
        let parts: Vec<&str> = record.splitn(9, '\x1f').collect();
        if parts.len() < 8 {
            return Err(GitError::InvalidInput(format!(
                "Unexpected git log output for {}",
                hash
            )));
        }

        let full_hash = parts[0].trim().to_string();
        let author = parts[1].trim().to_string();
        let author_email = parts[2].trim().to_string();
        let author_date = parts[3].trim().to_string();
        let committer = parts[4].trim().to_string();
        let committer_email = parts[5].trim().to_string();
        let committer_date = parts[6].trim().to_string();
        let parent_hashes = parts[7]
            .split_whitespace()
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect();
        let body = if parts.len() > 8 { parts[8] } else { "" };
        let processed_body = super::commit_message::process_commit_body(body);

        // Tags pointing at this commit (may be empty output)
        let tags_output =
            Self::run_git(&["tag", "--points-at", hash], Some(&repo_path)).unwrap_or_default();
        let tags = tags_output
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect();

        Ok(CommitDetails {
            hash: full_hash,
            author,
            author_email,
            author_date,
            committer,
            committer_email,
            committer_date,
            body: processed_body.body,
            parent_hashes,
            tags,
            trailers: processed_body.trailers,
        })
    }

    fn get_diff(&self, request: &DiffRequest) -> GitResult<FileDiff> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let file_path = request.file_path.trim();
        Self::reject_gitlink_file_operation(&repo_path, file_path)?;
        let line_ending = Self::detect_line_ending(&repo_path, file_path, request.staged);
        let detected_file_type =
            Self::detect_file_type_label(&repo_path, file_path, request.staged);

        let mut args = vec!["diff"];
        if request.staged {
            args.push("--cached");
        }
        args.push("--");
        args.push(file_path);

        let output = match Self::run_git_without_optional_locks(&args, Some(&repo_path)) {
            Ok(stdout) => stdout,
            Err(GitError::CommandFailed {
                command: _, stderr, ..
            }) if stderr.is_empty() => {
                // Empty stderr + non-zero exit: no tracked changes. Fall through to check
                // whether this is an untracked new file that we can diff with --no-index.
                String::new()
            }
            Err(error) => return Err(error),
        };

        // If we got no diff output, only synthesize an all-added diff for files that are truly
        // new (untracked in working tree, or added in index). Otherwise leave it empty.
        let output = if output.is_empty() {
            if request.staged {
                if Self::is_added_in_index(&repo_path, file_path) {
                    let index_ref = format!(":{}", file_path);
                    match Self::run_git(&["show", &index_ref], Some(&repo_path)) {
                        Ok(content) => {
                            // Build a synthetic diff from the index content for newly added files.
                            return Ok(Self::synthetic_new_file_diff(
                                file_path,
                                &content,
                                line_ending,
                                detected_file_type.clone(),
                            ));
                        }
                        Err(_) => String::new(),
                    }
                } else {
                    String::new()
                }
            } else {
                if Self::is_untracked_file(&repo_path, file_path) {
                    let null_device = if cfg!(windows) { "NUL" } else { "/dev/null" };
                    let full_path = repo_path.join(file_path);
                    let full_path_str = full_path.to_string_lossy().into_owned();

                    // Untracked file: diff against /dev/null (exits 1 when differences found)
                    match Self::run_git_allow_exit_codes(
                        &["diff", "--no-index", "--", null_device, &full_path_str],
                        Some(&repo_path),
                        &[1],
                    ) {
                        Ok(diff_output) if !diff_output.is_empty() => diff_output,
                        _ => String::new(),
                    }
                } else {
                    String::new()
                }
            }
        } else {
            output
        };

        if output.is_empty() {
            return Ok(FileDiff {
                file_path: file_path.to_string(),
                hunks: Vec::new(),
                is_binary: false,
                line_ending,
                detected_file_type,
            });
        }

        let is_binary_diff = output
            .lines()
            .any(|line| line.starts_with("Binary files ") && line.ends_with(" differ"))
            || output.lines().any(|line| line.trim() == "GIT binary patch");

        if is_binary_diff {
            return Ok(FileDiff {
                file_path: file_path.to_string(),
                hunks: Vec::new(),
                is_binary: true,
                line_ending,
                detected_file_type,
            });
        }

        let hunks = Self::parse_diff_hunks(&output);

        Ok(FileDiff {
            file_path: file_path.to_string(),
            hunks,
            is_binary: false,
            line_ending,
            detected_file_type,
        })
    }

    fn get_branches(&self, request: &RepoRequest) -> GitResult<Vec<BranchInfo>> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let output = Self::run_git(
            &[
                "branch",
                "-a",
                "--format=%(refname)|%(refname:short)|%(HEAD)|%(upstream:short)",
            ],
            Some(&repo_path),
        )?;

        let mut branches = Vec::new();

        for line in output.lines().filter(|l| !l.trim().is_empty()) {
            let parts: Vec<&str> = line.splitn(4, '|').collect();
            if parts.len() < 2 {
                continue;
            }

            let full_ref = parts[0].trim();
            let name = parts[1].trim().to_string();
            let is_current = parts.get(2).map(|s| s.trim() == "*").unwrap_or(false);
            let upstream_raw = parts
                .get(3)
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            let upstream = if upstream_raw.is_empty() {
                None
            } else {
                Some(upstream_raw.clone())
            };

            let is_remote = full_ref.starts_with("refs/remotes/");
            let upstream_status = if is_remote {
                UpstreamStatus::None
            } else {
                Self::branch_upstream_status(&repo_path, upstream.as_deref())
            };

            let (ahead, behind) = if matches!(upstream_status, UpstreamStatus::Tracked) {
                let up = upstream.as_deref().unwrap_or_default();
                Self::get_ahead_behind(&repo_path, &name, up)
            } else {
                (0, 0)
            };

            branches.push(BranchInfo {
                name,
                is_current,
                is_remote,
                upstream,
                upstream_status,
                ahead,
                behind,
            });
        }

        Ok(branches)
    }

    fn unstage_file(&self, request: &FileRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let file_path = request.file_path.trim();
        if Self::has_head_commit(&repo_path)? {
            Self::run_git(&["restore", "--staged", "--", file_path], Some(&repo_path))?;
        } else {
            Self::run_git(&["rm", "--cached", "-f", "--", file_path], Some(&repo_path))?;
        }

        Ok(OperationResult {
            message: format!("Unstaged {file_path}"),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn unstage_all(&self, request: &RepoRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        if Self::has_head_commit(&repo_path)? {
            Self::run_git(&["restore", "--staged", "."], Some(&repo_path))?;
        } else {
            Self::run_git(&["rm", "-r", "--cached", "-f", "--", "."], Some(&repo_path))?;
        }

        Ok(OperationResult {
            message: "Unstaged all files".to_string(),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn unstage_files(&self, request: &StageFilesRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let files: Vec<&str> = request
            .files
            .iter()
            .filter(|file| !file.is_empty())
            .map(String::as_str)
            .collect();

        if files.is_empty() {
            return Err(GitError::InvalidInput(
                "No files selected for unstaging".to_string(),
            ));
        }

        let mut pathspecs = Vec::new();
        for file in &files {
            if file.contains('\0') {
                return Err(GitError::InvalidInput(
                    "File paths cannot contain NUL characters".to_string(),
                ));
            }
            pathspecs.extend_from_slice(file.as_bytes());
            pathspecs.push(0);
        }

        if Self::has_head_commit(&repo_path)? {
            Self::run_git_with_stdin(
                &[
                    "--literal-pathspecs",
                    "restore",
                    "--staged",
                    "--pathspec-from-file=-",
                    "--pathspec-file-nul",
                ],
                &repo_path,
                &pathspecs,
            )?;
        } else {
            Self::run_git_with_stdin(
                &[
                    "--literal-pathspecs",
                    "rm",
                    "--cached",
                    "-f",
                    "--pathspec-from-file=-",
                    "--pathspec-file-nul",
                ],
                &repo_path,
                &pathspecs,
            )?;
        }

        Ok(OperationResult {
            message: format!(
                "Unstaged {} file(s) in {}",
                files.len(),
                repo_path.display()
            ),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn stage_all(&self, request: &RepoRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        Self::run_git(&["add", "-A"], Some(&repo_path))?;

        Ok(OperationResult {
            message: "Staged all files".to_string(),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn stage_hunk(&self, request: &HunkStageRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let file_path = request.file_path.trim();
        Self::reject_gitlink_file_operation(&repo_path, file_path)?;

        // Get the full diff for the file
        let diff_output =
            Self::run_git_without_optional_locks(&["diff", "--", file_path], Some(&repo_path))?;

        if diff_output.is_empty() {
            return Err(GitError::InvalidInput(
                "No unstaged changes for this file".to_string(),
            ));
        }

        // Extract the diff header (everything before the first hunk)
        let header = Self::extract_diff_header(&diff_output);

        // Parse hunks from the raw diff
        let raw_hunks = Self::extract_raw_hunks(&diff_output);

        if request.hunk_index >= raw_hunks.len() {
            return Err(GitError::InvalidInput(format!(
                "Hunk index {} out of range (file has {} hunks)",
                request.hunk_index,
                raw_hunks.len()
            )));
        }

        // Build a patch: header + single hunk
        let patch = format!("{}\n{}\n", header, raw_hunks[request.hunk_index]);

        Self::run_git_with_stdin(&["apply", "--cached"], &repo_path, patch.as_bytes())?;

        Ok(OperationResult {
            message: format!("Staged hunk {} of {file_path}", request.hunk_index),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn unstage_hunk(&self, request: &HunkStageRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let file_path = request.file_path.trim();
        Self::reject_gitlink_file_operation(&repo_path, file_path)?;

        // Get the staged diff for the file.
        let diff_output = Self::run_git_without_optional_locks(
            &["diff", "--cached", "--", file_path],
            Some(&repo_path),
        )?;

        if diff_output.is_empty() {
            return Err(GitError::InvalidInput(
                "No staged changes for this file".to_string(),
            ));
        }

        let header = Self::extract_diff_header(&diff_output);
        let raw_hunks = Self::extract_raw_hunks(&diff_output);

        if request.hunk_index >= raw_hunks.len() {
            return Err(GitError::InvalidInput(format!(
                "Hunk index {} out of range (file has {} hunks)",
                request.hunk_index,
                raw_hunks.len()
            )));
        }

        // Reverse-apply the staged hunk to the index to unstage it.
        let patch = format!("{}\n{}\n", header, raw_hunks[request.hunk_index]);
        Self::run_git_with_stdin(&["apply", "-R", "--cached"], &repo_path, patch.as_bytes())?;

        Ok(OperationResult {
            message: format!("Unstaged hunk {} of {file_path}", request.hunk_index),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn discard_file(&self, request: &FileRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let file_path = request.file_path.trim();
        Self::reject_gitlink_file_operation(&repo_path, file_path)?;

        // Check if the file is untracked
        let status_output = Self::run_git_without_optional_locks(
            &[
                "-c",
                "core.quotepath=false",
                "status",
                "--porcelain=v1",
                "--",
                file_path,
            ],
            Some(&repo_path),
        )?;

        let is_untracked = status_output.lines().any(|line| line.starts_with("??"));

        if is_untracked {
            let full_path = repo_path.join(file_path);
            if full_path.is_dir() {
                fs::remove_dir_all(&full_path).map_err(|e| GitError::IoError(e.to_string()))?;
            } else {
                fs::remove_file(&full_path).map_err(|e| GitError::IoError(e.to_string()))?;
            }
        } else {
            let full_path = repo_path.join(file_path);
            let status_is_empty = status_output.trim().is_empty();
            if full_path.is_dir() && status_is_empty {
                let tracked_files =
                    Self::run_git(&["ls-files", "--", file_path], Some(&repo_path))?;
                if tracked_files.trim().is_empty() {
                    fs::remove_dir_all(&full_path).map_err(|e| GitError::IoError(e.to_string()))?;
                } else {
                    Self::run_git(&["checkout", "--", file_path], Some(&repo_path))?;
                }
            } else {
                Self::run_git(&["checkout", "--", file_path], Some(&repo_path))?;
            }
        }

        Ok(OperationResult {
            message: format!("Discarded changes in {file_path}"),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn submodule_init(&self, request: &SubmoduleActionRequest) -> GitResult<OperationResult> {
        let (repo_path, submodule) = Self::validate_submodule_action(request)?;
        if submodule.configured_url.as_deref().unwrap_or("").is_empty() {
            return Err(Self::submodule_input_error(
                "SUBMODULE_REMOTE_UNAVAILABLE",
                format!("Submodule {} does not have a configured URL", submodule.path),
            ));
        }

        let mut args = vec!["-c", "protocol.file.allow=always", "submodule", "update", "--init"];
        if request.recursive {
            args.push("--recursive");
        }
        args.extend(["--", submodule.path.as_str()]);
        let output = Self::run_git(&args, Some(&repo_path)).map_err(|error| {
            Self::submodule_input_error("SUBMODULE_UPDATE_FAILED", error.to_string())
        })?;

        Ok(Self::operation_result(
            format!("Initialised submodule {}", submodule.path),
            output,
            &repo_path,
        ))
    }

    fn submodule_update(&self, request: &SubmoduleActionRequest) -> GitResult<OperationResult> {
        let (repo_path, submodule) = Self::validate_submodule_action(request)?;
        let submodule_path = repo_path.join(&submodule.path);
        if !submodule_path.join(".git").exists() {
            return Err(Self::submodule_input_error(
                "SUBMODULE_UNINITIALISED",
                format!("Submodule {} is not initialised", submodule.path),
            ));
        }
        Self::reject_dirty_submodule(&repo_path, &submodule.path, request.recursive)?;
        let index_commit = Self::submodule_index_commit(&repo_path, &submodule.path);
        let checked_out = Self::submodule_checked_out_commit(&repo_path, &submodule.path);
        if !request.recursive && index_commit.is_some() && index_commit == checked_out {
            return Ok(Self::operation_result(
                "alreadyAtRecordedCommit".to_string(),
                String::new(),
                &repo_path,
            ));
        }

        let mut args = vec!["-c", "protocol.file.allow=always", "submodule", "update", "--checkout"];
        if request.recursive {
            args.push("--init");
            args.push("--recursive");
        }
        args.extend(["--", submodule.path.as_str()]);
        let output = Self::run_git(&args, Some(&repo_path)).map_err(|error| {
            Self::submodule_input_error("SUBMODULE_UPDATE_FAILED", error.to_string())
        })?;
        let checked_out = Self::submodule_checked_out_commit(&repo_path, &submodule.path);
        let message = if output.trim().is_empty() && index_commit == checked_out {
            "alreadyAtRecordedCommit"
        } else {
            "recordedCommitCheckedOut"
        };
        Ok(Self::operation_result(
            message.to_string(),
            output,
            &repo_path,
        ))
    }

    fn submodule_prepare_update(
        &self,
        request: &SubmoduleActionRequest,
    ) -> GitResult<SubmoduleRemotePreview> {
        let (repo_path, submodule) = Self::validate_submodule_action(request)?;
        let submodule_path = Self::ensure_submodule_initialised(&repo_path, &submodule)?;
        let before = Self::submodule_checked_out_commit(&repo_path, &submodule.path);
        let index_before = Self::submodule_index_commit(&repo_path, &submodule.path);
        let remote = Self::default_remote_name(&submodule_path);
        Self::run_git(&["fetch", "--prune", remote.as_str()], Some(&submodule_path)).map_err(
            |error| {
                Self::submodule_input_error(
                    "SUBMODULE_REMOTE_UNAVAILABLE",
                    format!("Could not fetch submodule {}: {error}", submodule.path),
                )
            },
        )?;
        let preview = Self::submodule_remote_preview(&repo_path, &submodule, request.recursive)?;
        if Self::submodule_checked_out_commit(&repo_path, &submodule.path) != before
            || Self::submodule_index_commit(&repo_path, &submodule.path) != index_before
        {
            return Err(Self::submodule_input_error(
                "SUBMODULE_STALE_PREVIEW",
                "Preparing the remote update changed the submodule checkout",
            ));
        }
        Ok(preview)
    }

    fn submodule_apply_update(
        &self,
        request: &SubmoduleApplyRequest,
    ) -> GitResult<OperationResult> {
        let preview_request = SubmoduleActionRequest {
            repo_path: request.repo_path.clone(),
            path: request.path.clone(),
            recursive: request.recursive,
        };
        let (repo_path, submodule) = Self::validate_submodule_action(&preview_request)?;
        let current = Self::submodule_remote_preview(&repo_path, &submodule, request.recursive)
            .map_err(|error| {
                Self::submodule_input_error(
                    "SUBMODULE_STALE_PREVIEW",
                    format!("Submodule update preview is stale; prepare the update again\n{error}"),
                )
            })?;
        if current.remote != request.remote
            || current.branch != request.branch
            || current.target_commit != request.target_commit
            || current.current_commit != request.current_commit
            || current.index_commit != request.index_commit
            || current.parent_head_commit != request.parent_head_commit
            || current.configuration_token != request.configuration_token
        {
            return Err(Self::submodule_input_error(
                "SUBMODULE_STALE_PREVIEW",
                "Submodule update preview is stale; prepare the update again",
            ));
        }
        Self::reject_dirty_submodule(&repo_path, &submodule.path, request.recursive)?;
        let submodule_path = Self::ensure_submodule_initialised(&repo_path, &submodule)?;
        let mut output = if current.already_checked_out {
            String::new()
        } else {
            Self::run_git(
                &["checkout", "--detach", request.target_commit.as_str()],
                Some(&submodule_path),
            )?
        };
        if request.recursive {
            let nested = Self::run_git(
                &[
                    "-c",
                    "protocol.file.allow=always",
                    "submodule",
                    "update",
                    "--init",
                    "--recursive",
                    "--checkout",
                ],
                Some(&submodule_path),
            ).map_err(|error| {
                Self::submodule_input_error("SUBMODULE_UPDATE_FAILED", error.to_string())
            })?;
            if !nested.trim().is_empty() {
                if !output.is_empty() {
                    output.push('\n');
                }
                output.push_str(&nested);
            }
        }
        if Self::submodule_index_commit(&repo_path, &submodule.path) != request.index_commit {
            return Err(Self::submodule_input_error(
                "SUBMODULE_STALE_PREVIEW",
                "Applying the update changed the parent index; prepare the update again",
            ));
        }
        let message = if current.already_checked_out && output.trim().is_empty() {
            "alreadyAtRemoteCommit"
        } else {
            "submoduleUpdated"
        };
        Ok(Self::operation_result(
            message.to_string(),
            output,
            &repo_path,
        ))
    }

    fn submodule_sync(&self, request: &SubmoduleActionRequest) -> GitResult<OperationResult> {
        let (repo_path, submodule) = Self::validate_submodule_action(request)?;
        let local_url = Self::get_submodule_local_url(&repo_path, &submodule.name);
        let sync_required = submodule
            .configured_url
            .as_ref()
            .zip(local_url.as_ref())
            .map(|(configured_url, local_url)| {
                Self::resolved_submodule_url(&repo_path, configured_url) != *local_url
            })
            .unwrap_or(false);
        let nested_config_before = if request.recursive && repo_path.join(&submodule.path).join(".git").exists() {
            Some(Self::run_git(
                &["submodule", "foreach", "--recursive", "git config --local --list"],
                Some(&repo_path.join(&submodule.path)),
            )?)
        } else {
            None
        };
        if !sync_required && nested_config_before.is_none() {
            return Ok(Self::operation_result(
                "urlAlreadySynchronised".to_string(),
                String::new(),
                &repo_path,
            ));
        }
        let mut args = vec!["submodule", "sync"];
        if request.recursive {
            args.push("--recursive");
        }
        args.extend(["--", submodule.path.as_str()]);
        let output = Self::run_git(&args, Some(&repo_path))?;

        let nested_changed = match nested_config_before {
            Some(before) => before != Self::run_git(
                &["submodule", "foreach", "--recursive", "git config --local --list"],
                Some(&repo_path.join(&submodule.path)),
            )?,
            None => false,
        };
        Ok(Self::operation_result(
            if sync_required || nested_changed { "submoduleSynced" } else { "urlAlreadySynchronised" }.to_string(),
            output,
            &repo_path,
        ))
    }

    fn submodule_fetch(&self, request: &SubmoduleActionRequest) -> GitResult<OperationResult> {
        let (repo_path, submodule) = Self::validate_submodule_action(request)?;
        let submodule_path = Self::ensure_submodule_initialised(&repo_path, &submodule)?;
        let before = Self::remote_ref_snapshot(&submodule_path);
        let mut output = Self::run_git(&["fetch", "--prune"], Some(&submodule_path)).map_err(
            |error| {
                Self::submodule_input_error(
                    "SUBMODULE_REMOTE_UNAVAILABLE",
                    format!("Could not fetch submodule {}: {error}", submodule.path),
                )
            },
        )?;
        if request.recursive {
            let nested = Self::run_git(
                &["submodule", "foreach", "--recursive", "git fetch --prune"],
                Some(&submodule_path),
            )?;
            if !nested.trim().is_empty() {
                if !output.is_empty() {
                    output.push('\n');
                }
                output.push_str(&nested);
            }
        }
        let after = Self::remote_ref_snapshot(&submodule_path);
        let message = if before == after {
            "noNewCommitsFetched"
        } else {
            "submoduleFetched"
        };

        Ok(Self::operation_result(
            message.to_string(),
            output,
            &repo_path,
        ))
    }

    fn submodule_pull(&self, request: &SubmoduleActionRequest) -> GitResult<OperationResult> {
        let (repo_path, submodule) = Self::validate_submodule_action(request)?;
        let submodule_path = Self::ensure_submodule_initialised(&repo_path, &submodule)?;
        Self::reject_dirty_submodule(&repo_path, &submodule.path, false)?;
        let branch = Self::current_branch_name(&submodule_path)
            .filter(|branch| branch != "HEAD")
            .ok_or_else(|| {
            Self::submodule_input_error(
                "SUBMODULE_DETACHED",
                format!(
                    "Submodule {} is detached; checkout a branch before pulling",
                    submodule.path
                ),
            )
        })?;
        let upstream = Self::upstream_branch_name(&submodule_path).ok_or_else(|| {
            Self::submodule_input_error(
                "SUBMODULE_NO_UPSTREAM",
                format!(
                    "Submodule {} branch {branch} has no upstream",
                    submodule.path
                ),
            )
        })?;

        let output = Self::run_git(&["pull", "--ff-only"], Some(&submodule_path))?;

        Ok(Self::operation_result(
            format!("Pulled submodule {} from {}", submodule.path, upstream),
            output,
            &repo_path,
        ))
    }

    fn fetch_remote(&self, request: &FetchRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let mut args = vec!["fetch", "--prune"];
        if let Some(ref remote) = request.remote {
            let remote = remote.trim();
            if remote.is_empty() {
                return Err(GitError::InvalidInput(
                    "Remote name cannot be empty".to_string(),
                ));
            }
            Self::ensure_valid_remote_name(&repo_path, remote)?;
            args.push(remote);
        }
        let output = Self::run_git(&args, Some(&repo_path))?;

        Ok(OperationResult {
            message: "Fetched from remote".to_string(),
            output: (!output.is_empty()).then_some(output),
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn stash(&self, request: &StashPushRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let _lock = Self::lock_stashes(&repo_path)?;
        let selected_paths = if request.paths.is_empty() {
            Vec::new()
        } else {
            Self::stash_selected_paths(&repo_path, &request.paths)?
        };
        let selected_pathspecs = Self::selected_literal_pathspecs(&selected_paths);
        let mut cmd: Vec<String> = vec!["stash".into(), "push".into()];
        if request.include_untracked {
            cmd.push("--include-untracked".into());
        }
        if let Some(ref msg) = request.message {
            let trimmed = msg.trim();
            if !trimmed.is_empty() {
                cmd.push("-m".into());
                cmd.push(trimmed.to_string());
            }
        }
        if !selected_pathspecs.is_empty() {
            cmd.push("--".into());
            cmd.extend(selected_pathspecs.iter().cloned());
        }

        let refs: Vec<&str> = cmd.iter().map(String::as_str).collect();
        let output = if selected_paths.is_empty() {
            Self::run_git(&refs, Some(&repo_path))?
        } else {
            let index_path = PathBuf::from(Self::run_git(
                &["rev-parse", "--path-format=absolute", "--git-path", "index"],
                Some(&repo_path),
            )?);
            let mut lock_name = index_path.as_os_str().to_os_string();
            lock_name.push(".lock");
            let lock_path = PathBuf::from(lock_name);
            let mut index_lock = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path)?;
            // Stash includes the entire index, even with pathspecs. Isolate it while
            // holding the real index lock so unrelated staged entries never change.
            let mut stash_saved = false;
            let result = (|| -> GitResult<String> {
                let temporary = tempfile::tempdir()?;
                let stash_index = temporary.path().join("stash-index");
                let final_index = temporary.path().join("final-index");
                fs::copy(&index_path, &stash_index)?;
                fs::copy(&index_path, &final_index)?;
                let head = Self::run_git(&["rev-parse", "HEAD"], Some(&repo_path))?;
                let selected: HashSet<&str> = selected_paths.iter().map(String::as_str).collect();
                let excluded = Self::staged_paths_excluding(&repo_path, &selected)?;
                if !excluded.is_empty() {
                    Self::run_git_index_paths(
                        &repo_path,
                        &stash_index,
                        &["reset", "--quiet"],
                        &excluded,
                    )?;
                }
                let index_tree =
                    Self::run_git_with_index(&repo_path, &stash_index, &["write-tree"])?;
                let index_commit = Self::run_git(
                    &["commit-tree", &index_tree, "-p", &head, "-m", "index"],
                    Some(&repo_path),
                )?;
                let head_paths = Self::run_git_bytes(
                    &["ls-tree", "-r", "--name-only", "-z", "HEAD"],
                    Some(&repo_path),
                )?;
                let index_paths =
                    Self::run_git_bytes(&["ls-files", "--cached", "-z"], Some(&repo_path))?;
                let tracked: HashSet<String> = head_paths
                    .split(|byte| *byte == b'\0')
                    .chain(index_paths.split(|byte| *byte == b'\0'))
                    .filter(|path| !path.is_empty())
                    .map(|path| String::from_utf8_lossy(path).into_owned())
                    .collect();
                let untracked: HashSet<String> =
                    Self::untracked_paths(&repo_path)?.into_iter().collect();
                let indexed: HashSet<String> = index_paths
                    .split(|byte| *byte == b'\0')
                    .filter(|path| !path.is_empty())
                    .map(|path| String::from_utf8_lossy(path).into_owned())
                    .collect();
                let mut tracked_selected = Vec::new();
                let mut worktree_selected = Vec::new();
                let mut untracked_selected = Vec::new();
                for path in &selected_paths {
                    if tracked.contains(path) {
                        tracked_selected.push(path.clone());
                        if indexed.contains(path) || repo_path.join(path).symlink_metadata().is_ok()
                        {
                            worktree_selected.push(path.clone());
                        }
                    } else if request.include_untracked && untracked.contains(path) {
                        untracked_selected.push(path.clone());
                    } else {
                        return Err(GitError::InvalidInput(
                            "stash_selection_changed".to_string(),
                        ));
                    }
                }
                if !worktree_selected.is_empty() {
                    Self::run_git_index_paths(
                        &repo_path,
                        &stash_index,
                        &["add", "--all"],
                        &worktree_selected,
                    )?;
                }
                let worktree_tree =
                    Self::run_git_with_index(&repo_path, &stash_index, &["write-tree"])?;
                let head_tree = Self::run_git(&["rev-parse", "HEAD^{tree}"], Some(&repo_path))?;
                if index_tree == head_tree
                    && worktree_tree == head_tree
                    && untracked_selected.is_empty()
                {
                    index_lock.write_all(&fs::read(&index_path)?)?;
                    return Ok("No local changes to save".to_string());
                }
                let mut commit_args = vec![
                    "commit-tree",
                    worktree_tree.as_str(),
                    "-p",
                    head.as_str(),
                    "-p",
                    index_commit.as_str(),
                ];
                let untracked_commit = if untracked_selected.is_empty() {
                    None
                } else {
                    let untracked_index = temporary.path().join("untracked-index");
                    Self::run_git_with_index(
                        &repo_path,
                        &untracked_index,
                        &["read-tree", "--empty"],
                    )?;
                    Self::run_git_index_paths(
                        &repo_path,
                        &untracked_index,
                        &["add"],
                        &untracked_selected,
                    )?;
                    let tree =
                        Self::run_git_with_index(&repo_path, &untracked_index, &["write-tree"])?;
                    Some(Self::run_git(
                        &["commit-tree", &tree, "-m", "untracked files"],
                        Some(&repo_path),
                    )?)
                };
                if let Some(ref commit) = untracked_commit {
                    commit_args.extend(["-p", commit.as_str()]);
                }
                let message = request
                    .message
                    .as_deref()
                    .map(str::trim)
                    .filter(|message| !message.is_empty())
                    .unwrap_or("WIP");
                commit_args.extend(["-m", message]);
                let stash_commit = Self::run_git(&commit_args, Some(&repo_path))?;
                Self::run_git_index_paths(
                    &repo_path,
                    &final_index,
                    &["reset", "--quiet"],
                    &selected_paths,
                )?;
                index_lock.write_all(&fs::read(&final_index)?)?;
                index_lock.sync_all()?;
                Self::run_git(
                    &["stash", "store", "-m", message, &stash_commit],
                    Some(&repo_path),
                )?;
                stash_saved = true;
                if !tracked_selected.is_empty() {
                    Self::run_git_index_paths(
                        &repo_path,
                        &stash_index,
                        &["restore", "--source=HEAD", "--staged", "--worktree"],
                        &tracked_selected,
                    )?;
                }
                for path in &untracked_selected {
                    fs::remove_file(repo_path.join(path))?;
                }
                Ok(String::new())
            })();
            drop(index_lock);
            match result {
                Ok(output) => {
                    if let Err(error) = fs::rename(&lock_path, &index_path) {
                        drop(fs::remove_file(&lock_path));
                        return Err(GitError::InvalidInput(format!(
                            "stash_saved_cleanup_failed: {error}"
                        )));
                    }
                    output
                }
                Err(error) => {
                    drop(fs::remove_file(&lock_path));
                    return Err(if stash_saved {
                        GitError::InvalidInput(format!("stash_saved_cleanup_failed: {error}"))
                    } else {
                        error
                    });
                }
            }
        };

        Ok(OperationResult {
            message: "Stashed changes".to_string(),
            output: (!output.is_empty()).then_some(output),
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn list_stash_untracked_paths(&self, request: &RepoRequest) -> GitResult<Vec<String>> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        Self::untracked_paths(&repo_path)
    }

    fn stash_list(&self, request: &RepoRequest) -> GitResult<Vec<StashEntry>> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let output = match Self::run_git(
            &["stash", "list", "--abbrev=7", "--format=%gd|%h|%s"],
            Some(&repo_path),
        ) {
            Ok(o) => o,
            Err(GitError::CommandFailed { stderr, .. }) if stderr.is_empty() => {
                return Ok(Vec::new());
            }
            Err(e) => return Err(e),
        };

        let entries = output
            .lines()
            .filter(|l| !l.trim().is_empty())
            .filter_map(|line| {
                let parts: Vec<&str> = line.splitn(3, '|').collect();
                let ref_name = parts.first()?.trim();
                let index: u32 = ref_name
                    .strip_prefix("stash@{")
                    .and_then(|s| s.strip_suffix('}'))
                    .and_then(|s| s.parse().ok())?;
                let short_hash = parts
                    .get(1)
                    .map(|s| s.trim().to_string())
                    .unwrap_or_default();
                let message = parts
                    .get(2)
                    .map(|s| s.trim().to_string())
                    .unwrap_or_default();
                Some(StashEntry {
                    index,
                    message,
                    short_hash,
                })
            })
            .collect();

        Ok(entries)
    }

    fn stash_apply(&self, request: &StashRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let _lock = Self::lock_stashes(&repo_path)?;
        let stash_ref = format!("stash@{{{}}}", request.stash_index);
        let output = Self::run_git(&["stash", "apply", &stash_ref], Some(&repo_path))?;
        Ok(OperationResult {
            message: format!("Applied {}", stash_ref),
            output: (!output.is_empty()).then_some(output),
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn stash_pop(&self, request: &StashRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let _lock = Self::lock_stashes(&repo_path)?;
        let stash_ref = format!("stash@{{{}}}", request.stash_index);
        let output = Self::run_git(&["stash", "pop", &stash_ref], Some(&repo_path))?;
        Ok(OperationResult {
            message: format!("Popped {}", stash_ref),
            output: (!output.is_empty()).then_some(output),
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn stash_drop(&self, request: &StashRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let _lock = Self::lock_stashes(&repo_path)?;
        let stash_ref = format!("stash@{{{}}}", request.stash_index);
        let output = Self::run_git(&["stash", "drop", &stash_ref], Some(&repo_path))?;
        Ok(OperationResult {
            message: format!("Dropped {}", stash_ref),
            output: (!output.is_empty()).then_some(output),
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn get_identity(&self, request: &IdentityRequest) -> GitResult<GitIdentity> {
        let repo_path = Self::identity_working_directory(&request.repo_path, &request.scope)?;
        let name = Self::scoped_identity_config_get(&repo_path, &request.scope, "user.name")?;
        let email = Self::scoped_identity_config_get(&repo_path, &request.scope, "user.email")?;
        let signing_key = Self::scoped_identity_config_get(&repo_path, &request.scope, "user.signingkey")?;
        let signing_format = Self::scoped_identity_config_get(&repo_path, &request.scope, "gpg.format")?;
        let ssh_key_path = Self::scoped_identity_config_get(
            &repo_path,
            &request.scope,
            "gpg.ssh.allowedSignersFile",
        )?;
        let signing_value = Self::run_git_allow_exit_codes(
            &["config", Self::identity_scope_flag(&request.scope), "--no-includes", "--bool", "--get", "commit.gpgsign"],
            Some(&repo_path),
            &[1],
        )?;
        let commit_signing_enabled = (!signing_value.trim().is_empty())
            .then(|| signing_value.trim() == "true");

        Ok(GitIdentity {
            name,
            email,
            signing_key,
            signing_format,
            ssh_key_path,
            commit_signing_enabled,
        })
    }

    fn set_identity(&self, request: &SetIdentityRequest) -> GitResult<OperationResult> {
        let repo_path = Self::identity_working_directory(&request.repo_path, &request.scope)?;
        let scope_flag = Self::identity_scope_flag(&request.scope);

        let should_clear = |field: IdentityField| request.clear_fields.contains(&field);
        let set_or_unset = |field: IdentityField, key: &str, value: &Option<String>| -> GitResult<()> {
            if should_clear(field) {
                Self::run_git_allow_exit_codes(
                    &["config", scope_flag, "--unset-all", key],
                    Some(&repo_path),
                    &[5],
                )?;
                return Ok(());
            }
            let Some(raw) = value.as_ref() else {
                return Ok(());
            };

            if raw.trim().is_empty() {
                Self::run_git_allow_exit_codes(
                    &["config", scope_flag, "--unset-all", key],
                    Some(&repo_path),
                    &[5],
                )?;
                return Ok(());
            }

            Self::run_git(&["config", scope_flag, key, raw], Some(&repo_path))?;
            Ok(())
        };

        let update_result = (|| -> GitResult<()> {
            set_or_unset(IdentityField::Name, "user.name", &request.name)?;
            set_or_unset(IdentityField::Email, "user.email", &request.email)?;
            set_or_unset(IdentityField::SigningKey, "user.signingkey", &request.signing_key)?;
            set_or_unset(IdentityField::SigningFormat, "gpg.format", &request.signing_format)?;
            set_or_unset(IdentityField::SshKeyPath, "gpg.ssh.allowedSignersFile", &request.ssh_key_path)?;
            if should_clear(IdentityField::CommitSigningEnabled) {
                Self::run_git_allow_exit_codes(
                    &["config", scope_flag, "--unset-all", "commit.gpgsign"],
                    Some(&repo_path),
                    &[5],
                )?;
            } else if let Some(commit_signing_enabled) = request.commit_signing_enabled {
                let commit_gpgsign = if commit_signing_enabled {
                    "true"
                } else {
                    "false"
                };
                Self::run_git(
                    &["config", scope_flag, "commit.gpgsign", commit_gpgsign],
                    Some(&repo_path),
                )?;
                #[cfg(windows)]
                if commit_signing_enabled {
                    let signing_format = Self::run_git_allow_exit_codes(
                        &["config", "--get", "gpg.format"],
                        Some(&repo_path),
                        &[1],
                    )?;
                    if !signing_format.trim().eq_ignore_ascii_case("ssh") {
                        crate::ensure_windows_gpg_program_configured(Some(&repo_path))
                            .map_err(GitError::InvalidInput)?;
                    }
                }
            }
            Ok(())
        })();
        update_result.map_err(|error| {
            GitError::InvalidInput(format!("GITMUN_ERROR_IDENTITY_SAVE_FAILED: {error}"))
        })?;

        Ok(OperationResult {
            message: "Git identity updated".to_string(),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn get_ssh_allowed_signer_status(
        &self,
        request: &IdentityRequest,
    ) -> GitResult<SshAllowedSignerStatus> {
        let repo_path = Self::identity_working_directory(&request.repo_path, &request.scope)?;
        let signing_format = Self::scoped_config_get(&repo_path, &request.scope, "gpg.format")?;
        if !signing_format
            .as_deref()
            .map(|value| value.eq_ignore_ascii_case("ssh"))
            .unwrap_or(false)
        {
            return Ok(Self::ssh_allowed_signer_status(
                false,
                None,
                None,
                false,
                false,
                false,
                false,
                SshAllowedSignerReason::NotSsh,
            ));
        }

        let Some(signing_key) =
            Self::scoped_config_get(&repo_path, &request.scope, "user.signingkey")?
        else {
            return Ok(Self::ssh_allowed_signer_status(
                false,
                None,
                None,
                false,
                false,
                false,
                false,
                SshAllowedSignerReason::MissingSigningKey,
            ));
        };

        if Self::scoped_config_get(&repo_path, &request.scope, "user.email")?.is_none() {
            return Ok(Self::ssh_allowed_signer_status(
                false,
                None,
                Some(Self::SSH_ALLOWED_SIGNERS_MISSING_EMAIL.to_string()),
                false,
                false,
                true,
                false,
                SshAllowedSignerReason::MissingEmail,
            ));
        }

        let public_key = match Self::resolve_ssh_signing_public_key(&signing_key) {
            Ok(public_key) => public_key,
            Err(_) => {
                return Ok(Self::ssh_allowed_signer_status(
                    false,
                    None,
                    Some(Self::SSH_ALLOWED_SIGNERS_SIGNING_KEY_UNRESOLVED.to_string()),
                    false,
                    false,
                    true,
                    false,
                    SshAllowedSignerReason::UnresolvedSigningKey,
                ));
            }
        };

        let configured_signers =
            Self::scoped_config_get(&repo_path, &request.scope, "gpg.ssh.allowedSignersFile")?;
        let (target_path, configured) = Self::resolve_allowed_signers_path(
            &repo_path,
            &request.scope,
            configured_signers.as_deref(),
        )?;
        let exists = target_path.exists();
        if exists {
            let content = fs::read_to_string(&target_path)?;
            if Self::allowed_signers_contains_key(&content, &public_key) {
                return Ok(Self::ssh_allowed_signer_status(
                    false,
                    Some(&target_path),
                    None,
                    configured,
                    true,
                    true,
                    true,
                    SshAllowedSignerReason::Trusted,
                ));
            }
        }

        let reason = if configured && !exists {
            SshAllowedSignerReason::MissingAllowedSignersFile
        } else {
            SshAllowedSignerReason::UntrustedSigningKey
        };
        Ok(Self::ssh_allowed_signer_status(
            true,
            Some(&target_path),
            None,
            configured,
            exists,
            true,
            false,
            reason,
        ))
    }

    fn add_ssh_signing_key_to_allowed_signers(
        &self,
        request: &IdentityRequest,
    ) -> GitResult<OperationResult> {
        let repo_path = Self::identity_working_directory(&request.repo_path, &request.scope)?;
        let status = self.get_ssh_allowed_signer_status(request)?;
        if let Some(reason) = status.blocking_reason {
            return Err(GitError::InvalidInput(reason));
        }
        let Some(target_path) = status.target_path else {
            return Err(GitError::InvalidInput(
                Self::SSH_ALLOWED_SIGNERS_NO_TARGET.to_string(),
            ));
        };

        let signing_key =
            match Self::scoped_config_get(&repo_path, &request.scope, "user.signingkey")? {
                Some(value) => value,
                None => {
                    return Err(GitError::InvalidInput(
                        Self::SSH_ALLOWED_SIGNERS_SIGNING_KEY_MISSING.to_string(),
                    ));
                }
            };
        let email = Self::scoped_config_get(&repo_path, &request.scope, "user.email")?.ok_or_else(
            || GitError::InvalidInput(Self::SSH_ALLOWED_SIGNERS_MISSING_EMAIL.to_string()),
        )?;
        let public_key = Self::resolve_ssh_signing_public_key(&signing_key)?;
        let target_path = PathBuf::from(target_path);

        if let Some(parent) = target_path.parent() {
            fs::create_dir_all(parent)?;
        }

        let existing = fs::read_to_string(&target_path).unwrap_or_default();
        if !Self::allowed_signers_contains_key(&existing, &public_key) {
            let mut file = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&target_path)?;
            if !existing.is_empty() && !existing.ends_with('\n') {
                file.write_all(b"\n")?;
            }
            file.write_all(format!("{email} {public_key}\n").as_bytes())?;
        }

        if !status.allowed_signers_configured {
            let target_path_value = target_path.to_string_lossy().into_owned();
            Self::run_git(
                &[
                    "config",
                    Self::identity_scope_flag(&request.scope),
                    "gpg.ssh.allowedSignersFile",
                    target_path_value.as_str(),
                ],
                Some(&repo_path),
            )?;
        }

        Ok(OperationResult {
            message: Self::SSH_ALLOWED_SIGNERS_ADDED.to_string(),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn get_tags(&self, request: &RepoRequest) -> GitResult<Vec<TagInfo>> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let output = match Self::run_git(
            &[
                "tag",
                "-l",
                "--sort=-version:refname",
                "--format=%(refname:short)|%(objectname:short)|%(subject)",
            ],
            Some(&repo_path),
        ) {
            Ok(stdout) => stdout,
            Err(GitError::CommandFailed {
                command: _, stderr, ..
            }) if stderr.is_empty() => {
                return Ok(Vec::new());
            }
            Err(error) => return Err(error),
        };

        let mut tags = Vec::new();

        for line in output.lines().filter(|l| !l.trim().is_empty()) {
            let parts: Vec<&str> = line.splitn(3, '|').collect();
            if parts.is_empty() {
                continue;
            }

            let name = parts[0].trim().to_string();
            let hash = parts
                .get(1)
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            let message_raw = parts
                .get(2)
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            let message = if message_raw.is_empty() {
                None
            } else {
                Some(message_raw)
            };

            tags.push(TagInfo {
                name,
                hash,
                message,
            });
        }

        Ok(tags)
    }

    fn get_remotes(&self, request: &RepoRequest) -> GitResult<Vec<RemoteInfo>> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let output = Self::run_git(&["remote", "-v"], Some(&repo_path))?;

        let mut seen = HashMap::new();

        for line in output.lines().filter(|l| !l.trim().is_empty()) {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() < 2 {
                continue;
            }

            let name = parts[0].to_string();
            let url = parts[1].to_string();

            seen.entry(name).or_insert(url);
        }

        let remotes = seen
            .into_iter()
            .map(|(name, url)| RemoteInfo { name, url })
            .collect();

        Ok(remotes)
    }

    fn push_changes(&self, request: &PushRequest) -> GitResult<PushResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let current_branch = Self::selected_push_branch(&repo_path, request)?;
        let (remote_value, target_value) =
            Self::push_destination(&repo_path, request, &current_branch)?;
        let remote = remote_value
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let explicit_remote_branch = target_value
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if remote.is_none() && (request.set_upstream || explicit_remote_branch.is_some()) {
            return Err(GitError::InvalidInput(
                "Publishing requires an explicit remote selection.".to_string(),
            ));
        }

        let target_remote_branch = match (remote, explicit_remote_branch) {
            (Some(_), Some(branch)) => Some(branch.to_string()),
            (Some(_), None) => Some(current_branch.clone()),
            (None, Some(_)) => unreachable!(),
            (None, None) => None,
        };

        let mut args = vec!["push"];
        if request.force_with_lease && request.branch_name.is_none() {
            args.push("--force-with-lease");
        }
        if request.push_follow_tags {
            args.push("--follow-tags");
        }
        if request.set_upstream {
            args.push("--set-upstream");
        }

        let refspec = match (remote, target_remote_branch.as_deref()) {
            (Some(_), Some(target_branch)) => Some(format!(
                "refs/heads/{current_branch}:refs/heads/{target_branch}"
            )),
            _ => None,
        };

        if let Some(remote_name) = remote {
            args.push(remote_name);
            if let Some(target_refspec) = refspec.as_deref() {
                args.push(target_refspec);
            }
        }

        match Self::run_git(&args, Some(&repo_path)) {
            Ok(output) => Ok(PushResult {
                message: match (
                    remote,
                    target_remote_branch.as_deref(),
                    request.set_upstream,
                ) {
                    (Some(remote_name), Some(target_branch), true) => {
                        format!("Published branch to {remote_name}/{target_branch}")
                    }
                    (Some(remote_name), Some(target_branch), false) => {
                        format!("Pushed changes to {remote_name}/{target_branch}")
                    }
                    _ => "Pushed changes".to_string(),
                },
                output: (!output.is_empty()).then_some(output),
                repo_path: Some(Self::path_to_string(&repo_path)),
                backend_used: "git-cli".to_string(),
                interpreted_error: None,
                success: true,
                rejection: None,
            }),
            Err(GitError::CommandFailed {
                stderr, exit_code, ..
            }) => {
                let interpreted = Self::interpret_push_failure(&stderr, exit_code);
                let rejection = Self::classify_push_failure(
                    &repo_path,
                    &stderr,
                    request.branch_name.as_deref(),
                );
                Ok(PushResult {
                    message: rejection.message.clone(),
                    output: (!stderr.is_empty()).then_some(stderr),
                    repo_path: Some(Self::path_to_string(&repo_path)),
                    backend_used: "git-cli".to_string(),
                    interpreted_error: Some(interpreted),
                    success: false,
                    rejection: Some(rejection),
                })
            }
            Err(e) => Err(e),
        }
    }

    fn switch_branch(&self, request: &BranchRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let branch_name = request.branch_name.trim();

        if branch_name.is_empty() {
            return Err(GitError::InvalidInput(
                "Branch name cannot be empty".to_string(),
            ));
        }

        Self::ensure_no_active_branch_operation(&repo_path, "switch branches")?;

        // `git switch` is available from git 2.23+; fall back to `git checkout` if it fails
        let result = Self::run_git(&["switch", branch_name], Some(&repo_path));
        if result.is_err() {
            Self::run_git(&["checkout", branch_name], Some(&repo_path))?;
        }

        Ok(OperationResult {
            message: format!("Switched to branch '{branch_name}'"),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn set_branch_upstream(
        &self,
        request: &SetBranchUpstreamRequest,
    ) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let branch_name = request.branch_name.trim();
        let remote = request.remote.trim();
        let remote_branch = request.remote_branch.trim();

        if branch_name.is_empty() {
            return Err(GitError::InvalidInput(
                "Branch name cannot be empty".to_string(),
            ));
        }
        if remote.is_empty() {
            return Err(GitError::InvalidInput(
                "Remote name cannot be empty".to_string(),
            ));
        }
        if remote_branch.is_empty() {
            return Err(GitError::InvalidInput(
                "Remote branch name cannot be empty".to_string(),
            ));
        }

        Self::ensure_no_active_branch_operation(&repo_path, "change upstream tracking")?;

        let remote_tracking_ref = format!("{remote}/{remote_branch}");
        if !Self::remote_tracking_ref_exists(&repo_path, &remote_tracking_ref) {
            return Err(GitError::InvalidInput(format!(
                "Remote branch '{remote_tracking_ref}' was not found. Fetch or choose a different branch."
            )));
        }

        Self::run_git(
            &[
                "branch",
                "--set-upstream-to",
                &remote_tracking_ref,
                branch_name,
            ],
            Some(&repo_path),
        )?;

        Ok(OperationResult {
            message: format!("Set upstream for '{branch_name}' to '{remote_tracking_ref}'"),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn create_branch(&self, request: &CreateBranchRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        Self::ensure_no_active_branch_operation(&repo_path, "create a branch")?;

        let base_ref = request
            .base_ref
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let remote_tracking_ref =
            base_ref.and_then(|value| Self::resolve_remote_tracking_ref(&repo_path, value));

        let mut branch_name = request.branch_name.trim().to_string();

        if request.match_tracking_branch.unwrap_or(false) {
            let remote_ref = remote_tracking_ref.as_deref().ok_or_else(|| {
                GitError::InvalidInput(
                    "Match tracking branch name requires a remote branch base reference"
                        .to_string(),
                )
            })?;

            branch_name =
                Self::derive_local_branch_from_remote_ref(remote_ref).ok_or_else(|| {
                    GitError::InvalidInput(
                        "Cannot derive a local branch name from this remote reference".to_string(),
                    )
                })?;
        }

        if branch_name.trim().is_empty() {
            return Err(GitError::InvalidInput(
                "Branch name cannot be empty".to_string(),
            ));
        }

        Self::ensure_valid_branch_name(&repo_path, branch_name.as_str())?;

        let checkout = request.checkout_after_creation.unwrap_or(false);

        let mut args = if checkout {
            vec!["checkout", "-b", branch_name.as_str()]
        } else {
            vec!["branch", branch_name.as_str()]
        };

        if let Some(base_ref) = base_ref {
            args.push(base_ref);
        }

        Self::run_git(&args, Some(&repo_path))?;

        let mut result_message = format!("Created branch '{branch_name}'");

        if request.track_remote.unwrap_or(false) {
            let remote_branch = remote_tracking_ref.as_deref().ok_or_else(|| {
                GitError::InvalidInput(
                    "Tracking requires a valid remote branch base reference".to_string(),
                )
            })?;

            Self::run_git(
                &[
                    "branch",
                    "--set-upstream-to",
                    remote_branch,
                    branch_name.as_str(),
                ],
                Some(&repo_path),
            )?;
            result_message.push_str(&format!(" and set to track '{remote_branch}'"));
        }

        if checkout {
            result_message.push_str(" and checked out");
        }

        Ok(OperationResult {
            message: result_message,
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn delete_branch(&self, request: &DeleteBranchRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let branch_name = request.branch_name.trim();

        if branch_name.is_empty() {
            return Err(GitError::InvalidInput(
                "Branch name cannot be empty".to_string(),
            ));
        }

        Self::ensure_no_active_branch_operation(&repo_path, "delete a branch")?;

        let flag = if request.force.unwrap_or(false) {
            "-D"
        } else {
            "-d"
        };
        Self::run_git(&["branch", flag, branch_name], Some(&repo_path))?;

        Ok(OperationResult {
            message: format!("Deleted branch '{branch_name}'"),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn rename_branch(&self, request: &RenameBranchRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        Self::ensure_no_active_branch_operation(&repo_path, "rename a branch")?;

        let old_name = request.old_name.trim();
        let new_name = request.new_name.trim();

        if old_name.is_empty() || new_name.is_empty() {
            return Err(GitError::InvalidInput(
                "Branch names cannot be empty".to_string(),
            ));
        }

        if old_name == new_name {
            return Err(GitError::InvalidInput(
                "New branch name must be different from the current name".to_string(),
            ));
        }

        if Self::run_git(
            &[
                "show-ref",
                "--verify",
                "--quiet",
                &format!("refs/heads/{old_name}"),
            ],
            Some(&repo_path),
        )
        .is_err()
        {
            return Err(GitError::InvalidInput(format!(
                "Local branch '{old_name}' does not exist"
            )));
        }

        if Self::run_git(
            &[
                "show-ref",
                "--verify",
                "--quiet",
                &format!("refs/heads/{new_name}"),
            ],
            Some(&repo_path),
        )
        .is_ok()
        {
            return Err(GitError::InvalidInput(format!(
                "A branch named '{new_name}' already exists"
            )));
        }

        Self::ensure_valid_branch_name(&repo_path, new_name)?;

        Self::run_git(&["branch", "-m", old_name, new_name], Some(&repo_path))?;

        Ok(OperationResult {
            message: format!("Renamed branch '{old_name}' to '{new_name}'"),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn delete_tag(&self, request: &DeleteTagRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let tag_name = request.tag_name.trim();

        Self::ensure_valid_tag_name(&repo_path, tag_name)?;

        Self::run_git(&["tag", "-d", tag_name], Some(&repo_path))?;

        Ok(OperationResult {
            message: format!("Deleted tag '{tag_name}'"),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn create_tag(&self, request: &CreateTagRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let tag_name = request.tag_name.trim();

        Self::ensure_valid_tag_name(&repo_path, tag_name)?;

        let message = request
            .message
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty());
        let target = request
            .target
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty());

        if let Some(tgt) = target {
            if tgt.starts_with('-') {
                return Err(GitError::InvalidInput(
                    "Tag target cannot start with '-'".to_string(),
                ));
            }
            if Self::has_control_characters(tgt) {
                return Err(GitError::InvalidInput(
                    "Tag target contains invalid control characters".to_string(),
                ));
            }
        }

        let mut args: Vec<&str> = vec!["tag"];
        if let Some(msg) = message {
            args.extend_from_slice(&["-a", tag_name, "-m", msg]);
        } else {
            args.push(tag_name);
        }
        if let Some(tgt) = target {
            args.push(tgt);
        }

        Self::run_git(&args, Some(&repo_path))?;

        let kind = if message.is_some() {
            "annotated tag"
        } else {
            "tag"
        };
        Ok(OperationResult {
            message: format!("Created {kind} '{tag_name}'"),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn push_tag(&self, request: &PushTagRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let remote = request.remote.trim();
        let tag_name = request.tag_name.trim();

        Self::ensure_valid_remote_name(&repo_path, remote)?;
        Self::ensure_valid_tag_name(&repo_path, tag_name)?;

        Self::run_git(&["push", remote, tag_name], Some(&repo_path))?;

        Ok(OperationResult {
            message: format!("Pushed tag '{tag_name}' to '{remote}'"),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn delete_remote_tag(&self, request: &DeleteRemoteTagRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let remote = request.remote.trim();
        let tag_name = request.tag_name.trim();

        Self::ensure_valid_remote_name(&repo_path, remote)?;
        Self::ensure_valid_tag_name(&repo_path, tag_name)?;

        Self::run_git(&["push", remote, "--delete", tag_name], Some(&repo_path))?;

        Ok(OperationResult {
            message: format!("Deleted tag '{tag_name}' from remote '{remote}'"),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn delete_remote_branch(
        &self,
        request: &DeleteRemoteBranchRequest,
    ) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let remote = request.remote.trim();
        let branch = request.branch.trim();

        if branch.is_empty() {
            return Err(GitError::InvalidInput(
                "Branch name cannot be empty".to_string(),
            ));
        }

        Self::ensure_valid_remote_name(&repo_path, remote)?;

        let refspec = format!(":{branch}");
        match Self::run_git(&["push", remote, &refspec], Some(&repo_path)) {
            Ok(_) => {}
            Err(GitError::CommandFailed { ref stderr, .. })
                if stderr.contains("remote ref does not exist") =>
            {
                return Err(GitError::InvalidInput(format!(
                    "Branch '{branch}' no longer exists on remote '{remote}'. Try fetching to refresh the branch list."
                )));
            }
            Err(e) => return Err(e),
        }

        Ok(OperationResult {
            message: format!("Deleted remote branch '{remote}/{branch}'"),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn add_remote(&self, request: &AddRemoteRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let name = request.name.trim();
        let url = request.url.trim();
        if url.is_empty() {
            return Err(GitError::InvalidInput(
                "Remote name and URL cannot be empty".to_string(),
            ));
        }
        Self::ensure_valid_remote_name(&repo_path, name)?;
        Self::validate_remote_url(url)?;
        Self::run_git(&["remote", "add", name, url], Some(&repo_path))?;
        Ok(OperationResult {
            message: format!("Added remote '{name}' ({url})"),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn remove_remote(&self, request: &RemoveRemoteRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let name = request.name.trim();
        Self::ensure_valid_remote_name(&repo_path, name)?;
        Self::run_git(&["remote", "remove", name], Some(&repo_path))?;
        Ok(OperationResult {
            message: format!("Removed remote '{name}'"),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn rename_remote(&self, request: &RenameRemoteRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let old_name = request.old_name.trim();
        let new_name = request.new_name.trim();
        Self::ensure_valid_remote_name(&repo_path, old_name)?;
        Self::ensure_valid_remote_name(&repo_path, new_name)?;
        Self::run_git(&["remote", "rename", old_name, new_name], Some(&repo_path))?;
        Ok(OperationResult {
            message: format!("Renamed remote '{old_name}' to '{new_name}'"),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn set_remote_url(&self, request: &SetRemoteUrlRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let name = request.name.trim();
        let url = request.url.trim();
        if url.is_empty() {
            return Err(GitError::InvalidInput(
                "Remote name and URL cannot be empty".to_string(),
            ));
        }
        Self::ensure_valid_remote_name(&repo_path, name)?;
        Self::validate_remote_url(url)?;
        Self::run_git(&["remote", "set-url", name, url], Some(&repo_path))?;
        Ok(OperationResult {
            message: format!("Updated URL for remote '{name}' to '{url}'"),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn prune_remote(&self, request: &PruneRemoteRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let name = request.name.trim();
        Self::ensure_valid_remote_name(&repo_path, name)?;
        let output = Self::run_git(&["remote", "prune", name], Some(&repo_path))?;
        Ok(OperationResult {
            message: format!("Pruned stale tracking branches for '{name}'"),
            output: (!output.is_empty()).then_some(output),
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn merge_branch(&self, request: &MergeRequest) -> GitResult<MergeResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        if Self::is_merge_in_progress(&repo_path) {
            return Err(GitError::InvalidInput(
                "Cannot start merge while another merge is in progress".to_string(),
            ));
        }
        if Self::is_rebase_in_progress(&repo_path) {
            return Err(GitError::InvalidInput(
                "Cannot start merge while a rebase is in progress".to_string(),
            ));
        }
        if Self::is_cherry_pick_in_progress(&repo_path) {
            return Err(GitError::InvalidInput(
                "Cannot start merge while a cherry-pick is in progress".to_string(),
            ));
        }

        let mut args = vec!["merge"];

        if request.no_ff == Some(true) {
            args.push("--no-ff");
        }
        if request.ff_only == Some(true) {
            args.push("--ff-only");
        }
        if let Some(ref msg) = request.message {
            args.push("-m");
            args.push(msg.as_str());
        }

        args.push(&request.branch_name);

        // Allow exit code 1 - git merge exits 1 on conflicts
        let result = Self::run_git_allow_exit_codes(&args, Some(&repo_path), &[1]);

        match result {
            Ok(output) => {
                let merge_head_path = repo_path.join(".git/MERGE_HEAD");
                let has_conflicts = merge_head_path.exists();

                let conflicted_files = if has_conflicts {
                    Self::get_conflicted_files(&repo_path)
                } else {
                    vec![]
                };

                Ok(MergeResult {
                    message: if has_conflicts {
                        format!(
                            "Merge conflicts in {} file(s) - resolve and commit",
                            conflicted_files.len()
                        )
                    } else {
                        format!("Merged '{}' into current branch", request.branch_name)
                    },
                    output: Some(output),
                    repo_path: Some(Self::path_to_string(&repo_path)),
                    backend_used: "git-cli".to_string(),
                    interpreted_error: None,
                    success: !has_conflicts,
                    has_conflicts,
                    conflicted_files,
                })
            }
            Err(e) => Err(e),
        }
    }

    fn merge_abort(&self, request: &RepoRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;

        if !Self::is_merge_in_progress(&repo_path) {
            return Err(GitError::InvalidInput(
                "No merge in progress to abort".to_string(),
            ));
        }

        let output = Self::run_git(&["merge", "--abort"], Some(&repo_path))?;

        Ok(OperationResult {
            message: "Merge aborted".to_string(),
            output: if output.is_empty() {
                None
            } else {
                Some(output)
            },
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn rebase_start(&self, request: &RebaseRequest) -> GitResult<RebaseResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        Self::ensure_no_active_branch_operation(&repo_path, "start a rebase")?;

        let onto = request.onto.trim();

        if onto.is_empty() {
            return Err(GitError::InvalidInput(
                "Rebase target cannot be empty".to_string(),
            ));
        }

        let output = Self::run_git_allow_exit_codes(&["rebase", onto], Some(&repo_path), &[1])?;
        let rebase_in_progress = Self::is_rebase_in_progress(&repo_path);
        let conflicted_files = if rebase_in_progress {
            Self::get_conflicted_files(&repo_path)
        } else {
            vec![]
        };
        let has_conflicts = !conflicted_files.is_empty();

        Ok(RebaseResult {
            message: if has_conflicts {
                format!(
                    "Rebase conflicts in {} file(s) - resolve and continue",
                    conflicted_files.len()
                )
            } else {
                format!("Rebased current branch onto '{onto}'")
            },
            output: (!output.is_empty()).then_some(output),
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
            success: !has_conflicts,
            has_conflicts,
            conflicted_files,
            rebase_in_progress,
        })
    }

    fn rebase_continue(&self, request: &RepoRequest) -> GitResult<RebaseResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        if !Self::is_rebase_in_progress(&repo_path) {
            return Err(GitError::InvalidInput(
                "No rebase in progress to continue".to_string(),
            ));
        }

        let output = Self::run_git_with_overrides_allow_exit_codes(
            &["-c".to_string(), "core.editor=true".to_string()],
            &["rebase", "--continue"],
            Some(&repo_path),
            &[1],
        )?;
        let rebase_in_progress = Self::is_rebase_in_progress(&repo_path);
        let conflicted_files = if rebase_in_progress {
            Self::get_conflicted_files(&repo_path)
        } else {
            vec![]
        };
        let has_conflicts = !conflicted_files.is_empty();

        Ok(RebaseResult {
            message: if has_conflicts {
                format!(
                    "Rebase conflicts in {} file(s) - resolve and continue",
                    conflicted_files.len()
                )
            } else if rebase_in_progress {
                "Rebase continued".to_string()
            } else {
                "Rebase complete".to_string()
            },
            output: (!output.is_empty()).then_some(output),
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
            success: !has_conflicts,
            has_conflicts,
            conflicted_files,
            rebase_in_progress,
        })
    }

    fn rebase_abort(&self, request: &RepoRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        if !Self::is_rebase_in_progress(&repo_path) {
            return Err(GitError::InvalidInput(
                "No rebase in progress to abort".to_string(),
            ));
        }

        let output = Self::run_git(&["rebase", "--abort"], Some(&repo_path))?;
        Ok(OperationResult {
            message: "Rebase aborted".to_string(),
            output: (!output.is_empty()).then_some(output),
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn cherry_pick_start(&self, request: &CherryPickRequest) -> GitResult<CherryPickResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        Self::ensure_no_active_branch_operation(&repo_path, "start a cherry-pick")?;

        let commit_hash = request.commit_hash.trim();

        if commit_hash.is_empty() {
            return Err(GitError::InvalidInput(
                "Cherry-pick commit hash cannot be empty".to_string(),
            ));
        }

        let output =
            Self::run_git_allow_exit_codes(&["cherry-pick", commit_hash], Some(&repo_path), &[1])?;
        let cherry_pick_in_progress = Self::is_cherry_pick_in_progress(&repo_path);
        let conflicted_files = if cherry_pick_in_progress {
            Self::get_conflicted_files(&repo_path)
        } else {
            vec![]
        };
        let has_conflicts = !conflicted_files.is_empty();

        Ok(CherryPickResult {
            message: if has_conflicts {
                format!(
                    "Cherry-pick conflicts in {} file(s) - resolve and continue",
                    conflicted_files.len()
                )
            } else {
                format!("Cherry-picked '{commit_hash}' onto current branch")
            },
            output: (!output.is_empty()).then_some(output),
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
            success: !has_conflicts,
            has_conflicts,
            conflicted_files,
        })
    }

    fn cherry_pick_continue(&self, request: &RepoRequest) -> GitResult<CherryPickResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        if !Self::is_cherry_pick_in_progress(&repo_path) {
            return Err(GitError::InvalidInput(
                "No cherry-pick in progress to continue".to_string(),
            ));
        }

        let output = Self::run_git_with_overrides_allow_exit_codes(
            &["-c".to_string(), "core.editor=true".to_string()],
            &["cherry-pick", "--continue"],
            Some(&repo_path),
            &[1],
        )?;
        let cherry_pick_in_progress = Self::is_cherry_pick_in_progress(&repo_path);
        let conflicted_files = if cherry_pick_in_progress {
            Self::get_conflicted_files(&repo_path)
        } else {
            vec![]
        };
        let has_conflicts = !conflicted_files.is_empty();

        Ok(CherryPickResult {
            message: if has_conflicts {
                format!(
                    "Cherry-pick conflicts in {} file(s) - resolve and continue",
                    conflicted_files.len()
                )
            } else if cherry_pick_in_progress {
                "Cherry-pick continued".to_string()
            } else {
                "Cherry-pick complete".to_string()
            },
            output: (!output.is_empty()).then_some(output),
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
            success: !has_conflicts,
            has_conflicts,
            conflicted_files,
        })
    }

    fn cherry_pick_abort(&self, request: &RepoRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        if !Self::is_cherry_pick_in_progress(&repo_path) {
            return Err(GitError::InvalidInput(
                "No cherry-pick in progress to abort".to_string(),
            ));
        }

        let output = Self::run_git(&["cherry-pick", "--abort"], Some(&repo_path))?;
        Ok(OperationResult {
            message: "Cherry-pick aborted".to_string(),
            output: (!output.is_empty()).then_some(output),
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn revert_commit_start(&self, request: &RevertCommitRequest) -> GitResult<CherryPickResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        Self::ensure_no_active_branch_operation(&repo_path, "start a revert")?;

        let commit_hash = request.commit_hash.trim();
        if commit_hash.is_empty() {
            return Err(GitError::InvalidInput(
                "Revert commit hash cannot be empty".to_string(),
            ));
        }

        let output = Self::run_git_allow_exit_codes(
            &["revert", "--no-edit", commit_hash],
            Some(&repo_path),
            &[1],
        )?;
        let revert_in_progress = Self::is_revert_in_progress(&repo_path);
        let conflicted_files = if revert_in_progress {
            Self::get_conflicted_files(&repo_path)
        } else {
            vec![]
        };
        let has_conflicts = !conflicted_files.is_empty();

        Ok(CherryPickResult {
            message: if has_conflicts {
                format!(
                    "Revert conflicts in {} file(s) - resolve and continue",
                    conflicted_files.len()
                )
            } else {
                format!("Reverted '{commit_hash}'")
            },
            output: (!output.is_empty()).then_some(output),
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
            success: !has_conflicts,
            has_conflicts,
            conflicted_files,
        })
    }

    fn revert_continue(&self, request: &RepoRequest) -> GitResult<CherryPickResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        if !Self::is_revert_in_progress(&repo_path) {
            return Err(GitError::InvalidInput(
                "No revert in progress to continue".to_string(),
            ));
        }

        let output = Self::run_git_with_overrides_allow_exit_codes(
            &["-c".to_string(), "core.editor=true".to_string()],
            &["revert", "--continue"],
            Some(&repo_path),
            &[1],
        )?;
        let revert_in_progress = Self::is_revert_in_progress(&repo_path);
        let conflicted_files = if revert_in_progress {
            Self::get_conflicted_files(&repo_path)
        } else {
            vec![]
        };
        let has_conflicts = !conflicted_files.is_empty();

        Ok(CherryPickResult {
            message: if has_conflicts {
                format!(
                    "Revert conflicts in {} file(s) - resolve and continue",
                    conflicted_files.len()
                )
            } else if revert_in_progress {
                "Revert continued".to_string()
            } else {
                "Revert complete".to_string()
            },
            output: (!output.is_empty()).then_some(output),
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
            success: !has_conflicts,
            has_conflicts,
            conflicted_files,
        })
    }

    fn revert_abort(&self, request: &RepoRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        if !Self::is_revert_in_progress(&repo_path) {
            return Err(GitError::InvalidInput(
                "No revert in progress to abort".to_string(),
            ));
        }

        let output = Self::run_git(&["revert", "--abort"], Some(&repo_path))?;
        Ok(OperationResult {
            message: "Revert aborted".to_string(),
            output: (!output.is_empty()).then_some(output),
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn reset(&self, request: &ResetRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        if request.target.trim().is_empty() {
            return Err(GitError::InvalidInput(
                "Reset target is required".to_string(),
            ));
        }
        let mode_flag = match request.mode {
            ResetMode::Soft => "--soft",
            ResetMode::Mixed => "--mixed",
            ResetMode::Hard => "--hard",
        };
        Self::run_git(
            &["reset", mode_flag, request.target.trim()],
            Some(&repo_path),
        )?;
        let mode_label = match request.mode {
            ResetMode::Soft => "soft",
            ResetMode::Mixed => "mixed",
            ResetMode::Hard => "hard",
        };
        Ok(OperationResult {
            message: format!("Reset ({mode_label}) to {}", request.target.trim()),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn conflict_accept_theirs(&self, request: &FileRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let file_path = request.file_path.trim();
        if file_path.is_empty() {
            return Err(GitError::InvalidInput("File path is required".to_string()));
        }

        Self::run_git(&["checkout", "--theirs", "--", file_path], Some(&repo_path))?;
        Self::run_git(&["add", "--", file_path], Some(&repo_path))?;

        Ok(OperationResult {
            message: format!("Accepted theirs for {file_path}"),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn conflict_accept_ours(&self, request: &FileRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let file_path = request.file_path.trim();
        if file_path.is_empty() {
            return Err(GitError::InvalidInput("File path is required".to_string()));
        }

        Self::run_git(&["checkout", "--ours", "--", file_path], Some(&repo_path))?;
        Self::run_git(&["add", "--", file_path], Some(&repo_path))?;

        Ok(OperationResult {
            message: format!("Accepted ours for {file_path}"),
            output: None,
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }

    fn open_merge_tool(&self, request: &FileRequest) -> GitResult<OperationResult> {
        let repo_path = Self::normalise_repo_path(&request.repo_path)?;
        let file_path = request.file_path.trim();
        if file_path.is_empty() {
            return Err(GitError::InvalidInput("File path is required".to_string()));
        }

        let tool_name = Self::require_configured_merge_tool(&repo_path)?;
        Self::ensure_windows_diff_tool_available(&repo_path, &tool_name)?;

        // All tools go through git mergetool.
        // -c mergetool.keepBackup=false suppresses the .orig backup file.
        let mut overrides = Self::mergetool_cmd_overrides(&tool_name);
        overrides.extend(Self::difftool_path_overrides(&repo_path, &tool_name));
        overrides.extend(["-c".to_string(), "mergetool.keepBackup=false".to_string()]);
        let args = [
            "mergetool",
            "--tool",
            &tool_name,
            "--no-prompt",
            "--",
            file_path,
        ];
        let output = Self::map_bundled_git_external_tool_error(
            Self::run_git_with_overrides_allow_exit_codes(
                &overrides,
                &args,
                Some(&repo_path),
                &[],
            ),
            &tool_name,
        )?;

        Ok(OperationResult {
            message: format!("Opened merge tool for {file_path}"),
            output: if output.is_empty() {
                None
            } else {
                Some(output)
            },
            repo_path: Some(Self::path_to_string(&repo_path)),
            backend_used: "git-cli".to_string(),
            interpreted_error: None,
        })
    }
}

impl CliGitHandler {
    fn mime_token_to_label(token: &str) -> Option<String> {
        let mut cleaned = token.trim().to_ascii_lowercase();
        if cleaned.is_empty() {
            return None;
        }

        while let Some(rest) = cleaned
            .strip_prefix("x-")
            .or_else(|| cleaned.strip_prefix("vnd."))
        {
            cleaned = rest.to_string();
        }

        let words: Vec<String> = cleaned
            .split(['-', '_', '.', '+'])
            .filter(|part| !part.is_empty())
            .map(|part| {
                let mut chars = part.chars();
                match chars.next() {
                    Some(first) => {
                        let mut word = String::new();
                        word.extend(first.to_uppercase());
                        word.push_str(chars.as_str());
                        word
                    }
                    None => String::new(),
                }
            })
            .filter(|part| !part.is_empty())
            .collect();

        if words.is_empty() {
            None
        } else {
            Some(words.join(" "))
        }
    }

    fn file_type_label_from_mime(mime: &str) -> Option<String> {
        let essence = mime.split(';').next()?.trim().to_ascii_lowercase();
        let (top_level, subtype) = essence.split_once('/')?;

        if top_level == "text" {
            if subtype == "plain" {
                return Some("Text".to_string());
            }

            let preferred = subtype
                .rsplit_once('+')
                .map(|(_, suffix)| suffix)
                .unwrap_or(subtype);

            return Self::mime_token_to_label(preferred)
                .or_else(|| Self::mime_token_to_label(subtype))
                .or_else(|| Some("Text".to_string()));
        }

        let preferred = subtype
            .rsplit_once('+')
            .map(|(_, suffix)| suffix)
            .unwrap_or(subtype);

        Self::mime_token_to_label(preferred)
            .or_else(|| Self::mime_token_to_label(subtype))
            .or_else(|| Self::mime_token_to_label(top_level))
    }

    fn read_file_bytes_for_detection(
        repo_path: &Path,
        file_path: &str,
        staged: bool,
    ) -> Option<Vec<u8>> {
        if !staged {
            let full_path = repo_path.join(file_path);
            if let Ok(bytes) = fs::read(full_path) {
                return Some(bytes);
            }
        }

        let index_ref = format!(":{file_path}");
        Self::run_git_bytes(&["show", &index_ref], Some(repo_path)).ok()
    }

    fn detect_file_type_label(repo_path: &Path, file_path: &str, staged: bool) -> Option<String> {
        if let Some(bytes) = Self::read_file_bytes_for_detection(repo_path, file_path, staged) {
            let is_utf8_text = std::str::from_utf8(&bytes).is_ok();

            if is_utf8_text {
                if let Some(mime) = Self::preferred_mime_from_path(file_path) {
                    if mime.starts_with("text/") {
                        if let Some(label) = Self::file_type_label_from_mime(&mime) {
                            return Some(label);
                        }
                    }
                }

                if let Some(label) = Self::generic_label_from_path_extension(file_path) {
                    return Some(label);
                }

                return Some("Text".to_string());
            }

            if let Some(kind) = infer::get(&bytes) {
                if let Some(label) = Self::file_type_label_from_mime(kind.mime_type()) {
                    return Some(label);
                }
            }

            if let Some(mime) = Self::preferred_mime_from_path(file_path) {
                if let Some(label) = Self::file_type_label_from_mime(&mime) {
                    return Some(label);
                }
            }
        }

        if let Some(mime) = Self::preferred_mime_from_path(file_path) {
            return Self::file_type_label_from_mime(&mime);
        }

        if let Some(label) = Self::generic_label_from_path_extension(file_path) {
            return Some(label);
        }

        Some("Text".to_string())
    }

    fn parse_line_ending_token(token: &str) -> Option<LineEndingStyle> {
        match token {
            "lf" => Some(LineEndingStyle::Lf),
            "crlf" => Some(LineEndingStyle::Crlf),
            "mixed" => Some(LineEndingStyle::Mixed),
            _ => None,
        }
    }

    fn detect_line_ending_from_ls_files(
        repo_path: &Path,
        file_path: &str,
        staged: bool,
    ) -> Option<LineEndingStyle> {
        let output =
            Self::run_git(&["ls-files", "--eol", "--", file_path], Some(repo_path)).ok()?;
        let first_line = output.lines().find(|line| !line.trim().is_empty())?;

        let prefix = if staged { "i/" } else { "w/" };
        let token = first_line
            .split_whitespace()
            .find_map(|part| part.strip_prefix(prefix))?;

        Self::parse_line_ending_token(token)
    }

    fn detect_line_ending_from_bytes(bytes: &[u8]) -> Option<LineEndingStyle> {
        if bytes.is_empty() || bytes.contains(&0) {
            return None;
        }

        let mut lf_count = 0usize;
        let mut crlf_count = 0usize;

        let mut idx = 0usize;
        while idx < bytes.len() {
            if bytes[idx] == b'\n' {
                if idx > 0 && bytes[idx - 1] == b'\r' {
                    crlf_count += 1;
                } else {
                    lf_count += 1;
                }
            }
            idx += 1;
        }

        match (crlf_count > 0, lf_count > 0) {
            (true, false) => Some(LineEndingStyle::Crlf),
            (false, true) => Some(LineEndingStyle::Lf),
            (true, true) => Some(LineEndingStyle::Mixed),
            (false, false) => None,
        }
    }

    fn detect_line_ending_from_file(repo_path: &Path, file_path: &str) -> Option<LineEndingStyle> {
        let full_path = repo_path.join(file_path);
        let bytes = fs::read(full_path).ok()?;
        Self::detect_line_ending_from_bytes(&bytes)
    }

    fn detect_line_ending(repo_path: &Path, file_path: &str, staged: bool) -> LineEndingStyle {
        Self::detect_line_ending_from_ls_files(repo_path, file_path, staged)
            .or_else(|| {
                if staged {
                    None
                } else {
                    Self::detect_line_ending_from_file(repo_path, file_path)
                }
            })
            .unwrap_or(LineEndingStyle::Unknown)
    }

    fn is_untracked_file(repo_path: &Path, file_path: &str) -> bool {
        let output = match Self::run_git_without_optional_locks(
            &[
                "-c",
                "core.quotepath=false",
                "status",
                "--porcelain=v1",
                "--",
                file_path,
            ],
            Some(repo_path),
        ) {
            Ok(value) => value,
            Err(_) => return false,
        };

        output.lines().any(|line| {
            line.strip_prefix("?? ")
                .map(|path| path.trim() == file_path)
                .unwrap_or(false)
        })
    }

    fn is_added_in_index(repo_path: &Path, file_path: &str) -> bool {
        let output = match Self::run_git(
            &[
                "-c",
                "core.quotepath=false",
                "diff",
                "--cached",
                "--name-status",
                "--no-renames",
                "--",
                file_path,
            ],
            Some(repo_path),
        ) {
            Ok(value) => value,
            Err(_) => return false,
        };

        output.lines().any(|line| {
            let mut parts = line.splitn(2, '\t');
            let status = parts.next().unwrap_or_default().trim();
            let path = parts.next().unwrap_or_default().trim();
            status.starts_with('A') && path == file_path
        })
    }

    fn split_content_lines_for_display<'a>(
        content: &'a str,
        line_ending: LineEndingStyle,
    ) -> Vec<&'a str> {
        if matches!(line_ending, LineEndingStyle::Crlf) && content.contains("\r\n") {
            content.split_terminator("\r\n").collect()
        } else {
            content.lines().collect()
        }
    }

    /// Build a FileDiff from raw file content where every line is an addition.
    /// Used for newly staged files (no prior version in the index or working tree).
    fn synthetic_new_file_diff(
        file_path: &str,
        content: &str,
        line_ending: LineEndingStyle,
        detected_file_type: Option<String>,
    ) -> FileDiff {
        let lines = Self::split_content_lines_for_display(content, line_ending);
        let line_count = lines.len();

        let diff_lines: Vec<DiffLine> = lines
            .into_iter()
            .enumerate()
            .map(|(i, text)| DiffLine {
                kind: DiffLineKind::Add,
                content: text.to_string(),
                old_line_no: None,
                new_line_no: Some((i + 1) as u32),
            })
            .collect();

        let header = format!("@@ -0,0 +1,{} @@", line_count);
        let hunk = DiffHunk {
            header,
            lines: diff_lines,
        };

        FileDiff {
            file_path: file_path.to_string(),
            hunks: vec![hunk],
            is_binary: false,
            line_ending,
            detected_file_type,
        }
    }

    fn parse_repo_status(output: &str) -> RepoStatus {
        let mut changed_files = Vec::new();
        let mut staged_files = Vec::new();
        let mut unversioned_files = Vec::new();

        for line in output.lines().filter(|line| !line.trim().is_empty()) {
            let Some((x, y, path)) = Self::parse_status_line(line) else {
                continue;
            };

            if x == '?' && y == '?' {
                unversioned_files.push(path);
                continue;
            }

            // Conflict files (U in either column) are handled separately
            if x == 'U' || y == 'U' || (x == 'A' && y == 'A') || (x == 'D' && y == 'D') {
                continue;
            }

            let status = format!("{x}{y}");
            if x != ' ' && x != '?' {
                staged_files.push(FileStatusItem {
                    path: path.clone(),
                    status: status.clone(),
                    additions: None,
                    deletions: None,
                    kind: FileEntryKind::File,
                });
            }

            if y != ' ' && y != '?' {
                changed_files.push(FileStatusItem {
                    path,
                    status,
                    additions: None,
                    deletions: None,
                    kind: FileEntryKind::File,
                });
            }
        }

        RepoStatus {
            changed_files,
            staged_files,
            unversioned_items: unversioned_files
                .iter()
                .map(|path| UnversionedItem {
                    path: path.clone(),
                    kind: UnversionedItemKind::File,
                })
                .collect(),
            unversioned_files,
            submodules: vec![],
            current_branch: None,
            detached_head: false,
            shallow: false,
            merge_in_progress: false,
            merge_head_branch: None,
            conflicted_files: vec![],
            merge_message: None,
            rebase_in_progress: false,
            rebase_onto: None,
            cherry_pick_in_progress: false,
            cherry_pick_head: None,
            revert_in_progress: false,
            revert_head: None,
        }
    }

    fn parse_conflicted_files(porcelain_output: &str) -> Vec<ConflictFileItem> {
        let mut conflicts = Vec::new();
        for line in porcelain_output.lines() {
            let Some((x, y, path)) = Self::parse_status_line(line) else {
                continue;
            };

            let conflict_type = match (x, y) {
                ('U', 'U') => "both_modified",
                ('A', 'A') => "both_added",
                ('D', 'D') => "both_deleted",
                ('A', 'U') => "added_by_us",
                ('U', 'A') => "added_by_them",
                ('D', 'U') => "deleted_by_us",
                ('U', 'D') => "deleted_by_them",
                _ => continue,
            };

            conflicts.push(ConflictFileItem {
                path,
                conflict_type: conflict_type.to_string(),
            });
        }
        conflicts
    }

    fn get_conflicted_files(repo_path: &Path) -> Vec<String> {
        Self::run_git_without_optional_locks(
            &["diff", "--name-only", "--diff-filter=U"],
            Some(repo_path),
        )
        .unwrap_or_default()
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| l.trim().to_string())
            .collect()
    }

    fn parse_merge_subject_branch(first_line: &str, prefix: &str) -> Option<String> {
        first_line
            .strip_prefix(prefix)
            .and_then(|rest| rest.split('\'').next())
            .map(str::trim)
            .filter(|branch| !branch.is_empty())
            .map(|branch| branch.to_string())
    }

    fn detect_merge_branch(repo_path: &Path) -> Option<String> {
        let merge_msg_path = repo_path.join(".git/MERGE_MSG");
        if let Ok(msg) = std::fs::read_to_string(&merge_msg_path) {
            if let Some(first_line) = msg.lines().next() {
                if let Some(branch) = Self::parse_merge_subject_branch(first_line, "Merge branch '")
                {
                    return Some(branch);
                }
                if let Some(branch) =
                    Self::parse_merge_subject_branch(first_line, "Merge remote-tracking branch '")
                {
                    return Some(branch);
                }
            }
        }

        // Fallback: resolve MERGE_HEAD to a short hash
        Self::run_git(&["rev-parse", "--short=7", "MERGE_HEAD"], Some(repo_path))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    fn is_merge_in_progress(repo_path: &Path) -> bool {
        resolve_git_dir(repo_path).is_some_and(|dir| dir.join("MERGE_HEAD").exists())
    }

    fn is_rebase_in_progress(repo_path: &Path) -> bool {
        resolve_git_dir(repo_path).is_some_and(|dir| {
            dir.join("rebase-merge").exists() || dir.join("rebase-apply").exists()
        })
    }

    fn detect_rebase_onto(repo_path: &Path) -> Option<String> {
        let onto = [".git/rebase-merge/onto", ".git/rebase-apply/onto"]
            .iter()
            .find_map(|relative| {
                std::fs::read_to_string(repo_path.join(relative))
                    .ok()
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty())
            })?;

        Self::run_git(&["rev-parse", "--short=7", onto.as_str()], Some(repo_path))
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .or(Some(onto))
    }

    fn is_cherry_pick_in_progress(repo_path: &Path) -> bool {
        resolve_git_dir(repo_path).is_some_and(|dir| dir.join("CHERRY_PICK_HEAD").exists())
    }

    fn detect_cherry_pick_head(repo_path: &Path) -> Option<String> {
        let head = std::fs::read_to_string(repo_path.join(".git/CHERRY_PICK_HEAD"))
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())?;

        Self::run_git(&["rev-parse", "--short=7", head.as_str()], Some(repo_path))
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .or(Some(head))
    }

    fn is_revert_in_progress(repo_path: &Path) -> bool {
        resolve_git_dir(repo_path).is_some_and(|dir| dir.join("REVERT_HEAD").exists())
    }

    fn detect_revert_head(repo_path: &Path) -> Option<String> {
        let head = std::fs::read_to_string(repo_path.join(".git/REVERT_HEAD"))
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())?;

        Self::run_git(&["rev-parse", "--short=7", head.as_str()], Some(repo_path))
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .or(Some(head))
    }

    fn detect_current_branch(repo_path: &Path) -> Option<String> {
        let branch_name = Self::run_git(&["branch", "--show-current"], Some(repo_path)).ok()?;
        let trimmed_branch_name = branch_name.trim();
        if !trimmed_branch_name.is_empty() {
            return Some(trimmed_branch_name.to_string());
        }

        let detached_head =
            Self::run_git(&["rev-parse", "--short=7", "HEAD"], Some(repo_path)).ok()?;
        let trimmed_detached_head = detached_head.trim();
        if trimmed_detached_head.is_empty() {
            None
        } else {
            Some(format!("detached@{trimmed_detached_head}"))
        }
    }

    fn parse_status_line(line: &str) -> Option<(char, char, String)> {
        if line.len() < 4 {
            return None;
        }

        let mut chars = line.chars();
        let x = chars.next()?;
        let y = chars.next()?;
        let path_part = line.get(3..)?.trim();
        let path = Self::extract_status_path(path_part);

        if path.is_empty() {
            return None;
        }

        Some((x, y, path))
    }

    fn extract_status_path(path_part: &str) -> String {
        let trimmed = path_part.trim();
        if let Some((_, renamed_to)) = trimmed.rsplit_once(" -> ") {
            renamed_to.trim().to_string()
        } else {
            trimmed.to_string()
        }
    }

    pub fn resolve_clone_destination(repo_url: &str, destination: &str) -> GitResult<PathBuf> {
        let repo_url = repo_url.trim();
        let destination = destination.trim();

        Self::validate_clone_repo_url(repo_url)?;

        if destination.is_empty() {
            return Err(GitError::InvalidInput(
                "Destination path cannot be empty".to_string(),
            ));
        }

        let destination_path = PathBuf::from(destination);

        if !destination_path.exists() {
            return Ok(destination_path);
        }

        if !destination_path.is_dir() {
            return Err(GitError::InvalidInput(format!(
                "Destination must be a directory path: {}",
                destination_path.display()
            )));
        }

        let mut entries = fs::read_dir(&destination_path)?;
        if entries.next().is_none() {
            return Ok(destination_path);
        }

        let repo_name = Self::repo_name_from_url(repo_url).ok_or_else(|| {
            GitError::InvalidInput("Could not derive repository name from URL".to_string())
        })?;
        let final_path = destination_path.join(repo_name);

        if final_path.exists() {
            return Err(GitError::InvalidInput(format!(
                "Target path already exists: {}",
                final_path.display()
            )));
        }

        Ok(final_path)
    }

    fn repo_name_from_url(repo_url: &str) -> Option<String> {
        let trimmed = repo_url.trim().trim_end_matches('/');
        let last_segment = trimmed.rsplit(['/', '\\', ':']).next()?;
        let normalised = last_segment.trim_end_matches(".git").trim();

        if normalised.is_empty() {
            None
        } else {
            Some(normalised.to_string())
        }
    }

    fn parse_numstat(output: &str) -> HashMap<&str, (u32, u32)> {
        let mut stats = HashMap::new();
        for line in output.lines().filter(|l| !l.trim().is_empty()) {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() < 3 {
                continue;
            }
            // Binary files show "-" for additions/deletions
            let additions = parts[0].parse::<u32>().unwrap_or(0);
            let deletions = parts[1].parse::<u32>().unwrap_or(0);
            let path = parts[2].trim();
            stats.insert(path, (additions, deletions));
        }
        stats
    }

    fn parse_numstat_totals(output: &str) -> (u32, u32) {
        let mut additions = 0u32;
        let mut deletions = 0u32;

        for line in output.lines().filter(|line| !line.trim().is_empty()) {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() < 3 {
                continue;
            }
            additions = additions.saturating_add(parts[0].parse::<u32>().unwrap_or(0));
            deletions = deletions.saturating_add(parts[1].parse::<u32>().unwrap_or(0));
        }

        (additions, deletions)
    }

    fn get_ahead_behind(repo_path: &Path, branch: &str, upstream: &str) -> (u32, u32) {
        let range = format!("{branch}...{upstream}");
        let output = Self::run_git(
            &["rev-list", "--left-right", "--count", &range],
            Some(repo_path),
        );

        match output {
            Ok(stdout) => {
                let parts: Vec<&str> = stdout.split_whitespace().collect();
                if parts.len() == 2 {
                    let ahead = parts[0].parse::<u32>().unwrap_or(0);
                    let behind = parts[1].parse::<u32>().unwrap_or(0);
                    (ahead, behind)
                } else {
                    (0, 0)
                }
            }
            Err(_) => (0, 0),
        }
    }

    fn parse_diff_hunks(diff_output: &str) -> Vec<DiffHunk> {
        let mut hunks = Vec::new();
        let mut current_hunk: Option<DiffHunk> = None;
        let mut old_line: u32 = 0;
        let mut new_line: u32 = 0;

        for line in diff_output.lines() {
            if line.starts_with("@@") {
                // Save previous hunk if exists
                if let Some(hunk) = current_hunk.take() {
                    hunks.push(hunk);
                }

                // Parse hunk header: @@ -X,Y +A,B @@
                let (parsed_old, parsed_new) = Self::parse_hunk_header(line);
                old_line = parsed_old;
                new_line = parsed_new;

                current_hunk = Some(DiffHunk {
                    header: line.to_string(),
                    lines: Vec::new(),
                });
            } else if let Some(ref mut hunk) = current_hunk {
                if let Some(stripped) = line.strip_prefix('+') {
                    hunk.lines.push(DiffLine {
                        kind: DiffLineKind::Add,
                        content: stripped.to_string(),
                        old_line_no: None,
                        new_line_no: Some(new_line),
                    });
                    new_line += 1;
                } else if let Some(stripped) = line.strip_prefix('-') {
                    hunk.lines.push(DiffLine {
                        kind: DiffLineKind::Remove,
                        content: stripped.to_string(),
                        old_line_no: Some(old_line),
                        new_line_no: None,
                    });
                    old_line += 1;
                } else if line.starts_with(' ') || line.is_empty() {
                    let content = if line.is_empty() {
                        String::new()
                    } else {
                        line[1..].to_string()
                    };
                    hunk.lines.push(DiffLine {
                        kind: DiffLineKind::Context,
                        content,
                        old_line_no: Some(old_line),
                        new_line_no: Some(new_line),
                    });
                    old_line += 1;
                    new_line += 1;
                }
                // Skip lines like "\ No newline at end of file"
            }
        }

        // Don't forget the last hunk
        if let Some(hunk) = current_hunk {
            hunks.push(hunk);
        }

        hunks
    }

    fn parse_hunk_header(header: &str) -> (u32, u32) {
        // Parse @@ -X,Y +A,B @@ format
        let mut old_start: u32 = 1;
        let mut new_start: u32 = 1;

        if let Some(at_content) = header.strip_prefix("@@") {
            let at_content = if let Some(pos) = at_content[1..].find("@@") {
                &at_content[1..pos + 1]
            } else {
                at_content
            };

            for part in at_content.split_whitespace() {
                if let Some(old_part) = part.strip_prefix('-') {
                    if let Some((start, _)) = old_part.split_once(',') {
                        old_start = start.parse().unwrap_or(1);
                    } else {
                        old_start = old_part.parse().unwrap_or(1);
                    }
                } else if let Some(new_part) = part.strip_prefix('+') {
                    if let Some((start, _)) = new_part.split_once(',') {
                        new_start = start.parse().unwrap_or(1);
                    } else {
                        new_start = new_part.parse().unwrap_or(1);
                    }
                }
            }
        }

        (old_start, new_start)
    }

    fn extract_diff_header(diff_output: &str) -> String {
        let mut header_lines = Vec::new();
        for line in diff_output.lines() {
            if line.starts_with("@@") {
                break;
            }
            header_lines.push(line);
        }
        header_lines.join("\n")
    }

    fn extract_raw_hunks(diff_output: &str) -> Vec<String> {
        let mut hunks = Vec::new();
        let mut current_hunk_lines: Vec<&str> = Vec::new();
        let mut in_hunk = false;

        for line in diff_output.lines() {
            if line.starts_with("@@") {
                if in_hunk && !current_hunk_lines.is_empty() {
                    hunks.push(current_hunk_lines.join("\n"));
                    current_hunk_lines.clear();
                }
                in_hunk = true;
                current_hunk_lines.push(line);
            } else if in_hunk {
                current_hunk_lines.push(line);
            }
        }

        if !current_hunk_lines.is_empty() {
            hunks.push(current_hunk_lines.join("\n"));
        }

        hunks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo_with_stale_index_entry() -> (tempfile::TempDir, PathBuf, Vec<u8>) {
        let repo = tempfile::TempDir::new().expect("create temporary repository");
        let run_git = |args: &[&str]| {
            let status = Command::new("git")
                .args(args)
                .current_dir(repo.path())
                .status()
                .expect("run git");
            assert!(status.success(), "git {args:?} failed");
        };
        run_git(&["init", "-b", "main"]);
        run_git(&["config", "user.email", "test@gitmun.test"]);
        run_git(&["config", "user.name", "Gitmun Test"]);
        run_git(&["config", "commit.gpgsign", "false"]);
        fs::write(repo.path().join("inspection-record.txt"), "stable").expect("write tracked file");
        run_git(&["add", "inspection-record.txt"]);
        run_git(&["commit", "-m", "initial"]);

        let index_path = repo.path().join(".git/index");
        let index_before = fs::read(&index_path).expect("read index");
        let tracked_file = fs::OpenOptions::new()
            .write(true)
            .open(repo.path().join("inspection-record.txt"))
            .expect("open tracked file");
        tracked_file
            .set_times(
                fs::FileTimes::new().set_modified(UNIX_EPOCH + std::time::Duration::from_secs(1)),
            )
            .expect("set tracked file timestamp");
        (repo, index_path, index_before)
    }

    #[test]
    fn hunk_header_standard() {
        assert_eq!(
            CliGitHandler::parse_hunk_header("@@ -10,6 +10,7 @@"),
            (10, 10)
        );
    }

    #[test]
    fn hunk_header_different_lines() {
        assert_eq!(CliGitHandler::parse_hunk_header("@@ -1,3 +5,4 @@"), (1, 5));
    }

    #[test]
    fn hunk_header_single_line_no_count() {
        // @@ -5 +5 @@ (no comma)
        assert_eq!(CliGitHandler::parse_hunk_header("@@ -5 +7 @@"), (5, 7));
    }

    #[test]
    fn hunk_header_with_function_name() {
        assert_eq!(
            CliGitHandler::parse_hunk_header("@@ -20,4 +20,5 @@ fn my_func() {"),
            (20, 20)
        );
    }

    #[test]
    fn reset_mode_hard_serialises_as_hard() {
        assert_eq!(serde_json::to_string(&ResetMode::Hard).unwrap(), "\"hard\"");
        assert_eq!(
            serde_json::from_str::<ResetMode>("\"hard\"").unwrap(),
            ResetMode::Hard
        );
    }

    #[test]
    fn status_line_modified_unstaged() {
        let result = CliGitHandler::parse_status_line(" M src/main.rs");
        assert_eq!(result, Some((' ', 'M', "src/main.rs".to_string())));
    }

    #[test]
    fn status_line_staged_modified() {
        let result = CliGitHandler::parse_status_line("M  src/lib.rs");
        assert_eq!(result, Some(('M', ' ', "src/lib.rs".to_string())));
    }

    #[test]
    fn status_line_untracked() {
        let result = CliGitHandler::parse_status_line("?? new_file.txt");
        assert_eq!(result, Some(('?', '?', "new_file.txt".to_string())));
    }

    #[test]
    fn status_line_rename() {
        let result = CliGitHandler::parse_status_line("R  old.rs -> new.rs");
        assert_eq!(result, Some(('R', ' ', "new.rs".to_string())));
    }

    #[test]
    fn status_line_too_short_returns_none() {
        assert_eq!(CliGitHandler::parse_status_line("M "), None);
        assert_eq!(CliGitHandler::parse_status_line(""), None);
    }

    #[test]
    fn status_line_empty_path_returns_none() {
        assert_eq!(CliGitHandler::parse_status_line("M    "), None);
    }

    #[test]
    fn conflict_both_modified() {
        let output = "UU src/conflict.rs\n";
        let result = CliGitHandler::parse_conflicted_files(output);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].conflict_type, "both_modified");
        assert_eq!(result[0].path, "src/conflict.rs");
    }

    #[test]
    fn conflict_all_types() {
        let output = "\
UU both_mod.rs
AA both_add.rs
DD both_del.rs
AU added_by_us.rs
UA added_by_them.rs
DU deleted_by_us.rs
UD deleted_by_them.rs
";
        let result = CliGitHandler::parse_conflicted_files(output);
        assert_eq!(result.len(), 7);
        let types: Vec<&str> = result.iter().map(|c| c.conflict_type.as_str()).collect();
        assert!(types.contains(&"both_modified"));
        assert!(types.contains(&"both_added"));
        assert!(types.contains(&"both_deleted"));
        assert!(types.contains(&"added_by_us"));
        assert!(types.contains(&"added_by_them"));
        assert!(types.contains(&"deleted_by_us"));
        assert!(types.contains(&"deleted_by_them"));
    }

    #[test]
    fn conflict_non_conflict_lines_ignored() {
        let output = " M regular.rs\n?? untracked.rs\n";
        let result = CliGitHandler::parse_conflicted_files(output);
        assert!(result.is_empty());
    }

    #[test]
    fn three_way_patch_cleanliness_check_does_not_rewrite_index() {
        let (repo, index_path, index_before) = repo_with_stale_index_entry();

        CliGitHandler::ensure_clean_for_three_way_patch(repo.path())
            .expect("check clean repository");

        assert_eq!(
            fs::read(&index_path).expect("read index after cleanliness check"),
            index_before
        );
        assert!(!index_path.with_file_name("index.lock").exists());
    }

    #[test]
    fn untracked_file_check_does_not_rewrite_index() {
        let (repo, index_path, index_before) = repo_with_stale_index_entry();
        fs::write(repo.path().join("field-notes.txt"), "untracked").expect("write untracked file");

        assert!(CliGitHandler::is_untracked_file(
            repo.path(),
            "field-notes.txt"
        ));
        assert_eq!(
            fs::read(&index_path).expect("read index after untracked file check"),
            index_before
        );
        assert!(!index_path.with_file_name("index.lock").exists());
    }

    #[test]
    fn repo_status_untracked_file() {
        let output = "?? new_file.txt\n";
        let status = CliGitHandler::parse_repo_status(output);
        assert_eq!(status.unversioned_files, vec!["new_file.txt"]);
        assert!(status.staged_files.is_empty());
        assert!(status.changed_files.is_empty());
    }

    #[test]
    fn repo_status_staged_new_file() {
        let output = "A  new_staged.rs\n";
        let status = CliGitHandler::parse_repo_status(output);
        assert_eq!(status.staged_files.len(), 1);
        assert_eq!(status.staged_files[0].path, "new_staged.rs");
        assert!(status.changed_files.is_empty());
    }

    #[test]
    fn repo_status_modified_unstaged() {
        let output = " M changed.rs\n";
        let status = CliGitHandler::parse_repo_status(output);
        assert_eq!(status.changed_files.len(), 1);
        assert_eq!(status.changed_files[0].path, "changed.rs");
        assert!(status.staged_files.is_empty());
    }

    #[test]
    fn repo_status_staged_and_unstaged() {
        let output = "MM both.rs\n";
        let status = CliGitHandler::parse_repo_status(output);
        assert_eq!(status.staged_files.len(), 1);
        assert_eq!(status.changed_files.len(), 1);
    }

    #[test]
    fn repo_status_conflict_lines_excluded_from_staged_changed() {
        let output = "UU conflict.rs\nAA also_conflict.rs\n";
        let status = CliGitHandler::parse_repo_status(output);
        assert!(status.staged_files.is_empty());
        assert!(status.changed_files.is_empty());
    }

    #[test]
    fn repo_status_empty_output() {
        let status = CliGitHandler::parse_repo_status("");
        assert!(status.staged_files.is_empty());
        assert!(status.changed_files.is_empty());
        assert!(status.unversioned_files.is_empty());
    }

    #[test]
    fn diff_hunks_empty_input() {
        assert!(CliGitHandler::parse_diff_hunks("").is_empty());
    }

    #[test]
    fn diff_hunks_single_hunk() {
        let diff = "@@ -1,3 +1,4 @@\n context\n+added\n-removed\n context2\n";
        let hunks = CliGitHandler::parse_diff_hunks(diff);
        assert_eq!(hunks.len(), 1);
        assert_eq!(hunks[0].lines.len(), 4);
        assert!(matches!(hunks[0].lines[0].kind, DiffLineKind::Context));
        assert!(matches!(hunks[0].lines[1].kind, DiffLineKind::Add));
        assert!(matches!(hunks[0].lines[2].kind, DiffLineKind::Remove));
        assert!(matches!(hunks[0].lines[3].kind, DiffLineKind::Context));
    }

    #[test]
    fn diff_hunks_line_numbers() {
        let diff = "@@ -5,2 +10,2 @@\n context\n+added\n";
        let hunks = CliGitHandler::parse_diff_hunks(diff);
        let lines = &hunks[0].lines;
        // Context line at old=5, new=10
        assert_eq!(lines[0].old_line_no, Some(5));
        assert_eq!(lines[0].new_line_no, Some(10));
        // Add line increments new_line only
        assert_eq!(lines[1].old_line_no, None);
        assert_eq!(lines[1].new_line_no, Some(11));
    }

    #[test]
    fn diff_hunks_no_newline_marker_skipped() {
        let diff = "@@ -1,1 +1,1 @@\n context\n\\ No newline at end of file\n";
        let hunks = CliGitHandler::parse_diff_hunks(diff);
        // The "\ No newline" line should not appear as a hunk line
        assert_eq!(hunks[0].lines.len(), 1);
    }

    #[test]
    fn diff_hunks_multiple_hunks() {
        let diff = "@@ -1,1 +1,1 @@\n ctx1\n@@ -10,1 +10,1 @@\n ctx2\n";
        let hunks = CliGitHandler::parse_diff_hunks(diff);
        assert_eq!(hunks.len(), 2);
    }

    #[test]
    fn numstat_basic() {
        let output = "5\t3\tsrc/main.rs\n10\t0\tsrc/lib.rs\n";
        let stats = CliGitHandler::parse_numstat(output);
        assert_eq!(stats.get("src/main.rs"), Some(&(5, 3)));
        assert_eq!(stats.get("src/lib.rs"), Some(&(10, 0)));
    }

    #[test]
    fn numstat_binary_file() {
        // Binary files show "-" which parses as 0
        let output = "-\t-\timage.png\n";
        let stats = CliGitHandler::parse_numstat(output);
        assert_eq!(stats.get("image.png"), Some(&(0, 0)));
    }

    #[test]
    fn numstat_empty_input() {
        assert!(CliGitHandler::parse_numstat("").is_empty());
    }

    #[test]
    fn repo_name_https_with_git_suffix() {
        assert_eq!(
            CliGitHandler::repo_name_from_url("https://example.com/user/myrepo.git"),
            Some("myrepo".to_string())
        );
    }

    #[test]
    fn repo_name_https_without_git_suffix() {
        assert_eq!(
            CliGitHandler::repo_name_from_url("https://example.com/user/myrepo"),
            Some("myrepo".to_string())
        );
    }

    #[test]
    fn repo_name_ssh_url() {
        assert_eq!(
            CliGitHandler::repo_name_from_url("git@example.com:user/repo.git"),
            Some("repo".to_string())
        );
    }

    #[test]
    fn repo_name_trailing_slash() {
        assert_eq!(
            CliGitHandler::repo_name_from_url("https://example.com/user/repo/"),
            Some("repo".to_string())
        );
    }

    #[test]
    fn get_numstat_unstaged_does_not_rewrite_index() {
        let (repo, index_path, index_before) = repo_with_stale_index_entry();
        fs::write(repo.path().join("inspection-record.txt"), "modified")
            .expect("write modified file");

        let handler = CliGitHandler;
        let request = NumstatRequest {
            repo_path: repo.path().to_string_lossy().into_owned(),
            file_path: "inspection-record.txt".to_string(),
            staged: false,
        };
        let result = handler.get_numstat(&request).expect("get_numstat unstaged");
        assert_eq!(result.file_path, "inspection-record.txt");
        assert_eq!(result.additions, 1);
        assert_eq!(result.deletions, 1);

        assert_eq!(
            fs::read(&index_path).expect("read index after numstat"),
            index_before
        );
        assert!(!index_path.with_file_name("index.lock").exists());
    }

    #[test]
    fn get_numstat_staged_does_not_rewrite_index() {
        let (repo, index_path, _index_before) = repo_with_stale_index_entry();
        fs::write(repo.path().join("inspection-record.txt"), "modified")
            .expect("write modified file");
        let run_git = |args: &[&str]| {
            let status = Command::new("git")
                .args(args)
                .current_dir(repo.path())
                .status()
                .expect("run git");
            assert!(status.success(), "git {args:?} failed");
        };
        run_git(&["add", "inspection-record.txt"]);

        let index_after_stage = fs::read(&index_path).expect("read index after stage");
        let tracked_file = fs::OpenOptions::new()
            .write(true)
            .open(repo.path().join("inspection-record.txt"))
            .expect("open tracked file");
        tracked_file
            .set_times(
                fs::FileTimes::new()
                    .set_modified(UNIX_EPOCH + std::time::Duration::from_secs(1)),
            )
            .expect("set tracked file timestamp");

        let handler = CliGitHandler;
        let request = NumstatRequest {
            repo_path: repo.path().to_string_lossy().into_owned(),
            file_path: "inspection-record.txt".to_string(),
            staged: true,
        };
        let result = handler.get_numstat(&request).expect("get_numstat staged");
        assert_eq!(result.file_path, "inspection-record.txt");
        assert_eq!(result.additions, 1);
        assert_eq!(result.deletions, 1);

        assert_eq!(
            fs::read(&index_path).expect("read index after numstat"),
            index_after_stage
        );
        assert!(!index_path.with_file_name("index.lock").exists());
    }

    #[test]
    fn get_diff_unstaged_does_not_rewrite_index() {
        let (repo, index_path, index_before) = repo_with_stale_index_entry();
        fs::write(repo.path().join("inspection-record.txt"), "modified")
            .expect("write modified file");

        let handler = CliGitHandler;
        let request = DiffRequest {
            repo_path: repo.path().to_string_lossy().into_owned(),
            file_path: "inspection-record.txt".to_string(),
            staged: false,
        };
        let diff = handler.get_diff(&request).expect("get_diff unstaged");
        assert_eq!(diff.file_path, "inspection-record.txt");
        assert!(!diff.hunks.is_empty(), "expected diff hunks for modified file");

        assert_eq!(
            fs::read(&index_path).expect("read index after diff"),
            index_before
        );
        assert!(!index_path.with_file_name("index.lock").exists());
    }

    #[test]
    fn get_diff_staged_does_not_rewrite_index() {
        let (repo, index_path, _index_before) = repo_with_stale_index_entry();
        fs::write(repo.path().join("inspection-record.txt"), "modified")
            .expect("write modified file");
        let run_git = |args: &[&str]| {
            let status = Command::new("git")
                .args(args)
                .current_dir(repo.path())
                .status()
                .expect("run git");
            assert!(status.success(), "git {args:?} failed");
        };
        run_git(&["add", "inspection-record.txt"]);

        let index_after_stage = fs::read(&index_path).expect("read index after stage");
        let tracked_file = fs::OpenOptions::new()
            .write(true)
            .open(repo.path().join("inspection-record.txt"))
            .expect("open tracked file");
        tracked_file
            .set_times(
                fs::FileTimes::new()
                    .set_modified(UNIX_EPOCH + std::time::Duration::from_secs(1)),
            )
            .expect("set tracked file timestamp");

        let handler = CliGitHandler;
        let request = DiffRequest {
            repo_path: repo.path().to_string_lossy().into_owned(),
            file_path: "inspection-record.txt".to_string(),
            staged: true,
        };
        let diff = handler.get_diff(&request).expect("get_diff staged");
        assert_eq!(diff.file_path, "inspection-record.txt");
        assert!(!diff.hunks.is_empty(), "expected diff hunks for staged file");

        assert_eq!(
            fs::read(&index_path).expect("read index after diff"),
            index_after_stage
        );
        assert!(!index_path.with_file_name("index.lock").exists());
    }

    #[test]
    fn normalise_clone_branch_treats_blank_as_none() {
        assert_eq!(
            CliGitHandler::normalise_clone_branch(None).expect("absent branch"),
            None
        );
        assert_eq!(
            CliGitHandler::normalise_clone_branch(Some("")).expect("empty branch"),
            None
        );
        assert_eq!(
            CliGitHandler::normalise_clone_branch(Some("   ")).expect("blank branch"),
            None
        );
    }

    #[test]
    fn normalise_clone_branch_trims_a_valid_name() {
        assert_eq!(
            CliGitHandler::normalise_clone_branch(Some("  feature/payment-retry  "))
                .expect("valid branch"),
            Some("feature/payment-retry".to_string())
        );
        assert_eq!(
            CliGitHandler::normalise_clone_branch(Some("main")).expect("plain branch"),
            Some("main".to_string())
        );
    }

    #[test]
    fn normalise_clone_branch_rejects_unsafe_or_invalid_names() {
        assert!(CliGitHandler::normalise_clone_branch(Some("--help")).is_err());
        assert!(CliGitHandler::normalise_clone_branch(Some("-branch")).is_err());
        assert!(CliGitHandler::normalise_clone_branch(Some("HEAD")).is_err());
        assert!(CliGitHandler::normalise_clone_branch(Some("feat..fix")).is_err());
        assert!(CliGitHandler::normalise_clone_branch(Some("my branch")).is_err());
    }
}
