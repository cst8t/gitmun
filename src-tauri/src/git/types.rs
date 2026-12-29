use serde::{Deserialize, Deserializer, Serialize};

use super::error_interpretation::InterpretedGitError;
pub use crate::ai::types::{AiEffortCapability, AiProvider, AiReasoningPreference};
use crate::ai::types::{
    AiProfile, DEFAULT_COMMIT_CONTEXT_LIMIT_KIB, DEFAULT_COMMIT_MESSAGE_MAX_TOKENS,
    DEFAULT_COMMIT_MESSAGE_PROMPT, DEFAULT_CONFLICT_CONTEXT_LIMIT_KIB,
    DEFAULT_CONFLICT_RESOLUTION_MAX_TOKENS, DEFAULT_CONFLICT_RESOLUTION_PROMPT,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum CommitDateMode {
    AuthorDate,
    CommitterDate,
}

impl Default for CommitDateMode {
    fn default() -> Self {
        Self::AuthorDate
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum CommitPrimaryAction {
    Commit,
    CommitAndPush,
}

impl Default for CommitPrimaryAction {
    fn default() -> Self {
        Self::Commit
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum CommitLogScope {
    CurrentCheckout,
    AllRefs,
}

impl Default for CommitLogScope {
    fn default() -> Self {
        Self::CurrentCheckout
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum BackendMode {
    Default,
    GitCliOnly,
}

impl Default for BackendMode {
    fn default() -> Self {
        Self::Default
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum ThemeMode {
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum ExternalDiffTool {
    /// No known tool configured, or a tool Gitmun doesn't manage.
    Other,
    Meld,
    Kompare,
    WinMerge,
    VsCode,
    VsCodium,
}

impl Default for ExternalDiffTool {
    fn default() -> Self {
        Self::Other
    }
}

impl Default for ThemeMode {
    fn default() -> Self {
        Self::System
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum AvatarProviderMode {
    Off,
    Libravatar,
}

impl Default for AvatarProviderMode {
    fn default() -> Self {
        Self::Libravatar
    }
}

/// Controls WebKit graphics workarounds on Linux. Takes effect on next launch.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum LinuxGraphicsMode {
    /// Disable DMA-BUF renderer and compositing (recommended for most systems).
    Auto,
    /// Also force X11 backend and software rendering - for systems where `Auto`
    /// still causes issues (e.g. Wayland without XWayland).
    Safe,
    /// No overrides - full hardware acceleration.
    Native,
}

impl Default for LinuxGraphicsMode {
    fn default() -> Self {
        Self::Auto
    }
}

pub type LinuxTerminalId = String;

pub const LINUX_TERMINAL_AUTO_ID: &str = "auto";
pub const LINUX_TERMINAL_CUSTOM_ID: &str = "custom";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum RepoOpenBehaviour {
    Ask,
    ExistingWindow,
    NewWindow,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ExportPatchScope {
    Staged,
    Unstaged,
    All,
    Selected,
}

impl Default for RepoOpenBehaviour {
    fn default() -> Self {
        Self::Ask
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum RowStriping {
    Off,
    Subtle,
    Strong,
}

impl Default for RowStriping {
    fn default() -> Self {
        Self::Off
    }
}

const UI_TEXT_SCALE_VALUES: [f64; 5] = [0.9, 1.0, 1.1, 1.2, 1.3];
const DEFAULT_ERROR_TOAST_CLEAR_DELAY_MS: u32 = 8000;
const MIN_ERROR_TOAST_CLEAR_DELAY_MS: u32 = 1000;

fn default_ui_text_scale() -> f64 {
    1.0
}

fn normalise_ui_text_scale(value: f64) -> f64 {
    if UI_TEXT_SCALE_VALUES.contains(&value) {
        value
    } else {
        default_ui_text_scale()
    }
}

fn default_error_toast_clear_delay_ms() -> u32 {
    DEFAULT_ERROR_TOAST_CLEAR_DELAY_MS
}

fn normalise_error_toast_clear_delay_ms(value: u32) -> u32 {
    value.max(MIN_ERROR_TOAST_CLEAR_DELAY_MS)
}

fn legacy_commit_context_limit() -> u32 {
    DEFAULT_COMMIT_CONTEXT_LIMIT_KIB
}

fn legacy_conflict_context_limit() -> u32 {
    DEFAULT_CONFLICT_CONTEXT_LIMIT_KIB
}

fn legacy_commit_max_tokens() -> u32 {
    DEFAULT_COMMIT_MESSAGE_MAX_TOKENS
}

fn legacy_conflict_max_tokens() -> u32 {
    DEFAULT_CONFLICT_RESOLUTION_MAX_TOKENS
}

fn legacy_commit_prompt() -> String {
    DEFAULT_COMMIT_MESSAGE_PROMPT.to_string()
}

fn legacy_conflict_prompt() -> String {
    DEFAULT_CONFLICT_RESOLUTION_PROMPT.to_string()
}

fn deserialise_error_toast_clear_delay_ms<'de, D>(deserialiser: D) -> Result<u32, D::Error>
where
    D: Deserializer<'de>,
{
    let value = u32::deserialize(deserialiser)?;
    Ok(normalise_error_toast_clear_delay_ms(value))
}

#[derive(Deserialize)]
#[serde(untagged)]
enum UiTextScaleValue {
    Number(f64),
    Text(String),
    Other(serde::de::IgnoredAny),
}

fn deserialise_ui_text_scale<'de, D>(deserialiser: D) -> Result<f64, D::Error>
where
    D: Deserializer<'de>,
{
    let value = UiTextScaleValue::deserialize(deserialiser)?;
    let scale = match value {
        UiTextScaleValue::Number(value) => value,
        UiTextScaleValue::Text(value) => value
            .trim()
            .parse::<f64>()
            .unwrap_or(default_ui_text_scale()),
        UiTextScaleValue::Other(_) => default_ui_text_scale(),
    };
    Ok(normalise_ui_text_scale(scale))
}

fn default_linux_terminal_id() -> LinuxTerminalId {
    LINUX_TERMINAL_AUTO_ID.to_string()
}

pub fn normalise_linux_terminal_id(value: &str) -> LinuxTerminalId {
    match value.trim() {
        "" | "Auto" | "auto" => LINUX_TERMINAL_AUTO_ID.to_string(),
        "Custom" | "custom" => LINUX_TERMINAL_CUSTOM_ID.to_string(),
        "Konsole" | "konsole" => "konsole".to_string(),
        "GnomeTerminal" | "gnome-terminal" => "gnome-terminal".to_string(),
        "GnomeConsole" | "gnome-console" => "gnome-console".to_string(),
        "Xfce4Terminal" | "xfce4-terminal" => "xfce4-terminal".to_string(),
        "MateTerminal" | "mate-terminal" => "mate-terminal".to_string(),
        "Lxterminal" | "lxterminal" => "lxterminal".to_string(),
        "Alacritty" | "alacritty" => "alacritty".to_string(),
        "Ghostty" | "ghostty" => "ghostty".to_string(),
        "Kitty" | "kitty" => "kitty".to_string(),
        "WezTerm" | "wezterm" => "wezterm".to_string(),
        "Foot" | "foot" => "foot".to_string(),
        "Xterm" | "xterm" => "xterm".to_string(),
        other => other.to_string(),
    }
}

fn deserialise_linux_terminal_id<'de, D>(deserialiser: D) -> Result<LinuxTerminalId, D::Error>
where
    D: Deserializer<'de>,
{
    let value = String::deserialize(deserialiser)?;
    Ok(normalise_linux_terminal_id(&value))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub backend_mode: BackendMode,
    pub show_result_log: bool,
    pub theme_mode: ThemeMode,
    #[serde(
        default = "default_ui_text_scale",
        deserialize_with = "deserialise_ui_text_scale"
    )]
    pub ui_text_scale: f64,
    #[serde(default)]
    pub wrap_diff_lines: bool,
    #[serde(default)]
    pub row_striping: RowStriping,
    #[serde(default)]
    pub enable_local_copy: bool,
    #[serde(default)]
    pub persistent_error_toasts: bool,
    #[serde(
        default = "default_error_toast_clear_delay_ms",
        deserialize_with = "deserialise_error_toast_clear_delay_ms"
    )]
    pub error_toast_clear_delay_ms: u32,
    pub left_pane_width: u32,
    pub right_pane_width: u32,
    #[serde(default = "Settings::default_confirm_revert")]
    pub confirm_revert: bool,
    #[serde(default)]
    pub avatar_provider: AvatarProviderMode,
    #[serde(
        default = "Settings::default_try_platform_first",
        alias = "tryGithubFirst"
    )]
    pub try_platform_first: bool,
    #[serde(default)]
    pub default_clone_dir: String,
    #[serde(default)]
    pub commit_date_mode: CommitDateMode,
    #[serde(default)]
    pub commit_primary_action: CommitPrimaryAction,
    pub commit_message_recommended_length: u32,
    #[serde(default)]
    pub push_follow_tags: bool,
    /// How often an open, focused repository is fetched automatically.
    /// Zero disables automatic fetching.
    #[serde(default)]
    pub auto_fetch_interval_minutes: u32,
    #[serde(default = "Settings::default_auto_check_for_updates_on_launch")]
    pub auto_check_for_updates_on_launch: bool,
    #[serde(default)]
    pub auto_install_updates: bool,
    #[serde(default = "Settings::default_update_endpoint")]
    pub update_endpoint: String,
    #[serde(default)]
    pub linux_graphics_mode: LinuxGraphicsMode,
    #[serde(
        default = "default_linux_terminal_id",
        deserialize_with = "deserialise_linux_terminal_id"
    )]
    pub linux_terminal_emulator: LinuxTerminalId,
    #[serde(default)]
    pub linux_terminal_custom_command: String,
    #[serde(default)]
    pub repo_open_behaviour: RepoOpenBehaviour,
    #[serde(default)]
    pub git_executable_path: String,
    #[serde(default)]
    pub gpg_keyserver_verification_enabled: bool,
    #[serde(default)]
    pub extensions: crate::ai::types::ExtensionSettings,
    #[serde(default, skip_serializing)]
    pub ai_provider: AiProvider,
    #[serde(default, skip_serializing)]
    pub ai_endpoint: String,
    #[serde(default, skip_serializing)]
    pub ai_model: String,
    #[serde(default, skip_serializing)]
    pub ai_reasoning_preference: AiReasoningPreference,
    #[serde(default, skip_serializing)]
    pub ai_effort_capability: AiEffortCapability,
    #[serde(default = "legacy_commit_context_limit", skip_serializing)]
    pub ai_commit_context_limit_kib: u32,
    #[serde(default = "legacy_conflict_context_limit", skip_serializing)]
    pub ai_conflict_context_limit_kib: u32,
    #[serde(default = "legacy_commit_max_tokens", skip_serializing)]
    pub ai_commit_message_max_tokens: u32,
    #[serde(default = "legacy_conflict_max_tokens", skip_serializing)]
    pub ai_conflict_resolution_max_tokens: u32,
    #[serde(default = "legacy_commit_prompt", skip_serializing)]
    pub ai_commit_message_prompt: String,
    #[serde(default = "legacy_conflict_prompt", skip_serializing)]
    pub ai_conflict_resolution_prompt: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPatchRequest {
    pub repo_path: String,
    pub patch_path: String,
    #[serde(default)]
    pub three_way: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExportPatchFileSelection {
    pub path: String,
    pub staged: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportPatchRequest {
    pub repo_path: String,
    pub patch_path: String,
    pub scope: ExportPatchScope,
    #[serde(default)]
    pub files: Vec<ExportPatchFileSelection>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportCommitPatchRequest {
    pub repo_path: String,
    pub patch_path: String,
    #[serde(default)]
    pub commit_hashes: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            backend_mode: BackendMode::Default,
            show_result_log: false,
            theme_mode: ThemeMode::System,
            ui_text_scale: default_ui_text_scale(),
            wrap_diff_lines: false,
            row_striping: RowStriping::Off,
            enable_local_copy: false,
            persistent_error_toasts: false,
            error_toast_clear_delay_ms: DEFAULT_ERROR_TOAST_CLEAR_DELAY_MS,
            left_pane_width: 300,
            right_pane_width: 420,
            confirm_revert: true,
            avatar_provider: AvatarProviderMode::Libravatar,
            try_platform_first: true,
            default_clone_dir: String::new(),
            commit_date_mode: CommitDateMode::AuthorDate,
            commit_primary_action: CommitPrimaryAction::Commit,
            commit_message_recommended_length: 72,
            push_follow_tags: false,
            auto_fetch_interval_minutes: 0,
            auto_check_for_updates_on_launch: true,
            auto_install_updates: false,
            update_endpoint: Self::default_update_endpoint(),
            linux_graphics_mode: LinuxGraphicsMode::Auto,
            linux_terminal_emulator: default_linux_terminal_id(),
            linux_terminal_custom_command: String::new(),
            repo_open_behaviour: RepoOpenBehaviour::Ask,
            git_executable_path: String::new(),
            gpg_keyserver_verification_enabled: false,
            extensions: crate::ai::types::ExtensionSettings::default(),
            ai_provider: AiProvider::Disabled,
            ai_endpoint: String::new(),
            ai_model: String::new(),
            ai_reasoning_preference: AiReasoningPreference::Automatic,
            ai_effort_capability: AiEffortCapability::Unknown,
            ai_commit_context_limit_kib: legacy_commit_context_limit(),
            ai_conflict_context_limit_kib: legacy_conflict_context_limit(),
            ai_commit_message_max_tokens: legacy_commit_max_tokens(),
            ai_conflict_resolution_max_tokens: legacy_conflict_max_tokens(),
            ai_commit_message_prompt: legacy_commit_prompt(),
            ai_conflict_resolution_prompt: legacy_conflict_prompt(),
        }
    }
}

impl Settings {
    pub fn normalised_auto_fetch_interval_minutes(value: u32) -> u32 {
        if [0, 5, 10, 30, 60].contains(&value) {
            value
        } else {
            0
        }
    }

    pub fn normalised_ui_text_scale(value: f64) -> f64 {
        normalise_ui_text_scale(value)
    }

    pub fn normalised_error_toast_clear_delay_ms(value: u32) -> u32 {
        normalise_error_toast_clear_delay_ms(value)
    }

    pub fn normalised_ai_context_limit_kib(value: u32) -> u32 {
        crate::ai::types::normalise_context_limit(value)
    }

    pub fn normalised_ai_output_tokens(value: u32) -> u32 {
        crate::ai::types::normalise_output_tokens(value)
    }

    pub fn normalised_ai_commit_message_prompt(value: String) -> String {
        crate::ai::types::normalise_prompt(value, DEFAULT_COMMIT_MESSAGE_PROMPT)
    }

    pub fn normalised_ai_conflict_resolution_prompt(value: String) -> String {
        crate::ai::types::normalise_prompt(value, DEFAULT_CONFLICT_RESOLUTION_PROMPT)
    }

    pub fn migrate_legacy_ai(&mut self, legacy_configuration_present: bool) -> bool {
        if !legacy_configuration_present {
            return false;
        }

        let ai = &mut self.extensions.ai;
        ai.commit_context_limit_kib =
            crate::ai::types::normalise_context_limit(self.ai_commit_context_limit_kib);
        ai.conflict_context_limit_kib =
            crate::ai::types::normalise_context_limit(self.ai_conflict_context_limit_kib);
        ai.commit_message_max_tokens =
            crate::ai::types::normalise_output_tokens(self.ai_commit_message_max_tokens);
        ai.conflict_resolution_max_tokens =
            crate::ai::types::normalise_output_tokens(self.ai_conflict_resolution_max_tokens);
        ai.commit_message_prompt = crate::ai::types::normalise_prompt(
            self.ai_commit_message_prompt.clone(),
            DEFAULT_COMMIT_MESSAGE_PROMPT,
        );
        ai.conflict_resolution_prompt = crate::ai::types::normalise_prompt(
            self.ai_conflict_resolution_prompt.clone(),
            DEFAULT_CONFLICT_RESOLUTION_PROMPT,
        );

        if ai.profiles.is_empty()
            && (self.ai_provider != AiProvider::Disabled
                || !self.ai_endpoint.trim().is_empty()
                || !self.ai_model.trim().is_empty())
        {
            let profile = AiProfile {
                id: "migrated-default".to_string(),
                provider: self.ai_provider,
                endpoint: self.ai_endpoint.trim().to_string(),
                model: self.ai_model.trim().to_string(),
                reasoning_preference: self.ai_reasoning_preference,
                effort_capability: self.ai_effort_capability.clone(),
                ..AiProfile::default()
            };
            ai.enabled = profile.provider != AiProvider::Disabled;
            ai.selected_profile_id = profile.id.clone();
            ai.profiles.push(profile);
        }

        true
    }

    fn default_confirm_revert() -> bool {
        true
    }

    fn default_try_platform_first() -> bool {
        true
    }

    fn default_auto_check_for_updates_on_launch() -> bool {
        true
    }

    fn default_update_endpoint() -> String {
        "https://github.com/cst8t/gitmun/releases/latest/download/latest.json".to_string()
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloneRequest {
    pub repo_url: String,
    pub destination: String,
    #[serde(default)]
    pub branch: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum LocalCopyMode {
    CompleteRepository,
    FilesOnly,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum LocalCopyDestinationMode {
    DeleteExisting,
    DropOnTop,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalCopyRequest {
    pub source: String,
    pub destination: String,
    pub copy_mode: LocalCopyMode,
    pub destination_mode: LocalCopyDestinationMode,
    #[serde(default)]
    pub branch: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalCopyResult {
    pub destination_path: String,
    pub backend: String,
    pub warning: Option<LocalCopyWarning>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalCopyWarning {
    pub code: String,
    pub path: Option<String>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalCopyError {
    pub code: String,
    pub path: Option<String>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum LocalCopyProgressPhase {
    Preparing,
    Scanning,
    Cloning,
    Copying,
    Initialising,
    Finalising,
    RollingBack,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum LocalCopyProgress {
    Phase { phase: LocalCopyProgressPhase },
    ExternalOutput { line: String },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoRequest {
    pub repo_path: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NumstatRequest {
    pub repo_path: String,
    pub file_path: String,
    pub staged: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StageFilesRequest {
    pub repo_path: String,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmoduleActionRequest {
    pub repo_path: String,
    pub path: String,
    #[serde(default)]
    pub recursive: bool,
}

/// A fetched, immutable proposal for advancing one submodule.  Applying it
/// requires all of these values to still describe the repository.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmoduleRemotePreview {
    pub repo_path: String,
    pub path: String,
    #[serde(default)]
    pub recursive: bool,
    pub remote: String,
    pub branch: String,
    pub current_commit: Option<String>,
    pub index_commit: Option<String>,
    pub parent_head_commit: Option<String>,
    pub target_commit: String,
    pub already_checked_out: bool,
    pub will_detach_head: bool,
    pub configuration_token: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmoduleApplyRequest {
    pub repo_path: String,
    pub path: String,
    #[serde(default)]
    pub recursive: bool,
    pub remote: String,
    pub branch: String,
    pub current_commit: Option<String>,
    pub index_commit: Option<String>,
    pub parent_head_commit: Option<String>,
    pub target_commit: String,
    pub configuration_token: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitHistoryRequest {
    pub repo_path: String,
    pub limit: Option<usize>,
    /// Hash of the last commit from the previous page. The gix path uses this
    /// to start the walk from that commit's parents rather than skipping from
    /// HEAD, keeping each page O(limit) instead of O(offset + limit).
    /// The CLI fallback uses `offset` as a skip count (fast enough via git).
    pub after_hash: Option<String>,
    pub offset: Option<usize>,
    #[serde(default)]
    pub commit_date_mode: CommitDateMode,
    #[serde(default)]
    pub scope: CommitLogScope,
    #[serde(default)]
    pub topo_order: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitSearchRequest {
    pub repo_path: String,
    pub query: String,
    pub session_id: String,
    #[serde(default)]
    pub scope: CommitLogScope,
    #[serde(default)]
    pub topo_order: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitSearchEvent {
    pub session_id: String,
    pub commits: Vec<CommitHistoryItem>,
    pub scanned_count: usize,
    pub status: CommitSearchStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<CommitSearchFailure>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum CommitSearchStatus {
    Scanning,
    Paused,
    Complete,
    Error,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CommitSearchFailure {
    pub code: String,
    pub details: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitFilesRequest {
    pub repo_path: String,
    pub commit_hash: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitDetailsRequest {
    pub repo_path: String,
    pub commit_hash: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitTrailer {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitDetails {
    pub hash: String,
    pub author: String,
    pub author_email: String,
    pub author_date: String,
    pub committer: String,
    pub committer_email: String,
    pub committer_date: String,
    pub body: String,
    pub parent_hashes: Vec<String>,
    pub tags: Vec<String>,
    pub trailers: Vec<CommitTrailer>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalDiffRequest {
    pub repo_path: String,
    pub commit_hash: String,
    pub file_path: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitRequest {
    pub repo_path: String,
    pub message: String,
    pub amend: Option<bool>,
    #[serde(default)]
    pub skip_hooks: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "event"
)]
pub enum CommitProgressEvent {
    Output {
        stream: CommitOutputStream,
        text: String,
        truncated: bool,
    },
    HookStarted {
        hook_name: String,
    },
    HookFinished {
        hook_name: String,
        exit_status: Option<i32>,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CommitOutputStream {
    Stdout,
    Stderr,
}

#[derive(Debug, Clone, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "status"
)]
pub enum CommitAttemptResult {
    Committed {
        result: OperationResult,
        output_truncated: bool,
    },
    HookRejected {
        hook_name: String,
        exit_status: Option<i32>,
        output: Option<String>,
        output_truncated: bool,
        bypass_supported: bool,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitHookFailure {
    pub hook_name: String,
    pub exit_status: Option<i32>,
    pub output: Option<String>,
    pub output_truncated: bool,
    pub bypass_supported: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "status"
)]
pub enum GitHookAttemptResult<T> {
    Completed {
        result: T,
        hook_warning: Option<GitHookFailure>,
        output_truncated: bool,
    },
    HookRejected {
        hook_name: String,
        exit_status: Option<i32>,
        output: Option<String>,
        output_truncated: bool,
        bypass_supported: bool,
    },
}

#[cfg(test)]
mod commit_hook_serialisation_tests {
    use super::{CommitAttemptResult, CommitProgressEvent};

    #[test]
    fn serialises_commit_hook_wire_fields_in_camel_case() {
        let progress = serde_json::to_value(CommitProgressEvent::HookFinished {
            hook_name: "pre-commit".to_string(),
            exit_status: Some(1),
        })
        .expect("serialise hook progress");
        assert_eq!(
            progress,
            serde_json::json!({
                "event": "hookFinished",
                "hookName": "pre-commit",
                "exitStatus": 1,
            })
        );

        let rejection = serde_json::to_value(CommitAttemptResult::HookRejected {
            hook_name: "pre-commit".to_string(),
            exit_status: Some(1),
            output: Some("check failed".to_string()),
            output_truncated: false,
            bypass_supported: true,
        })
        .expect("serialise hook rejection");
        assert_eq!(
            rejection,
            serde_json::json!({
                "status": "hookRejected",
                "hookName": "pre-commit",
                "exitStatus": 1,
                "output": "check failed",
                "outputTruncated": false,
                "bypassSupported": true,
            })
        );
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitMessageRecovery {
    pub message: String,
    pub updated_at: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationResult {
    pub message: String,
    pub output: Option<String>,
    pub repo_path: Option<String>,
    pub backend_used: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interpreted_error: Option<InterpretedGitError>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NumstatResult {
    pub file_path: String,
    pub additions: u32,
    pub deletions: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum FileEntryKind {
    #[default]
    File,
    Directory,
    Submodule,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileStatusItem {
    pub path: String,
    pub status: String,
    pub additions: Option<u32>,
    pub deletions: Option<u32>,
    #[serde(default)]
    pub kind: FileEntryKind,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictFileItem {
    pub path: String,
    /// One of: "both_modified", "added_by_us", "added_by_them",
    /// "deleted_by_us", "deleted_by_them", "both_added", "both_deleted"
    pub conflict_type: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SubmoduleState {
    Clean,
    Uninitialised,
    Missing,
    Dirty,
    OutOfSync,
    Conflict,
    SyncRequired,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmoduleStatus {
    pub path: String,
    pub name: String,
    pub configured_url: Option<String>,
    pub local_url: Option<String>,
    pub branch: Option<String>,
    pub current_branch: Option<String>,
    pub expected_commit: Option<String>,
    pub parent_head_commit: Option<String>,
    pub checked_out_commit: Option<String>,
    pub staged_gitlink: bool,
    pub unstaged_gitlink: bool,
    pub upstream_branch: Option<String>,
    pub initialised: bool,
    pub missing: bool,
    pub dirty: bool,
    pub out_of_sync: bool,
    pub sync_required: bool,
    pub state: SubmoduleState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum UnversionedItemKind {
    File,
    Directory,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnversionedItem {
    pub path: String,
    pub kind: UnversionedItemKind,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoStatus {
    pub changed_files: Vec<FileStatusItem>,
    pub staged_files: Vec<FileStatusItem>,
    pub unversioned_files: Vec<String>,
    pub unversioned_items: Vec<UnversionedItem>,
    pub submodules: Vec<SubmoduleStatus>,
    pub current_branch: Option<String>,
    pub detached_head: bool,
    pub shallow: bool,
    /// True when the repo is in a merge state (.git/MERGE_HEAD exists).
    pub merge_in_progress: bool,
    /// The branch being merged (parsed from MERGE_MSG or MERGE_HEAD).
    pub merge_head_branch: Option<String>,
    /// Files with unresolved conflicts.
    pub conflicted_files: Vec<ConflictFileItem>,
    /// Contents of .git/MERGE_MSG (pre-populated commit message for merge commits).
    pub merge_message: Option<String>,
    /// True when the repo is in a rebase state (.git/rebase-merge or .git/rebase-apply exists).
    pub rebase_in_progress: bool,
    /// The rebase target (resolved from rebase metadata).
    pub rebase_onto: Option<String>,
    /// True when the repo is in a cherry-pick state (.git/CHERRY_PICK_HEAD exists).
    pub cherry_pick_in_progress: bool,
    /// The commit currently being cherry-picked (short hash when available).
    pub cherry_pick_head: Option<String>,
    /// True when the repo is in a revert state (.git/REVERT_HEAD exists).
    pub revert_in_progress: bool,
    /// The commit being reverted (short hash when available).
    pub revert_head: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeRequest {
    pub repo_path: String,
    pub branch_name: String,
    /// When true, always create a merge commit even for fast-forward merges.
    pub no_ff: Option<bool>,
    /// When true, only fast-forward (fail if not possible).
    pub ff_only: Option<bool>,
    /// Optional custom commit message for the merge commit.
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeResult {
    pub message: String,
    pub output: Option<String>,
    pub repo_path: Option<String>,
    pub backend_used: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interpreted_error: Option<InterpretedGitError>,
    /// True if the merge completed cleanly (fast-forward or auto-merge).
    pub success: bool,
    /// True if there are conflicts that require manual resolution.
    pub has_conflicts: bool,
    /// List of files with conflicts (empty if no conflicts).
    pub conflicted_files: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RebaseRequest {
    pub repo_path: String,
    pub onto: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RebaseResult {
    pub message: String,
    pub output: Option<String>,
    pub repo_path: Option<String>,
    pub backend_used: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interpreted_error: Option<InterpretedGitError>,
    pub success: bool,
    pub has_conflicts: bool,
    pub conflicted_files: Vec<String>,
    pub rebase_in_progress: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CherryPickRequest {
    pub repo_path: String,
    pub commit_hash: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CherryPickResult {
    pub message: String,
    pub output: Option<String>,
    pub repo_path: Option<String>,
    pub backend_used: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interpreted_error: Option<InterpretedGitError>,
    pub success: bool,
    pub has_conflicts: bool,
    pub conflicted_files: Vec<String>,
}

/// Whether the commit carries a cryptographic signature and, if so, whether
/// we were able to verify it against the local keyring / allowedSignersFile.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum SignatureStatus {
    /// No gpgsig header present.
    None,
    /// gpgsig header present but we have not attempted verification yet
    /// (fast path from gix - no subprocess cost).
    Signed,
    /// Signature cryptographically valid (G from git %G?).
    Verified,
    /// Signature valid, but trust in the signer's identity is unknown (U).
    UnknownTrust,
    /// Signature cryptographically valid but expired (X).
    ExpiredSignature,
    /// Signature valid, but the signing key has expired (Y).
    ExpiredKey,
    /// Signature valid, but the signing key has been revoked (R).
    RevokedKey,
    /// Signature present but key is not in the local keyring (E).
    UnknownKey,
    /// Signature is cryptographically bad (B).
    Bad,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum CommitRefKind {
    LocalBranch,
    RemoteBranch,
    Tag,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CommitRefDecoration {
    pub name: String,
    pub kind: CommitRefKind,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitHistoryItem {
    pub hash: String,
    pub short_hash: String,
    pub author: String,
    pub author_email: String,
    pub date: String,
    pub message: String,
    pub parent_hashes: Vec<String>,
    pub ref_decorations: Vec<CommitRefDecoration>,
    pub signature_status: SignatureStatus,
    /// "ssh" or "gpg", detected from the raw signature header.
    pub key_type: Option<String>,
}

/// Result of verifying a single commit's signature.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitVerification {
    pub hash: String,
    pub status: SignatureStatus,
    pub signer: Option<String>,
    pub fingerprint: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitMarkers {
    pub local_head: Option<String>,
    pub upstream_head: Option<String>,
    pub upstream_ref: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitFileItem {
    pub path: String,
    pub status: String,
}

// Diff types
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileDiff {
    pub version: Option<String>,
    pub file_path: String,
    pub hunks: Vec<DiffHunk>,
    pub is_binary: bool,
    pub line_ending: LineEndingStyle,
    pub detected_file_type: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LineEndingStyle {
    Lf,
    Crlf,
    Mixed,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffHunk {
    pub header: String,
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub content: String,
    pub old_line_no: Option<u32>,
    pub new_line_no: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiffLineKind {
    Add,
    Remove,
    Context,
}

// Branch info
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpstreamStatus {
    Tracked,
    None,
    Missing,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchInfo {
    pub name: String,
    pub is_current: bool,
    pub is_remote: bool,
    pub upstream: Option<String>,
    pub upstream_status: UpstreamStatus,
    pub ahead: u32,
    pub behind: u32,
}

// Identity
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitIdentity {
    pub name: Option<String>,
    pub email: Option<String>,
    pub signing_key: Option<String>,
    pub signing_format: Option<String>,
    pub ssh_key_path: Option<String>,
    pub commit_signing_enabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SshAllowedSignerReason {
    NotSsh,
    MissingSigningKey,
    MissingEmail,
    MissingAllowedSignersFile,
    UntrustedSigningKey,
    Trusted,
    UnresolvedSigningKey,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshAllowedSignerStatus {
    pub setup_needed: bool,
    pub target_path: Option<String>,
    pub blocking_reason: Option<String>,
    pub allowed_signers_configured: bool,
    pub allowed_signers_exists: bool,
    pub signing_key_present: bool,
    pub signing_key_trusted: bool,
    pub resolved_public_key_fingerprint: Option<String>,
    pub reason: Option<SshAllowedSignerReason>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum IdentityScope {
    #[serde(rename = "Local", alias = "local")]
    Local,
    #[serde(rename = "Global", alias = "global")]
    Global,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum IdentityField {
    Name,
    Email,
    SigningKey,
    SigningFormat,
    SshKeyPath,
    CommitSigningEnabled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetIdentityRequest {
    pub repo_path: String,
    pub scope: IdentityScope,
    pub name: Option<String>,
    pub email: Option<String>,
    pub signing_key: Option<String>,
    pub signing_format: Option<String>,
    pub ssh_key_path: Option<String>,
    pub commit_signing_enabled: Option<bool>,
    #[serde(default)]
    pub clear_fields: Vec<IdentityField>,
}

// Tags
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagInfo {
    pub name: String,
    pub hash: String,
    pub message: Option<String>,
}

// Remotes
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteInfo {
    pub name: String,
    pub url: String,
}

// Request types
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffRequest {
    pub repo_path: String,
    pub file_path: String,
    pub staged: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileRequest {
    pub repo_path: String,
    pub file_path: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HunkStageRequest {
    pub version: String,
    pub repo_path: String,
    pub file_path: String,
    pub hunk_index: usize,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdentityRequest {
    pub repo_path: String,
    pub scope: IdentityScope,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchRequest {
    pub repo_path: String,
    pub remote: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushRequest {
    pub review: Option<RemoteReview>,
    pub repo_path: String,
    #[serde(default)]
    pub branch_name: Option<String>,
    #[serde(default)]
    pub remote: Option<String>,
    #[serde(default)]
    pub remote_branch: Option<String>,
    #[serde(default)]
    pub set_upstream: bool,
    #[serde(default)]
    pub force_with_lease: bool,
    #[serde(default)]
    pub push_follow_tags: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullBranchRequest {
    pub repo_path: String,
    pub branch_name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum BranchPullState {
    Updated,
    UpToDate,
    AheadOnly,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchPullResult {
    pub state: BranchPullState,
    pub backend_used: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetBranchUpstreamRequest {
    pub repo_path: String,
    pub branch_name: String,
    pub remote: String,
    pub remote_branch: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PullState {
    UpToDate,
    BehindOnly,
    AheadOnly,
    Divergent,
    NoUpstream,
    DetachedHead,
    OperationInProgress,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PullRecommendedAction {
    None,
    FfOnlyPull,
    Push,
    Rebase,
    Merge,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PullAnalysis {
    pub repo_path: String,
    pub current_branch: Option<String>,
    pub upstream_branch: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub has_working_tree_changes: bool,
    pub has_staged_changes: bool,
    pub merge_in_progress: bool,
    pub rebase_in_progress: bool,
    pub cherry_pick_in_progress: bool,
    pub revert_in_progress: bool,
    pub state: PullState,
    pub recommended_action: PullRecommendedAction,
    pub message: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullStrategyRequest {
    pub repo_path: String,
    pub strategy: PullStrategy,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PullOutcome {
    Integrated,
    Conflicts,
    PullFailed,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PullResult {
    #[serde(flatten)]
    pub operation: OperationResult,
    pub outcome: PullOutcome,
    pub restore: Option<super::cli::quick_pull::RestoreOutcome>,
    pub stash_oid: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PullStrategy {
    FfOnly,
    Rebase,
    Merge,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PushFailureKind {
    NonFastForward,
    NoUpstream,
    UpstreamMissing,
    Auth,
    Network,
    Other,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PushRejectionAnalysis {
    pub repo_path: String,
    pub current_branch: Option<String>,
    pub upstream_branch: Option<String>,
    pub kind: PushFailureKind,
    pub message: String,
    pub suggested_next_actions: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PushResult {
    pub message: String,
    pub output: Option<String>,
    pub repo_path: Option<String>,
    pub backend_used: String,
    pub success: bool,
    pub rejection: Option<PushRejectionAnalysis>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interpreted_error: Option<InterpretedGitError>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchRequest {
    pub repo_path: String,
    pub branch_name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateBranchRequest {
    pub repo_path: String,
    pub branch_name: String,
    /// Base branch, tag, or commit to create from. Defaults to HEAD if None.
    pub base_ref: Option<String>,
    /// Whether to checkout the new branch after creation. Defaults to false if None.
    pub checkout_after_creation: Option<bool>,
    /// Whether to set up tracking relationship with remote. Defaults to false if None.
    pub track_remote: Option<bool>,
    /// When true, name the new branch to match the tracking branch name (strip the remote prefix).
    /// e.g. creating from "origin/feature/foo" → branch name "feature/foo". Defaults to false if None.
    pub match_tracking_branch: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteBranchRequest {
    pub repo_path: String,
    pub branch_name: String,
    /// When true, force-delete even if unmerged (git branch -D). Defaults to false.
    pub force: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameBranchRequest {
    pub repo_path: String,
    pub old_name: String,
    pub new_name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteRemoteBranchRequest {
    pub review: RemoteReview,
    pub repo_path: String,
    pub remote: String,
    pub branch: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddRemoteRequest {
    pub repo_path: String,
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoveRemoteRequest {
    pub repo_path: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameRemoteRequest {
    pub repo_path: String,
    pub old_name: String,
    pub new_name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetRemoteUrlRequest {
    pub repo_path: String,
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PruneRemoteRequest {
    pub repo_path: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteTagRequest {
    pub repo_path: String,
    pub tag_name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateTagRequest {
    pub repo_path: String,
    pub tag_name: String,
    pub message: Option<String>,
    pub target: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushTagRequest {
    pub repo_path: String,
    pub remote: String,
    pub tag_name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevertCommitRequest {
    pub repo_path: String,
    pub commit_hash: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteRemoteTagRequest {
    pub review: RemoteReview,
    pub repo_path: String,
    pub remote: String,
    pub tag_name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StashEntry {
    pub oid: String,
    pub index: u32,
    pub message: String,
    pub short_hash: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StashRequest {
    pub oid: String,
    pub repo_path: String,
    pub stash_index: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StashPushRequest {
    pub repo_path: String,
    pub message: Option<String>,
    pub include_untracked: bool,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ResetMode {
    Soft,
    Mixed,
    Hard,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResetRequest {
    pub repo_path: String,
    pub target: String,
    pub mode: ResetMode,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteReview {
    pub remote: String,
    pub destination: String,
    pub endpoint: String,
    pub oid: String,
    pub branch: Option<String>,
    pub source: Option<String>,
    pub commits: String,
}
