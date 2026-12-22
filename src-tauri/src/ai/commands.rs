//! Tauri command surface owned by the bundled AI extension.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, atomic::Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::Emitter;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::AppState;
use crate::ai::api::structured_output_cache_key;
use crate::ai::{
    AiApiStyle, AiAuthMode, AiCommitMessageMode, AiConfigurationSource, AiError,
    AiExtensionSettings, AiModelInfo, AiModelPage, AiModelQuery, AiOutputContract, AiProfile,
    AiRepositoryPolicy, AiRequestBudget, AiStructuredOutputMode, AiTask, AiUsage,
    EffectiveAiConfiguration, OpenRouterSettings, ProviderResult, api_key_optional,
    discover_effort, discover_models, discover_openrouter_model_details, run_provider,
    run_provider_with_output,
};
use crate::git::types::{AiEffortCapability, AiProvider, AiReasoningPreference};

const MAX_COMMIT_TOTAL_CONTEXT_BYTES: usize = 1024 * 1024;
const COMMIT_SUMMARY_MAX_BYTES: usize = 1024;
const COMMIT_SUMMARY_MAX_TOKENS: u32 = 1024;
const COMMIT_PATH_LIST_MAX_BYTES: usize = 1536;
const COMMIT_STYLE_EXAMPLES_MAX_BYTES: usize = 2048;
const MAX_GIT_PATH_OUTPUT_BYTES: usize = 256 * 1024;
const MAX_GIT_METADATA_OUTPUT_BYTES: usize = 64 * 1024;
const MAX_GIT_DIFF_ARGUMENT_BYTES: usize = 8 * 1024;
const AI_OPERATION_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const COMMIT_SUMMARY_PROMPT: &str = "Summarise this staged Git diff chunk for a later commit-message writer in at most 120 words. State only concrete changes and their purpose. Do not review the code, give advice, or write a commit message. Return concise plain text.";
const COMMIT_SUMMARY_REDUCTION_PROMPT: &str = "Consolidate these staged-change summaries for a later commit-message writer in at most 120 words. Preserve concrete changes and their purpose. Do not review the code, give advice, or write a commit message. Return concise plain text.";

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveAiConfigurationRequest {
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub profile_name: Option<String>,
    pub provider: AiProvider,
    pub endpoint: String,
    pub model: String,
    #[serde(default)]
    pub commit_message_model: Option<String>,
    pub reasoning_preference: AiReasoningPreference,
    #[serde(default)]
    pub api_style: Option<AiApiStyle>,
    #[serde(default)]
    pub request_path: Option<String>,
    #[serde(default)]
    pub models_path: Option<String>,
    #[serde(default)]
    pub auth_mode: Option<AiAuthMode>,
    #[serde(default)]
    pub auth_header: Option<String>,
    #[serde(default)]
    pub max_tokens_field: Option<String>,
    #[serde(default)]
    pub azure_deployment: Option<String>,
    #[serde(default)]
    pub azure_api_version: Option<String>,
    #[serde(default)]
    pub open_router: Option<OpenRouterSettings>,
    #[serde(default)]
    pub api_key: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiConfigurationView {
    pub chat_gpt_account: Option<super::chatgpt::ChatGptAccountView>,
    pub chat_gpt_error: Option<AiError>,
    pub enabled: bool,
    pub selected_profile_id: String,
    pub profiles: Vec<AiProfile>,
    pub provider: AiProvider,
    pub endpoint: String,
    pub model: String,
    pub commit_message_model: String,
    pub reasoning_preference: AiReasoningPreference,
    pub effort_capability: AiEffortCapability,
    pub commit_context_limit_kib: u32,
    pub conflict_context_limit_kib: u32,
    pub commit_message_max_tokens: u32,
    pub conflict_resolution_max_tokens: u32,
    pub commit_message_prompt: String,
    pub conflict_resolution_prompt: String,
    pub include_commit_history: bool,
    pub has_api_key: bool,
    pub credential_managed_by_environment: bool,
    pub configured: bool,
    pub insecure_transport: bool,
    pub sources: std::collections::BTreeMap<String, AiConfigurationSource>,
    pub environment_fields: Vec<String>,
    pub consent_required: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiContextPreview {
    pub provider: AiProvider,
    pub destination_authority: String,
    pub task: &'static str,
    pub files: Vec<String>,
    pub excluded_files: Vec<String>,
    pub context_size_kib: usize,
    pub context_limit_kib: u32,
    pub includes_commit_history: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetAiRepositoryPolicyRequest {
    pub repo_path: String,
    pub policy: AiRepositoryPolicy,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetAiPrivacySettingsRequest {
    pub include_commit_history: bool,
    pub global_exclusions: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoverAiModelDetailsRequest {
    pub configuration: SaveAiConfigurationRequest,
    pub model_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiConnectionTestResult {
    pub effort_capability: AiEffortCapability,
    pub usage: AiUsage,
    pub request_id: Option<String>,
    pub generation_id: Option<String>,
    pub routed_provider: Option<String>,
    pub routed_model: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiCommitMessageResult {
    pub message: String,
    pub usage: AiUsage,
    pub request_id: Option<String>,
    pub generation_id: Option<String>,
    pub routed_provider: Option<String>,
    pub routed_model: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
pub enum AiCommitWorkflow {
    #[default]
    Normal,
    Amend,
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

impl AiCommitWorkflow {
    fn label(self) -> &'static str {
        match self {
            Self::Normal => "normal commit",
            Self::Amend => "amended commit",
            Self::Merge => "merge commit",
            Self::Rebase => "rebase commit",
            Self::CherryPick => "cherry-pick commit",
            Self::Revert => "revert commit",
        }
    }

    fn expected_repository_operation(self) -> Option<&'static str> {
        match self {
            Self::Normal | Self::Amend => None,
            Self::Merge => Some("merge"),
            Self::Rebase => Some("rebase"),
            Self::CherryPick => Some("cherry-pick"),
            Self::Revert => Some("revert"),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GenerateAiCommitMessagesRequest {
    pub repo_path: String,
    pub subject_limit: u32,
    #[serde(default)]
    pub operation_id: String,
    #[serde(default = "default_candidate_count")]
    pub candidate_count: u8,
    #[serde(default)]
    pub mode: AiCommitMessageMode,
    #[serde(default)]
    pub commit_type: String,
    #[serde(default)]
    pub scope: String,
    #[serde(default)]
    pub language: String,
    #[serde(default)]
    pub issue_key: String,
    #[serde(default)]
    pub additional_instruction: String,
    #[serde(default)]
    pub workflow: AiCommitWorkflow,
    #[serde(default)]
    pub existing_message: String,
}

fn default_candidate_count() -> u8 {
    1
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiCommitCandidatesResult {
    pub candidates: Vec<AiCommitMessageResult>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub enum AiWritingTask {
    StagedReview,
    BranchSummary,
    PullRequestDescription,
    ReleaseNotes,
}

impl AiWritingTask {
    fn identifier(self) -> &'static str {
        match self {
            Self::StagedReview => "stagedReview",
            Self::BranchSummary => "branchSummary",
            Self::PullRequestDescription => "pullRequestDescription",
            Self::ReleaseNotes => "releaseNotes",
        }
    }

    fn system_prompt(self) -> &'static str {
        match self {
            Self::StagedReview => {
                "Review the supplied staged changes without modifying them. Return concise Markdown findings ordered by severity. Cite relevant paths, explain concrete correctness, security or testing risks, and omit speculative or cosmetic comments. State clearly when no actionable findings are present."
            }
            Self::BranchSummary => {
                "Summarise the supplied branch changes as concise Markdown. Explain the purpose, main implementation changes, tests and material risks. Do not invent work that is not present in the supplied context."
            }
            Self::PullRequestDescription => {
                "Write a pull request title and concise Markdown description from the supplied branch changes. Include summary, testing and material risk sections. Do not claim tests were run unless the context says so."
            }
            Self::ReleaseNotes => {
                "Write concise user-facing Markdown release notes from the supplied commits and changes. Group related changes, prioritise user impact, and omit implementation detail that is not useful to users. Do not invent changes."
            }
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GenerateAiWritingRequest {
    pub repo_path: String,
    pub task: AiWritingTask,
    #[serde(default)]
    pub base_reference: String,
    #[serde(default)]
    pub additional_instruction: String,
    #[serde(default)]
    pub operation_id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiWritingContextPreviewRequest {
    pub repo_path: String,
    pub task: AiWritingTask,
    #[serde(default)]
    pub base_reference: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiWritingResult {
    pub content: String,
    pub usage: AiUsage,
    pub request_id: Option<String>,
    pub generation_id: Option<String>,
    pub routed_provider: Option<String>,
    pub routed_model: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct AiOperationProgress {
    operation_id: String,
    task: &'static str,
    stage: &'static str,
}

fn emit_ai_progress(
    app: &tauri::AppHandle,
    operation_id: &str,
    task: &'static str,
    stage: &'static str,
) {
    drop(app.emit(
        "ai-operation-progress",
        AiOperationProgress {
            operation_id: operation_id.to_string(),
            task,
            stage,
        },
    ));
}

fn usage_task_from_identifier(task: &str) -> AiTask {
    match task {
        "commitMessage" => AiTask::CommitMessage,
        "conflictResolution" | "conflictRegeneration" => AiTask::ConflictResolution,
        _ => AiTask::Writing,
    }
}

fn record_ai_usage(
    state: &AppState,
    task: &str,
    started_at: Instant,
    usage: Option<&AiUsage>,
    request_id: Option<&str>,
    generation_id: Option<&str>,
    routed_provider: Option<&str>,
    routed_model: Option<&str>,
    diagnostic: Option<&str>,
    status: &str,
) {
    let settings = state.git_service.get_settings();
    let Ok(mut configuration) = state.ai_extension.environment.resolve(&settings) else {
        return;
    };
    configuration.apply_task_model(usage_task_from_identifier(task));
    let usage = usage.cloned().unwrap_or_default();
    state.git_service.record_ai_usage(crate::ai::AiUsageRecord {
        timestamp: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
        provider: configuration.provider,
        profile_id: configuration.profile_id,
        model: configuration.model,
        task: task.to_string(),
        duration_ms: started_at.elapsed().as_millis().min(u64::MAX as u128) as u64,
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
        reasoning_tokens: usage.reasoning_tokens,
        cached_tokens: usage.cached_tokens,
        cost: usage.cost,
        byok: usage.byok,
        request_id: request_id.map(str::to_string),
        generation_id: generation_id.map(str::to_string),
        routed_provider: routed_provider.map(str::to_string),
        routed_model: routed_model.map(str::to_string),
        diagnostic: diagnostic.map(str::to_string),
        status: status.to_string(),
    });
}

fn record_conflict_usage(
    state: &AppState,
    task: &'static str,
    started_at: Instant,
    result: &Result<AiConflictProposalResult, AiError>,
) {
    match result {
        Ok(result) => record_ai_usage(
            state,
            task,
            started_at,
            Some(&result.usage),
            result.request_id.as_deref(),
            result.generation_id.as_deref(),
            result.routed_provider.as_deref(),
            result.routed_model.as_deref(),
            None,
            "completed",
        ),
        Err(error) => {
            let provider_response = error.provider_response.as_ref();
            let mut diagnostics = error.detail.iter().cloned().collect::<Vec<_>>();
            if let Some(finish_reason) = provider_response
                .and_then(|response| response.finish_reason.as_deref())
                .filter(|finish_reason| {
                    finish_reason.len() <= 64
                        && finish_reason.chars().all(|character| {
                            character.is_ascii_alphanumeric()
                                || matches!(character, '-' | '_' | '.' | ' ')
                        })
                })
            {
                diagnostics.push(format!("finish={finish_reason}"));
            }
            if let Some(response) = provider_response {
                diagnostics.push(format!("responseBytes={}", response.response_bytes));
            }
            let diagnostic = (!diagnostics.is_empty()).then(|| diagnostics.join("; "));
            record_ai_usage(
                state,
                task,
                started_at,
                provider_response.map(|response| &response.usage),
                provider_response.and_then(|response| response.request_id.as_deref()),
                provider_response.and_then(|response| response.generation_id.as_deref()),
                provider_response.and_then(|response| response.routed_provider.as_deref()),
                provider_response.and_then(|response| response.routed_model.as_deref()),
                diagnostic.as_deref(),
                error.code,
            );
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveConflictWithAiRequest {
    pub repo_path: String,
    pub file_path: String,
    #[serde(default)]
    pub operation_id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictEligibilityBatchRequest {
    pub repo_path: String,
    pub file_paths: Vec<String>,
    #[serde(default)]
    pub previous: Vec<PreviousConflictEligibility>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviousConflictEligibility {
    pub file_path: String,
    pub token: Option<String>,
    pub eligible: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictEligibilityItem {
    pub file_path: String,
    pub token: Option<String>,
    pub eligible: bool,
    pub reason: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiConflictResolutionResult {
    pub file_path: String,
    pub resolved_regions: usize,
    pub marked_resolved: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiConflictRegionProposal {
    pub id: String,
    pub original: String,
    pub ours: String,
    pub theirs: String,
    pub ancestor: Option<String>,
    pub proposed: String,
    pub explanation: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiConflictProposalResult {
    pub proposal_id: String,
    pub file_path: String,
    pub regions: Vec<AiConflictRegionProposal>,
    pub usage: AiUsage,
    pub request_id: Option<String>,
    pub generation_id: Option<String>,
    pub routed_provider: Option<String>,
    pub routed_model: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyAiConflictProposalRequest {
    pub proposal_id: String,
    pub region_ids: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegenerateAiConflictRegionsRequest {
    pub proposal_id: String,
    pub region_ids: Vec<String>,
    #[serde(default)]
    pub operation_id: String,
}

#[derive(Debug, Clone)]
struct CommitContext {
    branch: String,
    workflow: AiCommitWorkflow,
    existing_message: String,
    subject_limit: u32,
    path_list: String,
    excluded_files: Vec<String>,
    recent_messages: String,
    diff: String,
    staged_snapshot: md5::Digest,
}

#[derive(Debug, Clone)]
struct WritingContext {
    files: Vec<String>,
    excluded_files: Vec<String>,
    content: String,
    snapshot: md5::Digest,
}

#[derive(Debug, Clone)]
struct ConflictRegion {
    id: String,
    start: usize,
    end: usize,
    prompt: String,
    original: String,
    ours: String,
    theirs: String,
    ancestor: Option<String>,
}

struct PreparedConflict {
    repository: PathBuf,
    original_bytes: Vec<u8>,
    operation: &'static str,
    unmerged_index: Vec<u8>,
    regions: Vec<ConflictRegion>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelConflictResponse {
    regions: Vec<ModelConflictReplacement>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelConflictReplacement {
    id: String,
    replacement: String,
    explanation: String,
}

async fn configuration_view(state: &AppState) -> Result<AiConfigurationView, AiError> {
    let settings = state.git_service.get_settings();
    configuration_view_for_settings(state, settings).await
}

async fn configuration_view_for_settings(
    state: &AppState,
    settings: crate::git::types::Settings,
) -> Result<AiConfigurationView, AiError> {
    let configuration = state.ai_extension.environment.resolve(&settings)?;
    let (chat_gpt_account, chat_gpt_error) = if configuration.provider == AiProvider::ChatGpt {
        let result = match chatgpt_accounts(state) {
            Ok(accounts) => accounts.accounts().await,
            Err(error) => Err(error),
        };
        match result {
            Ok(accounts) => {
                let profile = settings.extensions.ai.selected_profile();
                let mut account = accounts.into_iter().find(|account| {
                    Some(&account.id)
                        == profile.and_then(|profile| profile.chat_gpt_account_id.as_ref())
                });
                if profile.is_some_and(|profile| profile.chat_gpt_disconnected) {
                    if let Some(account) = &mut account {
                        account.signed_in = false;
                        account.plan_enabled = false;
                    }
                }
                (account, None)
            }
            Err(error) => (None, Some(error)),
        }
    } else {
        (None, None)
    };
    let has_api_key = if matches!(
        configuration.provider,
        AiProvider::Disabled | AiProvider::ChatGpt
    ) {
        false
    } else {
        read_api_key(state, &configuration, true).await?.is_some()
    };
    let insecure_transport =
        Url::parse(&configuration.endpoint).is_ok_and(|url| url.scheme() == "http");
    let configured = validate_effective_configuration(&configuration, true).is_ok()
        && (has_api_key
            || api_key_optional(&configuration)
            || chat_gpt_account
                .as_ref()
                .is_some_and(|account| account.signed_in && account.plan_enabled));
    let consent_required = configuration
        .consent_key()
        .is_ok_and(|key| !settings.extensions.ai.consented_destinations.contains(&key));
    Ok(AiConfigurationView {
        chat_gpt_account,
        chat_gpt_error,
        enabled: configuration.enabled,
        selected_profile_id: settings.extensions.ai.selected_profile_id,
        profiles: settings.extensions.ai.profiles,
        provider: configuration.provider,
        endpoint: configuration.endpoint,
        model: configuration.model,
        commit_message_model: configuration.commit_message_model,
        reasoning_preference: configuration.reasoning_preference,
        effort_capability: configuration.effort_capability,
        commit_context_limit_kib: configuration.commit_context_limit_kib,
        conflict_context_limit_kib: configuration.conflict_context_limit_kib,
        commit_message_max_tokens: configuration.commit_message_max_tokens,
        conflict_resolution_max_tokens: configuration.conflict_resolution_max_tokens,
        commit_message_prompt: configuration.commit_message_prompt,
        conflict_resolution_prompt: configuration.conflict_resolution_prompt,
        include_commit_history: configuration.include_commit_history,
        has_api_key,
        credential_managed_by_environment: configuration.environment_api_key,
        configured,
        insecure_transport,
        sources: configuration.sources,
        environment_fields: configuration.environment_fields,
        consent_required,
    })
}

fn require_consent(
    state: &AppState,
    configuration: &EffectiveAiConfiguration,
) -> Result<(), AiError> {
    let key = configuration.consent_key()?;
    if state
        .git_service
        .get_settings()
        .extensions
        .ai
        .consented_destinations
        .contains(&key)
    {
        Ok(())
    } else {
        Err(AiError::with_detail(
            "consentRequired",
            configuration.destination_authority()?,
        ))
    }
}

fn repository_context_options(
    state: &AppState,
    repo_path: &str,
    configuration: &EffectiveAiConfiguration,
) -> (bool, Vec<String>) {
    let settings = state.git_service.get_settings();
    let repository_key = Path::new(repo_path)
        .canonicalize()
        .ok()
        .map(|path| path.to_string_lossy().to_string());
    let policy = repository_key
        .as_ref()
        .and_then(|key| settings.extensions.ai.repository_policies.get(key))
        .or_else(|| settings.extensions.ai.repository_policies.get(repo_path));
    let include_history = policy
        .and_then(|policy| policy.include_commit_history)
        .unwrap_or(configuration.include_commit_history);
    let mut exclusions = configuration.global_exclusions.clone();
    if let Some(policy) = policy {
        exclusions.extend(policy.exclusions.clone());
    }
    (include_history, exclusions)
}

fn repository_policy(state: &AppState, repo_path: &str) -> AiRepositoryPolicy {
    let settings = state.git_service.get_settings();
    let repository_key = Path::new(repo_path)
        .canonicalize()
        .ok()
        .map(|path| path.to_string_lossy().to_string());
    repository_key
        .as_ref()
        .and_then(|key| settings.extensions.ai.repository_policies.get(key))
        .or_else(|| settings.extensions.ai.repository_policies.get(repo_path))
        .cloned()
        .unwrap_or_default()
}

fn read_repository_prompt(repo_path: &str, prompt_path: &str) -> Result<Option<String>, AiError> {
    if prompt_path.is_empty() {
        return Ok(None);
    }
    let path = safe_repository_file(repo_path, prompt_path)?;
    let file = std::fs::File::open(path).map_err(|_| AiError::new("promptFileUnavailable"))?;
    let mut bytes = Vec::new();
    file.take(MAX_GIT_METADATA_OUTPUT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| AiError::new("promptFileUnavailable"))?;
    if bytes.len() > MAX_GIT_METADATA_OUTPUT_BYTES {
        return Err(AiError::new("promptFileTooLarge"));
    }
    let prompt = String::from_utf8(bytes).map_err(|_| AiError::new("promptFileUnavailable"))?;
    let prompt = prompt.trim();
    if prompt.is_empty() {
        return Err(AiError::new("promptFileUnavailable"));
    }
    Ok(Some(prompt.to_string()))
}

async fn apply_repository_prompts(
    state: &AppState,
    repo_path: &str,
    configuration: &mut EffectiveAiConfiguration,
    task: AiTask,
) -> Result<(), AiError> {
    let policy = repository_policy(state, repo_path);
    match task {
        AiTask::CommitMessage => {
            if !configuration
                .environment_fields
                .iter()
                .any(|field| field == "commitMessagePrompt")
            {
                let repository = repo_path.to_string();
                let prompt_path = policy.commit_prompt_file;
                let prompt = tauri::async_runtime::spawn_blocking(move || {
                    read_repository_prompt(&repository, &prompt_path)
                })
                .await
                .map_err(|_| AiError::new("promptFileUnavailable"))??;
                if let Some(prompt) = prompt {
                    configuration.commit_message_prompt = prompt;
                }
            }
        }
        AiTask::ConflictResolution => {
            if !configuration
                .environment_fields
                .iter()
                .any(|field| field == "conflictResolutionPrompt")
            {
                let repository = repo_path.to_string();
                let prompt_path = policy.conflict_prompt_file;
                let prompt = tauri::async_runtime::spawn_blocking(move || {
                    read_repository_prompt(&repository, &prompt_path)
                })
                .await
                .map_err(|_| AiError::new("promptFileUnavailable"))??;
                if let Some(prompt) = prompt {
                    configuration.conflict_resolution_prompt = prompt;
                }
            }
        }
        AiTask::ConnectionTest | AiTask::Writing => {}
    }
    Ok(())
}

fn validate_configuration(request: &SaveAiConfigurationRequest) -> Result<(), AiError> {
    if request.provider == AiProvider::ChatGpt
        && ((!request.endpoint.is_empty() && request.endpoint != "https://api.openai.com/v1")
            || request.api_key.is_some()
            || request
                .api_style
                .is_some_and(|style| style != AiApiStyle::Responses)
            || request
                .auth_mode
                .is_some_and(|mode| mode != AiAuthMode::Bearer)
            || request
                .request_path
                .as_deref()
                .is_some_and(|path| !path.is_empty() && path != "/responses")
            || request
                .models_path
                .as_deref()
                .is_some_and(|path| !path.is_empty() && path != "/models")
            || request
                .auth_header
                .as_deref()
                .is_some_and(|header| !header.is_empty() && header != "Authorization")
            || request
                .max_tokens_field
                .as_deref()
                .is_some_and(|field| !field.is_empty()))
    {
        return Err(AiError::new("chatGptConfigurationInvalid"));
    }
    let endpoint = request.endpoint.trim().to_string();
    if request.provider == AiProvider::Disabled {
        return Ok(());
    }
    if endpoint.is_empty() && request.provider.default_endpoint().is_empty() {
        return Err(AiError::new("endpointRequired"));
    }
    if !endpoint.is_empty() {
        crate::ai::validate_endpoint(&endpoint)?;
    }
    for path in [
        request.request_path.as_deref(),
        request.models_path.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if !path.is_empty() && (!path.starts_with('/') || path.contains(['?', '#'])) {
            return Err(AiError::new("routeInvalid"));
        }
    }
    if request.provider == AiProvider::OpenRouter {
        let settings = request.open_router.as_ref().cloned().unwrap_or_default();
        for value in [&settings.max_prompt_price, &settings.max_completion_price] {
            if !value.is_empty()
                && value
                    .parse::<f64>()
                    .ok()
                    .is_none_or(|price| !price.is_finite() || price < 0.0)
            {
                return Err(AiError::new("routeInvalid"));
            }
        }
        for value in [
            &settings.preferred_max_latency,
            &settings.preferred_min_throughput,
        ] {
            if !value.is_empty()
                && value
                    .parse::<f64>()
                    .ok()
                    .is_none_or(|preference| !preference.is_finite() || preference <= 0.0)
            {
                return Err(AiError::new("routeInvalid"));
            }
        }
        for provider in settings
            .preferred_providers
            .iter()
            .chain(&settings.allowed_providers)
            .chain(&settings.ignored_providers)
        {
            if provider.is_empty() || provider.len() > 128 || provider.chars().any(char::is_control)
            {
                return Err(AiError::new("routeInvalid"));
            }
        }
    }
    Ok(())
}

fn validate_effective_configuration(
    configuration: &EffectiveAiConfiguration,
    require_model: bool,
) -> Result<(), AiError> {
    if !configuration.enabled || configuration.provider == AiProvider::Disabled {
        return Err(AiError::new("notConfigured"));
    }
    configuration.endpoint_url()?;
    configuration.validate_chatgpt_route()?;
    if require_model && configuration.model.trim().is_empty() {
        return Err(AiError::new("modelRequired"));
    }
    if configuration.provider == AiProvider::AzureOpenAi
        && configuration.azure_deployment.trim().is_empty()
    {
        return Err(AiError::new("deploymentRequired"));
    }
    Ok(())
}

fn profile_id(request: &SaveAiConfigurationRequest, current: Option<&AiProfile>) -> String {
    request
        .profile_id
        .as_deref()
        .map(str::trim)
        .filter(|id| {
            !id.is_empty()
                && id
                    .chars()
                    .all(|character| character == '-' || character.is_ascii_alphanumeric())
        })
        .map(str::to_string)
        .or_else(|| current.map(|profile| profile.id.clone()))
        .unwrap_or_else(|| {
            let timestamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            format!("profile-{timestamp:x}")
        })
}

fn profile_from_request(
    request: &SaveAiConfigurationRequest,
    current: Option<&AiProfile>,
) -> AiProfile {
    let mut profile = current.cloned().unwrap_or_default();
    profile.id = profile_id(request, current);
    if let Some(name) = &request.profile_name {
        profile.name = name.trim().to_string();
    }
    let destination_changed = profile.provider != request.provider
        || profile.endpoint.trim() != request.endpoint.trim()
        || profile.model.trim() != request.model.trim();
    profile.provider = request.provider;
    if profile.provider != AiProvider::ChatGpt
        || current.is_none_or(|current| current.provider != AiProvider::ChatGpt)
    {
        profile.chat_gpt_account_id = None;
        profile.chat_gpt_disconnected = false;
    }
    profile.endpoint = request.endpoint.trim().to_string();
    profile.model = request.model.trim().to_string();
    if let Some(value) = &request.commit_message_model {
        profile.commit_message_model = value.trim().to_string();
    }
    profile.reasoning_preference = request.reasoning_preference;
    if destination_changed {
        profile.effort_capability = AiEffortCapability::Unknown;
    }
    if let Some(value) = request.api_style {
        profile.api_style = value;
    }
    if let Some(value) = &request.request_path {
        profile.request_path = value.trim().to_string();
    }
    if let Some(value) = &request.models_path {
        profile.models_path = value.trim().to_string();
    }
    if let Some(value) = request.auth_mode {
        profile.auth_mode = value;
    }
    if let Some(value) = &request.auth_header {
        profile.auth_header = value.trim().to_string();
    }
    if let Some(value) = &request.max_tokens_field {
        profile.max_tokens_field = value.trim().to_string();
    }
    if let Some(value) = &request.azure_deployment {
        profile.azure_deployment = value.trim().to_string();
    }
    if let Some(value) = &request.azure_api_version {
        profile.azure_api_version = value.trim().to_string();
    }
    if let Some(value) = &request.open_router {
        profile.open_router = value.clone();
    }
    if profile.provider == AiProvider::ChatGpt {
        profile.endpoint = "https://api.openai.com/v1".to_string();
        profile.api_style = AiApiStyle::Responses;
        profile.request_path = "/responses".to_string();
        profile.models_path = "/models".to_string();
        profile.auth_mode = AiAuthMode::Bearer;
        profile.auth_header = "Authorization".to_string();
        profile.max_tokens_field.clear();
        profile.extra_headers.clear();
    }
    profile
}

fn requested_profile<'a>(
    request: &SaveAiConfigurationRequest,
    settings: &'a AiExtensionSettings,
) -> Option<&'a AiProfile> {
    request
        .profile_id
        .as_deref()
        .and_then(|id| settings.profiles.iter().find(|profile| profile.id == id))
}

async fn read_api_key(
    state: &AppState,
    configuration: &EffectiveAiConfiguration,
    migrate_legacy: bool,
) -> Result<Option<String>, AiError> {
    if configuration.provider == AiProvider::ChatGpt {
        return Ok(None);
    }
    if let Some(api_key) = state
        .ai_extension
        .environment
        .api_key(configuration.provider, configuration.auth_mode)
    {
        return Ok(Some(api_key));
    }
    let scope = configuration.credential_scope()?;
    let is_migrated_profile = configuration.profile_id == "migrated-default";
    let credentials = Arc::clone(&state.ai_extension.credentials);
    tauri::async_runtime::spawn_blocking(move || {
        if let Some(api_key) = credentials.read_api_key(&scope)? {
            return Ok(Some(api_key));
        }
        if migrate_legacy && is_migrated_profile {
            if let Some(api_key) = credentials.read_legacy_api_key()? {
                credentials.set_api_key(&scope, &api_key)?;
                credentials.clear_legacy_api_key()?;
                return Ok(Some(api_key));
            }
        }
        Ok(None)
    })
    .await
    .map_err(|_| AiError::new("credentialStoreUnavailable"))?
}

async fn write_api_key(
    state: &AppState,
    configuration: &EffectiveAiConfiguration,
    api_key: String,
) -> Result<(), AiError> {
    if configuration.provider == AiProvider::ChatGpt {
        return Err(AiError::new("chatGptConfigurationInvalid"));
    }
    if configuration.environment_api_key {
        return Err(AiError::new("environmentManaged"));
    }
    let scope = configuration.credential_scope()?;
    let credentials = Arc::clone(&state.ai_extension.credentials);
    tauri::async_runtime::spawn_blocking(move || credentials.set_api_key(&scope, api_key.trim()))
        .await
        .map_err(|_| AiError::new("credentialStoreUnavailable"))?
}

async fn clear_api_key_for(
    state: &AppState,
    configuration: &EffectiveAiConfiguration,
) -> Result<(), AiError> {
    if configuration.environment_api_key {
        return Err(AiError::new("environmentManaged"));
    }
    let scope = configuration.credential_scope()?;
    let credentials = Arc::clone(&state.ai_extension.credentials);
    tauri::async_runtime::spawn_blocking(move || credentials.clear_api_key(&scope))
        .await
        .map_err(|_| AiError::new("credentialStoreUnavailable"))?
}

async fn read_stored_api_key_for(
    state: &AppState,
    configuration: &EffectiveAiConfiguration,
) -> Result<Option<String>, AiError> {
    if configuration.provider == AiProvider::ChatGpt {
        return Ok(None);
    }
    let scope = configuration.credential_scope()?;
    let credentials = Arc::clone(&state.ai_extension.credentials);
    tauri::async_runtime::spawn_blocking(move || credentials.read_api_key(&scope))
        .await
        .map_err(|_| AiError::new("credentialStoreUnavailable"))?
}

async fn write_stored_api_key_for(
    state: &AppState,
    configuration: &EffectiveAiConfiguration,
    api_key: String,
) -> Result<(), AiError> {
    let scope = configuration.credential_scope()?;
    let credentials = Arc::clone(&state.ai_extension.credentials);
    tauri::async_runtime::spawn_blocking(move || credentials.set_api_key(&scope, &api_key))
        .await
        .map_err(|_| AiError::new("credentialStoreUnavailable"))?
}

async fn clear_stored_api_key_for(
    state: &AppState,
    configuration: &EffectiveAiConfiguration,
) -> Result<(), AiError> {
    if configuration.provider == AiProvider::ChatGpt {
        return Ok(());
    }
    let scope = configuration.credential_scope()?;
    let credentials = Arc::clone(&state.ai_extension.credentials);
    tauri::async_runtime::spawn_blocking(move || credentials.clear_api_key(&scope))
        .await
        .map_err(|_| AiError::new("credentialStoreUnavailable"))?
}

fn emit_configuration_updated(app: &tauri::AppHandle) {
    drop(app.emit("ai-configuration-updated", ()));
    crate::instance_coordinator::broadcast_settings_updated();
}

#[tauri::command]
pub async fn get_ai_configuration(
    profile_id: Option<String>,
    state: tauri::State<'_, AppState>,
) -> Result<AiConfigurationView, AiError> {
    let mut settings = state.git_service.get_settings();
    if let Some(profile_id) = profile_id {
        if !settings
            .extensions
            .ai
            .profiles
            .iter()
            .any(|profile| profile.id == profile_id)
        {
            return Err(AiError::new("profileNotFound"));
        }
        settings.extensions.ai.selected_profile_id = profile_id;
    }
    configuration_view_for_settings(&state, settings).await
}

#[tauri::command]
pub async fn save_ai_configuration(
    request: SaveAiConfigurationRequest,
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<AiConfigurationView, AiError> {
    validate_configuration(&request)?;
    if request
        .api_key
        .as_deref()
        .is_some_and(|api_key| api_key.trim().is_empty())
    {
        return Err(AiError::new("apiKeyRequired"));
    }
    let current = state.git_service.get_settings();
    let current_profile = requested_profile(&request, &current.extensions.ai);
    let profile = profile_from_request(&request, current_profile);
    let enabled = request.enabled.unwrap_or(current.extensions.ai.enabled);
    let mut proposed = current.clone();
    proposed.extensions.ai.enabled = enabled;
    proposed.extensions.ai.selected_profile_id = profile.id.clone();
    if let Some(existing) = proposed
        .extensions
        .ai
        .profiles
        .iter_mut()
        .find(|existing| existing.id == profile.id)
    {
        *existing = profile.clone();
    } else {
        proposed.extensions.ai.profiles.push(profile.clone());
    }
    let proposed_configuration = state.ai_extension.environment.resolve(&proposed)?;
    if proposed_configuration
        .environment_fields
        .iter()
        .any(|field| {
            matches!(
                field.as_str(),
                "enabled"
                    | "provider"
                    | "endpoint"
                    | "model"
                    | "commitMessageModel"
                    | "reasoningPreference"
            )
        })
    {
        return Err(AiError::new("environmentManaged"));
    }
    let current_configuration = current_profile.and_then(|profile| {
        let mut current_profile_settings = current.clone();
        current_profile_settings.extensions.ai.selected_profile_id = profile.id.clone();
        state
            .ai_extension
            .environment
            .resolve(&current_profile_settings)
            .ok()
    });
    let destination_changed = current_configuration.as_ref().is_some_and(|current| {
        current.credential_scope().ok() != proposed_configuration.credential_scope().ok()
    });
    let previous_destination_key = if destination_changed {
        let current_configuration = current_configuration.as_ref().unwrap();
        read_stored_api_key_for(&state, current_configuration).await?
    } else {
        None
    };
    let previous_api_key = if request.api_key.is_some() {
        read_stored_api_key_for(&state, &proposed_configuration).await?
    } else {
        None
    };
    if destination_changed {
        clear_stored_api_key_for(&state, current_configuration.as_ref().unwrap()).await?;
    }
    if let Some(api_key) = request.api_key.as_deref() {
        if let Err(error) =
            write_api_key(&state, &proposed_configuration, api_key.to_string()).await
        {
            if let (Some(current_configuration), Some(previous_destination_key)) = (
                current_configuration.as_ref(),
                previous_destination_key.as_ref(),
            ) {
                write_stored_api_key_for(
                    &state,
                    current_configuration,
                    previous_destination_key.clone(),
                )
                .await?;
            }
            return Err(error);
        }
    }
    let save_result = state.git_service.save_ai_profile(enabled, profile);
    if save_result.is_err() {
        if request.api_key.is_some() {
            if let Some(previous_api_key) = previous_api_key {
                write_stored_api_key_for(&state, &proposed_configuration, previous_api_key).await?;
            } else {
                clear_stored_api_key_for(&state, &proposed_configuration).await?;
            }
        }
        if let (Some(current_configuration), Some(previous_destination_key)) = (
            current_configuration.as_ref(),
            previous_destination_key.as_ref(),
        ) {
            write_stored_api_key_for(
                &state,
                current_configuration,
                previous_destination_key.clone(),
            )
            .await?;
        }
    }
    save_result.map_err(|_| AiError::new("configurationWriteFailed"))?;
    emit_configuration_updated(&app);
    configuration_view(&state).await
}

#[tauri::command]
pub async fn set_ai_api_key(
    api_key: String,
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<AiConfigurationView, AiError> {
    let key = api_key.trim();
    if key.is_empty() {
        return Err(AiError::new("apiKeyRequired"));
    }
    let settings = state.git_service.get_settings();
    let configuration = state.ai_extension.environment.resolve(&settings)?;
    write_api_key(&state, &configuration, key.to_string()).await?;
    emit_configuration_updated(&app);
    configuration_view(&state).await
}

#[tauri::command]
pub async fn clear_ai_api_key(
    profile_id: Option<String>,
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<AiConfigurationView, AiError> {
    let mut settings = state.git_service.get_settings();
    if let Some(profile_id) = profile_id {
        if !settings
            .extensions
            .ai
            .profiles
            .iter()
            .any(|profile| profile.id == profile_id)
        {
            return Err(AiError::new("profileNotFound"));
        }
        settings.extensions.ai.selected_profile_id = profile_id;
    }
    let configuration = state.ai_extension.environment.resolve(&settings)?;
    clear_api_key_for(&state, &configuration).await?;
    emit_configuration_updated(&app);
    configuration_view_for_settings(&state, settings).await
}

#[tauri::command]
pub async fn connect_openrouter(
    callback_message: String,
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<AiConfigurationView, AiError> {
    if state
        .ai_extension
        .openrouter_oauth_active
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err(AiError::new("openRouterOAuthInProgress"));
    }
    let result = connect_openrouter_inner(callback_message, &state, &app).await;
    state
        .ai_extension
        .openrouter_oauth_active
        .store(false, Ordering::Release);
    result
}

async fn connect_openrouter_inner(
    callback_message: String,
    state: &AppState,
    app: &tauri::AppHandle,
) -> Result<AiConfigurationView, AiError> {
    let settings = state.git_service.get_settings();
    let configuration = state.ai_extension.environment.resolve(&settings)?;
    if configuration.provider != AiProvider::OpenRouter {
        return Err(AiError::new("openRouterOAuthProviderRequired"));
    }
    if configuration.environment_api_key {
        return Err(AiError::new("environmentManaged"));
    }
    let endpoint = configuration.endpoint_url()?;
    if !openrouter_oauth_endpoint_allowed(&endpoint) {
        return Err(AiError::new("openRouterOAuthOfficialEndpointRequired"));
    }
    let runtime = state
        .ai_extension
        .runtime
        .as_ref()
        .ok_or_else(|| AiError::new("network"))?;
    let api_key = crate::ai::openrouter_oauth::authorise(runtime, app, callback_message).await?;
    write_api_key(state, &configuration, api_key).await?;
    emit_configuration_updated(app);
    configuration_view(state).await
}

fn openrouter_oauth_endpoint_allowed(endpoint: &Url) -> bool {
    endpoint.origin().ascii_serialization() == "https://openrouter.ai"
}

fn chatgpt_accounts(state: &AppState) -> Result<&Arc<super::chatgpt::ChatGptAccounts>, AiError> {
    state
        .ai_extension
        .runtime
        .as_ref()
        .and_then(|runtime| runtime.chatgpt.get())
        .ok_or_else(|| AiError::new("chatGptStorageFailed"))
}

async fn require_chatgpt_account(
    state: &AppState,
    configuration: &EffectiveAiConfiguration,
) -> Result<(), AiError> {
    let id = configuration
        .chat_gpt_account_id
        .as_deref()
        .ok_or_else(|| AiError::new("chatGptSignInRequired"))?;
    let account = chatgpt_accounts(state)?
        .accounts()
        .await?
        .into_iter()
        .find(|account| account.id == id)
        .ok_or_else(|| AiError::new("chatGptSignInRequired"))?;
    if !account.signed_in {
        return Err(AiError::new("chatGptSignInRequired"));
    }
    if !account.plan_enabled {
        return Err(AiError::new("chatGptPlanDisabled"));
    }
    Ok(())
}

fn chatgpt_profile_settings(
    state: &AppState,
    profile_id: &str,
) -> Result<crate::git::types::Settings, AiError> {
    let mut settings = state.git_service.get_settings();
    if !settings
        .extensions
        .ai
        .profiles
        .iter()
        .any(|profile| profile.id == profile_id && profile.provider == AiProvider::ChatGpt)
    {
        return Err(AiError::new("profileNotFound"));
    }
    settings.extensions.ai.selected_profile_id = profile_id.to_string();
    let configuration = state.ai_extension.environment.resolve(&settings)?;
    if configuration.provider != AiProvider::ChatGpt {
        return Err(AiError::new("environmentManaged"));
    }
    configuration.validate_chatgpt_route()?;
    Ok(settings)
}

#[tauri::command]
pub async fn connect_chatgpt(
    profile_id: String,
    reconsent: bool,
    callback_message: String,
    operation_id: String,
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<AiConfigurationView, AiError> {
    let cancellation = state.ai_extension.operations.begin(&operation_id)?;
    let result = async {
        let _connection_guard = tokio::select! {
            guard = state.ai_extension.chatgpt_connection_lock.lock() => guard,
            _ = cancellation.cancelled() => return Err(AiError::new("operationCancelled")),
        };
        let settings = chatgpt_profile_settings(&state, &profile_id)?;
        let profile = settings
            .extensions
            .ai
            .selected_profile()
            .ok_or_else(|| AiError::new("profileNotFound"))?;
        let account_id = profile.chat_gpt_account_id.clone();
        let disconnected = profile.chat_gpt_disconnected;
        let runtime = state
            .ai_extension
            .runtime
            .as_ref()
            .ok_or_else(|| AiError::new("network"))?;
        let result = chatgpt_accounts(&state)?
            .connect(
                &runtime.client,
                &app,
                account_id.as_deref(),
                reconsent,
                callback_message,
                cancellation.clone(),
            )
            .await;
        let account = result?;
        if cancellation.is_cancelled() {
            return Err(AiError::new("operationCancelled"));
        }
        chatgpt_profile_settings(&state, &profile_id)?;
        let account_id = account.id;
        state
            .git_service
            .set_ai_profile_chatgpt_account(
                &profile_id,
                account_id.clone(),
                settings
                    .extensions
                    .ai
                    .selected_profile()
                    .and_then(|profile| profile.chat_gpt_account_id.as_deref()),
                disconnected,
            )
            .map_err(|error| {
                AiError::new(if error == "operationCancelled" {
                    "operationCancelled"
                } else {
                    "configurationWriteFailed"
                })
            })?;
        emit_configuration_updated(&app);
        configuration_view_for_settings(&state, chatgpt_profile_settings(&state, &profile_id)?)
            .await
    }
    .await;
    state.ai_extension.operations.finish(&operation_id);
    result
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatGptSignOutResult {
    pub revocation_confirmed: bool,
}

#[tauri::command]
pub async fn disconnect_chatgpt(
    profile_id: String,
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<ChatGptSignOutResult, AiError> {
    let _connection_guard = state.ai_extension.chatgpt_connection_lock.lock().await;
    let settings = chatgpt_profile_settings(&state, &profile_id)?;
    let account_id = settings
        .extensions
        .ai
        .selected_profile()
        .and_then(|profile| profile.chat_gpt_account_id.clone());
    let updated = state
        .git_service
        .disconnect_ai_profile_chatgpt(&profile_id)
        .map_err(|_| AiError::new("configurationWriteFailed"))?;
    emit_configuration_updated(&app);
    state.ai_extension.operations.cancel_profile(&profile_id)?;
    let shared = updated.extensions.ai.profiles.iter().any(|profile| {
        profile.provider == AiProvider::ChatGpt
            && !profile.chat_gpt_disconnected
            && profile.chat_gpt_account_id == account_id
            && account_id.is_some()
    });
    let revocation_confirmed = if let Some(account_id) = account_id.filter(|_| !shared) {
        let runtime = state
            .ai_extension
            .runtime
            .as_ref()
            .ok_or_else(|| AiError::new("network"))?;
        chatgpt_accounts(&state)?
            .sign_out(&runtime.client, &account_id)
            .await?
    } else {
        true
    };
    Ok(ChatGptSignOutResult {
        revocation_confirmed,
    })
}

#[tauri::command]
pub async fn acknowledge_chatgpt_plan(
    account_id: String,
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<(), AiError> {
    chatgpt_accounts(&state)?
        .acknowledge_plan(&account_id)
        .await?;
    emit_configuration_updated(&app);
    Ok(())
}

#[tauri::command]
pub async fn grant_ai_consent(
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<AiConfigurationView, AiError> {
    let settings = state.git_service.get_settings();
    let configuration = state.ai_extension.environment.resolve(&settings)?;
    validate_effective_configuration(&configuration, false)?;
    state
        .git_service
        .grant_ai_destination_consent(configuration.consent_key()?)
        .map_err(|_| AiError::new("configurationWriteFailed"))?;
    emit_configuration_updated(&app);
    configuration_view(&state).await
}

fn normalise_repository_policy(policy: &mut AiRepositoryPolicy) -> Result<(), AiError> {
    if policy.exclusions.len() > 100 {
        return Err(AiError::new("invalidRepositoryPolicy"));
    }
    policy.exclusions = std::mem::take(&mut policy.exclusions)
        .into_iter()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .collect();
    if policy
        .exclusions
        .iter()
        .any(|value| value.len() > 256 || value.chars().any(char::is_control))
        || !valid_optional_repository_path(&policy.commit_prompt_file)
        || !valid_optional_repository_path(&policy.conflict_prompt_file)
    {
        return Err(AiError::new("invalidRepositoryPolicy"));
    }
    policy.default_commit_type = policy.default_commit_type.trim().to_string();
    policy.default_commit_scope = policy.default_commit_scope.trim().to_string();
    policy.default_language = policy.default_language.trim().to_string();
    if validate_commit_control(&policy.default_commit_type, 32).is_err()
        || validate_commit_control(&policy.default_commit_scope, 64).is_err()
        || validate_commit_control(&policy.default_language, 64).is_err()
    {
        return Err(AiError::new("invalidRepositoryPolicy"));
    }
    policy.commit_prompt_file = policy.commit_prompt_file.trim().to_string();
    policy.conflict_prompt_file = policy.conflict_prompt_file.trim().to_string();
    if let Some(mode) = policy.commit_message_mode {
        policy.conventional_commits = mode == AiCommitMessageMode::ConventionalCommits;
    }
    Ok(())
}

#[tauri::command]
pub async fn set_ai_repository_policy(
    mut request: SetAiRepositoryPolicyRequest,
    state: tauri::State<'_, AppState>,
) -> Result<(), AiError> {
    normalise_repository_policy(&mut request.policy)?;
    let repository = tauri::async_runtime::spawn_blocking(move || {
        Path::new(&request.repo_path)
            .canonicalize()
            .map(|path| (path.to_string_lossy().to_string(), request.policy))
            .map_err(|_| AiError::new("invalidRepository"))
    })
    .await
    .map_err(|_| AiError::new("invalidRepository"))??;
    state
        .git_service
        .set_ai_repository_policy(repository.0, repository.1)
        .map_err(|_| AiError::new("configurationWriteFailed"))?;
    Ok(())
}

fn valid_optional_repository_path(value: &str) -> bool {
    let value = value.trim();
    value.is_empty()
        || (value.len() <= 512
            && !value.chars().any(char::is_control)
            && !Path::new(value).is_absolute()
            && Path::new(value)
                .components()
                .all(|part| matches!(part, Component::Normal(_))))
}

#[tauri::command]
pub async fn get_ai_repository_policy(
    repo_path: String,
    state: tauri::State<'_, AppState>,
) -> Result<AiRepositoryPolicy, AiError> {
    let repository = tauri::async_runtime::spawn_blocking(move || {
        Path::new(&repo_path)
            .canonicalize()
            .map(|path| path.to_string_lossy().to_string())
            .map_err(|_| AiError::new("invalidRepository"))
    })
    .await
    .map_err(|_| AiError::new("invalidRepository"))??;
    Ok(state
        .git_service
        .get_settings()
        .extensions
        .ai
        .repository_policies
        .get(&repository)
        .cloned()
        .unwrap_or_default())
}

#[tauri::command]
pub fn set_ai_privacy_settings(
    mut request: SetAiPrivacySettingsRequest,
    state: tauri::State<'_, AppState>,
) -> Result<(), AiError> {
    let settings = state.git_service.get_settings();
    let configuration = state.ai_extension.environment.resolve(&settings)?;
    if configuration
        .environment_fields
        .iter()
        .any(|field| field == "includeCommitHistory")
    {
        request.include_commit_history = settings.extensions.ai.include_commit_history;
    }
    if request.global_exclusions.len() > 100 {
        return Err(AiError::new("invalidExclusion"));
    }
    let mut exclusions = Vec::with_capacity(request.global_exclusions.len());
    for exclusion in request.global_exclusions {
        let exclusion = exclusion.trim();
        if exclusion.is_empty() {
            continue;
        }
        if exclusion.len() > 256 || exclusion.chars().any(char::is_control) {
            return Err(AiError::new("invalidExclusion"));
        }
        if !exclusions.iter().any(|existing| existing == exclusion) {
            exclusions.push(exclusion.to_string());
        }
    }
    state
        .git_service
        .set_ai_privacy_settings(request.include_commit_history, exclusions)
        .map_err(|_| AiError::new("configurationWriteFailed"))?;
    Ok(())
}

async fn configured_settings(
    state: &AppState,
    require_model: bool,
    task: AiTask,
) -> Result<(EffectiveAiConfiguration, String), AiError> {
    let settings = state.git_service.get_settings();
    let mut configuration = state.ai_extension.environment.resolve(&settings)?;
    configuration.apply_task_model(task);
    validate_effective_configuration(&configuration, require_model)?;
    let key = if configuration.provider == AiProvider::ChatGpt {
        require_chatgpt_account(state, &configuration).await?;
        String::new()
    } else if api_key_optional(&configuration) {
        String::new()
    } else {
        read_api_key(state, &configuration, true)
            .await?
            .ok_or_else(|| AiError::new("notConfigured"))?
    };
    Ok((configuration, key))
}

fn require_unchanged_chatgpt_profile(
    state: &AppState,
    configuration: &EffectiveAiConfiguration,
) -> Result<(), AiError> {
    if configuration.provider == AiProvider::ChatGpt {
        let settings = state.git_service.get_settings();
        let current = settings
            .extensions
            .ai
            .profiles
            .iter()
            .find(|profile| profile.id == configuration.profile_id);
        if !current.is_some_and(|profile| {
            profile.provider == AiProvider::ChatGpt
                && !profile.chat_gpt_disconnected
                && profile.chat_gpt_account_id == configuration.chat_gpt_account_id
        }) {
            return Err(AiError::new("operationCancelled"));
        }
    }
    Ok(())
}

fn attach_chatgpt_operation(
    state: &AppState,
    operation_id: &str,
    configuration: &EffectiveAiConfiguration,
) -> Result<(), AiError> {
    if configuration.provider == AiProvider::ChatGpt {
        state
            .ai_extension
            .operations
            .attach_profile(operation_id, &configuration.profile_id)?;
        require_unchanged_chatgpt_profile(state, configuration)?;
    }
    Ok(())
}

#[tauri::command]
pub async fn test_ai_connection(
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<AiConnectionTestResult, AiError> {
    let (configuration, api_key) =
        configured_settings(&state, true, AiTask::ConnectionTest).await?;
    require_consent(&state, &configuration)?;
    let (result, capability) = run_connection_probe(&state, &configuration, &api_key).await?;
    if result.output_truncated {
        return Err(AiError::new("outputTruncated"));
    }
    if result.text.trim().is_empty() {
        return Err(AiError::new("invalidResponse"));
    }
    state
        .git_service
        .set_ai_effort_capability(&configuration.profile_id, capability.clone());
    emit_configuration_updated(&app);
    Ok(AiConnectionTestResult {
        effort_capability: capability,
        usage: result.usage,
        request_id: result.request_id,
        generation_id: result.generation_id,
        routed_provider: result.routed_provider,
        routed_model: result.routed_model,
    })
}

#[tauri::command]
pub async fn test_ai_connection_draft(
    request: SaveAiConfigurationRequest,
    state: tauri::State<'_, AppState>,
) -> Result<AiConnectionTestResult, AiError> {
    let (configuration, api_key) = draft_configuration(&request, &state, true).await?;
    let (result, capability) = run_connection_probe(&state, &configuration, &api_key).await?;
    if result.output_truncated || result.text.trim().is_empty() {
        return Err(AiError::new("invalidResponse"));
    }
    Ok(AiConnectionTestResult {
        effort_capability: capability,
        usage: result.usage,
        request_id: result.request_id,
        generation_id: result.generation_id,
        routed_provider: result.routed_provider,
        routed_model: result.routed_model,
    })
}

async fn run_connection_probe(
    state: &AppState,
    configuration: &EffectiveAiConfiguration,
    api_key: &str,
) -> Result<(ProviderResult, AiEffortCapability), AiError> {
    let operation_id = format!("connection-{}", operation_nonce());
    let cancellation = state.ai_extension.operations.begin(&operation_id)?;
    let result = async {
        attach_chatgpt_operation(state, &operation_id, configuration)?;
        let runtime = state
            .ai_extension
            .runtime
            .as_ref()
            .ok_or_else(|| AiError::new("network"))?;
        tokio::select! {
            _ = cancellation.cancelled() => Err(AiError::new("operationCancelled")),
            result = async {
                let discovered = discover_effort(runtime, configuration, api_key).await;
                let mut budget = AiRequestBudget::new();
                let (result, tested_capability) = run_provider(
                    runtime, configuration, api_key, "Return only the requested text.",
                    "Reply with OK only.", 64, AiTask::ConnectionTest, &mut budget,
                    Some(cancellation.clone()),
                ).await?;
                require_unchanged_chatgpt_profile(state, configuration)?;
                Ok((result, discovered.unwrap_or(tested_capability)))
            } => result,
        }
    }
    .await;
    state.ai_extension.operations.finish(&operation_id);
    result
}

async fn draft_configuration(
    request: &SaveAiConfigurationRequest,
    state: &AppState,
    require_model: bool,
) -> Result<(EffectiveAiConfiguration, String), AiError> {
    validate_configuration(&request)?;
    let current = state.git_service.get_settings();
    let current_profile = requested_profile(request, &current.extensions.ai);
    let profile = profile_from_request(&request, current_profile);
    let mut proposed = current;
    proposed.extensions.ai.enabled = request.enabled.unwrap_or(true);
    proposed.extensions.ai.selected_profile_id = profile.id.clone();
    if let Some(existing) = proposed
        .extensions
        .ai
        .profiles
        .iter_mut()
        .find(|existing| existing.id == profile.id)
    {
        *existing = profile;
    } else {
        proposed.extensions.ai.profiles.push(profile);
    }
    let configuration = state.ai_extension.environment.resolve(&proposed)?;
    validate_effective_configuration(&configuration, require_model)?;
    if configuration.provider == AiProvider::ChatGpt {
        require_chatgpt_account(state, &configuration).await?;
        return Ok((configuration, String::new()));
    }
    let api_key = if configuration.environment_api_key {
        state
            .ai_extension
            .environment
            .api_key(configuration.provider, configuration.auth_mode)
            .unwrap_or_default()
    } else if let Some(api_key) = request
        .api_key
        .as_deref()
        .filter(|key| !key.trim().is_empty())
    {
        api_key.to_string()
    } else {
        read_api_key(&state, &configuration, false)
            .await?
            .unwrap_or_default()
    };
    if api_key.is_empty() && !api_key_optional(&configuration) {
        return Err(AiError::new("apiKeyRequired"));
    }
    Ok((configuration, api_key))
}

#[tauri::command]
pub async fn discover_ai_models_draft(
    request: SaveAiConfigurationRequest,
    query: AiModelQuery,
    state: tauri::State<'_, AppState>,
) -> Result<AiModelPage, AiError> {
    let (configuration, api_key) = draft_configuration(&request, &state, false).await?;
    let runtime = state
        .ai_extension
        .runtime
        .as_ref()
        .ok_or_else(|| AiError::new("network"))?;
    discover_models(runtime, &configuration, &api_key, &query).await
}

#[tauri::command]
pub async fn discover_ai_model_details_draft(
    request: DiscoverAiModelDetailsRequest,
    state: tauri::State<'_, AppState>,
) -> Result<AiModelInfo, AiError> {
    let (configuration, api_key) =
        draft_configuration(&request.configuration, &state, false).await?;
    let runtime = state
        .ai_extension
        .runtime
        .as_ref()
        .ok_or_else(|| AiError::new("network"))?;
    let result =
        discover_openrouter_model_details(runtime, &configuration, &api_key, &request.model_id)
            .await;
    if result.is_ok() {
        let _ = state
            .git_service
            .update_structured_output_modes(runtime.structured_output_modes());
    }
    result
}

#[tauri::command]
pub async fn discover_ai_models(
    query: AiModelQuery,
    state: tauri::State<'_, AppState>,
) -> Result<AiModelPage, AiError> {
    let (configuration, api_key) =
        configured_settings(&state, false, AiTask::ConnectionTest).await?;
    let runtime = state
        .ai_extension
        .runtime
        .as_ref()
        .ok_or_else(|| AiError::new("network"))?;
    discover_models(runtime, &configuration, &api_key, &query).await
}

#[tauri::command]
pub async fn delete_ai_profile(
    profile_id: String,
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<AiConfigurationView, AiError> {
    let settings = state.git_service.get_settings();
    let profile = settings
        .extensions
        .ai
        .profiles
        .iter()
        .find(|profile| profile.id == profile_id)
        .cloned()
        .ok_or_else(|| AiError::new("profileNotFound"))?;
    let mut profile_settings = settings.clone();
    profile_settings.extensions.ai.selected_profile_id = profile.id.clone();
    let configuration = state.ai_extension.environment.resolve(&profile_settings)?;
    let previous_key = read_stored_api_key_for(&state, &configuration).await?;
    clear_stored_api_key_for(&state, &configuration).await?;
    let result = state
        .git_service
        .delete_ai_profile(&profile_id)
        .map_err(|_| AiError::new("configurationWriteFailed"));
    if result.is_err() {
        if let Some(previous_key) = previous_key {
            write_stored_api_key_for(&state, &configuration, previous_key).await?;
        }
    }
    result?;
    if let Ok(key) = structured_output_cache_key(&configuration) {
        if let Some(runtime) = &state.ai_extension.runtime {
            runtime.forget_structured_output_mode(&key);
            let _ = state.git_service.remove_structured_output_mode(&key);
        }
    }
    emit_configuration_updated(&app);
    configuration_view(&state).await
}

fn git_output(
    repo_path: &str,
    arguments: &[&str],
    maximum_bytes: usize,
) -> Result<Vec<u8>, AiError> {
    let mut command = crate::configured_git_command();
    command
        .arg("-C")
        .arg(repo_path)
        .args(arguments)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command
        .spawn()
        .map_err(|_| AiError::new("gitUnavailable"))?;
    let mut output = Vec::new();
    child
        .stdout
        .take()
        .ok_or_else(|| AiError::new("gitFailed"))?
        .take(maximum_bytes as u64 + 1)
        .read_to_end(&mut output)
        .map_err(|_| AiError::new("gitFailed"))?;
    if output.len() > maximum_bytes {
        drop(child.kill());
        drop(child.wait());
        return Err(AiError::new("contextTooLarge"));
    }
    let status = child.wait().map_err(|_| AiError::new("gitFailed"))?;
    if !status.success() {
        return Err(AiError::new("gitFailed"));
    }
    Ok(output)
}

fn repository_operation(repo_path: &str) -> Result<Option<&'static str>, AiError> {
    let git_dir = String::from_utf8(git_output(
        repo_path,
        &["rev-parse", "--absolute-git-dir"],
        MAX_GIT_METADATA_OUTPUT_BYTES,
    )?)
    .map_err(|_| AiError::new("gitFailed"))?;
    let git_dir = PathBuf::from(git_dir.trim());
    if git_dir.join("MERGE_HEAD").exists() {
        Ok(Some("merge"))
    } else if git_dir.join("rebase-merge").exists() || git_dir.join("rebase-apply").exists() {
        Ok(Some("rebase"))
    } else if git_dir.join("CHERRY_PICK_HEAD").exists() {
        Ok(Some("cherry-pick"))
    } else if git_dir.join("REVERT_HEAD").exists() {
        Ok(Some("revert"))
    } else {
        Ok(None)
    }
}

fn is_sensitive_path(path: &str) -> bool {
    let normalised = path.replace('\\', "/");
    let lower = normalised.to_ascii_lowercase();
    let components = lower.split('/').collect::<Vec<_>>();
    let file_name = components.last().copied().unwrap_or_default();
    file_name == ".env"
        || file_name.starts_with(".env.")
        || matches!(
            file_name,
            ".npmrc"
                | ".pypirc"
                | ".netrc"
                | ".dockercfg"
                | ".git-credentials"
                | "git-credentials"
                | ".htpasswd"
                | ".k5login"
                | ".s3cfg"
                | ".pgpass"
                | "pg_service.conf"
                | ".my.cnf"
                | ".azurerc"
                | ".boto"
                | ".token"
                | ".terraform.lock.hcl"
                | ".kubeconfig"
                | "kubeconfig"
                | "credentials"
                | "credentials.toml"
                | "credentials.json"
                | "secrets.yml"
                | "secrets.yaml"
                | "secrets.json"
        )
        || components
            .iter()
            .any(|part| matches!(*part, ".ssh" | ".aws" | ".gnupg" | ".kube" | ".docker"))
        || file_name.starts_with("id_rsa")
        || file_name.starts_with("id_ed25519")
        || file_name.starts_with("connectionstrings.")
        || [
            ".pem",
            ".key",
            ".p12",
            ".pfx",
            ".keytab",
            ".age",
            ".pgp",
            ".gpg",
            ".jks",
            ".keystore",
            ".truststore",
            ".tfvars",
            ".tfvars.json",
            ".tfstate",
            ".tfstate.backup",
            ".token",
        ]
        .iter()
        .any(|suffix| file_name.ends_with(suffix))
}

#[derive(Debug, Clone)]
struct ChangedPath {
    status: String,
    paths: Vec<String>,
}

impl ChangedPath {
    fn label(&self) -> String {
        self.paths.join(" -> ")
    }

    fn diff_paths(&self) -> &[String] {
        if self.status.starts_with('C') {
            &self.paths[1..]
        } else {
            &self.paths
        }
    }
}

fn parse_name_status(output: &[u8]) -> Result<Vec<ChangedPath>, AiError> {
    let fields = output
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty())
        .collect::<Vec<_>>();
    let mut result = Vec::new();
    let mut index = 0;
    while index < fields.len() {
        let status = std::str::from_utf8(fields[index])
            .map_err(|_| AiError::new("gitFailed"))?
            .to_string();
        index += 1;
        let count = if status.starts_with('R') || status.starts_with('C') {
            2
        } else {
            1
        };
        if index + count > fields.len() {
            return Err(AiError::new("gitFailed"));
        }
        let paths = fields[index..index + count]
            .iter()
            .map(|field| {
                std::str::from_utf8(field)
                    .map(str::to_string)
                    .map_err(|_| AiError::new("gitFailed"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        result.push(ChangedPath { status, paths });
        index += count;
    }
    Ok(result)
}

fn staged_paths(repo_path: &str) -> Result<Vec<ChangedPath>, AiError> {
    let output = git_output(
        repo_path,
        &[
            "diff",
            "--cached",
            "--name-status",
            "-z",
            "--find-renames",
            "--find-copies",
            "--find-copies-harder",
        ],
        MAX_GIT_PATH_OUTPUT_BYTES,
    )?;
    parse_name_status(&output)
}

fn split_context_paths(
    paths: Vec<ChangedPath>,
    exclusions: &[String],
) -> (Vec<ChangedPath>, Vec<ChangedPath>) {
    paths.into_iter().partition(|change| {
        !change
            .paths
            .iter()
            .any(|path| is_sensitive_path(path) || excluded_path(path, exclusions))
    })
}

fn context_diff(
    repo_path: &str,
    arguments: &[&str],
    eligible: &[ChangedPath],
    excluded: &[ChangedPath],
) -> Result<String, AiError> {
    let excluded_paths = excluded
        .iter()
        .flat_map(ChangedPath::diff_paths)
        .collect::<HashSet<_>>();
    let mut seen = HashSet::new();
    let paths = eligible
        .iter()
        .flat_map(ChangedPath::diff_paths)
        .filter(|path| !excluded_paths.contains(path) && seen.insert(*path))
        .map(|path| format!(":(literal){path}"))
        .collect::<Vec<_>>();
    if paths.is_empty() {
        return Err(AiError::new("noEligibleChanges"));
    }
    let mut prefix = arguments
        .iter()
        .map(|arg| arg.to_string())
        .collect::<Vec<_>>();
    prefix.push("--no-renames".to_string());
    prefix.push("--".to_string());
    let prefix_bytes = repo_path.len() + prefix.iter().map(|arg| arg.len() + 1).sum::<usize>();
    let mut output = Vec::new();
    let mut path_index = 0;
    while path_index < paths.len() {
        let mut args = prefix.clone();
        let mut argument_bytes = prefix_bytes;
        while path_index < paths.len()
            && argument_bytes + paths[path_index].len() + 1 <= MAX_GIT_DIFF_ARGUMENT_BYTES
        {
            argument_bytes += paths[path_index].len() + 1;
            args.push(paths[path_index].clone());
            path_index += 1;
        }
        if args.len() == prefix.len() {
            return Err(AiError::new("contextTooLarge"));
        }
        let refs = args.iter().map(String::as_str).collect::<Vec<_>>();
        output.extend(git_output(
            repo_path,
            &refs,
            MAX_COMMIT_TOTAL_CONTEXT_BYTES - output.len(),
        )?);
    }
    Ok(String::from_utf8_lossy(&output).into_owned())
}

fn recent_commit_messages(repo_path: &str) -> String {
    let Ok(output) = git_output(
        repo_path,
        &["log", "-n", "20", "--no-merges", "--format=%B%x00"],
        MAX_GIT_METADATA_OUTPUT_BYTES,
    ) else {
        return "None available.".to_string();
    };
    let messages = String::from_utf8_lossy(&output)
        .split('\0')
        .map(str::trim)
        .filter(|message| !message.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>();
    if messages.is_empty() {
        "None available.".to_string()
    } else {
        messages.join("\n---\n")
    }
}

fn validate_context_size(context_bytes: usize, context_limit_kib: u32) -> Result<(), AiError> {
    if context_bytes > context_limit_kib as usize * 1024 {
        return Err(AiError::context_too_large(context_bytes, context_limit_kib));
    }
    Ok(())
}

fn final_commit_instruction(subject_limit: u32) -> String {
    if subject_limit == 0 {
        "Now return only the commit message. Do not review or explain the changes.".to_string()
    } else {
        format!(
            "Now return only the commit message. Keep its subject to no more than {subject_limit} characters. Do not review or explain the changes."
        )
    }
}

fn render_commit_context(context: &CommitContext) -> String {
    let subject_limit = if context.subject_limit == 0 {
        "Disabled".to_string()
    } else {
        context.subject_limit.to_string()
    };
    let omitted = context.excluded_files.len();
    format!(
        "Protected changes omitted: {omitted}\nBranch: {}\nWorkflow: {}\nSubject limit: {subject_limit}\nExisting Git-provided or user message:\n{}\n\nStaged files:\n{}\n\nRecent commit messages for style:\n{}\n\nStaged diff:\n{}\n\n{}",
        context.branch,
        context.workflow.label(),
        if context.existing_message.is_empty() {
            "None."
        } else {
            &context.existing_message
        },
        context.path_list,
        context.recent_messages,
        context.diff,
        final_commit_instruction(context.subject_limit)
    )
}

fn wildcard_matches(pattern: &str, value: &str) -> bool {
    let pattern = pattern.as_bytes();
    let value = value.as_bytes();
    let (mut pattern_index, mut value_index, mut star, mut star_value) = (0, 0, None, 0);
    while value_index < value.len() {
        if pattern_index < pattern.len()
            && (pattern[pattern_index] == b'?' || pattern[pattern_index] == value[value_index])
        {
            pattern_index += 1;
            value_index += 1;
        } else if pattern_index < pattern.len() && pattern[pattern_index] == b'*' {
            star = Some(pattern_index);
            pattern_index += 1;
            star_value = value_index;
        } else if let Some(star_index) = star {
            pattern_index = star_index + 1;
            star_value += 1;
            value_index = star_value;
        } else {
            return false;
        }
    }
    while pattern_index < pattern.len() && pattern[pattern_index] == b'*' {
        pattern_index += 1;
    }
    pattern_index == pattern.len()
}

fn excluded_path(path: &str, exclusions: &[String]) -> bool {
    exclusions
        .iter()
        .map(|pattern| pattern.trim().replace('\\', "/"))
        .filter(|pattern| !pattern.is_empty())
        .any(|pattern| wildcard_matches(&pattern, &path.replace('\\', "/")))
}

fn staged_snapshot(repo_path: &str) -> Result<md5::Digest, AiError> {
    let index_changes = git_output(
        repo_path,
        &[
            "diff",
            "--cached",
            "--raw",
            "-z",
            "--no-abbrev",
            "--no-renames",
        ],
        MAX_GIT_PATH_OUTPUT_BYTES,
    )?;
    let head = git_output(
        repo_path,
        &["rev-parse", "--verify", "HEAD"],
        MAX_GIT_METADATA_OUTPUT_BYTES,
    )
    .ok()
    .and_then(|value| String::from_utf8(value).ok())
    .unwrap_or_else(|| "unborn".to_string());
    let operation = repository_operation(repo_path)?.unwrap_or("none");
    let mut snapshot = format!("{}\0{operation}\0", head.trim()).into_bytes();
    snapshot.extend_from_slice(&index_changes);
    Ok(md5::compute(snapshot))
}

fn build_commit_context(
    repo_path: &str,
    subject_limit: u32,
    include_commit_history: bool,
    exclusions: &[String],
    workflow: AiCommitWorkflow,
    existing_message: &str,
) -> Result<CommitContext, AiError> {
    if repository_operation(repo_path)? != workflow.expected_repository_operation() {
        return Err(AiError::new("operationInProgress"));
    }
    validate_existing_commit_message(existing_message)?;
    let paths = staged_paths(repo_path)?;
    if paths.is_empty() {
        return Err(AiError::new("noStagedChanges"));
    }
    let (paths, excluded) = split_context_paths(paths, exclusions);
    if paths.is_empty() {
        return Err(AiError::new("noEligibleChanges"));
    }
    let excluded_files = excluded.iter().map(ChangedPath::label).collect::<Vec<_>>();
    let branch = git_output(
        repo_path,
        &["symbolic-ref", "--short", "-q", "HEAD"],
        MAX_GIT_METADATA_OUTPUT_BYTES,
    )
    .ok()
    .and_then(|bytes| String::from_utf8(bytes).ok())
    .map(|branch| branch.trim().to_string())
    .filter(|branch| !branch.is_empty())
    .unwrap_or_else(|| "detached HEAD".to_string());
    let diff = context_diff(
        repo_path,
        &[
            "diff",
            "--cached",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--unified=1",
        ],
        &paths,
        &excluded,
    )?;
    let path_list = paths
        .iter()
        .map(|change| format!("{}\t{}", change.status, change.label()))
        .collect::<Vec<_>>()
        .join("\n");
    let recent_messages = if include_commit_history {
        recent_commit_messages(repo_path)
    } else {
        "Not included.".to_string()
    };
    let staged_snapshot = staged_snapshot(repo_path)?;
    let context = CommitContext {
        branch,
        workflow,
        existing_message: existing_message.trim().to_string(),
        subject_limit,
        path_list,
        excluded_files,
        recent_messages,
        diff,
        staged_snapshot,
    };
    validate_context_size(
        render_commit_context(&context).len(),
        (MAX_COMMIT_TOTAL_CONTEXT_BYTES / 1024) as u32,
    )?;
    Ok(context)
}

fn default_writing_base_reference(repo_path: &str, task: AiWritingTask) -> Result<String, AiError> {
    let arguments: &[&str] = match task {
        AiWritingTask::BranchSummary | AiWritingTask::PullRequestDescription => &[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ],
        AiWritingTask::ReleaseNotes => &["describe", "--tags", "--abbrev=0"],
        AiWritingTask::StagedReview => return Ok(String::new()),
    };
    let value = git_output(repo_path, arguments, MAX_GIT_METADATA_OUTPUT_BYTES)
        .ok()
        .and_then(|value| String::from_utf8(value).ok())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| AiError::new("baseReferenceRequired"))?;
    Ok(value)
}

fn validate_base_reference(repo_path: &str, reference: &str) -> Result<String, AiError> {
    validate_commit_control(reference, 256)?;
    if reference.trim().is_empty() || reference.starts_with('-') {
        return Err(AiError::new("baseReferenceInvalid"));
    }
    let revision = format!("{}^{{commit}}", reference.trim());
    let value = git_output(
        repo_path,
        &["rev-parse", "--verify", &revision],
        MAX_GIT_METADATA_OUTPUT_BYTES,
    )
    .map_err(|_| AiError::new("baseReferenceInvalid"))?;
    String::from_utf8(value)
        .map(|value| value.trim().to_string())
        .map_err(|_| AiError::new("baseReferenceInvalid"))
}

fn writing_context(
    repo_path: &str,
    task: AiWritingTask,
    base_reference: &str,
    include_commit_history: bool,
    exclusions: &[String],
) -> Result<WritingContext, AiError> {
    if matches!(task, AiWritingTask::StagedReview) {
        let context = build_commit_context(
            repo_path,
            0,
            include_commit_history,
            exclusions,
            AiCommitWorkflow::Normal,
            "",
        )?;
        let content = format!(
            "Protected changes omitted: {}\nBranch: {}\nStaged files:\n{}\n\nRecent commit messages:\n{}\n\nStaged diff:\n{}",
            context.excluded_files.len(),
            context.branch,
            context.path_list,
            context.recent_messages,
            context.diff
        );
        return Ok(WritingContext {
            files: context
                .path_list
                .lines()
                .filter_map(|line| line.split_once('\t').map(|(_, path)| path.to_string()))
                .collect(),
            excluded_files: context.excluded_files,
            content,
            snapshot: context.staged_snapshot,
        });
    }
    if repository_operation(repo_path)?.is_some() {
        return Err(AiError::new("operationInProgress"));
    }
    let base_reference = if base_reference.trim().is_empty() {
        default_writing_base_reference(repo_path, task)?
    } else {
        base_reference.trim().to_string()
    };
    let base_commit = validate_base_reference(repo_path, &base_reference)?;
    let separator = match task {
        AiWritingTask::BranchSummary | AiWritingTask::PullRequestDescription => "...",
        AiWritingTask::ReleaseNotes => "..",
        AiWritingTask::StagedReview => unreachable!(),
    };
    let range = format!("{base_commit}{separator}HEAD");
    let path_output = git_output(
        repo_path,
        &[
            "diff",
            "--name-status",
            "-z",
            "--find-renames",
            "--find-copies",
            "--find-copies-harder",
            &range,
        ],
        MAX_GIT_PATH_OUTPUT_BYTES,
    )?;
    let paths = parse_name_status(&path_output)?;
    if paths.is_empty() {
        return Err(AiError::new("noChanges"));
    }
    let (paths, excluded) = split_context_paths(paths, exclusions);
    if paths.is_empty() {
        return Err(AiError::new("noEligibleChanges"));
    }
    let excluded_files = excluded.iter().map(ChangedPath::label).collect::<Vec<_>>();
    let diff = context_diff(
        repo_path,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--unified=1",
            &range,
        ],
        &paths,
        &excluded,
    )?;
    let commit_range = format!("{base_commit}..HEAD");
    let commits = if include_commit_history {
        String::from_utf8(git_output(
            repo_path,
            &["log", "--abbrev=7", "--format=%h %s", &commit_range],
            MAX_GIT_METADATA_OUTPUT_BYTES,
        )?)
        .map_err(|_| AiError::new("gitFailed"))?
    } else {
        "Not included.\n".to_string()
    };
    let branch = git_output(
        repo_path,
        &["symbolic-ref", "--short", "-q", "HEAD"],
        MAX_GIT_METADATA_OUTPUT_BYTES,
    )
    .ok()
    .and_then(|value| String::from_utf8(value).ok())
    .map(|value| value.trim().to_string())
    .filter(|value| !value.is_empty())
    .unwrap_or_else(|| "detached HEAD".to_string());
    let path_list = paths
        .iter()
        .map(|change| format!("{}\t{}", change.status, change.label()))
        .collect::<Vec<_>>()
        .join("\n");
    let content = format!(
        "Protected changes omitted: {}\nBranch: {branch}\nBase reference: {base_reference}\nChanged files:\n{path_list}\n\nCommits:\n{}\nChanges:\n{diff}",
        excluded_files.len(),
        commits.trim()
    );
    let head = String::from_utf8(git_output(
        repo_path,
        &["rev-parse", "--verify", "HEAD"],
        MAX_GIT_METADATA_OUTPUT_BYTES,
    )?)
    .map_err(|_| AiError::new("gitFailed"))?;
    Ok(WritingContext {
        files: paths.iter().map(ChangedPath::label).collect(),
        excluded_files,
        snapshot: md5::compute(format!("{}\0{base_commit}\0{content}", head.trim())),
        content,
    })
}

fn truncate_text(text: &str, maximum_bytes: usize) -> String {
    if text.len() <= maximum_bytes {
        return text.to_string();
    }
    const SUFFIX: &str = "\n[truncated]";
    let mut end = maximum_bytes.saturating_sub(SUFFIX.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{SUFFIX}", &text[..end])
}

fn split_text(text: &str, maximum_bytes: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut remaining = text;
    while !remaining.is_empty() {
        let mut end = remaining.len().min(maximum_bytes);
        while !remaining.is_char_boundary(end) {
            end -= 1;
        }
        if end < remaining.len() {
            if let Some(line_end) = remaining[..end].rfind('\n') {
                end = line_end + 1;
            }
        }
        chunks.push(remaining[..end].to_string());
        remaining = &remaining[end..];
    }
    chunks
}

fn commit_request_context_bytes(configuration: &EffectiveAiConfiguration) -> usize {
    configuration.commit_context_limit_kib as usize * 1024
}

fn commit_summary_diff_bytes(configuration: &EffectiveAiConfiguration) -> usize {
    commit_request_context_bytes(configuration) * 5 / 8
}

fn commit_summary_max_tokens(configuration: &EffectiveAiConfiguration) -> u32 {
    configuration
        .commit_message_max_tokens
        .min(COMMIT_SUMMARY_MAX_TOKENS)
}

fn render_summary_context(context: &CommitContext, summaries: &[String]) -> String {
    let subject_limit = if context.subject_limit == 0 {
        "Disabled".to_string()
    } else {
        context.subject_limit.to_string()
    };
    let omitted = context.excluded_files.len();
    format!(
        "Protected changes omitted: {omitted}\nBranch: {}\nWorkflow: {}\nSubject limit: {subject_limit}\nExisting Git-provided or user message:\n{}\n\nStaged files:\n{}\n\nRecent commit messages for style:\n{}\n\nStaged change summaries:\n{}\n\n{}",
        context.branch,
        context.workflow.label(),
        if context.existing_message.is_empty() {
            "None."
        } else {
            &context.existing_message
        },
        truncate_text(&context.path_list, COMMIT_PATH_LIST_MAX_BYTES),
        truncate_text(&context.recent_messages, COMMIT_STYLE_EXAMPLES_MAX_BYTES),
        summaries.join("\n\n"),
        final_commit_instruction(context.subject_limit)
    )
}

fn combined_usage(left: AiUsage, right: AiUsage) -> AiUsage {
    fn add(left: Option<u64>, right: Option<u64>) -> Option<u64> {
        match (left, right) {
            (None, None) => None,
            (left, right) => Some(
                left.unwrap_or_default()
                    .saturating_add(right.unwrap_or_default()),
            ),
        }
    }

    AiUsage {
        input_tokens: add(left.input_tokens, right.input_tokens),
        output_tokens: add(left.output_tokens, right.output_tokens),
        reasoning_tokens: add(left.reasoning_tokens, right.reasoning_tokens),
        cached_tokens: add(left.cached_tokens, right.cached_tokens),
        cost: match (left.cost, right.cost) {
            (None, None) => None,
            (left, right) => Some(left.unwrap_or_default() + right.unwrap_or_default()),
        },
        byok: left.byok.or(right.byok),
    }
}

async fn run_commit_provider(
    runtime: &crate::ai::AiRuntime,
    configuration: &mut EffectiveAiConfiguration,
    budget: &mut AiRequestBudget,
    api_key: &str,
    system_prompt: &str,
    user_prompt: &str,
    max_tokens: u32,
    cancellation: Option<CancellationToken>,
) -> Result<ProviderResult, AiError> {
    validate_context_size(
        system_prompt.len().saturating_add(user_prompt.len()),
        configuration.commit_context_limit_kib,
    )?;
    let (result, capability) = run_provider(
        runtime,
        configuration,
        api_key,
        system_prompt,
        user_prompt,
        max_tokens,
        AiTask::CommitMessage,
        budget,
        cancellation,
    )
    .await?;
    if capability == AiEffortCapability::Unsupported {
        configuration.effort_capability = capability;
    }
    Ok(result)
}

async fn summarise_commit_diff(
    runtime: &crate::ai::AiRuntime,
    configuration: &mut EffectiveAiConfiguration,
    budget: &mut AiRequestBudget,
    api_key: &str,
    diff: &str,
    cancellation: Option<CancellationToken>,
) -> Result<(Vec<String>, AiUsage), AiError> {
    let chunks = split_text(diff, commit_summary_diff_bytes(configuration));
    let chunk_count = chunks.len();
    let mut summaries = Vec::with_capacity(chunk_count);
    let mut usage = AiUsage::default();
    for (index, chunk) in chunks.into_iter().enumerate() {
        let prompt = format!(
            "Diff chunk {} of {chunk_count}:\n{chunk}\n\nSummarise this chunk now.",
            index + 1
        );
        validate_context_size(prompt.len(), configuration.commit_context_limit_kib)?;
        let max_tokens = commit_summary_max_tokens(configuration);
        let result = run_commit_provider(
            runtime,
            configuration,
            budget,
            api_key,
            COMMIT_SUMMARY_PROMPT,
            &prompt,
            max_tokens,
            cancellation.clone(),
        )
        .await?;
        if result.output_truncated {
            return Err(AiError::new("outputTruncated"));
        }
        let summary = result.text.trim();
        if summary.is_empty() {
            return Err(AiError::new("invalidResponse"));
        }
        summaries.push(truncate_text(summary, COMMIT_SUMMARY_MAX_BYTES));
        usage = combined_usage(usage, result.usage);
    }
    Ok((summaries, usage))
}

async fn reduce_commit_summaries(
    runtime: &crate::ai::AiRuntime,
    configuration: &mut EffectiveAiConfiguration,
    budget: &mut AiRequestBudget,
    api_key: &str,
    summaries: Vec<String>,
    cancellation: Option<CancellationToken>,
) -> Result<(Vec<String>, AiUsage), AiError> {
    let joined = summaries.join("\n\n");
    let chunks = split_text(&joined, commit_summary_diff_bytes(configuration));
    if chunks.len() >= summaries.len() {
        return Err(AiError::new("contextTooLarge"));
    }
    let chunk_count = chunks.len();
    let mut reduced = Vec::with_capacity(chunk_count);
    let mut usage = AiUsage::default();
    for (index, chunk) in chunks.into_iter().enumerate() {
        let prompt = format!(
            "Summary group {} of {chunk_count}:\n{chunk}\n\nConsolidate this group now.",
            index + 1
        );
        let max_tokens = commit_summary_max_tokens(configuration);
        let result = run_commit_provider(
            runtime,
            configuration,
            budget,
            api_key,
            COMMIT_SUMMARY_REDUCTION_PROMPT,
            &prompt,
            max_tokens,
            cancellation.clone(),
        )
        .await?;
        if result.output_truncated {
            return Err(AiError::new("outputTruncated"));
        }
        let summary = result.text.trim();
        if summary.is_empty() {
            return Err(AiError::new("invalidResponse"));
        }
        reduced.push(truncate_text(summary, COMMIT_SUMMARY_MAX_BYTES));
        usage = combined_usage(usage, result.usage);
    }
    Ok((reduced, usage))
}

fn validate_commit_message(message: String, subject_limit: u32) -> Result<String, AiError> {
    let message = message.trim().to_string();
    let subject = message.lines().next().unwrap_or_default();
    if message.is_empty()
        || message.len() > 4096
        || message.contains("```")
        || message
            .chars()
            .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
        || (subject_limit > 0 && subject.chars().count() > subject_limit as usize)
        || subject.trim().is_empty()
    {
        return Err(AiError::new("invalidResponse"));
    }
    Ok(message)
}

async fn generate_commit_message_from_context(
    runtime: &crate::ai::AiRuntime,
    mut configuration: EffectiveAiConfiguration,
    api_key: &str,
    context: CommitContext,
    system_prompt: &str,
    budget: &mut AiRequestBudget,
    cancellation: Option<CancellationToken>,
) -> Result<AiCommitMessageResult, AiError> {
    let full_context = render_commit_context(&context);
    let request_context_bytes = commit_request_context_bytes(&configuration);
    let available_user_context_bytes = request_context_bytes.saturating_sub(system_prompt.len());
    if available_user_context_bytes == 0 {
        return Err(AiError::context_too_large(
            system_prompt.len(),
            configuration.commit_context_limit_kib,
        ));
    }
    let mut usage = AiUsage::default();
    let user_prompt = if full_context.len() <= available_user_context_bytes {
        full_context
    } else {
        let (mut summaries, summary_usage) = summarise_commit_diff(
            runtime,
            &mut configuration,
            budget,
            api_key,
            &context.diff,
            cancellation.clone(),
        )
        .await?;
        usage = combined_usage(usage, summary_usage);
        let mut summary_context = render_summary_context(&context, &summaries);
        while summary_context.len() > available_user_context_bytes {
            let (reduced, reduction_usage) = reduce_commit_summaries(
                runtime,
                &mut configuration,
                budget,
                api_key,
                summaries,
                cancellation.clone(),
            )
            .await?;
            summaries = reduced;
            usage = combined_usage(usage, reduction_usage);
            summary_context = render_summary_context(&context, &summaries);
        }
        summary_context
    };
    let max_tokens = configuration.commit_message_max_tokens;
    let result = run_commit_provider(
        runtime,
        &mut configuration,
        budget,
        api_key,
        system_prompt,
        &user_prompt,
        max_tokens,
        cancellation,
    )
    .await?;
    if result.output_truncated {
        return Err(AiError::new("outputTruncated"));
    }
    usage = combined_usage(usage, result.usage);
    Ok(AiCommitMessageResult {
        message: validate_commit_message(result.text, context.subject_limit)?,
        usage,
        request_id: result.request_id,
        generation_id: result.generation_id,
        routed_provider: result.routed_provider,
        routed_model: result.routed_model,
    })
}

#[tauri::command]
pub async fn generate_ai_commit_message(
    repo_path: String,
    subject_limit: u32,
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<AiCommitMessageResult, AiError> {
    let result = generate_ai_commit_messages(
        GenerateAiCommitMessagesRequest {
            repo_path,
            subject_limit,
            operation_id: format!("commit-{}", operation_nonce()),
            candidate_count: 1,
            mode: AiCommitMessageMode::RepositoryStyle,
            commit_type: String::new(),
            scope: String::new(),
            language: String::new(),
            issue_key: String::new(),
            additional_instruction: String::new(),
            workflow: AiCommitWorkflow::Normal,
            existing_message: String::new(),
        },
        state,
        app,
    )
    .await?;
    result
        .candidates
        .into_iter()
        .next()
        .ok_or_else(|| AiError::new("invalidResponse"))
}

fn validate_commit_control(value: &str, maximum_length: usize) -> Result<(), AiError> {
    if value.len() > maximum_length
        || value
            .chars()
            .any(|character| character.is_control() && character != '\t')
    {
        return Err(AiError::new("invalidCommitControl"));
    }
    Ok(())
}

fn validate_existing_commit_message(message: &str) -> Result<(), AiError> {
    if message.len() > 4096
        || message
            .chars()
            .any(|character| character.is_control() && !matches!(character, '\t' | '\n' | '\r'))
    {
        return Err(AiError::new("invalidCommitControl"));
    }
    Ok(())
}

fn commit_system_prompt(
    configuration: &EffectiveAiConfiguration,
    request: &GenerateAiCommitMessagesRequest,
) -> Result<String, AiError> {
    validate_commit_control(&request.commit_type, 32)?;
    validate_commit_control(&request.scope, 64)?;
    validate_commit_control(&request.language, 64)?;
    validate_commit_control(&request.issue_key, 64)?;
    validate_commit_control(&request.additional_instruction, 1000)?;
    validate_existing_commit_message(&request.existing_message)?;
    let mut prompt = configuration.commit_message_prompt.clone();
    if request.subject_limit > 0 {
        prompt.push_str(&format!(
            "\n\nThe commit subject must not exceed {} characters.",
            request.subject_limit
        ));
    }
    match request.mode {
        AiCommitMessageMode::RepositoryStyle => {
            prompt
                .push_str("\nFollow the supplied repository commit style where it is consistent.");
        }
        AiCommitMessageMode::ConventionalCommits => {
            prompt.push_str("\nUse Conventional Commits format for the subject.");
        }
        AiCommitMessageMode::FreeForm => {}
    }
    if !request.commit_type.trim().is_empty() {
        prompt.push_str(&format!(
            "\nUse commit type: {}.",
            request.commit_type.trim()
        ));
    }
    if !request.scope.trim().is_empty() {
        prompt.push_str(&format!("\nUse commit scope: {}.", request.scope.trim()));
    }
    if !request.language.trim().is_empty() {
        prompt.push_str(&format!("\nWrite in {}.", request.language.trim()));
    }
    if !request.issue_key.trim().is_empty() {
        prompt.push_str(&format!(
            "\nInclude issue key: {}.",
            request.issue_key.trim()
        ));
    }
    if !request.additional_instruction.trim().is_empty() {
        prompt.push_str(&format!(
            "\nAdditional user instruction: {}",
            request.additional_instruction.trim()
        ));
    }
    if request.workflow != AiCommitWorkflow::Normal {
        prompt.push_str(&format!(
            "\nThis is a {}. Treat the supplied existing message as context, but return a complete replacement candidate.",
            request.workflow.label()
        ));
    }
    Ok(prompt)
}

async fn generate_ai_commit_messages_inner(
    request: GenerateAiCommitMessagesRequest,
    state: &AppState,
    app: &tauri::AppHandle,
    cancellation: Option<CancellationToken>,
) -> Result<AiCommitCandidatesResult, AiError> {
    if !(1..=3).contains(&request.candidate_count) {
        return Err(AiError::new("invalidCandidateCount"));
    }
    emit_ai_progress(
        app,
        &request.operation_id,
        "commitMessage",
        "collectingContext",
    );
    let (mut configuration, api_key) =
        configured_settings(state, true, AiTask::CommitMessage).await?;
    attach_chatgpt_operation(state, &request.operation_id, &configuration)?;
    apply_repository_prompts(
        state,
        &request.repo_path,
        &mut configuration,
        AiTask::CommitMessage,
    )
    .await?;
    let runtime = state
        .ai_extension
        .runtime
        .as_ref()
        .ok_or_else(|| AiError::new("network"))?;
    require_consent(state, &configuration)?;
    let (include_commit_history, exclusions) =
        repository_context_options(state, &request.repo_path, &configuration);
    let context_repo_path = request.repo_path.clone();
    let subject_limit = request.subject_limit;
    let workflow = request.workflow;
    let existing_message = request.existing_message.clone();
    let context = tauri::async_runtime::spawn_blocking(move || {
        build_commit_context(
            &context_repo_path,
            subject_limit,
            include_commit_history,
            &exclusions,
            workflow,
            &existing_message,
        )
    })
    .await
    .map_err(|_| AiError::new("gitFailed"))??;
    let expected_snapshot = context.staged_snapshot;
    let system_prompt = commit_system_prompt(&configuration, &request)?;
    emit_ai_progress(
        app,
        &request.operation_id,
        "commitMessage",
        "contactingProvider",
    );
    let mut budget = AiRequestBudget::new();
    let mut candidates = Vec::with_capacity(request.candidate_count as usize);
    for _ in 0..request.candidate_count {
        require_unchanged_chatgpt_profile(state, &configuration)?;
        candidates.push(
            generate_commit_message_from_context(
                runtime,
                configuration.clone(),
                &api_key,
                context.clone(),
                &system_prompt,
                &mut budget,
                cancellation.clone(),
            )
            .await?,
        );
    }
    let current_snapshot =
        tauri::async_runtime::spawn_blocking(move || staged_snapshot(&request.repo_path))
            .await
            .map_err(|_| AiError::new("gitFailed"))??;
    if current_snapshot != expected_snapshot {
        return Err(AiError::new("stagedChangesChanged"));
    }
    require_unchanged_chatgpt_profile(state, &configuration)?;
    emit_ai_progress(app, &request.operation_id, "commitMessage", "complete");
    Ok(AiCommitCandidatesResult { candidates })
}

#[tauri::command]
pub async fn generate_ai_commit_messages(
    mut request: GenerateAiCommitMessagesRequest,
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<AiCommitCandidatesResult, AiError> {
    let started_at = Instant::now();
    if request.operation_id.is_empty() {
        request.operation_id = format!("commit-{}", operation_nonce());
    }
    let operation_id = request.operation_id.clone();
    let cancellation = state.ai_extension.operations.begin(&operation_id)?;
    let result = tokio::select! {
        _ = cancellation.cancelled() => Err(AiError::new("operationCancelled")),
        result = tokio::time::timeout(AI_OPERATION_TIMEOUT, generate_ai_commit_messages_inner(request, &state, &app, Some(cancellation.clone()))) => {
            result.map_err(|_| AiError::new("timeout")).and_then(|result| result)
        },
    };
    state.ai_extension.operations.finish(&operation_id);
    match &result {
        Ok(result) => {
            let usage = result
                .candidates
                .iter()
                .fold(AiUsage::default(), |total, candidate| {
                    combined_usage(total, candidate.usage.clone())
                });
            record_ai_usage(
                &state,
                "commitMessage",
                started_at,
                Some(&usage),
                result
                    .candidates
                    .first()
                    .and_then(|candidate| candidate.request_id.as_deref()),
                result
                    .candidates
                    .first()
                    .and_then(|candidate| candidate.generation_id.as_deref()),
                result
                    .candidates
                    .first()
                    .and_then(|candidate| candidate.routed_provider.as_deref()),
                result
                    .candidates
                    .first()
                    .and_then(|candidate| candidate.routed_model.as_deref()),
                None,
                "completed",
            );
        }
        Err(error) => record_ai_usage(
            &state,
            "commitMessage",
            started_at,
            None,
            None,
            None,
            None,
            None,
            error.detail.as_deref(),
            error.code,
        ),
    }
    result
}

fn operation_nonce() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}

#[tauri::command]
pub fn cancel_ai_operation(
    operation_id: String,
    state: tauri::State<'_, AppState>,
) -> Result<(), AiError> {
    state.ai_extension.operations.cancel(&operation_id)
}

#[tauri::command]
pub async fn get_ai_commit_context_preview(
    repo_path: String,
    subject_limit: u32,
    workflow: Option<AiCommitWorkflow>,
    existing_message: Option<String>,
    state: tauri::State<'_, AppState>,
) -> Result<AiContextPreview, AiError> {
    let settings = state.git_service.get_settings();
    let mut configuration = state.ai_extension.environment.resolve(&settings)?;
    apply_repository_prompts(
        &state,
        &repo_path,
        &mut configuration,
        AiTask::CommitMessage,
    )
    .await?;
    validate_effective_configuration(&configuration, true)?;
    let (include_commit_history, exclusions) =
        repository_context_options(&state, &repo_path, &configuration);
    let workflow = workflow.unwrap_or_default();
    let existing_message = existing_message.unwrap_or_default();
    let context = tauri::async_runtime::spawn_blocking(move || {
        build_commit_context(
            &repo_path,
            subject_limit,
            include_commit_history,
            &exclusions,
            workflow,
            &existing_message,
        )
    })
    .await
    .map_err(|_| AiError::new("gitFailed"))??;
    let files = context
        .path_list
        .lines()
        .filter_map(|line| line.split_once('\t').map(|(_, path)| path.to_string()))
        .collect();
    let context_bytes = render_commit_context(&context)
        .len()
        .saturating_add(configuration.commit_message_prompt.len());
    Ok(AiContextPreview {
        provider: configuration.provider,
        destination_authority: configuration.destination_authority()?,
        task: "commitMessage",
        files,
        excluded_files: context.excluded_files,
        context_size_kib: context_bytes.div_ceil(1024),
        context_limit_kib: configuration.commit_context_limit_kib,
        includes_commit_history: include_commit_history,
    })
}

async fn prepare_writing_context(
    state: &AppState,
    configuration: &EffectiveAiConfiguration,
    repo_path: String,
    task: AiWritingTask,
    base_reference: String,
) -> Result<(WritingContext, bool), AiError> {
    let (include_commit_history, exclusions) =
        repository_context_options(state, &repo_path, configuration);
    let context_exclusions = exclusions.clone();
    let context = tauri::async_runtime::spawn_blocking(move || {
        writing_context(
            &repo_path,
            task,
            &base_reference,
            include_commit_history,
            &context_exclusions,
        )
    })
    .await
    .map_err(|_| AiError::new("gitFailed"))??;
    Ok((context, include_commit_history))
}

#[tauri::command]
pub async fn get_ai_writing_context_preview(
    request: AiWritingContextPreviewRequest,
    state: tauri::State<'_, AppState>,
) -> Result<AiContextPreview, AiError> {
    let settings = state.git_service.get_settings();
    let configuration = state.ai_extension.environment.resolve(&settings)?;
    validate_effective_configuration(&configuration, true)?;
    let (context, include_commit_history) = prepare_writing_context(
        &state,
        &configuration,
        request.repo_path,
        request.task,
        request.base_reference,
    )
    .await?;
    let context_bytes = context
        .content
        .len()
        .saturating_add(request.task.system_prompt().len());
    validate_context_size(context_bytes, configuration.commit_context_limit_kib)?;
    Ok(AiContextPreview {
        provider: configuration.provider,
        destination_authority: configuration.destination_authority()?,
        task: request.task.identifier(),
        files: context.files,
        excluded_files: context.excluded_files,
        context_size_kib: context_bytes.div_ceil(1024),
        context_limit_kib: configuration.commit_context_limit_kib,
        includes_commit_history: include_commit_history,
    })
}

async fn generate_ai_writing_inner(
    request: &GenerateAiWritingRequest,
    state: &AppState,
    app: &tauri::AppHandle,
    cancellation: Option<CancellationToken>,
) -> Result<AiWritingResult, AiError> {
    validate_commit_control(&request.additional_instruction, 1000)?;
    emit_ai_progress(
        app,
        &request.operation_id,
        request.task.identifier(),
        "collectingContext",
    );
    let (configuration, api_key) = configured_settings(state, true, AiTask::Writing).await?;
    attach_chatgpt_operation(state, &request.operation_id, &configuration)?;
    require_consent(state, &configuration)?;
    let (context, _) = prepare_writing_context(
        state,
        &configuration,
        request.repo_path.clone(),
        request.task,
        request.base_reference.clone(),
    )
    .await?;
    let mut system_prompt = request.task.system_prompt().to_string();
    if !request.additional_instruction.trim().is_empty() {
        system_prompt.push_str(&format!(
            "\n\nAdditional user instruction: {}",
            request.additional_instruction.trim()
        ));
    }
    validate_context_size(
        system_prompt.len().saturating_add(context.content.len()),
        configuration.commit_context_limit_kib,
    )?;
    let runtime = state
        .ai_extension
        .runtime
        .as_ref()
        .ok_or_else(|| AiError::new("network"))?;
    let mut budget = AiRequestBudget::new();
    emit_ai_progress(
        app,
        &request.operation_id,
        request.task.identifier(),
        "contactingProvider",
    );
    let (result, _) = run_provider(
        runtime,
        &configuration,
        &api_key,
        &system_prompt,
        &context.content,
        configuration.commit_message_max_tokens,
        AiTask::Writing,
        &mut budget,
        cancellation,
    )
    .await?;
    if result.output_truncated {
        return Err(AiError::new("outputTruncated"));
    }
    let content = result.text.trim().to_string();
    if content.is_empty()
        || content.len() > 64 * 1024
        || content
            .chars()
            .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
    {
        return Err(AiError::new("invalidResponse"));
    }
    let current = prepare_writing_context(
        state,
        &configuration,
        request.repo_path.clone(),
        request.task,
        request.base_reference.clone(),
    )
    .await?
    .0;
    if current.snapshot != context.snapshot {
        return Err(AiError::new("repositoryChanged"));
    }
    require_unchanged_chatgpt_profile(state, &configuration)?;
    emit_ai_progress(
        app,
        &request.operation_id,
        request.task.identifier(),
        "complete",
    );
    Ok(AiWritingResult {
        content,
        usage: result.usage,
        request_id: result.request_id,
        generation_id: result.generation_id,
        routed_provider: result.routed_provider,
        routed_model: result.routed_model,
    })
}

#[tauri::command]
pub async fn generate_ai_writing(
    mut request: GenerateAiWritingRequest,
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<AiWritingResult, AiError> {
    let started_at = Instant::now();
    if request.operation_id.is_empty() {
        request.operation_id = format!("writing-{}", operation_nonce());
    }
    let operation_id = request.operation_id.clone();
    let task = request.task.identifier();
    let cancellation = state.ai_extension.operations.begin(&operation_id)?;
    let result = tokio::select! {
        _ = cancellation.cancelled() => Err(AiError::new("operationCancelled")),
        result = tokio::time::timeout(AI_OPERATION_TIMEOUT, generate_ai_writing_inner(&request, &state, &app, Some(cancellation.clone()))) => {
            result.map_err(|_| AiError::new("timeout")).and_then(|result| result)
        },
    };
    state.ai_extension.operations.finish(&operation_id);
    match &result {
        Ok(result) => record_ai_usage(
            &state,
            task,
            started_at,
            Some(&result.usage),
            result.request_id.as_deref(),
            result.generation_id.as_deref(),
            result.routed_provider.as_deref(),
            result.routed_model.as_deref(),
            None,
            "completed",
        ),
        Err(error) => record_ai_usage(
            &state,
            task,
            started_at,
            None,
            None,
            None,
            None,
            None,
            error.detail.as_deref(),
            error.code,
        ),
    }
    result
}

fn safe_repository_file(repo_path: &str, file_path: &str) -> Result<PathBuf, AiError> {
    if file_path.is_empty() || is_sensitive_path(file_path) {
        return Err(AiError::new(if file_path.is_empty() {
            "invalidPath"
        } else {
            "sensitivePath"
        }));
    }
    let relative = Path::new(file_path);
    if relative.is_absolute()
        || relative
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(AiError::new("invalidPath"));
    }
    let repository = Path::new(repo_path)
        .canonicalize()
        .map_err(|_| AiError::new("invalidRepository"))?;
    let candidate = repository.join(relative);
    let metadata = candidate
        .symlink_metadata()
        .map_err(|_| AiError::new("fileUnavailable"))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(AiError::new("unsupportedFile"));
    }
    let canonical = candidate
        .canonicalize()
        .map_err(|_| AiError::new("fileUnavailable"))?;
    if !canonical.starts_with(&repository) {
        return Err(AiError::new("invalidPath"));
    }
    Ok(canonical)
}

fn line_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut start = 0;
    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            ranges.push((start, index + 1));
            start = index + 1;
        }
    }
    if start < text.len() {
        ranges.push((start, text.len()));
    }
    ranges
}

fn trimmed_line<'a>(text: &'a str, range: (usize, usize)) -> &'a str {
    text[range.0..range.1].trim_end_matches(['\r', '\n'])
}

fn marker_size(line: &str, marker: char) -> Option<usize> {
    let count = line
        .chars()
        .take_while(|character| *character == marker)
        .count();
    (count >= 7).then_some(count)
}

fn marker_line(line: &str, marker: char, size: usize, allows_label: bool) -> bool {
    let marker_text = marker.to_string().repeat(size);
    let Some(remainder) = line.strip_prefix(&marker_text) else {
        return false;
    };
    if allows_label {
        remainder.is_empty() || remainder.starts_with(char::is_whitespace)
    } else {
        remainder.is_empty()
    }
}

fn parse_conflict_regions(text: &str) -> Result<Vec<ConflictRegion>, AiError> {
    let lines = line_ranges(text);
    let mut regions = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let outside_line = trimmed_line(text, lines[index]);
        let Some(size) = marker_size(outside_line, '<') else {
            if marker_size(outside_line, '=').is_some()
                || marker_size(outside_line, '>').is_some()
                || marker_size(outside_line, '|').is_some()
            {
                return Err(AiError::new("malformedConflict"));
            }
            index += 1;
            continue;
        };
        if !marker_line(outside_line, '<', size, true) {
            index += 1;
            continue;
        }
        let start_line = index;
        let mut base_line = None;
        let mut separator = None;
        let mut end_line = None;
        index += 1;
        while index < lines.len() {
            let line = trimmed_line(text, lines[index]);
            if marker_size(line, '<').is_some() {
                return Err(AiError::new("malformedConflict"));
            }
            if marker_line(line, '|', size, true) {
                if separator.is_some() || base_line.replace(index).is_some() {
                    return Err(AiError::new("malformedConflict"));
                }
            } else if marker_line(line, '=', size, false) {
                if separator.replace(index).is_some() {
                    return Err(AiError::new("malformedConflict"));
                }
            } else if marker_line(line, '>', size, true) {
                end_line = Some(index);
                break;
            }
            index += 1;
        }
        if separator.is_none() || end_line.is_none() {
            return Err(AiError::new("malformedConflict"));
        }
        let separator = separator.unwrap();
        let end_line = end_line.unwrap();
        if base_line.is_some_and(|base| base >= separator) {
            return Err(AiError::new("malformedConflict"));
        }
        let context_start = start_line.saturating_sub(12);
        let context_end = (end_line + 13).min(lines.len());
        let start = lines[start_line].0;
        let end = lines[end_line].1;
        let ours_end = base_line.unwrap_or(separator);
        let ours = text[lines[start_line].1..lines[ours_end].0].to_string();
        let ancestor = base_line.map(|base| text[lines[base].1..lines[separator].0].to_string());
        let theirs = text[lines[separator].1..lines[end_line].0].to_string();
        let original = text[start..end].to_string();
        let id = format!("{:x}", Sha256::digest(format!("{start}:{end}:{original}")));
        regions.push(ConflictRegion {
            id,
            start,
            end,
            prompt: text[lines[context_start].0..lines[context_end - 1].1].to_string(),
            original,
            ours,
            theirs,
            ancestor,
        });
        index = end_line + 1;
    }
    if regions.is_empty() {
        return Err(AiError::new("noConflictMarkers"));
    }
    Ok(regions)
}

fn build_conflict_prompt(file_path: &str, operation: &str, regions: &[ConflictRegion]) -> String {
    let mut prompt = format!("Path: {file_path}\nGit operation: {operation}\n\n");
    for region in regions {
        prompt.push_str(&format!(
            "Region ID: {}\nOriginal with context:\n{}\n\nOurs:\n{}\n\nAncestor:\n{}\n\nTheirs:\n{}\n\n",
            region.id,
            region.prompt,
            region.ours,
            region.ancestor.as_deref().unwrap_or("Not available."),
            region.theirs,
        ));
    }
    prompt.push_str(
        "Return only JSON matching this shape: {\"regions\":[{\"id\":\"the exact region ID\",\"replacement\":\"resolved text\",\"explanation\":\"brief rationale\"}]}. Include every region exactly once.",
    );
    prompt
}

fn parse_conflict_replacements(
    response: &str,
    regions: &[ConflictRegion],
    mode: AiStructuredOutputMode,
) -> Result<Vec<ModelConflictReplacement>, AiError> {
    let response = response.trim();
    let response = if mode == AiStructuredOutputMode::PromptOnly {
        if let Some(fenced) = response
            .strip_prefix("```json")
            .and_then(|response| response.strip_suffix("```"))
        {
            if fenced.contains("```") {
                return Err(AiError::new("malformedStructuredOutput"));
            }
            fenced.trim()
        } else {
            response
        }
    } else {
        response
    };
    let parsed: ModelConflictResponse =
        serde_json::from_str(response).map_err(|_| AiError::new("malformedStructuredOutput"))?;
    let expected = regions
        .iter()
        .map(|region| region.id.as_str())
        .collect::<HashSet<_>>();
    let mut replacements_by_id = HashMap::with_capacity(parsed.regions.len());
    for replacement in parsed.regions {
        if !expected.contains(replacement.id.as_str()) {
            return Err(AiError::new("unknownConflictRegion"));
        }
        if replacement.replacement.contains("<<<<<<<")
            || replacement.replacement.contains("=======")
            || replacement.replacement.contains(">>>>>>>")
        {
            return Err(AiError::new("unresolvedConflictMarkers"));
        }
        let id = replacement.id.clone();
        if replacements_by_id.insert(id, replacement).is_some() {
            return Err(AiError::new("duplicateConflictRegion"));
        }
    }
    if replacements_by_id.len() != regions.len() {
        return Err(AiError::new("missingConflictRegions"));
    }
    let mut replacements = Vec::with_capacity(regions.len());
    for region in regions {
        replacements.push(
            replacements_by_id
                .remove(&region.id)
                .ok_or_else(|| AiError::new("missingConflictRegions"))?,
        );
    }
    Ok(replacements)
}

fn normalise_replacement_line_endings(replacement: &str, original: &str) -> String {
    if original.contains("\r\n") {
        replacement.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        replacement.replace("\r\n", "\n")
    }
}

fn write_atomically(path: &Path, contents: &[u8]) -> Result<(), AiError> {
    let parent = path
        .parent()
        .ok_or_else(|| AiError::new("fileWriteFailed"))?;
    let permissions = path
        .metadata()
        .map_err(|_| AiError::new("fileWriteFailed"))?
        .permissions();
    let mut temporary =
        tempfile::NamedTempFile::new_in(parent).map_err(|_| AiError::new("fileWriteFailed"))?;
    temporary
        .write_all(contents)
        .map_err(|_| AiError::new("fileWriteFailed"))?;
    temporary
        .flush()
        .map_err(|_| AiError::new("fileWriteFailed"))?;
    temporary
        .as_file()
        .set_permissions(permissions)
        .map_err(|_| AiError::new("fileWriteFailed"))?;
    temporary
        .persist(path)
        .map_err(|_| AiError::new("fileWriteFailed"))?;
    Ok(())
}

fn read_bounded_file(path: &Path, maximum_bytes: usize) -> Result<Vec<u8>, AiError> {
    let file = std::fs::File::open(path).map_err(|_| AiError::new("fileUnavailable"))?;
    let mut bytes = Vec::new();
    file.take(maximum_bytes as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| AiError::new("fileUnavailable"))?;
    if bytes.len() > maximum_bytes {
        return Err(AiError::new("contextTooLarge"));
    }
    Ok(bytes)
}

fn unmerged_index_entries(repo_path: &str, file_path: &str) -> Result<Vec<u8>, AiError> {
    let output = git_output(
        repo_path,
        &["--literal-pathspecs", "ls-files", "-u", "-z", "--", file_path],
        MAX_GIT_METADATA_OUTPUT_BYTES,
    )?;
    if output.is_empty() {
        return Err(AiError::new("noUnmergedIndex"));
    }
    Ok(output)
}

fn file_index_entries(repo_path: &str, file_path: &str) -> Result<Vec<u8>, AiError> {
    git_output(
        repo_path,
        &["--literal-pathspecs", "ls-files", "--stage", "-z", "--", file_path],
        MAX_GIT_METADATA_OUTPUT_BYTES,
    )
}

fn stage_conflict_file(repo_path: &str, file_path: &str) -> Result<Vec<u8>, AiError> {
    let status = crate::git_command()
        .arg("-C")
        .arg(repo_path)
        .args(["--literal-pathspecs", "add", "--", file_path])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|_| AiError::new("gitUnavailable"))?;
    if !status.success() {
        return Err(AiError::new("conflictStageFailed"));
    }
    let entries = file_index_entries(repo_path, file_path)?;
    if entries.is_empty() {
        return Err(AiError::new("conflictStageFailed"));
    }
    Ok(entries)
}

fn restore_unmerged_index(
    repo_path: &str,
    file_path: &str,
    unmerged_index: &[u8],
) -> Result<(), AiError> {
    let first_entry = unmerged_index
        .split(|byte| *byte == 0)
        .next()
        .ok_or_else(|| AiError::new("conflictUndoFailed"))?;
    let mut fields = first_entry.split(|byte| *byte == b' ');
    fields
        .next()
        .ok_or_else(|| AiError::new("conflictUndoFailed"))?;
    let object_id = fields
        .next()
        .ok_or_else(|| AiError::new("conflictUndoFailed"))?;
    if object_id.is_empty() || !object_id.iter().all(u8::is_ascii_hexdigit) {
        return Err(AiError::new("conflictUndoFailed"));
    }

    let mut input =
        Vec::with_capacity(unmerged_index.len() + file_path.len() + object_id.len() + 4);
    input.extend_from_slice(b"0 ");
    input.extend(std::iter::repeat_n(b'0', object_id.len()));
    input.push(b'\t');
    input.extend_from_slice(file_path.as_bytes());
    input.push(0);
    input.extend_from_slice(unmerged_index);

    let mut child = crate::git_command()
        .arg("-C")
        .arg(repo_path)
        .args(["update-index", "-z", "--index-info"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| AiError::new("gitUnavailable"))?;
    child
        .stdin
        .take()
        .ok_or_else(|| AiError::new("conflictUndoFailed"))?
        .write_all(&input)
        .map_err(|_| AiError::new("conflictUndoFailed"))?;
    let status = child
        .wait()
        .map_err(|_| AiError::new("conflictUndoFailed"))?;
    if !status.success() {
        return Err(AiError::new("conflictUndoFailed"));
    }
    Ok(())
}

fn prepare_conflict(
    repo_path: &str,
    file_path: &str,
    maximum_bytes: usize,
) -> Result<PreparedConflict, AiError> {
    let repository = Path::new(repo_path)
        .canonicalize()
        .map_err(|_| AiError::new("invalidRepository"))?;
    let unmerged_index = unmerged_index_entries(repo_path, file_path)?;
    let operation = repository_operation(repo_path)?.unwrap_or("unmerged index");
    let path = safe_repository_file(repo_path, file_path)?;
    let original_bytes = read_bounded_file(&path, maximum_bytes)?;
    if original_bytes.contains(&0) {
        return Err(AiError::new("unsupportedFile"));
    }
    let original =
        String::from_utf8(original_bytes.clone()).map_err(|_| AiError::new("unsupportedFile"))?;
    let regions = parse_conflict_regions(&original)?;
    Ok(PreparedConflict {
        repository,
        original_bytes,
        operation,
        unmerged_index,
        regions,
    })
}

fn proposal_id(original: &[u8]) -> String {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "{:x}",
        Sha256::digest(format!(
            "{}:{timestamp}:{:x}",
            std::process::id(),
            Sha256::digest(original)
        ))
    )
}

#[tauri::command]
pub async fn get_ai_conflict_eligibilities(
    request: ConflictEligibilityBatchRequest,
    app: tauri::AppHandle,
) -> Result<Vec<ConflictEligibilityItem>, AiError> {
    use tauri::Manager;

    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let settings = state.git_service.get_settings();
        let configuration = match state.ai_extension.environment.resolve(&settings) {
            Ok(configuration) => configuration,
            Err(error) => {
                return request
                    .file_paths
                    .into_iter()
                    .map(|file_path| ConflictEligibilityItem {
                        file_path,
                        token: None,
                        eligible: false,
                        reason: Some(error.code),
                    })
                    .collect();
            }
        };
        let (_, exclusions) =
            repository_context_options(&state, &request.repo_path, &configuration);
        conflict_eligibilities(request, exclusions)
    })
    .await
    .map_err(|_| AiError::new("fileUnavailable"))
}

fn conflict_eligibilities(
    request: ConflictEligibilityBatchRequest,
    exclusions: Vec<String>,
) -> Vec<ConflictEligibilityItem> {
    let index = git_output(
        &request.repo_path,
        &["ls-files", "-u", "-z"],
        16 * 1024 * 1024,
    );
    let operation = repository_operation(&request.repo_path);
    let mut paths = HashMap::<Vec<u8>, Vec<u8>>::new();
    if let Ok(records) = &index {
        for record in records.split(|byte| *byte == 0) {
            if let Some(tab) = record.iter().position(|byte| *byte == b'\t') {
                let stages = paths.entry(record[tab + 1..].to_vec()).or_default();
                stages.extend_from_slice(record);
                stages.push(0);
            }
        }
    }
    let previous: HashMap<_, _> = request
        .previous
        .into_iter()
        .map(|item| (item.file_path.clone(), item))
        .collect();
    request
        .file_paths
        .into_iter()
        .map(|file_path| {
            let mut token = None;
            let result = (|| -> Result<(), AiError> {
                if excluded_path(&file_path, &exclusions) {
                    return Err(AiError::new("sensitivePath"));
                }
                if let Err(error) = &index {
                    return Err(error.clone());
                }
                let stages = paths
                    .get(file_path.as_bytes())
                    .ok_or_else(|| AiError::new("noUnmergedIndex"))?;
                let operation = operation.as_ref().map_err(Clone::clone)?.unwrap_or("");
                let path = safe_repository_file(&request.repo_path, &file_path)?;
                let bytes = read_bounded_file(&path, MAX_COMMIT_TOTAL_CONTEXT_BYTES)?;
                if bytes.contains(&0) {
                    return Err(AiError::new("unsupportedFile"));
                }
                let mut hash = Sha256::new();
                hash.update(b"gitmun-conflict-eligibility-v1");
                hash.update(stages);
                hash.update(operation.as_bytes());
                hash.update([0]);
                hash.update(&bytes);
                let current_token = format!("{:x}", hash.finalize());
                if previous.get(&file_path).is_some_and(|item| {
                    item.eligible && item.token.as_deref() == Some(current_token.as_str())
                }) {
                    token = Some(current_token);
                    return Ok(());
                }
                let content =
                    String::from_utf8(bytes).map_err(|_| AiError::new("unsupportedFile"))?;
                parse_conflict_regions(&content)?;
                token = Some(current_token);
                Ok(())
            })();
            ConflictEligibilityItem {
                file_path,
                token,
                eligible: result.is_ok(),
                reason: result.err().map(|error| error.code),
            }
        })
        .collect()
}

async fn resolve_conflict_with_ai_inner(
    request: ResolveConflictWithAiRequest,
    state: &AppState,
    app: &tauri::AppHandle,
    cancellation: Option<CancellationToken>,
) -> Result<AiConflictProposalResult, AiError> {
    resolve_conflict_with_ai_inner_filtered(request, state, app, cancellation, None).await
}

async fn resolve_conflict_with_ai_inner_filtered(
    request: ResolveConflictWithAiRequest,
    state: &AppState,
    app: &tauri::AppHandle,
    cancellation: Option<CancellationToken>,
    regen_ids: Option<HashSet<String>>,
) -> Result<AiConflictProposalResult, AiError> {
    emit_ai_progress(
        app,
        &request.operation_id,
        "conflictResolution",
        "collectingContext",
    );
    let (mut configuration, api_key) =
        configured_settings(state, true, AiTask::ConflictResolution).await?;
    attach_chatgpt_operation(state, &request.operation_id, &configuration)?;
    let (_, exclusions) = repository_context_options(state, &request.repo_path, &configuration);
    if excluded_path(&request.file_path, &exclusions) {
        return Err(AiError::new("sensitivePath"));
    }
    apply_repository_prompts(
        state,
        &request.repo_path,
        &mut configuration,
        AiTask::ConflictResolution,
    )
    .await?;
    let runtime = state
        .ai_extension
        .runtime
        .as_ref()
        .ok_or_else(|| AiError::new("network"))?;
    require_consent(state, &configuration)?;
    let maximum_bytes = configuration.conflict_context_limit_kib as usize * 1024;
    let repo_path = request.repo_path.clone();
    let file_path = request.file_path.clone();
    let prepared = tauri::async_runtime::spawn_blocking(move || {
        prepare_conflict(&repo_path, &file_path, maximum_bytes)
    })
    .await
    .map_err(|_| AiError::new("fileUnavailable"))??;
    let regions: Vec<_> = if let Some(regen_ids) = &regen_ids {
        prepared
            .regions
            .into_iter()
            .filter(|region| regen_ids.contains(&region.id))
            .collect()
    } else {
        prepared.regions
    };
    let prompt = build_conflict_prompt(&request.file_path, prepared.operation, &regions);
    validate_context_size(
        prompt
            .len()
            .saturating_add(configuration.conflict_resolution_prompt.len()),
        configuration.conflict_context_limit_kib,
    )?;
    emit_ai_progress(
        app,
        &request.operation_id,
        "conflictResolution",
        "contactingProvider",
    );
    let mut budget = AiRequestBudget::new();
    let output_contract = AiOutputContract::JsonSchema {
        name: "gitmun_conflict_resolution",
        schema: serde_json::json!({
            "type": "object",
            "properties": {
                "regions": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": {"type": "string"},
                            "replacement": {"type": "string"},
                            "explanation": {"type": "string"}
                        },
                        "required": ["id", "replacement", "explanation"],
                        "additionalProperties": false
                    }
                }
            },
            "required": ["regions"],
            "additionalProperties": false
        }),
    };
    let (result, _, structured_output_mode) = run_provider_with_output(
        runtime,
        &configuration,
        &api_key,
        &configuration.conflict_resolution_prompt,
        &prompt,
        configuration.conflict_resolution_max_tokens,
        AiTask::ConflictResolution,
        &mut budget,
        &output_contract,
        cancellation,
    )
    .await?;
    let _ = state
        .git_service
        .update_structured_output_modes(runtime.structured_output_modes());
    if result.output_truncated {
        return Err(AiError::new("outputTruncated").with_provider_response(result.metadata()));
    }
    let replacements = parse_conflict_replacements(
        &result.text,
        &regions,
        structured_output_mode.unwrap_or(AiStructuredOutputMode::PromptOnly),
    )
    .map_err(|error| error.with_provider_response(result.metadata()))?;
    require_unchanged_chatgpt_profile(state, &configuration)?;
    let proposal_id = proposal_id(&prepared.original_bytes);
    let proposals = regions
        .iter()
        .zip(&replacements)
        .map(|(region, replacement)| AiConflictRegionProposal {
            id: region.id.clone(),
            original: region.original.clone(),
            ours: region.ours.clone(),
            theirs: region.theirs.clone(),
            ancestor: region.ancestor.clone(),
            proposed: replacement.replacement.clone(),
            explanation: Some(replacement.explanation.clone()),
        })
        .collect::<Vec<_>>();
    let session_replacements = regions
        .iter()
        .zip(replacements)
        .map(|(region, replacement)| crate::ai::ConflictReplacement {
            id: region.id.clone(),
            start: region.start,
            end: region.end,
            replacement: replacement.replacement,
        })
        .collect();
    state.ai_extension.conflict_sessions.insert(
        proposal_id.clone(),
        crate::ai::ConflictSession::new(
            prepared.repository,
            request.file_path.clone(),
            prepared.original_bytes,
            prepared.unmerged_index,
            session_replacements,
        ),
    )?;
    emit_ai_progress(app, &request.operation_id, "conflictResolution", "complete");
    Ok(AiConflictProposalResult {
        proposal_id,
        file_path: request.file_path,
        regions: proposals,
        usage: result.usage,
        request_id: result.request_id,
        generation_id: result.generation_id,
        routed_provider: result.routed_provider,
        routed_model: result.routed_model,
    })
}

#[tauri::command]
pub async fn resolve_conflict_with_ai(
    mut request: ResolveConflictWithAiRequest,
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<AiConflictProposalResult, AiError> {
    let started_at = Instant::now();
    if request.operation_id.is_empty() {
        request.operation_id = format!("conflict-{}", operation_nonce());
    }
    let operation_id = request.operation_id.clone();
    let cancellation = state.ai_extension.operations.begin(&operation_id)?;
    let result = tokio::select! {
        _ = cancellation.cancelled() => Err(AiError::new("operationCancelled")),
        result = tokio::time::timeout(AI_OPERATION_TIMEOUT, resolve_conflict_with_ai_inner(request, &state, &app, Some(cancellation.clone()))) => {
            result.map_err(|_| AiError::new("timeout")).and_then(|result| result)
        },
    };
    state.ai_extension.operations.finish(&operation_id);
    record_conflict_usage(&state, "conflictResolution", started_at, &result);
    result
}

#[tauri::command]
pub async fn regenerate_ai_conflict_regions(
    mut request: RegenerateAiConflictRegionsRequest,
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<AiConflictProposalResult, AiError> {
    if request.region_ids.is_empty() {
        return Err(AiError::new("noConflictRegionsSelected"));
    }
    let (session_clone, proposal_id) =
        state
            .ai_extension
            .conflict_sessions
            .mutate(&request.proposal_id, |s| {
                if !s.applied_ids.is_empty() {
                    return Err(AiError::new("fileChanged"));
                }
                if request.region_ids.iter().any(|id| {
                    !s.replacements
                        .iter()
                        .any(|replacement| &replacement.id == id)
                }) {
                    return Err(AiError::new("conflictRegionUnknown"));
                }
                Ok((s.clone(), request.proposal_id.clone()))
            })?;
    if request.operation_id.is_empty() {
        request.operation_id = format!("conflict-{}", operation_nonce());
    }
    let operation_id = request.operation_id.clone();
    let conflict_request = ResolveConflictWithAiRequest {
        repo_path: session_clone.repository.to_string_lossy().to_string(),
        file_path: session_clone.file_path.clone(),
        operation_id: operation_id.clone(),
    };
    let started_at = Instant::now();
    let cancellation = state.ai_extension.operations.begin(&operation_id)?;
    let region_ids: HashSet<String> = request.region_ids.iter().cloned().collect();
    let result = tokio::select! {
        _ = cancellation.cancelled() => Err(AiError::new("operationCancelled")),
        result = tokio::time::timeout(AI_OPERATION_TIMEOUT, resolve_conflict_with_ai_inner_filtered(conflict_request, &state, &app, Some(cancellation.clone()), Some(region_ids))) => {
            result.map_err(|_| AiError::new("timeout")).and_then(|result| result)
        },
    };
    state.ai_extension.operations.finish(&operation_id);
    record_conflict_usage(&state, "conflictRegeneration", started_at, &result);
    let mut result = result?;
    let generated_session = state
        .ai_extension
        .conflict_sessions
        .get(&result.proposal_id)?;
    state
        .ai_extension
        .conflict_sessions
        .mutate(&proposal_id, |s| {
            for replacement in &mut s.replacements {
                if request.region_ids.contains(&replacement.id) {
                    let generated = generated_session
                        .replacements
                        .iter()
                        .find(|generated| generated.id == replacement.id)
                        .ok_or_else(|| AiError::new("conflictRegionUnknown"))?;
                    replacement.replacement = generated.replacement.clone();
                }
            }
            Ok(())
        })?;
    state
        .ai_extension
        .conflict_sessions
        .remove(&result.proposal_id)?;
    result.proposal_id = request.proposal_id;
    result
        .regions
        .retain(|region| request.region_ids.contains(&region.id));
    Ok(result)
}

#[tauri::command]
pub fn get_ai_usage_history(state: tauri::State<'_, AppState>) -> Vec<crate::ai::AiUsageRecord> {
    state.git_service.get_settings().extensions.ai.usage_history
}

#[tauri::command]
pub fn clear_ai_usage_history(state: tauri::State<'_, AppState>) -> Result<(), AiError> {
    state
        .git_service
        .clear_ai_usage_history()
        .map(|_| ())
        .map_err(|_| AiError::new("configurationWriteFailed"))
}

#[tauri::command]
pub async fn get_ai_conflict_context_preview(
    request: ResolveConflictWithAiRequest,
    state: tauri::State<'_, AppState>,
) -> Result<AiContextPreview, AiError> {
    let settings = state.git_service.get_settings();
    let mut configuration = state.ai_extension.environment.resolve(&settings)?;
    let (_, exclusions) = repository_context_options(&state, &request.repo_path, &configuration);
    if excluded_path(&request.file_path, &exclusions) {
        return Err(AiError::new("sensitivePath"));
    }
    apply_repository_prompts(
        &state,
        &request.repo_path,
        &mut configuration,
        AiTask::ConflictResolution,
    )
    .await?;
    validate_effective_configuration(&configuration, true)?;
    let maximum_bytes = configuration.conflict_context_limit_kib as usize * 1024;
    let file_path = request.file_path.clone();
    let prepared = tauri::async_runtime::spawn_blocking(move || {
        prepare_conflict(&request.repo_path, &request.file_path, maximum_bytes)
    })
    .await
    .map_err(|_| AiError::new("fileUnavailable"))??;
    let context_bytes = build_conflict_prompt(&file_path, prepared.operation, &prepared.regions)
        .len()
        .saturating_add(configuration.conflict_resolution_prompt.len());
    Ok(AiContextPreview {
        provider: configuration.provider,
        destination_authority: configuration.destination_authority()?,
        task: "conflictResolution",
        files: vec![file_path],
        excluded_files: Vec::new(),
        context_size_kib: context_bytes.div_ceil(1024),
        context_limit_kib: configuration.conflict_context_limit_kib,
        includes_commit_history: false,
    })
}

fn apply_conflict_session(
    mut session: crate::ai::ConflictSession,
) -> Result<(crate::ai::ConflictSession, bool), AiError> {
    let repository = session.repository.to_string_lossy().to_string();
    let path = safe_repository_file(&repository, &session.file_path)?;
    let current = read_bounded_file(&path, MAX_COMMIT_TOTAL_CONTEXT_BYTES)?;
    if md5::compute(&current) != session.current_hash {
        return Err(AiError::new("fileChanged"));
    }
    if unmerged_index_entries(&repository, &session.file_path)? != session.unmerged_index {
        return Err(AiError::new("indexChanged"));
    }

    let original =
        String::from_utf8(session.original.clone()).map_err(|_| AiError::new("unsupportedFile"))?;
    let mut resolved = original.clone();
    for replacement in session.replacements.iter().rev() {
        if session.applied_ids.contains(&replacement.id) {
            let replacement_text =
                normalise_replacement_line_endings(&replacement.replacement, &original);
            resolved.replace_range(replacement.start..replacement.end, &replacement_text);
        }
    }
    write_atomically(&path, resolved.as_bytes())?;

    let marked_resolved = session.applied_ids.len() == session.replacements.len();
    if marked_resolved {
        match stage_conflict_file(&repository, &session.file_path) {
            Ok(resolved_index) => session.resolved_index = Some(resolved_index),
            Err(_) => {
                drop(restore_unmerged_index(
                    &repository,
                    &session.file_path,
                    &session.unmerged_index,
                ));
                drop(write_atomically(&path, &current));
                return Err(AiError::new("conflictStageFailed"));
            }
        }
    }
    session.current_hash = md5::compute(resolved.as_bytes());
    Ok((session, marked_resolved))
}

fn undo_conflict_session(session: &crate::ai::ConflictSession) -> Result<(), AiError> {
    let repository = session.repository.to_string_lossy().to_string();
    let path = safe_repository_file(&repository, &session.file_path)?;
    let current = read_bounded_file(&path, MAX_COMMIT_TOTAL_CONTEXT_BYTES)?;
    if md5::compute(&current) != session.current_hash {
        return Err(AiError::new("fileChanged"));
    }

    if let Some(resolved_index) = &session.resolved_index {
        if file_index_entries(&repository, &session.file_path)? != *resolved_index {
            return Err(AiError::new("indexChanged"));
        }
        write_atomically(&path, &session.original)?;
        if restore_unmerged_index(&repository, &session.file_path, &session.unmerged_index).is_err()
        {
            drop(write_atomically(&path, &current));
            return Err(AiError::new("conflictUndoFailed"));
        }
    } else {
        if unmerged_index_entries(&repository, &session.file_path)? != session.unmerged_index {
            return Err(AiError::new("indexChanged"));
        }
        write_atomically(&path, &session.original)?;
    }
    Ok(())
}

#[tauri::command]
pub async fn apply_ai_conflict_proposal(
    request: ApplyAiConflictProposalRequest,
    state: tauri::State<'_, AppState>,
) -> Result<AiConflictResolutionResult, AiError> {
    let session = state
        .ai_extension
        .conflict_sessions
        .mutate(&request.proposal_id, |s| {
            if request.region_ids.iter().any(|id| {
                !s.replacements
                    .iter()
                    .any(|replacement| &replacement.id == id)
            }) {
                return Err(AiError::new("conflictRegionUnknown"));
            }
            if request.region_ids.is_empty() {
                return Err(AiError::new("noConflictRegionsSelected"));
            }
            let mut session = s.clone();
            session
                .applied_ids
                .extend(request.region_ids.iter().cloned());
            Ok(session)
        })?;
    let proposal_id = request.proposal_id;
    let result = tauri::async_runtime::spawn_blocking(move || apply_conflict_session(session))
        .await
        .map_err(|_| AiError::new("fileWriteFailed"))??;
    let resolved_regions = result.0.applied_ids.len();
    let file_path = result.0.file_path.clone();
    state
        .ai_extension
        .conflict_sessions
        .mutate(&proposal_id, |s| {
            s.current_hash = result.0.current_hash;
            s.resolved_index.clone_from(&result.0.resolved_index);
            s.applied_ids = s
                .applied_ids
                .union(&result.0.applied_ids)
                .cloned()
                .collect();
            Ok(())
        })?;
    Ok(AiConflictResolutionResult {
        file_path,
        resolved_regions,
        marked_resolved: result.1,
    })
}

#[tauri::command]
pub async fn undo_ai_conflict_proposal(
    proposal_id: String,
    state: tauri::State<'_, AppState>,
) -> Result<AiConflictResolutionResult, AiError> {
    let session = state.ai_extension.conflict_sessions.get(&proposal_id)?;
    let file_path = session.file_path.clone();
    tauri::async_runtime::spawn_blocking(move || undo_conflict_session(&session))
        .await
        .map_err(|_| AiError::new("fileWriteFailed"))??;
    state.ai_extension.conflict_sessions.remove(&proposal_id)?;
    Ok(AiConflictResolutionResult {
        file_path,
        resolved_regions: 0,
        marked_resolved: false,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiConflictBatchUndoResult {
    pub undone: usize,
    pub failed: Vec<AiConflictBatchUndoFailure>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiConflictBatchUndoFailure {
    pub proposal_id: String,
    pub reason: String,
}

#[tauri::command]
pub async fn undo_ai_conflict_batch(
    proposal_ids: Vec<String>,
    state: tauri::State<'_, AppState>,
) -> Result<AiConflictBatchUndoResult, AiError> {
    let mut undone = 0;
    let mut failed = Vec::new();
    for proposal_id in proposal_ids {
        match state.ai_extension.conflict_sessions.get(&proposal_id) {
            Ok(session) => {
                match tauri::async_runtime::spawn_blocking(move || undo_conflict_session(&session))
                    .await
                {
                    Ok(Ok(())) => {
                        state.ai_extension.conflict_sessions.remove(&proposal_id)?;
                        undone += 1;
                    }
                    Ok(Err(error)) => failed.push(AiConflictBatchUndoFailure {
                        proposal_id,
                        reason: error.code.to_string(),
                    }),
                    Err(_) => failed.push(AiConflictBatchUndoFailure {
                        proposal_id,
                        reason: "fileWriteFailed".to_string(),
                    }),
                }
            }
            Err(error) => failed.push(AiConflictBatchUndoFailure {
                proposal_id,
                reason: error.code.to_string(),
            }),
        }
    }
    Ok(AiConflictBatchUndoResult { undone, failed })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::mpsc;

    fn provider_configuration(provider: AiProvider, endpoint: String) -> EffectiveAiConfiguration {
        EffectiveAiConfiguration {
            enabled: true,
            chat_gpt_account_id: None,
            profile_id: "test".to_string(),
            provider,
            endpoint,
            model: "test-model".to_string(),
            commit_message_model: String::new(),
            api_style: AiApiStyle::ChatCompletions,
            request_path: if provider == AiProvider::Claude {
                "/messages".to_string()
            } else {
                "/chat/completions".to_string()
            },
            models_path: "/models".to_string(),
            auth_mode: AiAuthMode::Bearer,
            auth_header: "Authorization".to_string(),
            max_tokens_field: "max_completion_tokens".to_string(),
            extra_headers: Default::default(),
            azure_deployment: String::new(),
            azure_api_version: String::new(),
            reasoning_preference: AiReasoningPreference::Automatic,
            effort_capability: AiEffortCapability::Unknown,
            open_router: OpenRouterSettings::default(),
            commit_context_limit_kib: 24,
            conflict_context_limit_kib: 48,
            commit_message_max_tokens: 512,
            conflict_resolution_max_tokens: 4096,
            commit_message_prompt: String::new(),
            conflict_resolution_prompt: String::new(),
            include_commit_history: true,
            global_exclusions: Vec::new(),
            sources: Default::default(),
            environment_fields: Vec::new(),
            environment_api_key: false,
        }
    }

    fn configuration_request(profile_id: Option<&str>) -> SaveAiConfigurationRequest {
        SaveAiConfigurationRequest {
            enabled: Some(true),
            profile_id: profile_id.map(str::to_string),
            profile_name: Some("Profile".to_string()),
            provider: AiProvider::OpenAi,
            endpoint: "https://api.openai.com/v1".to_string(),
            model: "test-model".to_string(),
            commit_message_model: None,
            reasoning_preference: AiReasoningPreference::Automatic,
            api_style: None,
            request_path: None,
            models_path: None,
            auth_mode: None,
            auth_header: None,
            max_tokens_field: None,
            azure_deployment: None,
            azure_api_version: None,
            open_router: None,
            api_key: None,
        }
    }

    #[test]
    fn usage_history_records_commit_message_override_model() {
        let mut configuration =
            provider_configuration(AiProvider::OpenAi, "https://api.openai.com/v1".to_string());
        configuration.model = "main-model".to_string();
        configuration.commit_message_model = "commit-model".to_string();

        for (task, expected_model) in [
            ("commitMessage", "commit-model"),
            ("conflictResolution", "main-model"),
            ("conflictRegeneration", "main-model"),
            ("stagedReview", "main-model"),
            ("branchSummary", "main-model"),
            ("pullRequestDescription", "main-model"),
            ("releaseNotes", "main-model"),
        ] {
            let mut resolved = configuration.clone();
            resolved.apply_task_model(usage_task_from_identifier(task));
            assert_eq!(
                resolved.model, expected_model,
                "usage task {task} should record {expected_model}"
            );
        }
    }

    #[test]
    fn chatgpt_profiles_fix_routes_and_reject_api_key_or_endpoint_overrides() {
        let mut request = configuration_request(Some("chatgpt"));
        request.provider = AiProvider::ChatGpt;
        let profile = profile_from_request(&request, None);
        assert_eq!(profile.api_style, AiApiStyle::Responses);
        assert_eq!(profile.request_path, "/responses");
        assert_eq!(profile.models_path, "/models");
        assert!(profile.max_tokens_field.is_empty());
        assert!(validate_configuration(&request).is_ok());
        request.api_key = Some("api-key".into());
        assert_eq!(
            validate_configuration(&request).unwrap_err().code,
            "chatGptConfigurationInvalid"
        );
        request.api_key = None;
        request.endpoint = "https://proxy.example/v1".into();
        assert_eq!(
            validate_configuration(&request).unwrap_err().code,
            "chatGptConfigurationInvalid"
        );
        request.endpoint = "https://api.openai.com/v1".into();
        request.request_path = Some("/chat/completions".into());
        assert_eq!(
            validate_configuration(&request).unwrap_err().code,
            "chatGptConfigurationInvalid"
        );
    }

    #[test]
    fn chatgpt_profile_credentials_are_references_and_never_api_keys() {
        let mut request = configuration_request(Some("chatgpt"));
        request.provider = AiProvider::ChatGpt;
        let mut profile = profile_from_request(&request, None);
        assert!(profile.chat_gpt_account_id.is_none());
        profile.chat_gpt_account_id = Some("registration".into());
        profile.chat_gpt_disconnected = true;
        let encoded = serde_json::to_value(&profile).unwrap();
        assert_eq!(encoded["chatGptAccountId"], "registration");
        assert!(encoded.get("accessToken").is_none());
        assert_eq!(
            profile_from_request(&request, Some(&profile))
                .chat_gpt_account_id
                .as_deref(),
            Some("registration")
        );
        assert!(profile_from_request(&request, Some(&profile)).chat_gpt_disconnected);
        request.provider = AiProvider::OpenAi;
        assert!(
            profile_from_request(&request, Some(&profile))
                .chat_gpt_account_id
                .is_none()
        );
    }

    #[test]
    fn unavailable_chatgpt_storage_does_not_break_the_settings_view() {
        let directory = tempfile::tempdir().unwrap();
        let git_service = crate::git::handler::GitService::new();
        git_service.initialise_config(directory.path().join("config.toml"));
        let mut request = configuration_request(Some("chatgpt"));
        request.provider = AiProvider::ChatGpt;
        git_service
            .save_ai_profile(true, profile_from_request(&request, None))
            .unwrap();
        let state = AppState {
            git_service,
            avatar_service: Arc::new(crate::avatar::AvatarService::new(
                crate::git::types::AvatarProviderMode::default(),
                false,
            )),
            ai_extension: crate::ai::AiExtensionState::new(),
        };
        let view = tauri::async_runtime::block_on(configuration_view(&state)).unwrap();
        assert!(!view.configured);
        assert!(view.chat_gpt_account.is_none());
        assert_eq!(view.chat_gpt_error.unwrap().code, "chatGptStorageFailed");
        assert_eq!(
            state
                .git_service
                .get_settings()
                .extensions
                .ai
                .profiles
                .len(),
            1
        );
    }

    #[test]
    fn attaching_after_disconnect_rejects_the_old_profile_configuration() {
        let directory = tempfile::tempdir().unwrap();
        let git_service = crate::git::handler::GitService::new();
        git_service.initialise_config(directory.path().join("config.toml"));
        git_service
            .save_ai_profile(
                true,
                AiProfile {
                    id: "chatgpt".into(),
                    provider: AiProvider::ChatGpt,
                    ..Default::default()
                },
            )
            .unwrap();
        git_service
            .set_ai_profile_chatgpt_account("chatgpt", "account".into(), None, false)
            .unwrap();
        let state = AppState {
            git_service,
            avatar_service: Arc::new(crate::avatar::AvatarService::new(
                crate::git::types::AvatarProviderMode::default(),
                false,
            )),
            ai_extension: crate::ai::AiExtensionState::new(),
        };
        let configuration = state
            .ai_extension
            .environment
            .resolve(&state.git_service.get_settings())
            .unwrap();
        state.ai_extension.operations.begin("operation").unwrap();
        state
            .git_service
            .disconnect_ai_profile_chatgpt("chatgpt")
            .unwrap();
        state
            .ai_extension
            .operations
            .cancel_profile("chatgpt")
            .unwrap();
        assert_eq!(
            attach_chatgpt_operation(&state, "operation", &configuration)
                .unwrap_err()
                .code,
            "operationCancelled"
        );
        state.ai_extension.operations.finish("operation");
    }

    #[test]
    fn commit_command_contract_uses_camel_case_json() {
        let request: GenerateAiCommitMessagesRequest = serde_json::from_value(json!({
            "repoPath": "/tmp/repository",
            "subjectLimit": 72,
            "operationId": "commit-test",
            "candidateCount": 2,
            "commitType": "feat",
            "issueKey": "AI-19",
            "existingMessage": "Existing subject"
        }))
        .unwrap();

        assert_eq!(request.repo_path, "/tmp/repository");
        assert_eq!(request.subject_limit, 72);
        assert_eq!(request.candidate_count, 2);
        assert_eq!(request.operation_id, "commit-test");
        assert_eq!(request.issue_key, "AI-19");

        let response = serde_json::to_value(AiCommitMessageResult {
            message: "feat: add AI coverage".to_string(),
            usage: AiUsage::default(),
            request_id: Some("request-1".to_string()),
            generation_id: None,
            routed_provider: Some("provider".to_string()),
            routed_model: Some("model".to_string()),
        })
        .unwrap();
        assert_eq!(response["requestId"], "request-1");
        assert_eq!(response["routedProvider"], "provider");
        assert!(response.get("request_id").is_none());
    }

    #[test]
    fn writing_command_contract_uses_camel_case_json() {
        let request: GenerateAiWritingRequest = serde_json::from_value(json!({
            "repoPath": "/tmp/repository",
            "task": "BranchSummary",
            "baseReference": "main",
            "additionalInstruction": "Keep it concise",
            "operationId": "writing-test"
        }))
        .unwrap();

        assert_eq!(request.repo_path, "/tmp/repository");
        assert_eq!(request.base_reference, "main");
        assert_eq!(request.additional_instruction, "Keep it concise");
        assert_eq!(request.operation_id, "writing-test");

        let response = serde_json::to_value(AiWritingResult {
            content: "Summary".to_string(),
            usage: AiUsage::default(),
            request_id: Some("request-2".to_string()),
            generation_id: Some("generation-2".to_string()),
            routed_provider: None,
            routed_model: Some("model".to_string()),
        })
        .unwrap();
        assert_eq!(response["content"], "Summary");
        assert_eq!(response["generationId"], "generation-2");
        assert_eq!(response["routedModel"], "model");
    }

    #[test]
    fn conflict_command_contract_uses_camel_case_json() {
        let request: ResolveConflictWithAiRequest = serde_json::from_value(json!({
            "repoPath": "/tmp/repository",
            "filePath": "src/conflicted.ts",
            "operationId": "conflict-test"
        }))
        .unwrap();

        assert_eq!(request.repo_path, "/tmp/repository");
        assert_eq!(request.file_path, "src/conflicted.ts");
        assert_eq!(request.operation_id, "conflict-test");

        let response = serde_json::to_value(AiConflictProposalResult {
            proposal_id: "proposal-1".to_string(),
            file_path: request.file_path,
            regions: Vec::new(),
            usage: AiUsage::default(),
            request_id: Some("request-3".to_string()),
            generation_id: None,
            routed_provider: None,
            routed_model: Some("model".to_string()),
        })
        .unwrap();
        assert_eq!(response["proposalId"], "proposal-1");
        assert_eq!(response["filePath"], "src/conflicted.ts");
        assert_eq!(response["routedModel"], "model");
        assert!(response.get("proposal_id").is_none());
    }

    #[test]
    fn a_request_without_a_profile_id_creates_a_new_profile() {
        let mut settings = AiExtensionSettings::default();
        settings.selected_profile_id = "existing".to_string();
        settings.profiles.push(AiProfile {
            id: "existing".to_string(),
            name: "Existing".to_string(),
            ..AiProfile::default()
        });

        let request = configuration_request(None);
        let created = profile_from_request(&request, requested_profile(&request, &settings));
        assert_ne!(created.id, "existing");
        settings.profiles.push(created);
        assert_eq!(settings.profiles.len(), 2);
        assert_eq!(settings.profiles[0].name, "Existing");
        assert_eq!(
            requested_profile(&configuration_request(Some("existing")), &settings)
                .map(|profile| profile.id.as_str()),
            Some("existing")
        );
    }

    #[test]
    fn allows_openrouter_oauth_only_for_the_official_https_origin() {
        assert!(openrouter_oauth_endpoint_allowed(
            &Url::parse("https://openrouter.ai/api/v1").unwrap()
        ));
        assert!(!openrouter_oauth_endpoint_allowed(
            &Url::parse("http://openrouter.ai/api/v1").unwrap()
        ));
        assert!(!openrouter_oauth_endpoint_allowed(
            &Url::parse("https://openrouter.ai.example/api/v1").unwrap()
        ));
        assert!(!openrouter_oauth_endpoint_allowed(
            &Url::parse("https://example.com/api/v1").unwrap()
        ));
    }

    #[test]
    fn repository_commit_defaults_are_trimmed_and_mirrored() {
        let mut policy = AiRepositoryPolicy {
            commit_message_mode: Some(AiCommitMessageMode::ConventionalCommits),
            default_commit_type: " docs ".to_string(),
            default_commit_scope: " ai ".to_string(),
            default_language: " British English ".to_string(),
            ..AiRepositoryPolicy::default()
        };

        normalise_repository_policy(&mut policy).unwrap();

        assert!(policy.conventional_commits);
        assert_eq!(policy.default_commit_type, "docs");
        assert_eq!(policy.default_commit_scope, "ai");
        assert_eq!(policy.default_language, "British English");
    }

    #[test]
    fn repository_commit_defaults_reject_invalid_controls() {
        let mut long_type = AiRepositoryPolicy {
            default_commit_type: "x".repeat(33),
            ..AiRepositoryPolicy::default()
        };
        assert_eq!(
            normalise_repository_policy(&mut long_type)
                .unwrap_err()
                .code,
            "invalidRepositoryPolicy"
        );

        let mut control_scope = AiRepositoryPolicy {
            default_commit_scope: "ai\nsettings".to_string(),
            ..AiRepositoryPolicy::default()
        };
        assert_eq!(
            normalise_repository_policy(&mut control_scope)
                .unwrap_err()
                .code,
            "invalidRepositoryPolicy"
        );
    }

    fn run_git(repo: &Path, arguments: &[&str]) {
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(arguments)
            .status()
            .unwrap();
        assert!(status.success());
    }

    fn read_http_request(stream: &mut TcpStream) -> String {
        let mut request = Vec::new();
        let mut buffer = [0_u8; 4096];
        loop {
            let read = stream.read(&mut buffer).unwrap();
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..read]);
            if let Some(header_end) = request.windows(4).position(|window| window == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&request[..header_end]);
                let content_length = headers
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(str::trim)
                            .map(str::to_string)
                    })
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap_or(0);
                if request.len() >= header_end + 4 + content_length {
                    break;
                }
            }
        }
        String::from_utf8(request).unwrap()
    }

    fn write_http_response(stream: &mut TcpStream, status: &str, body: &str) {
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nX-Request-Id: request-1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(response.as_bytes()).unwrap();
    }

    fn mock_responses(responses: Vec<(String, String)>) -> (String, mpsc::Receiver<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let mut requests = Vec::new();
            for (status, body) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                requests.push(read_http_request(&mut stream));
                write_http_response(&mut stream, &status, &body);
            }
            drop(sender.send(requests));
        });
        (endpoint, receiver)
    }

    #[test]
    fn blocks_sensitive_paths() {
        for path in [
            ".env",
            "config/.env.local",
            ".ssh/config",
            "keys/id_ed25519.pub",
            "certs/client.pem",
            ".dockercfg",
            ".docker/config.json",
            ".git-credentials",
            "git-credentials",
            ".kube/config",
            "terraform/prod.tfvars",
            "secrets/prod.tfvars.json",
            "terraform/prod.tfstate",
            "terraform/prod.tfstate.backup",
            ".terraform.lock.hcl",
            "credentials",
            "credentials.toml",
            "credentials.json",
            "secrets.yml",
            "secrets.yaml",
            "secrets.json",
            ".kubeconfig",
            "kubeconfig",
            "keys/service.keytab",
            "keys/secret.age",
            "keys/signing.pgp",
            "client.gpg",
            ".htpasswd",
            ".k5login",
            "store/app.jks",
            "store/app.keystore",
            "store/app.truststore",
            ".s3cfg",
            ".pgpass",
            "pg_service.conf",
            ".my.cnf",
            ".azurerc",
            ".boto",
            ".token",
            "api.token",
            "config/connectionStrings.config",
        ] {
            assert!(is_sensitive_path(path), "{path}");
        }
        assert!(!is_sensitive_path("src/environment.ts"));
        assert!(!is_sensitive_path("src/credentials.ts"));
        assert!(!is_sensitive_path(".htpasswd.txt"));
        assert!(!is_sensitive_path("terraform/modules/main.tf"));
    }

    #[test]
    fn batch_conflict_eligibility_preserves_order_and_rechecks_content() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        run_git(repo, &["init", "-qb", "main"]);
        run_git(repo, &["config", "user.name", "Test"]);
        run_git(repo, &["config", "user.email", "test@example.com"]);
        run_git(repo, &["config", "commit.gpgsign", "false"]);
        std::fs::write(repo.join("note"), "base\n").unwrap();
        run_git(repo, &["add", "."]);
        run_git(repo, &["commit", "-qm", "base"]);
        run_git(repo, &["checkout", "-qb", "other"]);
        std::fs::write(repo.join("note"), "other\n").unwrap();
        run_git(repo, &["commit", "-qam", "other"]);
        run_git(repo, &["checkout", "-q", "main"]);
        std::fs::write(repo.join("note"), "main\n").unwrap();
        run_git(repo, &["commit", "-qam", "main"]);
        assert!(
            !std::process::Command::new("git")
                .current_dir(repo)
                .args(["merge", "other"])
                .status()
                .unwrap()
                .success()
        );
        let request = |previous| ConflictEligibilityBatchRequest {
            repo_path: repo.to_string_lossy().into_owned(),
            file_paths: vec!["missing".into(), "note".into()],
            previous,
        };
        let first = conflict_eligibilities(request(vec![]), vec![]);
        assert_eq!(first.len(), 2);
        assert_eq!(first[0].reason, Some("noUnmergedIndex"));
        assert!(first[1].eligible);
        let previous = vec![PreviousConflictEligibility {
            file_path: "note".into(),
            token: first[1].token.clone(),
            eligible: true,
        }];
        let unchanged = conflict_eligibilities(request(previous.clone()), vec![]);
        assert_eq!(unchanged[1].token, first[1].token);
        assert!(unchanged[1].token.is_some());
        std::fs::write(repo.join("note"), [0, 1]).unwrap();
        assert_eq!(
            conflict_eligibilities(request(previous.clone()), vec![])[1].reason,
            Some("unsupportedFile")
        );
        std::fs::write(
            repo.join("note"),
            vec![b'x'; MAX_COMMIT_TOTAL_CONTEXT_BYTES + 1],
        )
        .unwrap();
        assert_eq!(
            conflict_eligibilities(request(previous.clone()), vec![])[1].reason,
            Some("contextTooLarge")
        );
        std::fs::write(repo.join("note"), "resolved\n").unwrap();
        let second = conflict_eligibilities(request(previous), vec![]);
        assert!(!second[1].eligible);
        run_git(repo, &["add", "note"]);
        assert_eq!(
            conflict_eligibilities(request(vec![]), vec![])[1].reason,
            Some("noUnmergedIndex")
        );
        let excluded = conflict_eligibilities(request(vec![]), vec!["note".into()]);
        assert_eq!(excluded[1].reason, Some("sensitivePath"));
    }

    #[test]
    fn excluded_path_matches_user_globs() {
        let exclusions = vec!["vendor/**".to_string(), "secrets/*".to_string()];
        assert!(excluded_path("vendor/lib/a.rs", &exclusions));
        assert!(excluded_path("secrets/token.txt", &exclusions));
        assert!(!excluded_path("src/main.rs", &exclusions));
    }

    #[test]
    fn parses_multiple_conflict_regions() {
        let text = "before\n<<<<<<< HEAD\none\n=======\ntwo\n>>>>>>> branch\nmiddle\n<<<<<<< HEAD\nthree\n||||||| base\nbase\n=======\nfour\n>>>>>>> branch\nafter\n";
        let regions = parse_conflict_regions(text).unwrap();
        assert_eq!(regions.len(), 2);
        assert!(regions[0].prompt.contains("before"));
        assert!(regions[1].prompt.contains("after"));
    }

    #[test]
    fn stages_a_complete_proposal_and_undo_restores_the_unmerged_index() {
        let repository = tempfile::tempdir().unwrap();
        run_git(repository.path(), &["init", "-b", "main"]);
        run_git(
            repository.path(),
            &["config", "user.email", "test@example.com"],
        );
        run_git(repository.path(), &["config", "user.name", "Test"]);
        run_git(repository.path(), &["config", "commit.gpgsign", "false"]);

        let middle = (0..20)
            .map(|index| format!("unchanged {index}\n"))
            .collect::<String>();
        std::fs::write(
            repository.path().join("conflicted.txt"),
            format!("first base\n{middle}second base\n"),
        )
        .unwrap();
        run_git(repository.path(), &["add", "conflicted.txt"]);
        run_git(repository.path(), &["commit", "-m", "base"]);
        run_git(repository.path(), &["checkout", "-b", "incoming"]);
        std::fs::write(
            repository.path().join("conflicted.txt"),
            format!("first incoming\n{middle}second incoming\n"),
        )
        .unwrap();
        run_git(repository.path(), &["commit", "-am", "incoming"]);
        run_git(repository.path(), &["checkout", "main"]);
        std::fs::write(
            repository.path().join("conflicted.txt"),
            format!("first current\n{middle}second current\n"),
        )
        .unwrap();
        run_git(repository.path(), &["commit", "-am", "current"]);
        let merge_status = std::process::Command::new("git")
            .arg("-C")
            .arg(repository.path())
            .args(["merge", "incoming"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(!merge_status.success());

        let repository_path = repository.path().to_string_lossy().to_string();
        let prepared = prepare_conflict(
            &repository_path,
            "conflicted.txt",
            MAX_COMMIT_TOTAL_CONTEXT_BYTES,
        )
        .unwrap();
        assert_eq!(prepared.regions.len(), 2);
        let replacements = prepared
            .regions
            .iter()
            .enumerate()
            .map(|(index, region)| crate::ai::ConflictReplacement {
                id: region.id.clone(),
                start: region.start,
                end: region.end,
                replacement: format!("resolved {index}\n"),
            })
            .collect::<Vec<_>>();
        let original = prepared.original_bytes.clone();
        let original_index = prepared.unmerged_index.clone();
        let mut session = crate::ai::ConflictSession::new(
            prepared.repository,
            "conflicted.txt".to_string(),
            prepared.original_bytes,
            prepared.unmerged_index,
            replacements,
        );
        session
            .applied_ids
            .insert(session.replacements[0].id.clone());

        let (mut session, marked_resolved) = apply_conflict_session(session).unwrap();
        assert!(!marked_resolved);
        assert_eq!(
            unmerged_index_entries(&repository_path, "conflicted.txt").unwrap(),
            original_index
        );

        session
            .applied_ids
            .insert(session.replacements[1].id.clone());
        let (session, marked_resolved) = apply_conflict_session(session).unwrap();
        assert!(marked_resolved);
        assert_eq!(
            unmerged_index_entries(&repository_path, "conflicted.txt")
                .unwrap_err()
                .code,
            "noUnmergedIndex"
        );

        undo_conflict_session(&session).unwrap();
        assert_eq!(
            std::fs::read(repository.path().join("conflicted.txt")).unwrap(),
            original
        );
        assert_eq!(
            unmerged_index_entries(&repository_path, "conflicted.txt").unwrap(),
            original_index
        );
    }

    #[test]
    fn rejects_malformed_conflict_regions() {
        let error = parse_conflict_regions("<<<<<<< HEAD\none\n>>>>>>> branch\n").unwrap_err();
        assert_eq!(error.code, "malformedConflict");
    }

    #[test]
    fn parses_only_complete_structured_conflict_replacements() {
        let regions =
            parse_conflict_regions("<<<<<<< HEAD\none\n=======\ntwo\n>>>>>>> branch\n").unwrap();
        let response = json!({
            "regions": [{
                "id": regions[0].id,
                "replacement": "resolved\n",
                "explanation": "Kept both changes."
            }]
        })
        .to_string();
        let replacements =
            parse_conflict_replacements(&response, &regions, AiStructuredOutputMode::JsonSchema)
                .unwrap();

        assert_eq!(replacements[0].replacement, "resolved\n");
        assert_eq!(replacements[0].explanation, "Kept both changes.");
        assert_eq!(
            parse_conflict_replacements(
                r#"{"regions":[]}"#,
                &regions,
                AiStructuredOutputMode::JsonSchema,
            )
            .unwrap_err()
            .code,
            "missingConflictRegions"
        );
    }

    #[test]
    fn prompt_only_conflict_output_accepts_one_outer_json_fence() {
        let regions =
            parse_conflict_regions("<<<<<<< HEAD\none\n=======\ntwo\n>>>>>>> branch\n").unwrap();
        let response = format!(
            "```json\n{{\"regions\":[{{\"id\":\"{}\",\"replacement\":\"resolved\",\"explanation\":\"Kept both.\"}}]}}\n```",
            regions[0].id
        );

        assert!(
            parse_conflict_replacements(&response, &regions, AiStructuredOutputMode::PromptOnly,)
                .is_ok()
        );
        assert_eq!(
            parse_conflict_replacements(&response, &regions, AiStructuredOutputMode::JsonSchema,)
                .unwrap_err()
                .code,
            "malformedStructuredOutput"
        );
    }

    #[test]
    fn conflict_output_reports_structural_validation_failures() {
        let regions =
            parse_conflict_regions("<<<<<<< HEAD\none\n=======\ntwo\n>>>>>>> branch\n").unwrap();
        let id = &regions[0].id;
        for (response, expected_code) in [
            (
                format!(
                    r#"{{"regions":[{{"id":"{id}","replacement":"one","explanation":"first"}},{{"id":"{id}","replacement":"two","explanation":"second"}}]}}"#
                ),
                "duplicateConflictRegion",
            ),
            (
                r#"{"regions":[{"id":"unknown","replacement":"resolved","explanation":"reason"}]}"#
                    .to_string(),
                "unknownConflictRegion",
            ),
            (
                format!(
                    r#"{{"regions":[{{"id":"{id}","replacement":"<<<<<<< HEAD\nstill conflicted","explanation":"reason"}}]}}"#
                ),
                "unresolvedConflictMarkers",
            ),
            (
                format!(r#"{{"regions":[{{"id":"{id}","replacement":"resolved"}}]}}"#),
                "malformedStructuredOutput",
            ),
            (
                format!(
                    r#"Commentary before JSON {{"regions":[{{"id":"{id}","replacement":"resolved","explanation":"reason"}}]}}"#
                ),
                "malformedStructuredOutput",
            ),
        ] {
            assert_eq!(
                parse_conflict_replacements(
                    &response,
                    &regions,
                    AiStructuredOutputMode::PromptOnly,
                )
                .unwrap_err()
                .code,
                expected_code
            );
        }
    }

    #[test]
    fn commit_messages_reject_markdown_fences() {
        assert!(validate_commit_message("```text\nmessage\n```".to_string(), 72).is_err());
        assert_eq!(
            validate_commit_message("subject\n\nbody".to_string(), 72).unwrap(),
            "subject\n\nbody"
        );
        assert!(validate_commit_message("x".repeat(73), 72).is_err());
    }

    #[test]
    fn commit_existing_message_retains_length_and_control_limits() {
        assert!(validate_existing_commit_message(&"x".repeat(4096)).is_ok());
        for message in [
            "x".repeat(4097),
            "Subject\0body".to_string(),
            "Subject\u{1b}body".to_string(),
        ] {
            assert_eq!(
                validate_existing_commit_message(&message).unwrap_err().code,
                "invalidCommitControl"
            );
        }
        assert_eq!(
            validate_commit_control("scope\nvalue", 64)
                .unwrap_err()
                .code,
            "invalidCommitControl"
        );
    }

    #[test]
    fn commit_existing_message_accepts_line_breaks_in_preview_and_generation() {
        let repository = tempfile::tempdir().unwrap();
        run_git(repository.path(), &["init", "-q"]);
        std::fs::write(repository.path().join("notes.txt"), "Updated notes\n").unwrap();
        run_git(repository.path(), &["add", "notes.txt"]);
        let configuration =
            provider_configuration(AiProvider::OpenAi, "https://api.openai.com/v1".to_string());

        for message in [
            "Existing subject\n\nExisting body\n\tIndented detail",
            "Existing subject\r\n\r\nExisting body",
        ] {
            let context = build_commit_context(
                repository.path().to_str().unwrap(),
                72,
                false,
                &[],
                AiCommitWorkflow::Normal,
                message,
            )
            .unwrap();
            assert_eq!(context.existing_message, message);
            assert!(render_commit_context(&context).contains(message));

            let request: GenerateAiCommitMessagesRequest = serde_json::from_value(json!({
                "repoPath": repository.path().to_str().unwrap(),
                "subjectLimit": 72,
                "operationId": "replacement-test",
                "candidateCount": 1,
                "existingMessage": message
            }))
            .unwrap();
            assert!(commit_system_prompt(&configuration, &request).is_ok());
        }
    }

    #[test]
    fn commit_context_accepts_non_utf8_staged_text() {
        let repository = tempfile::tempdir().unwrap();
        run_git(repository.path(), &["init", "-q"]);
        std::fs::write(repository.path().join("notes.txt"), b"caf\xe9 menu\n").unwrap();
        run_git(repository.path(), &["add", "notes.txt"]);

        let context = build_commit_context(
            repository.path().to_str().unwrap(),
            72,
            false,
            &[],
            AiCommitWorkflow::Normal,
            "",
        )
        .unwrap();

        assert!(context.diff.contains("+caf\u{fffd} menu"));
    }

    #[test]
    fn commit_context_contains_only_the_staged_version() {
        let repository = tempfile::tempdir().unwrap();
        run_git(repository.path(), &["init", "-q"]);
        let path = repository.path().join("notes.txt");
        std::fs::write(&path, "staged line\n").unwrap();
        run_git(repository.path(), &["add", "notes.txt"]);
        std::fs::write(&path, "staged line\nunstaged secret\n").unwrap();

        let context = render_commit_context(
            &build_commit_context(
                repository.path().to_str().unwrap(),
                72,
                false,
                &[],
                AiCommitWorkflow::Normal,
                "",
            )
            .unwrap(),
        );

        assert!(context.contains("staged line"));
        assert!(!context.contains("unstaged secret"));
    }

    #[test]
    fn commit_context_includes_recent_commit_messages_for_style() {
        let repository = tempfile::tempdir().unwrap();
        run_git(repository.path(), &["init", "-q"]);
        std::fs::write(repository.path().join("notes.txt"), "first\n").unwrap();
        run_git(repository.path(), &["add", "notes.txt"]);
        run_git(
            repository.path(),
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.test",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "-m",
                "feat: record baseline",
            ],
        );
        std::fs::write(repository.path().join("notes.txt"), "first\nsecond\n").unwrap();
        run_git(repository.path(), &["add", "notes.txt"]);

        let context = render_commit_context(
            &build_commit_context(
                repository.path().to_str().unwrap(),
                72,
                true,
                &[],
                AiCommitWorkflow::Normal,
                "",
            )
            .unwrap(),
        );

        assert!(context.contains("Recent commit messages for style:"));
        assert!(context.contains("feat: record baseline"));
    }

    #[test]
    fn commit_context_requires_and_describes_the_active_git_workflow() {
        let repository = tempfile::tempdir().unwrap();
        run_git(repository.path(), &["init", "-q"]);
        std::fs::write(repository.path().join("notes.txt"), "first\n").unwrap();
        run_git(repository.path(), &["add", "notes.txt"]);
        run_git(
            repository.path(),
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.test",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "-m",
                "baseline",
            ],
        );
        std::fs::write(repository.path().join("notes.txt"), "first\nmerged\n").unwrap();
        run_git(repository.path(), &["add", "notes.txt"]);
        let git_directory = String::from_utf8(
            git_output(
                repository.path().to_str().unwrap(),
                &["rev-parse", "--absolute-git-dir"],
                MAX_GIT_METADATA_OUTPUT_BYTES,
            )
            .unwrap(),
        )
        .unwrap();
        std::fs::write(Path::new(git_directory.trim()).join("MERGE_HEAD"), "test\n").unwrap();

        let normal_error = build_commit_context(
            repository.path().to_str().unwrap(),
            72,
            false,
            &[],
            AiCommitWorkflow::Normal,
            "",
        )
        .unwrap_err();
        assert_eq!(normal_error.code, "operationInProgress");

        let context = build_commit_context(
            repository.path().to_str().unwrap(),
            72,
            false,
            &[],
            AiCommitWorkflow::Merge,
            "Merge feature branch",
        )
        .unwrap();
        let rendered = render_commit_context(&context);
        assert!(rendered.contains("Workflow: merge commit"));
        assert!(rendered.contains("Merge feature branch"));
    }

    #[test]
    fn writing_contexts_cover_staged_and_branch_changes_without_writing() {
        let repository = tempfile::tempdir().unwrap();
        run_git(repository.path(), &["init", "-q"]);
        std::fs::write(repository.path().join("notes.txt"), "baseline\n").unwrap();
        run_git(repository.path(), &["add", "notes.txt"]);

        let staged = writing_context(
            repository.path().to_str().unwrap(),
            AiWritingTask::StagedReview,
            "",
            false,
            &[],
        )
        .unwrap();
        assert_eq!(staged.files, vec!["notes.txt"]);
        assert!(staged.content.contains("baseline"));

        run_git(
            repository.path(),
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.test",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "-m",
                "baseline",
            ],
        );
        let base = String::from_utf8(
            git_output(
                repository.path().to_str().unwrap(),
                &["rev-parse", "HEAD"],
                MAX_GIT_METADATA_OUTPUT_BYTES,
            )
            .unwrap(),
        )
        .unwrap();
        std::fs::write(
            repository.path().join("notes.txt"),
            "baseline\nbranch change\n",
        )
        .unwrap();
        run_git(repository.path(), &["add", "notes.txt"]);
        run_git(
            repository.path(),
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.test",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "-m",
                "record branch change",
            ],
        );

        let branch = writing_context(
            repository.path().to_str().unwrap(),
            AiWritingTask::BranchSummary,
            base.trim(),
            true,
            &[],
        )
        .unwrap();
        assert_eq!(branch.files, vec!["notes.txt"]);
        assert!(branch.content.contains("record branch change"));
        assert!(branch.content.contains("branch change"));
    }

    #[test]
    fn protected_changes_are_omitted_from_commit_and_writing_contexts() {
        let repository = tempfile::tempdir().unwrap();
        let dir = repository.path();
        run_git(dir, &["init", "-q"]);
        for (path, content) in [
            ("safe[1].txt", "safe contents\n"),
            ("safe1.txt", "glob secret\n"),
            (".env", "environment secret\n"),
            ("key.pem", "private key\n"),
            ("private.txt", "excluded content\n"),
        ] {
            std::fs::write(dir.join(path), content).unwrap();
        }
        run_git(dir, &["add", "--all"]);
        let exclusions = vec!["safe1.txt".to_string(), "private*".to_string()];
        let repo = dir.to_str().unwrap();
        let context =
            build_commit_context(repo, 72, false, &exclusions, AiCommitWorkflow::Normal, "")
                .unwrap();
        assert_eq!(context.excluded_files.len(), 4);
        let rendered = render_commit_context(&context);
        assert!(rendered.contains("safe contents"));
        assert!(rendered.contains("Protected changes omitted: 4"));
        for secret in [
            "glob secret",
            "environment secret",
            "private key",
            "excluded content",
            "safe1.txt",
            ".env",
            "key.pem",
            "private.txt",
        ] {
            assert!(!rendered.contains(secret), "leaked {secret}");
        }
        let staged =
            writing_context(repo, AiWritingTask::StagedReview, "", false, &exclusions).unwrap();
        assert_eq!(staged.excluded_files.len(), 4);
        assert!(!staged.content.contains("private key"));
        run_git(
            dir,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.test",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "-m",
                "base",
            ],
        );
        let base = String::from_utf8(
            git_output(repo, &["rev-parse", "HEAD"], MAX_GIT_METADATA_OUTPUT_BYTES).unwrap(),
        )
        .unwrap();
        std::fs::write(dir.join("safe[1].txt"), "new safe contents\n").unwrap();
        std::fs::write(dir.join("key.pem"), "new private key\n").unwrap();
        run_git(dir, &["add", "--all"]);
        run_git(
            dir,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.test",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "-m",
                "changes",
            ],
        );
        for task in [
            AiWritingTask::BranchSummary,
            AiWritingTask::PullRequestDescription,
            AiWritingTask::ReleaseNotes,
        ] {
            let context = writing_context(repo, task, base.trim(), false, &exclusions).unwrap();
            assert_eq!(context.excluded_files, vec!["key.pem"]);
            assert!(context.content.contains("new safe contents"));
            assert!(!context.content.contains("key.pem"));
            assert!(!context.content.contains("new private key"));
        }
    }

    #[test]
    fn rename_and_copy_exclude_both_paths_when_either_is_protected() {
        let paths =
            parse_name_status(b"R100\0old.pem\0public.txt\0C100\0safe.txt\0.env\0M\0safe[1].txt\0")
                .unwrap();
        let (eligible, excluded) = split_context_paths(paths, &[]);
        assert_eq!(eligible[0].label(), "safe[1].txt");
        assert_eq!(excluded.len(), 2);
        assert_eq!(excluded[0].label(), "old.pem -> public.txt");
        assert_eq!(excluded[1].label(), "safe.txt -> .env");
    }

    #[test]
    fn staged_rename_from_protected_path_is_excluded_as_a_whole() {
        let repository = tempfile::tempdir().unwrap();
        let dir = repository.path();
        run_git(dir, &["init", "-q"]);
        std::fs::write(dir.join("old.pem"), "private material\n").unwrap();
        run_git(dir, &["add", "--all"]);
        run_git(
            dir,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.test",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "-m",
                "base",
            ],
        );
        run_git(dir, &["mv", "old.pem", "public.txt"]);
        std::fs::write(dir.join("safe.txt"), "safe material\n").unwrap();
        run_git(dir, &["add", "safe.txt"]);
        let context = build_commit_context(
            dir.to_str().unwrap(),
            72,
            false,
            &[],
            AiCommitWorkflow::Normal,
            "",
        )
        .unwrap();
        assert_eq!(context.excluded_files, vec!["old.pem -> public.txt"]);
        let rendered = render_commit_context(&context);
        assert!(rendered.contains("safe material"));
        assert!(!rendered.contains("old.pem"));
        assert!(!rendered.contains("public.txt"));
        assert!(!rendered.contains("private material"));
    }

    #[test]
    fn staged_copy_from_protected_path_is_excluded_as_a_whole() {
        let repository = tempfile::tempdir().unwrap();
        let dir = repository.path();
        run_git(dir, &["init", "-q"]);
        std::fs::write(dir.join("old.pem"), "private material\n").unwrap();
        run_git(dir, &["add", "--all"]);
        run_git(
            dir,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.test",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "-m",
                "base",
            ],
        );
        std::fs::copy(dir.join("old.pem"), dir.join("public.txt")).unwrap();
        std::fs::write(dir.join("safe.txt"), "safe material\n").unwrap();
        run_git(dir, &["add", "--all"]);
        let context = build_commit_context(
            dir.to_str().unwrap(),
            72,
            false,
            &[],
            AiCommitWorkflow::Normal,
            "",
        )
        .unwrap();
        assert_eq!(context.excluded_files, vec!["old.pem -> public.txt"]);
        let rendered = render_commit_context(&context);
        assert!(rendered.contains("safe material"));
        assert!(!rendered.contains("public.txt"));
        assert!(!rendered.contains("private material"));
    }

    #[test]
    fn excluding_a_copy_keeps_independent_source_changes() {
        let repository = tempfile::tempdir().unwrap();
        let dir = repository.path();
        run_git(dir, &["init", "-q"]);
        std::fs::write(dir.join("source.txt"), "base contents\n").unwrap();
        run_git(dir, &["add", "--all"]);
        run_git(
            dir,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.test",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "-m",
                "base",
            ],
        );
        std::fs::copy(dir.join("source.txt"), dir.join(".env")).unwrap();
        std::fs::write(
            dir.join("source.txt"),
            "base contents\nindependent change\n",
        )
        .unwrap();
        run_git(dir, &["add", "--all"]);
        let context = build_commit_context(
            dir.to_str().unwrap(),
            72,
            false,
            &[],
            AiCommitWorkflow::Normal,
            "",
        )
        .unwrap();
        assert_eq!(context.excluded_files, vec!["source.txt -> .env"]);
        assert!(context.diff.contains("independent change"));
        assert!(!context.diff.contains(".env"));
    }

    #[test]
    fn literal_diff_allowlists_are_batched_without_losing_files() {
        let repository = tempfile::tempdir().unwrap();
        let dir = repository.path();
        run_git(dir, &["init", "-q"]);
        let mut expected = Vec::new();
        for index in 0..100 {
            let name = format!("report_{index}_{}.txt", "x".repeat(100));
            let content = format!("unique report contents {index}\n");
            std::fs::write(dir.join(name), &content).unwrap();
            expected.push(content);
        }
        std::fs::write(dir.join(".env"), "omitted credentials\n").unwrap();
        run_git(dir, &["add", "--all"]);
        let context = build_commit_context(
            dir.to_str().unwrap(),
            72,
            false,
            &[],
            AiCommitWorkflow::Normal,
            "",
        )
        .unwrap();
        assert!(context.path_list.len() > MAX_GIT_DIFF_ARGUMENT_BYTES);
        for content in expected {
            assert_eq!(context.diff.matches(&format!("+{content}")).count(), 1);
        }
        assert!(!context.diff.contains("omitted credentials"));
        assert_eq!(context.excluded_files, vec![".env"]);
    }

    #[test]
    fn commit_context_refuses_sensitive_and_oversized_changes() {
        let sensitive_repository = tempfile::tempdir().unwrap();
        run_git(sensitive_repository.path(), &["init", "-q"]);
        std::fs::write(sensitive_repository.path().join(".env"), "TOKEN=value\n").unwrap();
        run_git(sensitive_repository.path(), &["add", ".env"]);
        let error = build_commit_context(
            sensitive_repository.path().to_str().unwrap(),
            72,
            false,
            &[],
            AiCommitWorkflow::Normal,
            "",
        )
        .unwrap_err();
        assert_eq!(error.code, "noEligibleChanges");
        let writing_error = writing_context(
            sensitive_repository.path().to_str().unwrap(),
            AiWritingTask::StagedReview,
            "",
            false,
            &[],
        )
        .unwrap_err();
        assert_eq!(writing_error.code, "noEligibleChanges");

        let large_repository = tempfile::tempdir().unwrap();
        run_git(large_repository.path(), &["init", "-q"]);
        std::fs::write(
            large_repository.path().join("large.txt"),
            "x".repeat(MAX_COMMIT_TOTAL_CONTEXT_BYTES + 1),
        )
        .unwrap();
        run_git(large_repository.path(), &["add", "large.txt"]);
        let error = build_commit_context(
            large_repository.path().to_str().unwrap(),
            72,
            false,
            &[],
            AiCommitWorkflow::Normal,
            "",
        )
        .unwrap_err();
        assert_eq!(error.code, "contextTooLarge");
        assert_eq!(error.context_size_kib, None);
    }

    #[test]
    fn context_size_limit_is_inclusive_and_reports_rounded_size() {
        assert!(validate_context_size(8 * 1024, 8).is_ok());

        let error = validate_context_size(8 * 1024 + 1, 8).unwrap_err();
        assert_eq!(error.code, "contextTooLarge");
        assert_eq!(error.context_size_kib, Some(9));
        assert_eq!(error.context_limit_kib, Some(8));
    }

    #[test]
    fn splits_commit_context_without_losing_unicode_text() {
        let maximum_bytes = 5 * 1024;
        let text = format!("{}\n{}", "a".repeat(maximum_bytes), "£".repeat(20));
        let chunks = split_text(&text, maximum_bytes);

        assert!(chunks.len() > 1);
        assert!(chunks.iter().all(|chunk| chunk.len() <= maximum_bytes));
        assert_eq!(chunks.concat(), text);
    }

    #[test]
    fn repeats_commit_requirements_after_the_supplied_context() {
        let context = CommitContext {
            branch: "main".to_string(),
            workflow: AiCommitWorkflow::Normal,
            existing_message: String::new(),
            subject_limit: 72,
            path_list: "M\tsrc/main.rs".to_string(),
            excluded_files: Vec::new(),
            recent_messages: "feat: existing style".to_string(),
            diff: "diff --git a/src/main.rs b/src/main.rs".to_string(),
            staged_snapshot: md5::compute("snapshot"),
        };

        let prompt = render_commit_context(&context);

        assert!(prompt.ends_with(
            "Now return only the commit message. Keep its subject to no more than 72 characters. Do not review or explain the changes."
        ));
    }

    #[test]
    fn generates_commit_messages_from_bounded_diff_summaries() {
        let summary_response = |text: &str, finish_reason: &str| {
            json!({
                "choices": [{"message": {"content": text}, "finish_reason": finish_reason}],
                "usage": {"prompt_tokens": 10, "completion_tokens": 3}
            })
            .to_string()
        };
        let final_response = json!({
            "choices": [{
                "message": {"content": "feat: summarise staged changes"},
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 20, "completion_tokens": 5}
        })
        .to_string();
        let (endpoint, requests) = mock_responses(vec![
            (
                "200 OK".to_string(),
                summary_response("Changed the first part.", "stop"),
            ),
            (
                "200 OK".to_string(),
                summary_response("Changed the second part.", "stop"),
            ),
            ("200 OK".to_string(), final_response),
        ]);
        let mut configuration = provider_configuration(AiProvider::OpenAiCompatible, endpoint);
        configuration.commit_context_limit_kib = 8;
        let request_context_bytes = commit_request_context_bytes(&configuration);
        let summary_max_tokens = commit_summary_max_tokens(&configuration);
        let context = CommitContext {
            branch: "main".to_string(),
            workflow: AiCommitWorkflow::Normal,
            existing_message: String::new(),
            subject_limit: 72,
            path_list: "M\tsrc/main.rs".to_string(),
            excluded_files: Vec::new(),
            recent_messages: "feat: existing style".to_string(),
            diff: "x".repeat(request_context_bytes + 1),
            staged_snapshot: md5::compute("snapshot"),
        };
        let runtime = crate::ai::AiRuntime::new().unwrap();
        let mut budget = AiRequestBudget::new();

        let result = tauri::async_runtime::block_on(generate_commit_message_from_context(
            &runtime,
            configuration,
            "secret",
            context,
            "Custom commit prompt",
            &mut budget,
            None,
        ))
        .unwrap();

        assert_eq!(result.message, "feat: summarise staged changes");
        assert_eq!(result.usage.input_tokens, Some(40));
        assert_eq!(result.usage.output_tokens, Some(11));
        let requests = requests.recv().unwrap();
        assert_eq!(requests.len(), 3);
        let bodies = requests
            .iter()
            .map(|request| {
                serde_json::from_str::<Value>(request.split("\r\n\r\n").nth(1).unwrap()).unwrap()
            })
            .collect::<Vec<_>>();
        assert_eq!(
            bodies[0]
                .pointer("/messages/0/content")
                .and_then(Value::as_str),
            Some(COMMIT_SUMMARY_PROMPT)
        );
        assert_eq!(bodies[0]["max_completion_tokens"], summary_max_tokens);
        assert_eq!(bodies[1]["max_completion_tokens"], summary_max_tokens);
        assert_eq!(
            bodies[2]
                .pointer("/messages/0/content")
                .and_then(Value::as_str),
            Some("Custom commit prompt")
        );
        let final_context = bodies[2]
            .pointer("/messages/1/content")
            .and_then(Value::as_str)
            .unwrap();
        assert!(final_context.contains("Changed the first part."));
        assert!(final_context.contains("Changed the second part."));
        assert!(final_context.ends_with(
            "Now return only the commit message. Keep its subject to no more than 72 characters. Do not review or explain the changes."
        ));
        assert!(final_context.len() <= request_context_bytes);
    }

    #[test]
    fn sends_the_full_diff_when_the_configured_request_limit_allows_it() {
        let response = json!({
            "choices": [{
                "message": {"content": "feat: use configured request limit"},
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 2000, "completion_tokens": 7}
        });
        let (endpoint, requests) =
            mock_responses(vec![("200 OK".to_string(), response.to_string())]);
        let configuration = provider_configuration(AiProvider::OpenAiCompatible, endpoint);
        let diff = "x".repeat(9 * 1024);
        let context = CommitContext {
            branch: "main".to_string(),
            workflow: AiCommitWorkflow::Normal,
            existing_message: String::new(),
            subject_limit: 72,
            path_list: "M\tsrc/main.rs".to_string(),
            excluded_files: Vec::new(),
            recent_messages: "feat: existing style".to_string(),
            diff: diff.clone(),
            staged_snapshot: md5::compute("snapshot"),
        };
        let runtime = crate::ai::AiRuntime::new().unwrap();
        let mut budget = AiRequestBudget::new();

        let result = tauri::async_runtime::block_on(generate_commit_message_from_context(
            &runtime,
            configuration,
            "secret",
            context,
            "Custom commit prompt",
            &mut budget,
            None,
        ))
        .unwrap();

        assert_eq!(result.message, "feat: use configured request limit");
        let requests = requests.recv().unwrap();
        assert_eq!(requests.len(), 1);
        let body: Value =
            serde_json::from_str(requests[0].split("\r\n\r\n").nth(1).unwrap()).unwrap();
        let prompt = body
            .pointer("/messages/1/content")
            .and_then(Value::as_str)
            .unwrap();
        assert!(prompt.contains(&diff));
        assert!(!prompt.contains("Staged change summaries:"));
    }
}
