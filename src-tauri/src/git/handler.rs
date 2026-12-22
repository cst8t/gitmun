use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use super::cli::CliGitHandler;
use super::error::GitResult;
use super::gix_handler::GixGitHandler;
use super::types::{
    AddRemoteRequest, BackendMode, BranchInfo, BranchRequest, BranchPullResult, PullBranchRequest, CherryPickRequest, CherryPickResult,
    CloneRequest, CommitAttemptResult, CommitDateMode, CommitDetails, CommitDetailsRequest,
    CommitFileItem, CommitFilesRequest, CommitHistoryItem, CommitHistoryRequest, CommitMarkers,
    CommitMessageRecovery, CommitPrimaryAction, CommitProgressEvent, CommitRequest,
    CreateBranchRequest, CreateTagRequest, DeleteBranchRequest, DeleteRemoteBranchRequest,
    DeleteRemoteTagRequest, DeleteTagRequest, DiffRequest, ExportCommitPatchRequest,
    ExportPatchRequest, ExternalDiffRequest, FetchRequest, FileDiff, FileRequest,
    GitHookAttemptResult, GitIdentity, HunkStageRequest, IdentityRequest, ImportPatchRequest,
    MergeRequest, MergeResult, NumstatRequest, NumstatResult, OperationResult, PruneRemoteRequest,
    PullAnalysis, PullStrategyRequest, PushRequest, PushResult, PushTagRequest, RebaseRequest,
    RebaseResult, RemoteInfo, RemoveRemoteRequest, RenameBranchRequest, RenameRemoteRequest,
    RepoRequest, RepoStatus, ResetRequest, RevertCommitRequest, SetBranchUpstreamRequest,
    SetIdentityRequest, SetRemoteUrlRequest, Settings, SshAllowedSignerStatus, StageFilesRequest,
    StashEntry, StashPushRequest, StashRequest, SubmoduleActionRequest, SubmoduleApplyRequest,
    SubmoduleRemotePreview, TagInfo, ThemeMode,
};

pub trait GitOperationHandler: Send + Sync {
    fn validate_repo_path(&self, repo_path: &str) -> GitResult<OperationResult>;
    fn get_numstat(&self, request: &NumstatRequest) -> GitResult<NumstatResult>;
    #[allow(dead_code)]
    fn clone_repo(&self, request: &CloneRequest) -> GitResult<OperationResult>;
    fn analyze_pull(&self, request: &RepoRequest) -> GitResult<PullAnalysis>;
    fn pull_changes(&self, request: &RepoRequest) -> GitResult<OperationResult>;
    fn pull_with_strategy(&self, request: &PullStrategyRequest) -> GitResult<OperationResult>;
    fn push_changes(&self, request: &PushRequest) -> GitResult<PushResult>;
    fn commit_changes(&self, request: &CommitRequest) -> GitResult<OperationResult>;
    fn get_commit_message_recovery(
        &self,
        request: &RepoRequest,
    ) -> GitResult<Option<CommitMessageRecovery>>;
    fn stage_files(&self, request: &StageFilesRequest) -> GitResult<OperationResult>;
    fn get_configured_diff_tool(&self, request: &RepoRequest) -> GitResult<Option<String>>;
    fn open_external_diff(&self, request: &ExternalDiffRequest) -> GitResult<OperationResult>;
    fn open_working_tree_diff(&self, request: &DiffRequest) -> GitResult<OperationResult>;
    fn check_patch_file(&self, request: &ImportPatchRequest) -> GitResult<OperationResult>;
    fn import_patch_file(&self, request: &ImportPatchRequest) -> GitResult<OperationResult>;
    fn export_patch_file(&self, request: &ExportPatchRequest) -> GitResult<OperationResult>;
    fn export_commit_patch_file(
        &self,
        request: &ExportCommitPatchRequest,
    ) -> GitResult<OperationResult>;
    fn get_repo_status(&self, request: &RepoRequest) -> GitResult<RepoStatus>;
    fn get_commit_history(
        &self,
        request: &CommitHistoryRequest,
    ) -> GitResult<Vec<CommitHistoryItem>>;
    fn get_commit_markers(&self, request: &RepoRequest) -> GitResult<CommitMarkers>;
    fn get_commit_files(&self, request: &CommitFilesRequest) -> GitResult<Vec<CommitFileItem>>;
    fn get_commit_details(&self, request: &CommitDetailsRequest) -> GitResult<CommitDetails>;
    fn get_diff(&self, request: &DiffRequest) -> GitResult<FileDiff>;
    fn get_branches(&self, request: &RepoRequest) -> GitResult<Vec<BranchInfo>>;
    fn create_branch(&self, request: &CreateBranchRequest) -> GitResult<OperationResult>;
    fn unstage_file(&self, request: &FileRequest) -> GitResult<OperationResult>;
    fn unstage_files(&self, request: &StageFilesRequest) -> GitResult<OperationResult>;
    fn unstage_all(&self, request: &RepoRequest) -> GitResult<OperationResult>;
    fn stage_all(&self, request: &RepoRequest) -> GitResult<OperationResult>;
    fn stage_hunk(&self, request: &HunkStageRequest) -> GitResult<OperationResult>;
    fn unstage_hunk(&self, request: &HunkStageRequest) -> GitResult<OperationResult>;
    fn discard_file(&self, request: &FileRequest) -> GitResult<OperationResult> {
        self.discard_files(&StageFilesRequest {
            repo_path: request.repo_path.clone(),
            files: vec![request.file_path.clone()],
        })
    }
    fn discard_files(&self, request: &StageFilesRequest) -> GitResult<OperationResult>;
    fn submodule_init(&self, request: &SubmoduleActionRequest) -> GitResult<OperationResult>;
    fn submodule_update(&self, request: &SubmoduleActionRequest) -> GitResult<OperationResult>;
    fn submodule_prepare_update(
        &self,
        request: &SubmoduleActionRequest,
    ) -> GitResult<SubmoduleRemotePreview>;
    fn submodule_apply_update(
        &self,
        request: &SubmoduleApplyRequest,
    ) -> GitResult<OperationResult>;
    fn submodule_sync(&self, request: &SubmoduleActionRequest) -> GitResult<OperationResult>;
    fn submodule_fetch(&self, request: &SubmoduleActionRequest) -> GitResult<OperationResult>;
    fn submodule_pull(&self, request: &SubmoduleActionRequest) -> GitResult<OperationResult>;
    fn fetch_remote(&self, request: &FetchRequest) -> GitResult<OperationResult>;
    fn stash(&self, request: &StashPushRequest) -> GitResult<OperationResult>;
    fn list_stash_untracked_paths(&self, request: &RepoRequest) -> GitResult<Vec<String>>;
    fn stash_list(&self, request: &RepoRequest) -> GitResult<Vec<StashEntry>>;
    fn stash_apply(&self, request: &StashRequest) -> GitResult<OperationResult>;
    fn stash_pop(&self, request: &StashRequest) -> GitResult<OperationResult>;
    fn stash_drop(&self, request: &StashRequest) -> GitResult<OperationResult>;
    fn get_identity(&self, request: &IdentityRequest) -> GitResult<GitIdentity>;
    fn set_identity(&self, request: &SetIdentityRequest) -> GitResult<OperationResult>;
    fn get_ssh_allowed_signer_status(
        &self,
        request: &IdentityRequest,
    ) -> GitResult<SshAllowedSignerStatus>;
    fn add_ssh_signing_key_to_allowed_signers(
        &self,
        request: &IdentityRequest,
    ) -> GitResult<OperationResult>;
    fn get_tags(&self, request: &RepoRequest) -> GitResult<Vec<TagInfo>>;
    fn get_remotes(&self, request: &RepoRequest) -> GitResult<Vec<RemoteInfo>>;
    fn switch_branch(&self, request: &BranchRequest) -> GitResult<OperationResult>;
    fn set_branch_upstream(&self, request: &SetBranchUpstreamRequest)
    -> GitResult<OperationResult>;
    fn delete_branch(&self, request: &DeleteBranchRequest) -> GitResult<OperationResult>;
    fn rename_branch(&self, request: &RenameBranchRequest) -> GitResult<OperationResult>;
    fn delete_tag(&self, request: &DeleteTagRequest) -> GitResult<OperationResult>;
    fn create_tag(&self, request: &CreateTagRequest) -> GitResult<OperationResult>;
    fn push_tag(&self, request: &PushTagRequest) -> GitResult<OperationResult>;
    fn delete_remote_tag(&self, request: &DeleteRemoteTagRequest) -> GitResult<OperationResult>;
    fn merge_branch(&self, request: &MergeRequest) -> GitResult<MergeResult>;
    fn merge_abort(&self, request: &RepoRequest) -> GitResult<OperationResult>;
    fn rebase_start(&self, request: &RebaseRequest) -> GitResult<RebaseResult>;
    fn rebase_continue(&self, request: &RepoRequest) -> GitResult<RebaseResult>;
    fn rebase_abort(&self, request: &RepoRequest) -> GitResult<OperationResult>;
    fn cherry_pick_start(&self, request: &CherryPickRequest) -> GitResult<CherryPickResult>;
    fn cherry_pick_continue(&self, request: &RepoRequest) -> GitResult<CherryPickResult>;
    fn cherry_pick_abort(&self, request: &RepoRequest) -> GitResult<OperationResult>;
    fn revert_commit_start(&self, request: &RevertCommitRequest) -> GitResult<CherryPickResult>;
    fn revert_continue(&self, request: &RepoRequest) -> GitResult<CherryPickResult>;
    fn revert_abort(&self, request: &RepoRequest) -> GitResult<OperationResult>;
    fn reset(&self, request: &ResetRequest) -> GitResult<OperationResult>;
    fn delete_remote_branch(
        &self,
        request: &DeleteRemoteBranchRequest,
    ) -> GitResult<OperationResult>;
    fn add_remote(&self, request: &AddRemoteRequest) -> GitResult<OperationResult>;
    fn remove_remote(&self, request: &RemoveRemoteRequest) -> GitResult<OperationResult>;
    fn rename_remote(&self, request: &RenameRemoteRequest) -> GitResult<OperationResult>;
    fn set_remote_url(&self, request: &SetRemoteUrlRequest) -> GitResult<OperationResult>;
    fn prune_remote(&self, request: &PruneRemoteRequest) -> GitResult<OperationResult>;
    fn conflict_accept_theirs(&self, request: &FileRequest) -> GitResult<OperationResult>;
    fn conflict_accept_ours(&self, request: &FileRequest) -> GitResult<OperationResult>;
    fn conflict_mark_resolved(&self, request: &FileRequest) -> GitResult<OperationResult>;
    fn open_merge_tool(&self, request: &FileRequest) -> GitResult<OperationResult>;
}

macro_rules! forward_read_methods {
    ($(fn $name:ident($request:ident : $request_ty:ty) -> $return_ty:ty;)+) => {
        $(
            pub fn $name(&self, $request: $request_ty) -> $return_ty {
                self.active_read_handler().$name(&$request)
            }
        )+
    };
}

macro_rules! forward_write_methods {
    ($(fn $name:ident($request:ident : $request_ty:ty) -> $return_ty:ty;)+) => {
        $(
            pub fn $name(&self, $request: $request_ty) -> $return_ty {
                self.active_write_handler().$name(&$request)
            }
        )+
    };
}

pub struct GitService {
    settings: RwLock<Settings>,
    config_path: RwLock<Option<PathBuf>>,
    gix_handler: Arc<dyn GitOperationHandler>,
    cli_handler: Arc<CliGitHandler>,
}

impl GitService {
    pub fn new() -> Self {
        Self {
            settings: RwLock::new(Settings::default()),
            config_path: RwLock::new(None),
            gix_handler: Arc::new(GixGitHandler::new()),
            cli_handler: Arc::new(CliGitHandler::new()),
        }
    }

    pub fn initialise_config(&self, path: PathBuf) {
        let json_path = path.with_extension("json");

        if let Ok(mut config_path) = self.config_path.write() {
            *config_path = Some(path.clone());
        }

        let (loaded, should_persist) = crate::config_file::load_or_migrate(&path, &json_path);

        if let Ok(mut settings) = self.settings.write() {
            crate::set_configured_git_executable_path(loaded.git_executable_path.clone());
            *settings = loaded;
        }

        if should_persist {
            let _ = self.persist_settings();
        }
    }

    pub fn get_config_file_path(&self) -> Option<String> {
        self.config_path.read().ok().and_then(|path| {
            path.as_ref()
                .map(|p| crate::display_config_path(p).to_string_lossy().to_string())
        })
    }

    pub fn get_config_folder_path(&self) -> Option<String> {
        self.config_path.read().ok().and_then(|path| {
            path.as_ref().and_then(|p| {
                crate::display_config_path(p)
                    .parent()
                    .map(|folder| folder.to_string_lossy().to_string())
            })
        })
    }

    pub fn get_settings(&self) -> Settings {
        self.settings
            .read()
            .map(|settings| settings.clone())
            .unwrap_or_else(|_| Settings::default())
    }

    pub(crate) fn reload_theme_mode(&self) -> Option<ThemeMode> {
        let path = self.config_path.read().ok()?.clone()?;
        let text = std::fs::read_to_string(path).ok()?;
        let mode = toml::from_str::<Settings>(&text).ok()?.theme_mode;
        let mut settings = self.settings.write().ok()?;
        if settings.theme_mode == mode {
            return None;
        }
        settings.theme_mode = mode.clone();
        Some(mode)
    }

    fn update_settings(&self, update: impl FnOnce(&mut Settings)) -> Settings {
        if let Ok(mut settings) = self.settings.write() {
            update(&mut settings);
            let next = settings.clone();
            drop(settings);
            let _ = self.persist_settings();
            return next;
        }

        Settings::default()
    }

    fn update_settings_persisted(
        &self,
        update: impl FnOnce(&mut Settings),
    ) -> Result<Settings, String> {
        let path = self
            .config_path
            .read()
            .map_err(|_| "Failed to acquire config path lock".to_string())?
            .clone()
            .ok_or_else(|| "Config path is not initialised".to_string())?;
        let mut settings = self
            .settings
            .write()
            .map_err(|_| "Failed to acquire settings lock".to_string())?;
        let mut next = settings.clone();
        update(&mut next);
        crate::config_file::persist(&path, &next)?;
        *settings = next.clone();
        Ok(next)
    }

    pub fn set_backend_mode(&self, mode: BackendMode) -> Settings {
        self.update_settings(|settings| {
            settings.backend_mode = mode;
        })
    }

    pub fn set_show_result_log(&self, show_result_log: bool) -> Settings {
        self.update_settings(|settings| {
            settings.show_result_log = show_result_log;
        })
    }

    pub fn set_theme_mode(&self, theme_mode: ThemeMode) -> Settings {
        self.update_settings(|settings| {
            settings.theme_mode = theme_mode;
        })
    }

    pub fn set_ui_text_scale(&self, ui_text_scale: f64) -> Settings {
        self.update_settings(|settings| {
            settings.ui_text_scale = Settings::normalised_ui_text_scale(ui_text_scale);
        })
    }

    pub fn set_wrap_diff_lines(&self, wrap_diff_lines: bool) -> Settings {
        self.update_settings(|settings| {
            settings.wrap_diff_lines = wrap_diff_lines;
        })
    }

    pub fn set_row_striping(&self, row_striping: super::types::RowStriping) -> Settings {
        self.update_settings(|settings| {
            settings.row_striping = row_striping;
        })
    }

    pub fn set_enable_local_copy(&self, enable_local_copy: bool) -> Settings {
        self.update_settings(|settings| {
            settings.enable_local_copy = enable_local_copy;
        })
    }

    pub fn set_persistent_error_toasts(&self, persistent_error_toasts: bool) -> Settings {
        self.update_settings(|settings| {
            settings.persistent_error_toasts = persistent_error_toasts;
        })
    }

    pub fn set_error_toast_clear_delay_ms(&self, delay_ms: u32) -> Settings {
        self.update_settings(|settings| {
            settings.error_toast_clear_delay_ms =
                Settings::normalised_error_toast_clear_delay_ms(delay_ms);
        })
    }

    pub fn set_confirm_revert(&self, confirm_revert: bool) -> Settings {
        self.update_settings(|settings| {
            settings.confirm_revert = confirm_revert;
        })
    }

    pub fn set_try_platform_first(&self, try_platform_first: bool) -> Settings {
        self.update_settings(|settings| {
            settings.try_platform_first = try_platform_first;
        })
    }

    pub fn set_default_clone_dir(&self, default_clone_dir: String) -> Settings {
        self.update_settings(|settings| {
            settings.default_clone_dir = default_clone_dir;
        })
    }

    pub fn set_avatar_provider(
        &self,
        avatar_provider: super::types::AvatarProviderMode,
    ) -> Settings {
        self.update_settings(|settings| {
            settings.avatar_provider = avatar_provider;
        })
    }

    pub fn set_commit_date_mode(&self, commit_date_mode: CommitDateMode) -> Settings {
        self.update_settings(|settings| {
            settings.commit_date_mode = commit_date_mode;
        })
    }

    pub fn set_push_follow_tags(&self, push_follow_tags: bool) -> Settings {
        self.update_settings(|settings| {
            settings.push_follow_tags = push_follow_tags;
        })
    }

    pub fn set_auto_fetch_interval_minutes(&self, minutes: u32) -> Settings {
        self.update_settings(|settings| {
            settings.auto_fetch_interval_minutes =
                Settings::normalised_auto_fetch_interval_minutes(minutes);
        })
    }

    pub fn set_commit_primary_action(
        &self,
        commit_primary_action: CommitPrimaryAction,
    ) -> Settings {
        self.update_settings(|settings| {
            settings.commit_primary_action = commit_primary_action;
        })
    }

    pub fn set_commit_message_recommended_length(
        &self,
        commit_message_recommended_length: u32,
    ) -> Settings {
        self.update_settings(|settings| {
            settings.commit_message_recommended_length = commit_message_recommended_length;
        })
    }

    pub fn set_auto_check_for_updates_on_launch(
        &self,
        auto_check_for_updates_on_launch: bool,
    ) -> Settings {
        self.update_settings(|settings| {
            settings.auto_check_for_updates_on_launch = auto_check_for_updates_on_launch;
        })
    }

    pub fn set_auto_install_updates(&self, auto_install_updates: bool) -> Settings {
        self.update_settings(|settings| {
            settings.auto_install_updates = auto_install_updates;
        })
    }

    pub fn set_update_endpoint(&self, update_endpoint: String) -> Settings {
        self.update_settings(|settings| {
            settings.update_endpoint = update_endpoint;
        })
    }

    pub fn set_linux_graphics_mode(&self, mode: super::types::LinuxGraphicsMode) -> Settings {
        self.update_settings(|settings| {
            settings.linux_graphics_mode = mode;
        })
    }

    pub fn set_linux_terminal_emulator(&self, id: super::types::LinuxTerminalId) -> Settings {
        self.update_settings(|settings| {
            settings.linux_terminal_emulator = id;
        })
    }

    pub fn set_linux_terminal_custom_command(&self, command: String) -> Settings {
        self.update_settings(|settings| {
            settings.linux_terminal_custom_command = command;
        })
    }

    pub fn set_repo_open_behaviour(&self, behaviour: super::types::RepoOpenBehaviour) -> Settings {
        self.update_settings(|settings| {
            settings.repo_open_behaviour = behaviour;
        })
    }

    pub fn set_git_executable_path(&self, path: String) -> Settings {
        self.update_settings(|settings| {
            crate::set_configured_git_executable_path(path.clone());
            settings.git_executable_path = path;
        })
    }

    pub fn set_ai_configuration(
        &self,
        provider: super::types::AiProvider,
        endpoint: String,
        model: String,
        reasoning_preference: super::types::AiReasoningPreference,
        effort_capability: super::types::AiEffortCapability,
    ) -> Settings {
        self.update_settings(|settings| {
            let ai = &mut settings.extensions.ai;
            ai.enabled = provider != super::types::AiProvider::Disabled;
            let profile = ai.ensure_profile();
            profile.provider = provider;
            profile.endpoint = endpoint;
            profile.model = model;
            profile.reasoning_preference = reasoning_preference;
            profile.effort_capability = effort_capability;
        })
    }

    pub fn save_ai_profile(
        &self,
        enabled: bool,
        mut profile: crate::ai::AiProfile,
    ) -> Result<Settings, String> {
        self.update_settings_persisted(|settings| {
            let ai = &mut settings.extensions.ai;
            ai.enabled = enabled;
            ai.selected_profile_id = profile.id.clone();
            if let Some(existing) = ai
                .profiles
                .iter_mut()
                .find(|existing| existing.id == profile.id)
            {
                if existing.provider == crate::ai::AiProvider::ChatGpt
                    && profile.provider == existing.provider
                {
                    profile.chat_gpt_account_id = existing.chat_gpt_account_id.clone();
                    profile.chat_gpt_disconnected = existing.chat_gpt_disconnected;
                    if profile.chat_gpt_disconnected {
                        profile.model.clear();
                        profile.commit_message_model.clear();
                        profile.effort_capability = crate::ai::AiEffortCapability::Unknown;
                    }
                } else {
                    profile.chat_gpt_account_id = None;
                    profile.chat_gpt_disconnected = false;
                }
                *existing = profile;
            } else {
                profile.chat_gpt_account_id = None;
                profile.chat_gpt_disconnected = false;
                ai.profiles.push(profile);
            }
        })
    }

    pub fn set_ai_profile_chatgpt_account(
        &self,
        profile_id: &str,
        account_id: String,
        expected_account_id: Option<&str>,
        expected_disconnected: bool,
    ) -> Result<Settings, String> {
        let mut updated = false;
        let settings = self.update_settings_persisted(|settings| {
            if let Some(profile) = settings.extensions.ai.profiles.iter_mut().find(|profile| {
                profile.id == profile_id
                    && profile.provider == crate::ai::AiProvider::ChatGpt
                    && profile.chat_gpt_account_id.as_deref() == expected_account_id
                    && profile.chat_gpt_disconnected == expected_disconnected
            }) {
                if profile.chat_gpt_account_id.as_ref() != Some(&account_id) {
                    profile.model.clear();
                    profile.commit_message_model.clear();
                    profile.effort_capability = crate::ai::AiEffortCapability::Unknown;
                }
                profile.chat_gpt_account_id = Some(account_id);
                profile.chat_gpt_disconnected = false;
                updated = true;
            }
        })?;
        if !updated {
            return Err("operationCancelled".to_string());
        }
        Ok(settings)
    }

    pub fn delete_ai_profile(&self, profile_id: &str) -> Result<Settings, String> {
        self.update_settings_persisted(|settings| {
            let ai = &mut settings.extensions.ai;
            ai.profiles.retain(|profile| profile.id != profile_id);
            if ai.selected_profile_id == profile_id {
                ai.selected_profile_id = ai
                    .profiles
                    .first()
                    .map(|profile| profile.id.clone())
                    .unwrap_or_default();
            }
            if ai.profiles.is_empty() {
                ai.enabled = false;
            }
        })
    }

    pub fn disconnect_ai_profile_chatgpt(&self, profile_id: &str) -> Result<Settings, String> {
        let mut found = false;
        let settings = self.update_settings_persisted(|settings| {
            if let Some(profile) = settings.extensions.ai.profiles.iter_mut().find(|profile| {
                profile.id == profile_id && profile.provider == crate::ai::AiProvider::ChatGpt
            }) {
                profile.chat_gpt_disconnected = true;
                profile.model.clear();
                profile.commit_message_model.clear();
                profile.effort_capability = crate::ai::AiEffortCapability::Unknown;
                found = true;
            }
        })?;
        if !found {
            return Err("profileNotFound".into());
        }
        Ok(settings)
    }

    pub fn update_structured_output_modes(
        &self,
        modes: std::collections::HashMap<String, String>,
    ) -> Result<Settings, String> {
        self.update_settings_persisted(|settings| {
            settings.extensions.ai.structured_output_modes = modes;
        })
    }

    pub fn remove_structured_output_mode(&self, key: &str) -> Result<Settings, String> {
        self.update_settings_persisted(|settings| {
            settings.extensions.ai.structured_output_modes.remove(key);
        })
    }

    pub fn set_ai_effort_capability(
        &self,
        profile_id: &str,
        capability: super::types::AiEffortCapability,
    ) -> Settings {
        self.update_settings(|settings| {
            if let Some(profile) = settings
                .extensions
                .ai
                .profiles
                .iter_mut()
                .find(|profile| {
                    profile.id == profile_id
                        && !(profile.provider == crate::ai::AiProvider::ChatGpt
                            && profile.chat_gpt_disconnected)
                })
            {
                profile.effort_capability = capability;
            }
        })
    }

    pub fn grant_ai_destination_consent(&self, destination: String) -> Result<Settings, String> {
        self.update_settings_persisted(|settings| {
            let destinations = &mut settings.extensions.ai.consented_destinations;
            if !destinations.contains(&destination) {
                destinations.push(destination);
            }
        })
    }

    pub fn set_ai_repository_policy(
        &self,
        repository: String,
        policy: crate::ai::AiRepositoryPolicy,
    ) -> Result<Settings, String> {
        self.update_settings_persisted(|settings| {
            settings
                .extensions
                .ai
                .repository_policies
                .insert(repository, policy);
        })
    }

    pub fn set_ai_privacy_settings(
        &self,
        include_commit_history: bool,
        global_exclusions: Vec<String>,
    ) -> Result<Settings, String> {
        self.update_settings_persisted(|settings| {
            settings.extensions.ai.include_commit_history = include_commit_history;
            settings.extensions.ai.global_exclusions = global_exclusions;
        })
    }

    pub fn record_ai_usage(&self, record: crate::ai::AiUsageRecord) {
        drop(self.update_settings_persisted(|settings| {
            const THIRTY_DAYS_SECONDS: u64 = 30 * 24 * 60 * 60;
            let oldest = record.timestamp.saturating_sub(THIRTY_DAYS_SECONDS);
            let history = &mut settings.extensions.ai.usage_history;
            history.retain(|existing| existing.timestamp >= oldest);
            history.push(record);
            if history.len() > 1000 {
                history.drain(..history.len() - 1000);
            }
        }));
    }

    pub fn clear_ai_usage_history(&self) -> Result<Settings, String> {
        self.update_settings_persisted(|settings| settings.extensions.ai.usage_history.clear())
    }

    pub fn set_ai_commit_context_limit_kib(&self, limit_kib: u32) -> Settings {
        self.update_settings(|settings| {
            settings.extensions.ai.commit_context_limit_kib =
                Settings::normalised_ai_context_limit_kib(limit_kib);
        })
    }

    pub fn set_ai_conflict_context_limit_kib(&self, limit_kib: u32) -> Settings {
        self.update_settings(|settings| {
            settings.extensions.ai.conflict_context_limit_kib =
                Settings::normalised_ai_context_limit_kib(limit_kib);
        })
    }

    pub fn set_ai_commit_message_max_tokens(&self, max_tokens: u32) -> Settings {
        self.update_settings(|settings| {
            settings.extensions.ai.commit_message_max_tokens =
                Settings::normalised_ai_output_tokens(max_tokens);
        })
    }

    pub fn set_ai_conflict_resolution_max_tokens(&self, max_tokens: u32) -> Settings {
        self.update_settings(|settings| {
            settings.extensions.ai.conflict_resolution_max_tokens =
                Settings::normalised_ai_output_tokens(max_tokens);
        })
    }

    pub fn set_ai_commit_message_prompt(&self, prompt: String) -> Settings {
        self.update_settings(|settings| {
            settings.extensions.ai.commit_message_prompt =
                Settings::normalised_ai_commit_message_prompt(prompt);
        })
    }

    pub fn set_ai_conflict_resolution_prompt(&self, prompt: String) -> Settings {
        self.update_settings(|settings| {
            settings.extensions.ai.conflict_resolution_prompt =
                Settings::normalised_ai_conflict_resolution_prompt(prompt);
        })
    }

    pub fn set_gpg_keyserver_verification_enabled(&self, enabled: bool) -> Settings {
        self.update_settings(|settings| {
            settings.gpg_keyserver_verification_enabled = enabled;
        })
    }

    pub fn set_panel_layout(&self, left_pane_width: u32, right_pane_width: u32) -> Settings {
        self.update_settings(|settings| {
            settings.left_pane_width = left_pane_width;
            settings.right_pane_width = right_pane_width;
        })
    }

    pub fn read_handler(&self) -> Arc<dyn GitOperationHandler> {
        self.active_read_handler()
    }

    fn active_read_handler(&self) -> Arc<dyn GitOperationHandler> {
        let mode = self
            .settings
            .read()
            .map(|settings| settings.backend_mode.clone())
            .unwrap_or(BackendMode::GitCliOnly);

        match mode {
            BackendMode::Default => Arc::clone(&self.gix_handler),
            BackendMode::GitCliOnly => self.cli_handler.clone(),
        }
    }

    fn active_write_handler(&self) -> Arc<dyn GitOperationHandler> {
        self.cli_handler.clone()
    }

    #[allow(dead_code)]
    pub fn clone_repo(&self, request: CloneRequest) -> GitResult<OperationResult> {
        self.active_write_handler().clone_repo(&request)
    }

    pub fn get_numstat(&self, request: NumstatRequest) -> GitResult<NumstatResult> {
        self.cli_handler.get_numstat(&request)
    }

    pub fn validate_repo_path(&self, repo_path: &str) -> GitResult<OperationResult> {
        self.active_read_handler().validate_repo_path(repo_path)
    }

    pub fn get_commit_message_recovery(
        &self,
        request: RepoRequest,
    ) -> GitResult<Option<CommitMessageRecovery>> {
        self.active_read_handler()
            .get_commit_message_recovery(&request)
    }

    pub fn commit_changes_with_progress(
        &self,
        request: CommitRequest,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<CommitAttemptResult> {
        self.cli_handler
            .commit_changes_with_progress(&request, on_progress)
    }

    pub(crate) fn commit_reviewed_index(
        &self,
        request: &CommitRequest,
        index: &std::path::Path,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<CommitAttemptResult> {
        self.cli_handler.commit_with_index(request, on_progress, Some(index))
    }

    pub fn push_changes_with_progress(
        &self,
        request: PushRequest,
        skip_hooks: bool,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<GitHookAttemptResult<PushResult>> {
        self.cli_handler
            .push_changes_with_progress(&request, skip_hooks, on_progress)
    }

    pub fn pull_branch(&self, request: PullBranchRequest) -> GitResult<BranchPullResult> {
        self.cli_handler.pull_branch(&request)
    }

    pub fn pull_changes_with_progress(
        &self,
        request: RepoRequest,
        skip_hooks: bool,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<GitHookAttemptResult<OperationResult>> {
        self.cli_handler
            .pull_changes_with_progress(&request, skip_hooks, on_progress)
    }

    pub fn pull_with_strategy_with_progress(
        &self,
        request: PullStrategyRequest,
        skip_hooks: bool,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<GitHookAttemptResult<OperationResult>> {
        self.cli_handler
            .pull_with_strategy_with_progress(&request, skip_hooks, on_progress)
    }

    pub fn merge_branch_with_progress(
        &self,
        request: MergeRequest,
        skip_hooks: bool,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<GitHookAttemptResult<MergeResult>> {
        self.cli_handler
            .merge_branch_with_progress(&request, skip_hooks, on_progress)
    }

    pub fn rebase_start_with_progress(
        &self,
        request: RebaseRequest,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<GitHookAttemptResult<RebaseResult>> {
        self.cli_handler
            .rebase_start_with_progress(&request, on_progress)
    }

    pub fn rebase_continue_with_progress(
        &self,
        request: RepoRequest,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<GitHookAttemptResult<RebaseResult>> {
        self.cli_handler
            .rebase_continue_with_progress(&request, on_progress)
    }

    pub fn switch_branch_with_progress(
        &self,
        request: BranchRequest,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<GitHookAttemptResult<OperationResult>> {
        self.cli_handler
            .switch_branch_with_progress(&request, on_progress)
    }

    pub fn create_branch_with_progress(
        &self,
        request: CreateBranchRequest,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<GitHookAttemptResult<OperationResult>> {
        self.cli_handler
            .create_branch_with_progress(&request, on_progress)
    }

    pub fn push_tag_with_progress(
        &self,
        request: PushTagRequest,
        skip_hooks: bool,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<GitHookAttemptResult<OperationResult>> {
        self.cli_handler
            .push_tag_with_progress(&request, skip_hooks, on_progress)
    }

    pub fn delete_remote_tag_with_progress(
        &self,
        request: DeleteRemoteTagRequest,
        skip_hooks: bool,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<GitHookAttemptResult<OperationResult>> {
        self.cli_handler
            .delete_remote_tag_with_progress(&request, skip_hooks, on_progress)
    }

    pub fn delete_remote_branch_with_progress(
        &self,
        request: DeleteRemoteBranchRequest,
        skip_hooks: bool,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
    ) -> GitResult<GitHookAttemptResult<OperationResult>> {
        self.cli_handler
            .delete_remote_branch_with_progress(&request, skip_hooks, on_progress)
    }

    forward_write_methods! {
        fn analyze_pull(request: RepoRequest) -> GitResult<PullAnalysis>;
        fn pull_changes(request: RepoRequest) -> GitResult<OperationResult>;
        fn pull_with_strategy(request: PullStrategyRequest) -> GitResult<OperationResult>;
        fn push_changes(request: PushRequest) -> GitResult<PushResult>;
        fn commit_changes(request: CommitRequest) -> GitResult<OperationResult>;
        fn stage_files(request: StageFilesRequest) -> GitResult<OperationResult>;
        fn create_branch(request: CreateBranchRequest) -> GitResult<OperationResult>;
        fn unstage_file(request: FileRequest) -> GitResult<OperationResult>;
        fn unstage_files(request: StageFilesRequest) -> GitResult<OperationResult>;
        fn unstage_all(request: RepoRequest) -> GitResult<OperationResult>;
        fn stage_all(request: RepoRequest) -> GitResult<OperationResult>;
        fn stage_hunk(request: HunkStageRequest) -> GitResult<OperationResult>;
        fn unstage_hunk(request: HunkStageRequest) -> GitResult<OperationResult>;
        fn discard_files(request: StageFilesRequest) -> GitResult<OperationResult>;
        fn discard_file(request: FileRequest) -> GitResult<OperationResult>;
        fn submodule_init(request: SubmoduleActionRequest) -> GitResult<OperationResult>;
        fn submodule_update(request: SubmoduleActionRequest) -> GitResult<OperationResult>;
        fn submodule_prepare_update(request: SubmoduleActionRequest) -> GitResult<SubmoduleRemotePreview>;
        fn submodule_apply_update(request: SubmoduleApplyRequest) -> GitResult<OperationResult>;
        fn submodule_sync(request: SubmoduleActionRequest) -> GitResult<OperationResult>;
        fn submodule_fetch(request: SubmoduleActionRequest) -> GitResult<OperationResult>;
        fn submodule_pull(request: SubmoduleActionRequest) -> GitResult<OperationResult>;
        fn fetch_remote(request: FetchRequest) -> GitResult<OperationResult>;
        fn stash(request: StashPushRequest) -> GitResult<OperationResult>;
        fn stash_apply(request: StashRequest) -> GitResult<OperationResult>;
        fn stash_pop(request: StashRequest) -> GitResult<OperationResult>;
        fn stash_drop(request: StashRequest) -> GitResult<OperationResult>;
        fn set_identity(request: SetIdentityRequest) -> GitResult<OperationResult>;
        fn add_ssh_signing_key_to_allowed_signers(request: IdentityRequest) -> GitResult<OperationResult>;
        fn switch_branch(request: BranchRequest) -> GitResult<OperationResult>;
        fn set_branch_upstream(request: SetBranchUpstreamRequest) -> GitResult<OperationResult>;
        fn delete_branch(request: DeleteBranchRequest) -> GitResult<OperationResult>;
        fn rename_branch(request: RenameBranchRequest) -> GitResult<OperationResult>;
        fn delete_tag(request: DeleteTagRequest) -> GitResult<OperationResult>;
        fn create_tag(request: CreateTagRequest) -> GitResult<OperationResult>;
        fn push_tag(request: PushTagRequest) -> GitResult<OperationResult>;
        fn delete_remote_tag(request: DeleteRemoteTagRequest) -> GitResult<OperationResult>;
        fn merge_branch(request: MergeRequest) -> GitResult<MergeResult>;
        fn merge_abort(request: RepoRequest) -> GitResult<OperationResult>;
        fn rebase_start(request: RebaseRequest) -> GitResult<RebaseResult>;
        fn rebase_continue(request: RepoRequest) -> GitResult<RebaseResult>;
        fn rebase_abort(request: RepoRequest) -> GitResult<OperationResult>;
        fn cherry_pick_start(request: CherryPickRequest) -> GitResult<CherryPickResult>;
        fn cherry_pick_continue(request: RepoRequest) -> GitResult<CherryPickResult>;
        fn cherry_pick_abort(request: RepoRequest) -> GitResult<OperationResult>;
        fn revert_commit_start(request: RevertCommitRequest) -> GitResult<CherryPickResult>;
        fn revert_continue(request: RepoRequest) -> GitResult<CherryPickResult>;
        fn revert_abort(request: RepoRequest) -> GitResult<OperationResult>;
        fn reset(request: ResetRequest) -> GitResult<OperationResult>;
        fn delete_remote_branch(request: DeleteRemoteBranchRequest) -> GitResult<OperationResult>;
        fn add_remote(request: AddRemoteRequest) -> GitResult<OperationResult>;
        fn remove_remote(request: RemoveRemoteRequest) -> GitResult<OperationResult>;
        fn rename_remote(request: RenameRemoteRequest) -> GitResult<OperationResult>;
        fn set_remote_url(request: SetRemoteUrlRequest) -> GitResult<OperationResult>;
        fn prune_remote(request: PruneRemoteRequest) -> GitResult<OperationResult>;
        fn conflict_accept_theirs(request: FileRequest) -> GitResult<OperationResult>;
        fn conflict_accept_ours(request: FileRequest) -> GitResult<OperationResult>;
        fn conflict_mark_resolved(request: FileRequest) -> GitResult<OperationResult>;
        fn open_merge_tool(request: FileRequest) -> GitResult<OperationResult>;
        fn check_patch_file(request: ImportPatchRequest) -> GitResult<OperationResult>;
        fn import_patch_file(request: ImportPatchRequest) -> GitResult<OperationResult>;
        fn export_patch_file(request: ExportPatchRequest) -> GitResult<OperationResult>;
        fn export_commit_patch_file(request: ExportCommitPatchRequest) -> GitResult<OperationResult>;
    }

    forward_read_methods! {
        fn get_configured_diff_tool(request: RepoRequest) -> GitResult<Option<String>>;
        fn open_external_diff(request: ExternalDiffRequest) -> GitResult<OperationResult>;
        fn open_working_tree_diff(request: DiffRequest) -> GitResult<OperationResult>;
        fn get_repo_status(request: RepoRequest) -> GitResult<RepoStatus>;
        fn get_commit_markers(request: RepoRequest) -> GitResult<CommitMarkers>;
        fn get_commit_files(request: CommitFilesRequest) -> GitResult<Vec<CommitFileItem>>;
        fn get_commit_details(request: CommitDetailsRequest) -> GitResult<CommitDetails>;
        fn get_diff(request: DiffRequest) -> GitResult<FileDiff>;
        fn get_branches(request: RepoRequest) -> GitResult<Vec<BranchInfo>>;
        fn list_stash_untracked_paths(request: RepoRequest) -> GitResult<Vec<String>>;
        fn stash_list(request: RepoRequest) -> GitResult<Vec<StashEntry>>;
        fn get_identity(request: IdentityRequest) -> GitResult<GitIdentity>;
        fn get_ssh_allowed_signer_status(request: IdentityRequest) -> GitResult<SshAllowedSignerStatus>;
        fn get_tags(request: RepoRequest) -> GitResult<Vec<TagInfo>>;
        fn get_remotes(request: RepoRequest) -> GitResult<Vec<RemoteInfo>>;
    }

    fn persist_settings(&self) -> Result<(), String> {
        let path = self
            .config_path
            .read()
            .map_err(|_| "Failed to acquire config path lock".to_string())?
            .clone()
            .ok_or_else(|| "Config path is not initialised".to_string())?;

        let settings = self
            .settings
            .read()
            .map_err(|_| "Failed to acquire settings lock".to_string())?
            .clone();

        crate::config_file::persist(&path, &settings)
    }
}

#[cfg(test)]
mod tests {
    use super::GitService;

    #[test]
    fn reload_theme_mode_only_updates_the_local_theme_without_writing() {
        use super::ThemeMode;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        let service = GitService::new();
        service.initialise_config(path.clone());
        service.set_theme_mode(ThemeMode::Light);
        let other = GitService::new();
        other.initialise_config(path.clone());
        other.set_show_result_log(!service.get_settings().show_result_log);
        other.set_theme_mode(ThemeMode::Dark);
        let saved = std::fs::read(&path).unwrap();
        assert_eq!(service.reload_theme_mode(), Some(ThemeMode::Dark));
        assert_eq!(service.get_settings().theme_mode, ThemeMode::Dark);
        assert_ne!(
            service.get_settings().show_result_log,
            other.get_settings().show_result_log
        );
        assert_eq!(service.reload_theme_mode(), None);
        assert_eq!(std::fs::read(path).unwrap(), saved);
    }

    #[test]
    fn chatgpt_callbacks_update_the_original_profile_without_changing_selection() {
        let directory = tempfile::tempdir().unwrap();
        let service = GitService::new();
        service.initialise_config(directory.path().join("config.toml"));
        let profile = crate::ai::AiProfile {
            id: "chatgpt".into(),
            provider: crate::ai::AiProvider::ChatGpt,
            model: "old-model".into(),
            ..Default::default()
        };
        service.save_ai_profile(true, profile).unwrap();
        service
            .save_ai_profile(
                true,
                crate::ai::AiProfile {
                    id: "other".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        service
            .set_ai_profile_chatgpt_account("chatgpt", "registration".into(), None, false)
            .unwrap();
        let settings = service.get_settings();
        assert_eq!(settings.extensions.ai.selected_profile_id, "other");
        let profile = settings
            .extensions
            .ai
            .profiles
            .iter()
            .find(|profile| profile.id == "chatgpt")
            .unwrap();
        assert_eq!(profile.chat_gpt_account_id.as_deref(), Some("registration"));
        assert!(profile.model.is_empty());
        assert!(
            service
                .set_ai_profile_chatgpt_account("other", "registration".into(), None, false)
                .is_err()
        );
    }

    #[test]
    fn disconnecting_chatgpt_profile_preserves_other_profiles_and_reconnect_identity() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        let service = GitService::new();
        service.initialise_config(path.clone());
        for id in ["first", "second"] {
            service
                .save_ai_profile(
                    true,
                    crate::ai::AiProfile {
                        id: id.into(),
                        provider: crate::ai::AiProvider::ChatGpt,
                        model: "model".into(),
                        commit_message_model: "commit-model".into(),
                        effort_capability: crate::ai::AiEffortCapability::Accepted,
                        ..Default::default()
                    },
                )
                .unwrap();
            service
                .set_ai_profile_chatgpt_account(id, "shared".into(), None, false)
                .unwrap();
        }
        service.disconnect_ai_profile_chatgpt("first").unwrap();
        service.set_ai_effort_capability("first", crate::ai::AiEffortCapability::Accepted);
        let reloaded = GitService::new();
        reloaded.initialise_config(path);
        let settings = reloaded.get_settings();
        let first = settings
            .extensions
            .ai
            .profiles
            .iter()
            .find(|p| p.id == "first")
            .unwrap();
        let second = settings
            .extensions
            .ai
            .profiles
            .iter()
            .find(|p| p.id == "second")
            .unwrap();
        assert_eq!(first.chat_gpt_account_id.as_deref(), Some("shared"));
        assert!(first.chat_gpt_disconnected);
        assert!(first.model.is_empty() && first.commit_message_model.is_empty());
        assert_eq!(
            first.effort_capability,
            crate::ai::AiEffortCapability::Unknown
        );
        assert!(!second.chat_gpt_disconnected);
        assert_eq!(second.chat_gpt_account_id.as_deref(), Some("shared"));
        let mut stale = first.clone();
        stale.chat_gpt_disconnected = false;
        stale.model = "stale-model".into();
        stale.effort_capability = crate::ai::AiEffortCapability::Accepted;
        service.save_ai_profile(true, stale).unwrap();
        assert!(
            service
                .get_settings()
                .extensions
                .ai
                .profiles
                .iter()
                .find(|p| p.id == "first")
                .unwrap()
                .chat_gpt_disconnected
        );
        assert!(service.get_settings().extensions.ai.profiles.iter().find(|profile| profile.id == "first").unwrap().model.is_empty());
        assert!(
            service
                .set_ai_profile_chatgpt_account("first", "shared".into(), Some("shared"), false)
                .is_err()
        );
        service
            .set_ai_profile_chatgpt_account("first", "shared".into(), Some("shared"), true)
            .unwrap();
        assert!(
            !service
                .get_settings()
                .extensions
                .ai
                .profiles
                .iter()
                .find(|p| p.id == "first")
                .unwrap()
                .chat_gpt_disconnected
        );
    }

    #[test]
    fn set_enable_local_copy_updates_settings() {
        let service = GitService::new();

        let settings = service.set_enable_local_copy(true);

        assert!(settings.enable_local_copy);
        assert!(service.get_settings().enable_local_copy);
    }

    #[test]
    fn auto_fetch_interval_survives_reload_and_disables_unsupported_values() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        let service = GitService::new();
        service.initialise_config(path.clone());

        let settings = service.set_auto_fetch_interval_minutes(5);
        assert_eq!(settings.auto_fetch_interval_minutes, 5);

        let reloaded = GitService::new();
        reloaded.initialise_config(path);
        assert_eq!(reloaded.get_settings().auto_fetch_interval_minutes, 5);

        let settings = reloaded.set_auto_fetch_interval_minutes(1);
        assert_eq!(settings.auto_fetch_interval_minutes, 0);
    }

    #[test]
    fn ai_context_limit_setters_normalise_values() {
        let service = GitService::new();

        let settings = service.set_ai_commit_context_limit_kib(1);
        assert_eq!(settings.extensions.ai.commit_context_limit_kib, 8);

        let settings = service.set_ai_conflict_context_limit_kib(2048);
        assert_eq!(settings.extensions.ai.conflict_context_limit_kib, 1024);
    }

    #[test]
    fn ai_output_token_setters_normalise_values() {
        let service = GitService::new();

        let settings = service.set_ai_commit_message_max_tokens(0);
        assert_eq!(settings.extensions.ai.commit_message_max_tokens, 1);

        let settings = service.set_ai_conflict_resolution_max_tokens(100_000);
        assert_eq!(
            settings.extensions.ai.conflict_resolution_max_tokens,
            65_536
        );
    }

    #[test]
    fn empty_ai_prompts_restore_defaults() {
        let service = GitService::new();

        let settings = service.set_ai_commit_message_prompt("  ".to_string());
        assert!(
            settings
                .extensions
                .ai
                .commit_message_prompt
                .starts_with("Write a concise")
        );

        let settings = service.set_ai_conflict_resolution_prompt("\n".to_string());
        assert!(
            settings
                .extensions
                .ai
                .conflict_resolution_prompt
                .starts_with("Resolve the supplied")
        );
    }
}
