import {OpenAiLogo} from "@phosphor-icons/react";
import {confirmAiPlan, getAiUsageDestination} from "../../features/ai/aiPlan";
import {AiManageUsageButton} from "../../features/ai/AiManageUsageButton";
import React, {useState, useEffect, useCallback, useRef} from "react";
import {invoke} from "@tauri-apps/api/core";
import {emit, listen} from "@tauri-apps/api/event";
import {getCurrentWindow} from "@tauri-apps/api/window";
import {open as openDialog} from "@tauri-apps/plugin-dialog";
import {openPath, openUrl} from "@tauri-apps/plugin-opener";
import {platform} from "@tauri-apps/plugin-os";
import {useTranslation} from "react-i18next";
import type {TFunction} from "i18next";
import type {
    AvatarProviderMode,
    AiConfigurationView,
    AiError,
    AiProvider,
    AiReasoningPreference,
    AppUpdateChannel,
    BackendMode,
    CommitDateMode,
    ExternalDiffTool,
    LinuxGraphicsMode,
    LinuxTerminalId,
    LinuxTerminalOption,
    RepoOpenBehaviour,
    RowStriping,
    Settings,
    ThemeMode,
    UiTextScale
} from "../../types";
import {connectChatGpt, disconnectChatGpt, cancelAiOperation} from "../../features/ai";
import type {AiApiStyle, AiAuthMode, AiModelInfo, AiModelSort, AiUsageRecord, OpenRouterSettings} from "../../features/ai";
import {
    getAppUpdateChannel,
    clearAiApiKey,
    clearAiUsageHistory,
    connectOpenRouter,
    getAiConfiguration,
    getConfigFilePath,
    getConfigFolderPath,
    getGlobalDiffToolPath,
    getGlobalGpgProgramPath,
    getLinuxTerminalOptions,
    openResultLogWindow,
    saveAiConfiguration,
    deleteAiProfile,
    discoverAiModelsDraft,
    discoverAiModelDetailsDraft,
    setAiPrivacySettings,
    setGlobalDiffToolWithPath,
    setGlobalGpgProgram as saveGlobalGpgProgram,
    setUpdateEndpoint,
    testAiConnectionDraft,
} from "../../api/commands";
import {CloseIcon, FileIcon, FolderIcon} from "../icons";
import {SettingsSkeleton} from "./SettingsSkeleton";
import {applyThemeMode} from "../../utils/theme";
import {UI_TEXT_SCALE_VALUES, applyUiTextScale, normaliseUiTextScale} from "../../utils/uiTextScale";
import "./SettingsWindow.css";

const BACKEND_MODE_KEY = "gitmun.backendMode";
const SHOW_RESULT_LOG_KEY = "gitmun.showResultLog";
const THEME_MODE_KEY = "gitmun.themeMode";
const DEFAULT_LEFT_PANE_WIDTH = 300;
const DEFAULT_RIGHT_PANE_WIDTH = 480;
const LEFT_PANE_RATIO_KEY = "gitmun.leftPaneRatio";
const RIGHT_PANE_RATIO_KEY = "gitmun.rightPaneRatio";
const DEFAULT_UPDATE_ENDPOINT = "https://github.com/cst8t/gitmun/releases/latest/download/latest.json";
const DEFAULT_COMMIT_MESSAGE_RECOMMENDED_LENGTH = 72;
const DEFAULT_ERROR_TOAST_CLEAR_DELAY_MS = 8000;
const DEFAULT_OPENAI_ENDPOINT = "https://api.openai.com/v1";
const DEFAULT_CLAUDE_ENDPOINT = "https://api.anthropic.com/v1";
const DEFAULT_BEDROCK_ENDPOINT = "https://bedrock-runtime.eu-west-2.amazonaws.com";
const BEDROCK_RUNTIME_REGIONS = [
    "af-south-1",
    "ap-east-2",
    "ap-northeast-1",
    "ap-northeast-2",
    "ap-northeast-3",
    "ap-south-1",
    "ap-south-2",
    "ap-southeast-1",
    "ap-southeast-2",
    "ap-southeast-3",
    "ap-southeast-4",
    "ap-southeast-5",
    "ap-southeast-6",
    "ap-southeast-7",
    "ca-central-1",
    "ca-west-1",
    "eu-central-1",
    "eu-central-2",
    "eu-north-1",
    "eu-south-1",
    "eu-south-2",
    "eu-west-1",
    "eu-west-2",
    "eu-west-3",
    "il-central-1",
    "me-central-1",
    "me-south-1",
    "sa-east-1",
    "us-east-1",
    "us-east-2",
    "us-west-1",
    "us-west-2",
    "us-gov-east-1",
    "us-gov-west-1",
] as const;
const BEDROCK_RUNTIME_ENDPOINTS = BEDROCK_RUNTIME_REGIONS.map(
    region => `https://bedrock-runtime.${region}.amazonaws.com`,
);
const AI_PROVIDER_ENDPOINTS: Partial<Record<AiProvider, string>> = {
    ChatGpt: DEFAULT_OPENAI_ENDPOINT,
    Bedrock: DEFAULT_BEDROCK_ENDPOINT,
    AzureOpenAi: "",
    Claude: DEFAULT_CLAUDE_ENDPOINT,
    GoogleGemini: "https://generativelanguage.googleapis.com/v1beta/openai",
    LmStudio: "http://127.0.0.1:1234/v1",
    Mistral: "https://api.mistral.ai/v1",
    Ollama: "http://127.0.0.1:11434/v1",
    OpenAi: DEFAULT_OPENAI_ENDPOINT,
    OpenAiCompatible: "",
    OpenRouter: "https://openrouter.ai/api/v1",
};
const AI_PROVIDER_AUTH: Partial<Record<AiProvider, { mode: AiAuthMode; header: string }>> = {
    Claude: { mode: "Header", header: "x-api-key" },
    AzureOpenAi: { mode: "Header", header: "api-key" },
};
const DEFAULT_OPEN_ROUTER_SETTINGS: OpenRouterSettings = {
    privacy: "NoDataCollection",
    allowFallbacks: true,
    requireParameters: true,
    routingStrategy: "Default",
    maxPromptPrice: "",
    maxCompletionPrice: "",
    preferredProviders: [],
    allowedProviders: [],
    ignoredProviders: [],
    preferredMaxLatency: "",
    preferredMinThroughput: "",
    diagnostics: false,
};
const DEFAULT_AI_COMMIT_CONTEXT_LIMIT_KIB = 24;
const DEFAULT_AI_CONFLICT_CONTEXT_LIMIT_KIB = 48;
const MIN_AI_CONTEXT_LIMIT_KIB = 8;
const MAX_AI_CONTEXT_LIMIT_KIB = 1024;
const AI_CONTEXT_LIMIT_WARNING_KIB = 256;
const DEFAULT_AI_COMMIT_MESSAGE_MAX_TOKENS = 512;
const DEFAULT_AI_CONFLICT_RESOLUTION_MAX_TOKENS = 4096;
const MIN_AI_OUTPUT_TOKENS = 1;
const MAX_AI_OUTPUT_TOKENS = 65_536;
const MIN_ERROR_TOAST_CLEAR_DELAY_MS = 1000;
const DEFAULT_LINUX_TERMINAL_OPTIONS: LinuxTerminalOption[] = [
    {id: "auto", label: "Terminal"},
    {id: "custom", label: "Terminal"},
];

function normaliseOptionalGitConfig(value: string | null | undefined): string {
    return value?.trim() ?? "";
}

function supportedDiffTools(os: string): ExternalDiffTool[] {
    const tools: ExternalDiffTool[] = ["Other", "Meld", "VsCode", "VsCodium"];
    if (os === "linux") tools.push("Kompare");
    if (os === "windows") tools.push("WinMerge");
    return tools;
}

function requiresWindowsDiffToolPath(tool: ExternalDiffTool): boolean {
    return tool === "Meld" || tool === "WinMerge";
}

function safePlatform(): string {
    try {
        return platform();
    } catch {
        return "linux";
    }
}

type SettingsTab = "application" | "git" | "ai";
type GitBooleanConfig = "" | "true" | "false";
type PullRebaseMode = "" | "false" | "true" | "merges" | "interactive";
type PullFastForwardMode = "" | "true" | "false" | "only";
type PushDefaultMode = "" | "nothing" | "current" | "upstream" | "simple" | "matching";
type LineEndingMode = "" | "false" | "true" | "input";
type SettingsLoadState =
    | {status: "loading"}
    | {status: "loaded"}
    | {status: "error"; message: string};

function GitConfigLabel({children, configKey}: {children: React.ReactNode; configKey: string}) {
    return (
        <span className="settings-window__label-content">
            <span>{children}</span>
            <code className="settings-window__git-config-key">{configKey}</code>
        </span>
    );
}

function SettingsLoadError({message, onRetry}: {message: string; onRetry: () => void}) {
    const {t} = useTranslation("settings");

    return (
        <div className="settings-window__load-error" role="alert">
            <h2 className="settings-window__load-error-title">{t("labels.loadErrorTitle")}</h2>
            <p className="settings-window__load-error-message">{message}</p>
            <div className="settings-window__load-error-actions">
                <button className="settings-window__btn settings-window__btn--secondary" type="button" onClick={onRetry}>
                    {t("actions.retry")}
                </button>
            </div>
        </div>
    );
}

async function saveGlobalConfigIfChanged(
    value: string,
    loadedValue: string,
    getCommand: string,
    setCommand: string,
    argName: string,
): Promise<string | null> {
    const desiredValue = value.trim();
    if (desiredValue === loadedValue) return null;

    const currentValue = await invoke<string | null>(getCommand);
    if (normaliseOptionalGitConfig(currentValue) === desiredValue) return null;

    const result = await invoke<{message: string}>(setCommand, {[argName]: desiredValue});
    return result.message;
}

function normaliseChoice<T extends string>(value: string | null, allowed: readonly T[]): T {
    return allowed.includes(value as T) ? value as T : allowed[0];
}

function aiErrorCode(error: unknown): string {
    if (typeof error === "object" && error !== null && "code" in error) {
        return String((error as AiError).code);
    }
    return "unknown";
}

function localiseAiSettingsError(
    error: unknown,
    translate: TFunction<"settings">,
    translateAi: TFunction<"ai">,
): string {
    const code = aiErrorCode(error);
    const detail = typeof error === "object" && error !== null && "detail" in error
        ? String((error as AiError).detail ?? "")
        : "";
    if (code === "invalidEnvironment" && /^[A-Z][A-Z0-9_]+$/.test(detail)) {
        return translate("aiErrors.invalidEnvironmentVariable", {variable: detail});
    }
    if (code.startsWith("chatGpt")) {
        return translateAi(`errors.${code}`, {defaultValue: translateAi("errors.unknown")});
    }
    return translate(`aiErrors.${code}`, {defaultValue: translate("aiErrors.unknown")});
}

function aiApiKeyOptional(provider: AiProvider, endpoint: string): boolean {
    if (!["Ollama", "LmStudio", "OpenAiCompatible"].includes(provider)) return false;
    try {
        const hostname = new URL(endpoint.trim()).hostname.replace(/^\[|\]$/g, "");
        return hostname === "localhost" || hostname === "::1" || /^127(?:\.\d{1,3}){3}$/.test(hostname);
    } catch {
        return false;
    }
}

function normaliseAiContextLimit(value: string, fallback: number): number {
    const parsed = Number.parseInt(value, 10);
    if (!Number.isFinite(parsed)) return fallback;
    return Math.min(MAX_AI_CONTEXT_LIMIT_KIB, Math.max(MIN_AI_CONTEXT_LIMIT_KIB, parsed));
}

function normaliseAiOutputTokens(value: string, fallback: number): number {
    const parsed = Number.parseInt(value, 10);
    if (!Number.isFinite(parsed)) return fallback;
    return Math.min(MAX_AI_OUTPUT_TOKENS, Math.max(MIN_AI_OUTPUT_TOKENS, parsed));
}

function formatAiPricePerMillionTokens(value: string | null, translate: TFunction<"settings">): string {
    if (!value) return translate("notes.aiModelUnknown");
    const price = Number(value);
    if (!Number.isFinite(price) || price < 0) return translate("notes.aiModelUnknown");
    const pricePerMillion = price * 1_000_000;
    const fractionDigits = pricePerMillion !== 0 && pricePerMillion < 0.01 ? 4 : 2;
    return translate("notes.aiModelPricePerMillion", {price: pricePerMillion.toFixed(fractionDigits)});
}

function formatAiMetric(value: number | null, maximumFractionDigits: number): string | null {
    if (value == null || !Number.isFinite(value) || value < 0) return null;
    return value.toLocaleString(undefined, {maximumFractionDigits});
}

function formatAiUptime(value: number | null): string | null {
    if (value == null || value > 100) return null;
    return formatAiMetric(value, 2);
}

function positiveNumberOrNull(value: string): number | null {
    const parsed = Number(value);
    return value.trim() !== "" && Number.isFinite(parsed) && parsed > 0 ? parsed : null;
}

function nonNegativeNumberOrNull(value: string): number | null {
    const parsed = Number(value);
    return value.trim() !== "" && Number.isFinite(parsed) && parsed >= 0 ? parsed : null;
}

function pricePerMillionToPerTokenOrNull(value: string): number | null {
    const pricePerMillion = nonNegativeNumberOrNull(value);
    return pricePerMillion == null ? null : pricePerMillion / 1_000_000;
}

export function SettingsWindow() {
    const {t} = useTranslation("settings");
    const {t: tAi} = useTranslation("ai");
    const [loadState, setLoadState] = useState<SettingsLoadState>({status: "loading"});
    const [tab, setTab] = useState<SettingsTab>("application");
    const useNativeWindowBar = true;
    const os = safePlatform();
    const cloneDestinationPlaceholder = os === "windows"
        ? t("placeholders.defaultCloneDestinationWindows")
        : os === "macos"
            ? t("placeholders.defaultCloneDestinationMac")
            : t("placeholders.defaultCloneDestinationLinux");
    const [backendMode, setBackendMode] = useState<BackendMode>("Default");
    const [themeMode, setThemeMode] = useState<ThemeMode>("System");
    const [uiTextScale, setUiTextScale] = useState<UiTextScale>(1);
    const [wrapDiffLines, setWrapDiffLines] = useState(false);
    const [rowStriping, setRowStriping] = useState<RowStriping>("Off");
    const [enableLocalCopy, setEnableLocalCopy] = useState(false);
    const [persistentErrorToasts, setPersistentErrorToasts] = useState(false);
    const [errorToastClearDelayMs, setErrorToastClearDelayMs] = useState(String(DEFAULT_ERROR_TOAST_CLEAR_DELAY_MS));
    const [openResultLogOnLaunch, setOpenResultLogOnLaunch] = useState(false);
    const [avatarProvider, setAvatarProvider] = useState<AvatarProviderMode>("Libravatar");
    const [tryPlatformFirst, setTryPlatformFirst] = useState(true);
    const [externalDiffTool, setExternalDiffTool] = useState<ExternalDiffTool>("Other");
    const [globalDefaultBranch, setGlobalDefaultBranch] = useState<string>("");
    const [loadedGlobalDefaultBranch, setLoadedGlobalDefaultBranch] = useState("");
    const [globalFileMode, setGlobalFileMode] = useState(true);
    const [loadedGlobalFileMode, setLoadedGlobalFileMode] = useState(true);
    const [globalPullRebase, setGlobalPullRebase] = useState<PullRebaseMode>("");
    const [loadedGlobalPullRebase, setLoadedGlobalPullRebase] = useState("");
    const [globalPullFastForward, setGlobalPullFastForward] = useState<PullFastForwardMode>("");
    const [loadedGlobalPullFastForward, setLoadedGlobalPullFastForward] = useState("");
    const [globalPullAutostash, setGlobalPullAutostash] = useState<GitBooleanConfig>("");
    const [loadedGlobalPullAutostash, setLoadedGlobalPullAutostash] = useState("");
    const [globalFetchPrune, setGlobalFetchPrune] = useState<GitBooleanConfig>("");
    const [loadedGlobalFetchPrune, setLoadedGlobalFetchPrune] = useState("");
    const [globalSubmoduleRecurse, setGlobalSubmoduleRecurse] = useState<GitBooleanConfig>("");
    const [loadedGlobalSubmoduleRecurse, setLoadedGlobalSubmoduleRecurse] = useState("");
    const [globalPushDefault, setGlobalPushDefault] = useState<PushDefaultMode>("");
    const [loadedGlobalPushDefault, setLoadedGlobalPushDefault] = useState("");
    const [globalPushAutoSetupRemote, setGlobalPushAutoSetupRemote] = useState<GitBooleanConfig>("");
    const [loadedGlobalPushAutoSetupRemote, setLoadedGlobalPushAutoSetupRemote] = useState("");
    const [globalCoreEditor, setGlobalCoreEditor] = useState("");
    const [loadedGlobalCoreEditor, setLoadedGlobalCoreEditor] = useState("");
    const [globalLineEndings, setGlobalLineEndings] = useState<LineEndingMode>("");
    const [loadedGlobalLineEndings, setLoadedGlobalLineEndings] = useState("");
    const [globalCredentialHelper, setGlobalCredentialHelper] = useState("");
    const [loadedGlobalCredentialHelper, setLoadedGlobalCredentialHelper] = useState("");
    const [allowedDiffTools, setAllowedDiffTools] = useState<ExternalDiffTool[]>(["Other", "Meld"]);
    const [defaultCloneDir, setDefaultCloneDir] = useState<string>("");
    const [commitDateMode, setCommitDateMode] = useState<CommitDateMode>("AuthorDate");
    const [commitMessageRecommendedLength, setCommitMessageRecommendedLength] = useState(String(DEFAULT_COMMIT_MESSAGE_RECOMMENDED_LENGTH));
    const [pushFollowTags, setPushFollowTags] = useState(false);
    const [autoFetchIntervalMinutes, setAutoFetchIntervalMinutes] = useState(0);
    const [autoCheckForUpdatesOnLaunch, setAutoCheckForUpdatesOnLaunch] = useState(true);
    const [autoInstallUpdates, setAutoInstallUpdates] = useState(false);
    const [updateEndpoint, setUpdateEndpointState] = useState(DEFAULT_UPDATE_ENDPOINT);
    const [linuxGraphicsMode, setLinuxGraphicsMode] = useState<LinuxGraphicsMode>("Auto");
    const [linuxTerminalOptions, setLinuxTerminalOptions] = useState<LinuxTerminalOption[]>(DEFAULT_LINUX_TERMINAL_OPTIONS);
    const [linuxTerminalEmulator, setLinuxTerminalEmulator] = useState<LinuxTerminalId>("auto");
    const [linuxTerminalCustomCommand, setLinuxTerminalCustomCommand] = useState("");
    const [repoOpenBehaviour, setRepoOpenBehaviour] = useState<RepoOpenBehaviour>("Ask");
    const [isLinux, setIsLinux] = useState(false);
    const [isWindows, setIsWindows] = useState(false);
    const [updateChannel, setUpdateChannel] = useState<AppUpdateChannel>("SystemManaged");
    const [configFilePath, setConfigFilePath] = useState<string>("");
    const [configFolderPath, setConfigFolderPath] = useState<string>("");
    const [buildVersion, setBuildVersion] = useState<string>("");
    const [externalDiffToolPath, setExternalDiffToolPath] = useState("");
    const [loadedExternalDiffTool, setLoadedExternalDiffTool] = useState<ExternalDiffTool>("Other");
    const [externalDiffToolPathEdited, setExternalDiffToolPathEdited] = useState(false);
    const [gitExecutablePath, setGitExecutablePath] = useState("");
    const [gitExecutableConfiguredPath, setGitExecutableConfiguredPath] = useState("");
    const [gitExecutableEdited, setGitExecutableEdited] = useState(false);
    const [gitVersion, setGitVersion] = useState("");
    const [globalGpgProgram, setGlobalGpgProgram] = useState("");
    const [globalGpgProgramConfigured, setGlobalGpgProgramConfigured] = useState("");
    const [globalGpgProgramEdited, setGlobalGpgProgramEdited] = useState(false);
    const [gpgKeyserverVerificationEnabled, setGpgKeyserverVerificationEnabledState] = useState(false);
    const [loadedGpgKeyserverVerificationEnabled, setLoadedGpgKeyserverVerificationEnabled] = useState(false);
    const [aiEnabled, setAiEnabled] = useState(false);
    const [aiProfileId, setAiProfileId] = useState("");
    const [aiProfileName, setAiProfileName] = useState("");
    const [aiProvider, setAiProvider] = useState<AiProvider>("OpenRouter");
    const [aiEndpoint, setAiEndpoint] = useState("");
    const [aiModel, setAiModel] = useState("");
    const [aiCommitMessageModel, setAiCommitMessageModel] = useState("");
    const [aiSplitCommitModel, setAiSplitCommitModel] = useState(false);
    const [aiModelCatalogueTarget, setAiModelCatalogueTarget] = useState<"model" | "commitMessageModel">("model");
    const [aiReasoningPreference, setAiReasoningPreference] = useState<AiReasoningPreference>("Automatic");
    const [aiCommitContextLimitKib, setAiCommitContextLimitKib] = useState(String(DEFAULT_AI_COMMIT_CONTEXT_LIMIT_KIB));
    const [aiConflictContextLimitKib, setAiConflictContextLimitKib] = useState(String(DEFAULT_AI_CONFLICT_CONTEXT_LIMIT_KIB));
    const [aiCommitMessageMaxTokens, setAiCommitMessageMaxTokens] = useState(String(DEFAULT_AI_COMMIT_MESSAGE_MAX_TOKENS));
    const [aiConflictResolutionMaxTokens, setAiConflictResolutionMaxTokens] = useState(String(DEFAULT_AI_CONFLICT_RESOLUTION_MAX_TOKENS));
    const [aiCommitMessagePrompt, setAiCommitMessagePrompt] = useState("");
    const [aiConflictResolutionPrompt, setAiConflictResolutionPrompt] = useState("");
    const [aiIncludeCommitHistory, setAiIncludeCommitHistory] = useState(true);
    const [aiGlobalExclusions, setAiGlobalExclusions] = useState("");
    const [aiConfiguration, setAiConfiguration] = useState<AiConfigurationView | null>(null);
    const aiProfileSelectionRef = useRef("");
    const aiDraftRevisionRef = useRef(0);
    const [aiApiKey, setAiApiKeyState] = useState("");
    const [aiBedrockAccessKeyId, setAiBedrockAccessKeyId] = useState("");
    const [aiBedrockSecretAccessKey, setAiBedrockSecretAccessKey] = useState("");
    const [aiBedrockSessionToken, setAiBedrockSessionToken] = useState("");
    const [aiOpenRouter, setAiOpenRouter] = useState<OpenRouterSettings>(DEFAULT_OPEN_ROUTER_SETTINGS);
    const [aiApiStyle, setAiApiStyle] = useState<AiApiStyle>("ChatCompletions");
    const [aiRequestPath, setAiRequestPath] = useState("");
    const [aiModelsPath, setAiModelsPath] = useState("");
    const aiProviderRef = useRef(aiProvider);
    aiProviderRef.current = aiProvider;
    const [aiAuthMode, setAiAuthMode] = useState<AiAuthMode>("Bearer");
    const [aiAuthHeader, setAiAuthHeader] = useState("");
    const [aiMaxTokensField, setAiMaxTokensField] = useState("");
    const [aiAzureDeployment, setAiAzureDeployment] = useState("");
    const [aiAzureApiVersion, setAiAzureApiVersion] = useState("2024-10-21");
    const [aiModelSearch, setAiModelSearch] = useState("");
    const [aiModelSort, setAiModelSort] = useState<AiModelSort>("Popularity");
    const [aiProgrammingModelsOnly, setAiProgrammingModelsOnly] = useState(false);
    const [aiZdrModelsOnly, setAiZdrModelsOnly] = useState(false);
    const [aiModelAuthor, setAiModelAuthor] = useState("");
    const [aiModelHostingProvider, setAiModelHostingProvider] = useState("");
    const [aiModelMinimumContext, setAiModelMinimumContext] = useState("");
    const [aiModelMaximumPromptPrice, setAiModelMaximumPromptPrice] = useState("");
    const [aiModelMaximumCompletionPrice, setAiModelMaximumCompletionPrice] = useState("");
    const [aiModelPage, setAiModelPage] = useState(1);
    const [aiModelsHaveMore, setAiModelsHaveMore] = useState(false);
    const [aiModels, setAiModels] = useState<AiModelInfo[]>([]);
    const [discoveringAiModels, setDiscoveringAiModels] = useState(false);
    const [chatGptOperation, setChatGptOperation] = useState("");
    const chatGptAttemptRef = useRef("");
    const [connectingOpenRouter, setConnectingOpenRouter] = useState(false);
    const [aiUsageHistory, setAiUsageHistory] = useState<AiUsageRecord[]>([]);
    const [testingAi, setTestingAi] = useState(false);
    const [status, setStatus] = useState(() => t("status.ready"));
    const [saving, setSaving] = useState(false);
    const suggestedTools = allowedDiffTools.filter((tool) => tool !== "Other");
    const currentAiCapability = aiConfiguration?.provider === aiProvider
        && aiConfiguration.endpoint === aiEndpoint.trim()
        && aiConfiguration.model === aiModel.trim()
        ? aiConfiguration.effortCapability
        : {status: "unknown" as const};
    const aiKeyOptional = aiApiKeyOptional(aiProvider, aiEndpoint);
    const aiCredentialValue = aiProvider === "Bedrock" && aiAuthMode === "AwsSigV4"
        ? aiBedrockAccessKeyId.trim() && aiBedrockSecretAccessKey.trim()
            ? JSON.stringify({
                accessKeyId: aiBedrockAccessKeyId.trim(),
                secretAccessKey: aiBedrockSecretAccessKey.trim(),
                sessionToken: aiBedrockSessionToken.trim() || undefined,
            })
            : ""
        : aiApiKey.trim();
    const aiConfigurationMatchesProfile = aiProfileId !== "" && aiConfiguration?.selectedProfileId === aiProfileId;
    const aiHasStoredCredential = aiConfigurationMatchesProfile && Boolean(aiConfiguration?.hasApiKey);
    const aiHasChatGptSession = aiConfigurationMatchesProfile && aiProvider === "ChatGpt"
        && Boolean(aiConfiguration?.chatGptAccount?.signedIn && aiConfiguration.chatGptAccount.planEnabled);
    const aiCredentialManagedByEnvironment = aiConfigurationMatchesProfile && Boolean(aiConfiguration?.credentialManagedByEnvironment);
    const aiFieldManaged = useCallback((field: string) => aiConfigurationMatchesProfile
        && (aiConfiguration?.environmentFields ?? []).includes(field),
    [aiConfiguration, aiConfigurationMatchesProfile]);
    const aiUsesCustomBedrockEndpoint = aiProvider === "Bedrock"
        && !BEDROCK_RUNTIME_ENDPOINTS.includes(aiEndpoint.trim());
    const aiReasoningUnavailable = (level: AiReasoningPreference): boolean => {
        if (level === "Off") return false;
        if (currentAiCapability.status === "unsupported") return true;
        if (currentAiCapability.status !== "supported") return false;
        return !currentAiCapability.levels.includes(level);
    };
    const labelDiffTool = useCallback((tool: ExternalDiffTool): string => {
        switch (tool) {
            case "Other":
                return t("options.diffToolNone");
            case "VsCode":
                return t("options.vsCode");
            case "VsCodium":
                return t("options.vsCodium");
            default:
                return tool;
        }
    }, [t]);
    const labelLinuxTerminal = useCallback((option: LinuxTerminalOption): string => {
        switch (option.id) {
            case "auto":
                return t("options.linuxTerminalAuto");
            case "custom":
                return t("options.linuxTerminalCustom");
            default:
                return option.label;
        }
    }, [t]);

    const refreshGitExecutable = useCallback(async () => {
        const activeGitPath = await invoke<string>("get_active_git_executable_path");
        setGitExecutablePath(activeGitPath);
        const activeGitVersion = await invoke<string>("get_active_git_version");
        setGitVersion(activeGitVersion);
    }, []);

    const loadSettings = useCallback(async () => {
        setLoadState({status: "loading"});
        setStatus(t("status.ready"));

        try {
            const persistedMode = localStorage.getItem(BACKEND_MODE_KEY);
            if (persistedMode === "Default" || persistedMode === "GitCliOnly") {
                await invoke("set_backend_mode", {mode: persistedMode});
            }

            const persistedLog = localStorage.getItem(SHOW_RESULT_LOG_KEY);
            if (persistedLog === "true" || persistedLog === "false") {
                await invoke("set_show_result_log", {showResultLog: persistedLog === "true"});
            }

            const persistedTheme = localStorage.getItem(THEME_MODE_KEY);
            if (persistedTheme === "System" || persistedTheme === "Light" || persistedTheme === "Dark") {
                await invoke("set_theme_mode", {themeMode: persistedTheme});
            }

            const os = safePlatform();
            const supported = supportedDiffTools(os);
            setAllowedDiffTools(supported);
            setUpdateChannel(await getAppUpdateChannel());
            setIsLinux(os === "linux");
            setIsWindows(os === "windows");
            if (os === "linux") {
                setLinuxTerminalOptions(await getLinuxTerminalOptions());
            }

            const globalDiffTool = await invoke<ExternalDiffTool>("get_global_diff_tool");
            setExternalDiffTool(supported.includes(globalDiffTool) ? globalDiffTool : "Other");
            setLoadedExternalDiffTool(supported.includes(globalDiffTool) ? globalDiffTool : "Other");
            const defaultBranch = await invoke<string | null>("get_global_default_branch");
            setGlobalDefaultBranch(defaultBranch ?? "");
            setLoadedGlobalDefaultBranch(defaultBranch ?? "");

            const fileMode = await invoke<boolean | null>("get_global_file_mode");
            setGlobalFileMode(fileMode ?? true);
            setLoadedGlobalFileMode(fileMode ?? true);

            const pullRebase = normaliseChoice<PullRebaseMode>(
                await invoke<string | null>("get_global_pull_rebase"),
                ["", "false", "true", "merges", "interactive"],
            );
            setGlobalPullRebase(pullRebase);
            setLoadedGlobalPullRebase(pullRebase);
            const pullFastForward = normaliseChoice<PullFastForwardMode>(
                await invoke<string | null>("get_global_pull_ff"),
                ["", "true", "false", "only"],
            );
            setGlobalPullFastForward(pullFastForward);
            setLoadedGlobalPullFastForward(pullFastForward);
            const pullAutostash = normaliseChoice<GitBooleanConfig>(
                await invoke<string | null>("get_global_pull_autostash"),
                ["", "true", "false"],
            );
            setGlobalPullAutostash(pullAutostash);
            setLoadedGlobalPullAutostash(pullAutostash);
            const fetchPrune = normaliseChoice<GitBooleanConfig>(
                await invoke<string | null>("get_global_fetch_prune"),
                ["", "true", "false"],
            );
            setGlobalFetchPrune(fetchPrune);
            setLoadedGlobalFetchPrune(fetchPrune);
            const submoduleRecurse = normaliseChoice<GitBooleanConfig>(
                await invoke<string | null>("get_global_submodule_recurse"),
                ["", "true", "false"],
            );
            setGlobalSubmoduleRecurse(submoduleRecurse);
            setLoadedGlobalSubmoduleRecurse(submoduleRecurse);
            const pushDefault = normaliseChoice<PushDefaultMode>(
                await invoke<string | null>("get_global_push_default"),
                ["", "nothing", "current", "upstream", "simple", "matching"],
            );
            setGlobalPushDefault(pushDefault);
            setLoadedGlobalPushDefault(pushDefault);
            const pushAutoSetupRemote = normaliseChoice<GitBooleanConfig>(
                await invoke<string | null>("get_global_push_auto_setup_remote"),
                ["", "true", "false"],
            );
            setGlobalPushAutoSetupRemote(pushAutoSetupRemote);
            setLoadedGlobalPushAutoSetupRemote(pushAutoSetupRemote);
            const coreEditor = await invoke<string | null>("get_global_core_editor");
            setGlobalCoreEditor(coreEditor ?? "");
            setLoadedGlobalCoreEditor(coreEditor ?? "");
            const lineEndings = normaliseChoice<LineEndingMode>(
                await invoke<string | null>("get_global_core_autocrlf"),
                ["", "false", "true", "input"],
            );
            setGlobalLineEndings(lineEndings);
            setLoadedGlobalLineEndings(lineEndings);
            const credentialHelper = await invoke<string | null>("get_global_credential_helper");
            setGlobalCredentialHelper(credentialHelper ?? "");
            setLoadedGlobalCredentialHelper(credentialHelper ?? "");

            const configuredGpgProgram = await invoke<string | null>("get_global_gpg_program");
            setGlobalGpgProgramConfigured(configuredGpgProgram ?? "");
            setGlobalGpgProgramEdited(false);
            const gpgProgram = await getGlobalGpgProgramPath();
            setGlobalGpgProgram(gpgProgram ?? "");

            const settings = await invoke<Settings>("get_settings");
            const ai = await getAiConfiguration();
            const activeGitPath = await invoke<string>("get_active_git_executable_path");
            setGitExecutableConfiguredPath(settings.gitExecutablePath ?? "");
            setGitExecutablePath(settings.gitExecutablePath || activeGitPath);
            setGitExecutableEdited(false);
            const activeGitVersion = await invoke<string>("get_active_git_version");
            setGitVersion(activeGitVersion);
            setBackendMode(settings.backendMode);
            setThemeMode(settings.themeMode);
            setUiTextScale(normaliseUiTextScale(settings.uiTextScale));
            setWrapDiffLines(settings.wrapDiffLines ?? false);
            setRowStriping(settings.rowStriping ?? "Off");
            setEnableLocalCopy(settings.enableLocalCopy ?? false);
            setPersistentErrorToasts(settings.persistentErrorToasts ?? false);
            setErrorToastClearDelayMs(String(settings.errorToastClearDelayMs ?? DEFAULT_ERROR_TOAST_CLEAR_DELAY_MS));
            setOpenResultLogOnLaunch(settings.showResultLog);
            setAvatarProvider(settings.avatarProvider);
            setTryPlatformFirst(settings.tryPlatformFirst);
            setDefaultCloneDir(settings.defaultCloneDir);
            setCommitDateMode(settings.commitDateMode ?? "AuthorDate");
            setCommitMessageRecommendedLength(String(settings.commitMessageRecommendedLength ?? DEFAULT_COMMIT_MESSAGE_RECOMMENDED_LENGTH));
            setPushFollowTags(settings.pushFollowTags ?? false);
            setAutoFetchIntervalMinutes(settings.autoFetchIntervalMinutes ?? 0);
            setAutoCheckForUpdatesOnLaunch(settings.autoCheckForUpdatesOnLaunch ?? true);
            setAutoInstallUpdates(settings.autoInstallUpdates ?? false);
            setUpdateEndpointState(settings.updateEndpoint ?? DEFAULT_UPDATE_ENDPOINT);
            setLinuxGraphicsMode(settings.linuxGraphicsMode ?? "Auto");
            setLinuxTerminalEmulator(settings.linuxTerminalEmulator ?? "auto");
            setLinuxTerminalCustomCommand(settings.linuxTerminalCustomCommand ?? "");
            setRepoOpenBehaviour(settings.repoOpenBehaviour ?? "Ask");
            setGpgKeyserverVerificationEnabledState(settings.gpgKeyserverVerificationEnabled ?? false);
            setLoadedGpgKeyserverVerificationEnabled(settings.gpgKeyserverVerificationEnabled ?? false);
            setAiEnabled(Boolean(ai.enabled));
            const selectedProfileId = ai.selectedProfileId ?? "";
            aiProfileSelectionRef.current = selectedProfileId;
            setAiProfileId(selectedProfileId);
            const selectedAiProfile = ai.profiles?.find(profile => profile.id === ai.selectedProfileId);
            setAiProfileName(selectedAiProfile?.name ?? "");
            setAiOpenRouter(selectedAiProfile?.openRouter ?? DEFAULT_OPEN_ROUTER_SETTINGS);
            setAiApiStyle(selectedAiProfile?.apiStyle ?? "ChatCompletions");
            setAiRequestPath(selectedAiProfile?.requestPath ?? "");
            setAiModelsPath(selectedAiProfile?.modelsPath ?? "");
            setAiAuthMode(selectedAiProfile?.authMode ?? "Bearer");
            setAiAuthHeader(selectedAiProfile?.authHeader ?? "");
            setAiMaxTokensField(selectedAiProfile?.maxTokensField ?? "");
            setAiAzureDeployment(selectedAiProfile?.azureDeployment ?? "");
            setAiAzureApiVersion(selectedAiProfile?.azureApiVersion || "2024-10-21");
            setAiProvider(ai.provider === "Disabled" ? "OpenRouter" : ai.provider);
            setAiEndpoint(ai.provider === "Disabled" ? AI_PROVIDER_ENDPOINTS.OpenRouter ?? "" : ai.endpoint);
            setAiModel(ai.model);
            const loadedCommitModel = ai.commitMessageModel ?? "";
            setAiCommitMessageModel(loadedCommitModel);
            setAiSplitCommitModel(Boolean(loadedCommitModel.trim()));
            setAiModelCatalogueTarget("model");
            setAiReasoningPreference(ai.reasoningPreference);
            setAiCommitContextLimitKib(String(ai.commitContextLimitKib));
            setAiConflictContextLimitKib(String(ai.conflictContextLimitKib));
            setAiCommitMessageMaxTokens(String(ai.commitMessageMaxTokens));
            setAiConflictResolutionMaxTokens(String(ai.conflictResolutionMaxTokens));
            setAiCommitMessagePrompt(ai.commitMessagePrompt);
            setAiConflictResolutionPrompt(ai.conflictResolutionPrompt);
            setAiIncludeCommitHistory(ai.includeCommitHistory);
            setAiGlobalExclusions(settings.extensions.ai.globalExclusions.join("\n"));
            setAiUsageHistory(settings.extensions.ai.usageHistory ?? []);
            setAiConfiguration(ai);
            setAiApiKeyState("");
            await applyThemeMode(settings.themeMode);
            applyUiTextScale(settings.uiTextScale);

            const cfgPath = await getConfigFilePath();
            setConfigFilePath(cfgPath ?? "");
            const cfgFolderPath = await getConfigFolderPath();
            setConfigFolderPath(cfgFolderPath ?? "");

            const version = await invoke<string>("get_build_version");
            setBuildVersion(version);
            setStatus(t("status.loaded"));
            setLoadState({status: "loaded"});
        } catch (e) {
            const message = t("status.loadFailed", {message: String(e)});
            console.error("Failed to load settings", e);
            setStatus(message);
            setLoadState({status: "error", message});
        }
    }, [t]);

    useEffect(() => {
        void loadSettings();
    }, [loadSettings]);

    useEffect(() => {
        if (!isWindows || !requiresWindowsDiffToolPath(externalDiffTool)) {
            setExternalDiffToolPath("");
            return;
        }

        let cancelled = false;
        (async () => {
            try {
                const path = await getGlobalDiffToolPath(externalDiffTool);
                if (!cancelled) {
                    setExternalDiffToolPath(path ?? "");
                    setExternalDiffToolPathEdited(false);
                }
            } catch (e) {
                if (!cancelled) {
                    setExternalDiffToolPath("");
                    setStatus(t("status.diffToolPathFailed", {message: String(e)}));
                }
            }
        })();

        return () => {
            cancelled = true;
        };
    }, [externalDiffTool, isWindows, t]);

    useEffect(() => {
        const handler = (e: KeyboardEvent) => {
            if (e.key === "Escape") getCurrentWindow().close();
        };
        window.addEventListener("keydown", handler);
        return () => window.removeEventListener("keydown", handler);
    }, []);

    const saveCurrentAiConfiguration = useCallback(async (): Promise<AiConfigurationView> => {
        const selectionAtStart = aiProfileSelectionRef.current;
        const revisionAtStart = aiDraftRevisionRef.current;
        let saved = await saveAiConfiguration({
            enabled: aiEnabled,
            profileId: aiProfileId || undefined,
            profileName: aiProfileName,
            provider: aiProvider,
            endpoint: aiEndpoint,
            model: aiModel,
            commitMessageModel: aiSplitCommitModel ? aiCommitMessageModel.trim() : "",
            reasoningPreference: aiReasoningPreference,
            openRouter: aiOpenRouter,
            apiStyle: aiApiStyle,
            requestPath: aiRequestPath,
            modelsPath: aiModelsPath,
            authMode: aiAuthMode,
            authHeader: aiAuthHeader,
            maxTokensField: aiMaxTokensField,
            azureDeployment: aiAzureDeployment,
            azureApiVersion: aiAzureApiVersion,
            apiKey: aiCredentialValue || undefined,
        });
        if (aiProfileSelectionRef.current !== selectionAtStart || aiDraftRevisionRef.current !== revisionAtStart) return saved;
        setAiApiKeyState("");
        setAiConfiguration(saved);
        setAiEnabled(saved.enabled);
        aiProfileSelectionRef.current = saved.selectedProfileId;
        setAiProfileId(saved.selectedProfileId);
        setAiEndpoint(saved.endpoint);
        setAiModel(saved.model);
        setAiCommitMessageModel(saved.commitMessageModel ?? "");
        setAiSplitCommitModel(Boolean(saved.commitMessageModel?.trim()));
        return saved;
    }, [aiApiStyle, aiAuthHeader, aiAuthMode, aiAzureApiVersion, aiAzureDeployment, aiCommitMessageModel, aiCredentialValue, aiEnabled, aiEndpoint, aiMaxTokensField, aiModel, aiModelsPath, aiOpenRouter, aiProfileId, aiProfileName, aiProvider, aiReasoningPreference, aiRequestPath, aiSplitCommitModel]);

    const handleAiProviderChange = useCallback((provider: AiProvider) => {
        aiDraftRevisionRef.current += 1;
        setAiProvider(provider);
        setStatus("");
        setAiConfiguration(current => current && ({...current, chatGptAccount: null, chatGptError: null}));
        if (provider === "ChatGpt") {
            setAiApiStyle("Responses");
            setAiModel("");
            setAiCommitMessageModel("");
            setAiRequestPath("");
            setAiModelsPath("");
            setAiMaxTokensField("");
            setAiApiKeyState("");
        }
        setAiEndpoint(current => {
            if (provider === "ChatGpt") return DEFAULT_OPENAI_ENDPOINT;
            const isKnownDefault = Object.values(AI_PROVIDER_ENDPOINTS).includes(current);
            if (!current || isKnownDefault) return AI_PROVIDER_ENDPOINTS[provider] ?? "";
            return current;
        });
        const auth = AI_PROVIDER_AUTH[provider];
        setAiAuthMode(auth?.mode ?? "Bearer");
        setAiAuthHeader(auth?.header ?? "");
        setAiModels([]);
    }, []);

    const handleAiProfileChange = useCallback((profileId: string) => {
        const profile = aiConfiguration?.profiles.find(candidate => candidate.id === profileId);
        if (!profile) return;
        aiDraftRevisionRef.current += 1;
        const revision = aiDraftRevisionRef.current;
        aiProfileSelectionRef.current = profile.id;
        setStatus("");
        setAiProfileId(profile.id);
        setAiProfileName(profile.name);
        setAiProvider(profile.provider === "Disabled" ? "OpenRouter" : profile.provider);
        setAiEndpoint(profile.provider === "Disabled"
            ? AI_PROVIDER_ENDPOINTS.OpenRouter ?? ""
            : profile.endpoint || AI_PROVIDER_ENDPOINTS[profile.provider] || "");
        setAiModel(profile.model);
        setAiCommitMessageModel(profile.commitMessageModel ?? "");
        setAiSplitCommitModel(Boolean(profile.commitMessageModel?.trim()));
        setAiModelCatalogueTarget("model");
        setAiReasoningPreference(profile.reasoningPreference);
        setAiOpenRouter(profile.openRouter);
        setAiApiStyle(profile.apiStyle);
        setAiRequestPath(profile.requestPath);
        setAiModelsPath(profile.modelsPath);
        setAiAuthMode(profile.authMode);
        setAiAuthHeader(profile.authHeader);
        setAiMaxTokensField(profile.maxTokensField);
        setAiAzureDeployment(profile.azureDeployment);
        setAiAzureApiVersion(profile.azureApiVersion || "2024-10-21");
        setAiApiKeyState("");
        setAiBedrockAccessKeyId("");
        setAiBedrockSecretAccessKey("");
        setAiBedrockSessionToken("");
        setAiModels([]);
        setAiConfiguration(current => current && ({
            ...current,
            selectedProfileId: profile.id,
            hasApiKey: false,
            chatGptAccount: null,
            chatGptError: null,
            credentialManagedByEnvironment: false,
            environmentFields: [],
        }));
        void getAiConfiguration(profile.id)
            .then(configuration => {
                if (aiProfileSelectionRef.current === profile.id && aiDraftRevisionRef.current === revision) {
                    setAiConfiguration(configuration);
                }
            })
            .catch(error => {
                if (aiProfileSelectionRef.current === profile.id && aiDraftRevisionRef.current === revision) {
                    setStatus(localiseAiSettingsError(error, t, tAi));
                }
            });
    }, [aiConfiguration, t]);

    const handleNewAiProfile = useCallback(() => {
        aiDraftRevisionRef.current += 1;
        aiProfileSelectionRef.current = "";
        setStatus("");
        setAiConfiguration(current => current && ({...current, chatGptAccount: null, chatGptError: null}));
        setAiProfileId("");
        setAiProfileName("");
        setAiProvider("OpenRouter");
        setAiEndpoint(AI_PROVIDER_ENDPOINTS.OpenRouter ?? "");
        setAiModel("");
        setAiCommitMessageModel("");
        setAiSplitCommitModel(false);
        setAiModelCatalogueTarget("model");
        setAiReasoningPreference("Automatic");
        setAiOpenRouter(DEFAULT_OPEN_ROUTER_SETTINGS);
        setAiApiStyle("ChatCompletions");
        setAiRequestPath("");
        setAiModelsPath("");
        setAiAuthMode("Bearer");
        setAiAuthHeader("");
        setAiMaxTokensField("");
        setAiAzureDeployment("");
        setAiAzureApiVersion("2024-10-21");
        setAiApiKeyState("");
        setAiBedrockAccessKeyId("");
        setAiBedrockSecretAccessKey("");
        setAiBedrockSessionToken("");
        setAiModels([]);
    }, []);

    const handleDeleteAiProfile = useCallback(async () => {
        if (!aiProfileId) return;
        const revision = aiDraftRevisionRef.current;
        try {
            const deletedProfile = aiConfiguration?.profiles.find(candidate => candidate.id === aiProfileId);
            const disconnected = deletedProfile?.provider === "ChatGpt" ? await disconnectChatGpt(aiProfileId) : null;
            const configuration = await deleteAiProfile(aiProfileId);
            await emit("ai-configuration-updated");
            if (aiProfileSelectionRef.current !== aiProfileId || aiDraftRevisionRef.current !== revision) return;
            aiDraftRevisionRef.current += 1;
            if (disconnected && !disconnected.revocationConfirmed) setStatus(t("status.aiChatGptRevocationUnconfirmed"));
            setAiConfiguration(configuration);
            setAiEnabled(configuration.enabled);
            aiProfileSelectionRef.current = configuration.selectedProfileId;
            setAiProfileId(configuration.selectedProfileId);
            const profile = configuration.profiles.find(candidate => candidate.id === configuration.selectedProfileId);
            setAiProfileName(profile?.name ?? "");
            setAiProvider(configuration.provider);
            setAiEndpoint(configuration.endpoint);
            setAiModel(configuration.model);
            const commitModel = configuration.commitMessageModel ?? "";
            setAiCommitMessageModel(commitModel);
            setAiSplitCommitModel(Boolean(commitModel.trim()));
            setAiModelCatalogueTarget("model");
            setAiReasoningPreference(configuration.reasoningPreference);
            setAiOpenRouter(profile?.openRouter ?? DEFAULT_OPEN_ROUTER_SETTINGS);
            setAiApiStyle(profile?.apiStyle ?? "ChatCompletions");
            setAiRequestPath(profile?.requestPath ?? "");
            setAiModelsPath(profile?.modelsPath ?? "");
            setAiAuthMode(profile?.authMode ?? "Bearer");
            setAiAuthHeader(profile?.authHeader ?? "");
            setAiMaxTokensField(profile?.maxTokensField ?? "");
            setAiAzureDeployment(profile?.azureDeployment ?? "");
            setAiAzureApiVersion(profile?.azureApiVersion || "2024-10-21");
        } catch (error) {
            setStatus(localiseAiSettingsError(error, t, tAi));
        }
    }, [aiConfiguration, aiProfileId, t]);

    const handleDiscoverAiModels = useCallback(async (requestedPage = 1) => {
        setDiscoveringAiModels(true);
        try {
            const query = {
                search: aiModelSearch,
                page: requestedPage,
                pageSize: 100,
                programmingOnly: aiProvider === "ChatGpt" ? false : aiProgrammingModelsOnly,
                author: aiProvider === "ChatGpt" ? "" : aiModelAuthor,
                hostingProvider: aiProvider === "ChatGpt" ? "" : aiModelHostingProvider,
                minimumContextLength: aiProvider === "ChatGpt" ? null : positiveNumberOrNull(aiModelMinimumContext),
                maximumPromptPrice: aiProvider === "ChatGpt" ? null : pricePerMillionToPerTokenOrNull(aiModelMaximumPromptPrice),
                maximumCompletionPrice: aiProvider === "ChatGpt" ? null : pricePerMillionToPerTokenOrNull(aiModelMaximumCompletionPrice),
                zdrOnly: aiProvider === "ChatGpt" ? false : aiZdrModelsOnly,
                sort: aiModelSort,
            };
            const page = await discoverAiModelsDraft({
                enabled: aiEnabled,
                profileId: aiProfileId || undefined,
                profileName: aiProfileName,
                provider: aiProvider,
                endpoint: aiEndpoint,
                model: aiModel,
                commitMessageModel: aiSplitCommitModel ? aiCommitMessageModel.trim() : "",
                reasoningPreference: aiReasoningPreference,
                openRouter: aiOpenRouter,
                apiStyle: aiApiStyle,
                requestPath: aiRequestPath,
                modelsPath: aiModelsPath,
                authMode: aiAuthMode,
                authHeader: aiAuthHeader,
                maxTokensField: aiMaxTokensField,
                azureDeployment: aiAzureDeployment,
                azureApiVersion: aiAzureApiVersion,
                apiKey: aiCredentialValue || undefined,
            }, query);
            setAiModels(page.models);
            setAiModelPage(page.page);
            setAiModelsHaveMore(page.hasMore);
        } catch (error) {
            setStatus(localiseAiSettingsError(error, t, tAi));
        } finally {
            setDiscoveringAiModels(false);
        }
    }, [aiApiStyle, aiAuthHeader, aiAuthMode, aiAzureApiVersion, aiAzureDeployment, aiCommitMessageModel, aiCredentialValue, aiEnabled, aiEndpoint, aiMaxTokensField, aiModel, aiModelAuthor, aiModelHostingProvider, aiModelMaximumCompletionPrice, aiModelMaximumPromptPrice, aiModelMinimumContext, aiModelSearch, aiModelSort, aiModelsPath, aiOpenRouter, aiProfileId, aiProfileName, aiProgrammingModelsOnly, aiProvider, aiReasoningPreference, aiRequestPath, aiSplitCommitModel, aiZdrModelsOnly, t]);

    const handleSelectAiModel = useCallback(async (model: AiModelInfo) => {
        if (aiSplitCommitModel && aiModelCatalogueTarget === "commitMessageModel") {
            if (!aiFieldManaged("commitMessageModel")) {
                setAiCommitMessageModel(model.id);
            }
        } else {
            if (!aiFieldManaged("model")) {
                setAiModel(model.id);
            }
        }
        if (aiProvider !== "OpenRouter") return;
        setDiscoveringAiModels(true);
        try {
            const details = await discoverAiModelDetailsDraft({
                enabled: aiEnabled,
                profileId: aiProfileId || undefined,
                profileName: aiProfileName,
                provider: aiProvider,
                endpoint: aiEndpoint,
                model: model.id,
                commitMessageModel: aiSplitCommitModel ? aiCommitMessageModel.trim() : "",
                reasoningPreference: aiReasoningPreference,
                openRouter: aiOpenRouter,
                apiStyle: aiApiStyle,
                requestPath: aiRequestPath,
                modelsPath: aiModelsPath,
                authMode: aiAuthMode,
                authHeader: aiAuthHeader,
                maxTokensField: aiMaxTokensField,
                azureDeployment: aiAzureDeployment,
                azureApiVersion: aiAzureApiVersion,
                apiKey: aiCredentialValue || undefined,
            }, model.id);
            setAiModels(current => current.map(currentModel => currentModel.id === details.id
                ? {...currentModel, ...details, zeroDataRetention: currentModel.zeroDataRetention}
                : currentModel));
        } catch (error) {
            setStatus(localiseAiSettingsError(error, t, tAi));
        } finally {
            setDiscoveringAiModels(false);
        }
    }, [aiApiStyle, aiAuthHeader, aiAuthMode, aiAzureApiVersion, aiAzureDeployment, aiCommitMessageModel, aiCredentialValue, aiEnabled, aiEndpoint, aiFieldManaged, aiMaxTokensField, aiModelCatalogueTarget, aiModelsPath, aiOpenRouter, aiProfileId, aiProfileName, aiProvider, aiReasoningPreference, aiRequestPath, aiSplitCommitModel, t]);

    const handleClearAiUsageHistory = useCallback(async () => {
        try {
            await clearAiUsageHistory();
            setAiUsageHistory([]);
            setStatus(t("status.aiUsageHistoryCleared"));
        } catch (error) {
            setStatus(localiseAiSettingsError(error, t, tAi));
        }
    }, [t]);

    const handleCopyAiDiagnostics = useCallback(async () => {
        if (!aiConfiguration) return;
        try {
            const endpointAuthority = new URL(aiConfiguration.endpoint).host;
            await navigator.clipboard.writeText(JSON.stringify({
                enabled: aiConfiguration.enabled,
                provider: aiConfiguration.provider,
                endpointAuthority,
                model: aiConfiguration.model,
                commitMessageModel: aiConfiguration.commitMessageModel,
                configured: aiConfiguration.configured,
                environmentFields: aiConfiguration.environmentFields,
                sources: aiConfiguration.sources,
                usageHistory: aiUsageHistory,
            }, null, 2));
            setStatus(t("status.aiDiagnosticsCopied"));
        } catch {
            setStatus(t("status.aiDiagnosticsCopyFailed"));
        }
    }, [aiConfiguration, aiUsageHistory, t]);

    const handleClearAiApiKey = useCallback(async () => {
        try {
            const configuration = await clearAiApiKey(aiProfileId || undefined);
            setAiConfiguration(configuration);
            setAiApiKeyState("");
            setStatus(t("status.aiKeyCleared"));
        } catch (error) {
            setStatus(localiseAiSettingsError(error, t, tAi));
        }
    }, [aiProfileId, t]);

    useEffect(() => {
        let active = true;
        let requestRevision = 0;
        const subscriptions = ["ai-configuration-updated", "instance-settings-updated"].map(event => listen(event, () => {
            const profileId = aiProfileSelectionRef.current;
            const revision = aiDraftRevisionRef.current;
            const request = ++requestRevision;
            if (!profileId) return;
            void getAiConfiguration(profileId).then(configuration => {
                if (active && request === requestRevision && aiProfileSelectionRef.current === profileId && aiDraftRevisionRef.current === revision && configuration.provider === aiProviderRef.current) setAiConfiguration(configuration);
            }).catch(error => { if (active && request === requestRevision && aiProfileSelectionRef.current === profileId && aiDraftRevisionRef.current === revision) setStatus(localiseAiSettingsError(error, t, tAi)); });
        }).catch(() => () => {}));
        return () => { active = false; for (const subscription of subscriptions) void subscription.then(remove => remove()).catch(() => {}); };
    }, [t]);

    const applyChatGptConfiguration = async (configuration: AiConfigurationView, profileId: string, revision: number) => {
        if (aiProfileSelectionRef.current !== profileId || aiDraftRevisionRef.current !== revision) return;
        setAiConfiguration(configuration);
        setAiModel(configuration.model);
        setAiCommitMessageModel(configuration.commitMessageModel);
        setAiModels([]);
        if (!configuration.chatGptAccount?.signedIn || !configuration.chatGptAccount.planEnabled) return;
        await confirmAiPlan(configuration, tAi);
        if (aiProfileSelectionRef.current !== profileId || aiDraftRevisionRef.current !== revision) return;
        setDiscoveringAiModels(true);
        try {
            const page = await discoverAiModelsDraft({
                profileId, provider: "ChatGpt", endpoint: DEFAULT_OPENAI_ENDPOINT,
                model: configuration.model, reasoningPreference: configuration.reasoningPreference,
                apiStyle: "Responses",
            }, {search: "", page: 1, pageSize: 100, programmingOnly: false, author: "", hostingProvider: "", minimumContextLength: null, maximumPromptPrice: null, maximumCompletionPrice: null, zdrOnly: false, sort: "Popularity"});
            if (aiProfileSelectionRef.current === profileId && aiDraftRevisionRef.current === revision) {
                setAiModels(page.models);
                setAiModelPage(page.page);
                setAiModelsHaveMore(page.hasMore);
            }
        } finally { setDiscoveringAiModels(false); }
    };

    const handleChatGptConnect = async (reconsent = false) => {
        aiDraftRevisionRef.current += 1;
        const revision = aiDraftRevisionRef.current;
        const operationId = `chatgpt-${Date.now()}-${Math.random().toString(16).slice(2)}`;
        chatGptAttemptRef.current = operationId;
        setChatGptOperation(operationId);
        try {
            const saved = await saveCurrentAiConfiguration();
            if (chatGptAttemptRef.current !== operationId) return;
            const profileId = saved.selectedProfileId;
            const configuration = await connectChatGpt(profileId, reconsent, t("notes.aiChatGptCallback"), operationId);
            await applyChatGptConfiguration(configuration, profileId, revision);
            await emit("ai-configuration-updated");
            if (aiDraftRevisionRef.current === revision && chatGptAttemptRef.current === operationId) setStatus(t("status.aiChatGptConnected"));
        } catch (error) {
            if (aiDraftRevisionRef.current === revision && chatGptAttemptRef.current === operationId) setStatus(localiseAiSettingsError(error, t, tAi));
        }
        finally {
            if (chatGptAttemptRef.current === operationId) {
                chatGptAttemptRef.current = "";
                setChatGptOperation("");
            }
        }
    };

    const handleChatGptCancel = () => {
        const operationId = chatGptAttemptRef.current;
        chatGptAttemptRef.current = "";
        setChatGptOperation("");
        if (operationId) void cancelAiOperation(operationId).catch(error => {
            if (typeof error !== "object" || error === null || !("code" in error) || error.code !== "operationNotFound") setStatus(localiseAiSettingsError(error, t, tAi));
        });
    };

    const handleChatGptDisconnect = async () => {
        aiDraftRevisionRef.current += 1;
        const revision = aiDraftRevisionRef.current;
        const profileId = aiProfileId;
        setChatGptOperation(`disconnect-${profileId}`);
        try {
            const result = await disconnectChatGpt(profileId);
            if (aiProfileSelectionRef.current === profileId && aiDraftRevisionRef.current === revision) {
                setStatus(t(result.revocationConfirmed ? "status.aiChatGptDisconnected" : "status.aiChatGptRevocationUnconfirmed"));
            }
            await emit("ai-configuration-updated");
        } catch (error) {
            if (aiProfileSelectionRef.current === profileId && aiDraftRevisionRef.current === revision) setStatus(localiseAiSettingsError(error, t, tAi));
        } finally {
            try {
                const configuration = await getAiConfiguration(profileId);
                if (aiProfileSelectionRef.current === profileId && aiDraftRevisionRef.current === revision) {
                    setAiConfiguration(configuration);
                    setAiModel(configuration.model);
                    setAiCommitMessageModel(configuration.commitMessageModel);
                    setAiSplitCommitModel(Boolean(configuration.commitMessageModel));
                    setAiModels([]);
                }
            } catch (error) {
                if (aiProfileSelectionRef.current === profileId && aiDraftRevisionRef.current === revision) setStatus(localiseAiSettingsError(error, t, tAi));
            }
            setChatGptOperation("");
        }
    };

    const handleConnectOpenRouter = useCallback(async () => {
        setConnectingOpenRouter(true);
        setStatus(t("status.aiOpenRouterConnecting"));
        try {
            await saveCurrentAiConfiguration();
            const configuration = await connectOpenRouter(t("notes.aiOpenRouterOAuthCallback"));
            setAiConfiguration(configuration);
            aiProfileSelectionRef.current = configuration.selectedProfileId;
            setAiProfileId(configuration.selectedProfileId);
            setAiApiKeyState("");
            setStatus(t("status.aiOpenRouterConnected"));
        } catch (error) {
            setStatus(t("status.aiOpenRouterConnectionFailed", {
                message: localiseAiSettingsError(error, t, tAi),
            }));
        } finally {
            setConnectingOpenRouter(false);
        }
    }, [saveCurrentAiConfiguration, t]);

    const handleStoreAiApiKey = useCallback(async () => {
        if (!aiCredentialValue) return;
        try {
            await saveCurrentAiConfiguration();
            setAiBedrockAccessKeyId("");
            setAiBedrockSecretAccessKey("");
            setAiBedrockSessionToken("");
            setStatus(t("status.aiKeyStored"));
        } catch (error) {
            setStatus(localiseAiSettingsError(error, t, tAi));
        }
    }, [aiCredentialValue, saveCurrentAiConfiguration, t]);

    const handleTestAiConnection = useCallback(async () => {
        const revision = aiDraftRevisionRef.current;
        setTestingAi(true);
        try {
            const result = await testAiConnectionDraft({
                enabled: aiEnabled,
                profileId: aiProfileId || undefined,
                profileName: aiProfileName,
                provider: aiProvider,
                endpoint: aiEndpoint,
                model: aiModel,
                commitMessageModel: aiSplitCommitModel ? aiCommitMessageModel.trim() : "",
                reasoningPreference: aiReasoningPreference,
                openRouter: aiOpenRouter,
                apiStyle: aiApiStyle,
                requestPath: aiRequestPath,
                modelsPath: aiModelsPath,
                authMode: aiAuthMode,
                authHeader: aiAuthHeader,
                maxTokensField: aiMaxTokensField,
                azureDeployment: aiAzureDeployment,
                azureApiVersion: aiAzureApiVersion,
                apiKey: aiCredentialValue || undefined,
            });
            const tokenCount = (result.usage.inputTokens ?? 0) + (result.usage.outputTokens ?? 0);
            if (aiDraftRevisionRef.current === revision) setStatus(t("status.aiConnectionSucceeded", {count: tokenCount}));
        } catch (error) {
            if (aiDraftRevisionRef.current === revision) setStatus(t("status.aiConnectionFailed", {message: localiseAiSettingsError(error, t, tAi)}));
        } finally {
            setTestingAi(false);
        }
    }, [aiApiStyle, aiAuthHeader, aiAuthMode, aiAzureApiVersion, aiAzureDeployment, aiCommitMessageModel, aiCredentialValue, aiEnabled, aiEndpoint, aiMaxTokensField, aiModel, aiModelsPath, aiOpenRouter, aiProfileId, aiProfileName, aiProvider, aiReasoningPreference, aiRequestPath, aiSplitCommitModel, t]);

    const handleSave = useCallback(async () => {
        setSaving(true);
        try {
            const gitConfigMessages: string[] = [];
            const desiredGpgProgram = globalGpgProgram.trim();
            const signatureSettingsChanged = (gitExecutableEdited && gitExecutablePath !== gitExecutableConfiguredPath)
                || (globalGpgProgramEdited && desiredGpgProgram !== globalGpgProgramConfigured)
                || gpgKeyserverVerificationEnabled !== loadedGpgKeyserverVerificationEnabled;

            await invoke("set_backend_mode", {mode: backendMode});
            await invoke("set_show_result_log", {showResultLog: openResultLogOnLaunch});
            await invoke<Settings>("set_theme_mode", {themeMode});
            await invoke<Settings>("set_ui_text_scale", {uiTextScale});
            await invoke<Settings>("set_wrap_diff_lines", {wrapDiffLines});
            await invoke<Settings>("set_row_striping", {rowStriping});
            await invoke<Settings>("set_enable_local_copy", {enableLocalCopy});
            await invoke<Settings>("set_persistent_error_toasts", {persistentErrorToasts});
            const parsedErrorToastClearDelayMs = Number.parseInt(errorToastClearDelayMs, 10);
            const savedErrorToastClearDelayMs = Number.isFinite(parsedErrorToastClearDelayMs)
                ? Math.max(MIN_ERROR_TOAST_CLEAR_DELAY_MS, parsedErrorToastClearDelayMs)
                : DEFAULT_ERROR_TOAST_CLEAR_DELAY_MS;
            await invoke<Settings>("set_error_toast_clear_delay_ms", {errorToastClearDelayMs: savedErrorToastClearDelayMs});
            await invoke("set_avatar_provider", {avatarProvider});
            await invoke("set_try_platform_first", {tryPlatformFirst: avatarProvider !== "Off" && tryPlatformFirst});
            await invoke("set_default_clone_dir", {defaultCloneDir});
            await invoke<Settings>("set_git_executable_path", {
                gitExecutablePath: gitExecutableEdited ? gitExecutablePath : gitExecutableConfiguredPath,
            });

            const diffToolSettingChanged = externalDiffTool !== loadedExternalDiffTool || externalDiffToolPathEdited;
            const currentDiffTool = diffToolSettingChanged
                ? await invoke<ExternalDiffTool>("get_global_diff_tool")
                : loadedExternalDiffTool;
            const diffToolPath = isWindows && requiresWindowsDiffToolPath(externalDiffTool)
                ? externalDiffToolPath.trim()
                : "";
            let shouldSaveDiffTool = diffToolSettingChanged && currentDiffTool !== externalDiffTool;
            if (diffToolSettingChanged && isWindows && requiresWindowsDiffToolPath(externalDiffTool)) {
                const currentDiffToolPath = await getGlobalDiffToolPath(externalDiffTool);
                shouldSaveDiffTool ||= normaliseOptionalGitConfig(currentDiffToolPath) !== diffToolPath;
            }
            if (shouldSaveDiffTool) {
                const diffToolResult = await setGlobalDiffToolWithPath(
                    externalDiffTool,
                    diffToolPath || null,
                );
                gitConfigMessages.push(diffToolResult.message);
            }

            const desiredDefaultBranch = globalDefaultBranch.trim();
            if (desiredDefaultBranch !== loadedGlobalDefaultBranch) {
                const currentDefaultBranch = await invoke<string | null>("get_global_default_branch");
                if (normaliseOptionalGitConfig(currentDefaultBranch) !== desiredDefaultBranch) {
                    const result = await invoke<{message: string}>("set_global_default_branch", {defaultBranch: globalDefaultBranch});
                    gitConfigMessages.push(result.message);
                }
            }

            if (globalFileMode !== loadedGlobalFileMode) {
                const currentFileMode = await invoke<boolean | null>("get_global_file_mode");
                if ((currentFileMode ?? true) !== globalFileMode) {
                    const result = await invoke<{message: string}>("set_global_file_mode", {fileMode: globalFileMode});
                    gitConfigMessages.push(result.message);
                }
            }

            const optionalGitConfigSaves = [
                await saveGlobalConfigIfChanged(globalPullRebase, loadedGlobalPullRebase, "get_global_pull_rebase", "set_global_pull_rebase", "pullRebase"),
                await saveGlobalConfigIfChanged(globalPullFastForward, loadedGlobalPullFastForward, "get_global_pull_ff", "set_global_pull_ff", "pullFf"),
                await saveGlobalConfigIfChanged(globalPullAutostash, loadedGlobalPullAutostash, "get_global_pull_autostash", "set_global_pull_autostash", "pullAutostash"),
                await saveGlobalConfigIfChanged(globalFetchPrune, loadedGlobalFetchPrune, "get_global_fetch_prune", "set_global_fetch_prune", "fetchPrune"),
                await saveGlobalConfigIfChanged(globalSubmoduleRecurse, loadedGlobalSubmoduleRecurse, "get_global_submodule_recurse", "set_global_submodule_recurse", "submoduleRecurse"),
                await saveGlobalConfigIfChanged(globalPushDefault, loadedGlobalPushDefault, "get_global_push_default", "set_global_push_default", "pushDefault"),
                await saveGlobalConfigIfChanged(globalPushAutoSetupRemote, loadedGlobalPushAutoSetupRemote, "get_global_push_auto_setup_remote", "set_global_push_auto_setup_remote", "pushAutoSetupRemote"),
                await saveGlobalConfigIfChanged(globalCoreEditor, loadedGlobalCoreEditor, "get_global_core_editor", "set_global_core_editor", "coreEditor"),
                await saveGlobalConfigIfChanged(globalLineEndings, loadedGlobalLineEndings, "get_global_core_autocrlf", "set_global_core_autocrlf", "coreAutocrlf"),
                await saveGlobalConfigIfChanged(globalCredentialHelper, loadedGlobalCredentialHelper, "get_global_credential_helper", "set_global_credential_helper", "credentialHelper"),
            ];
            gitConfigMessages.push(...optionalGitConfigSaves.filter((message): message is string => message != null));

            if (globalGpgProgramEdited && desiredGpgProgram !== globalGpgProgramConfigured) {
                const currentGpgProgram = await invoke<string | null>("get_global_gpg_program");
                if (normaliseOptionalGitConfig(currentGpgProgram) !== desiredGpgProgram) {
                    const gpgProgramResult = await saveGlobalGpgProgram(globalGpgProgram);
                    gitConfigMessages.push(gpgProgramResult.message);
                }
            }

            const parsedCommitMessageRecommendedLength = Number.parseInt(commitMessageRecommendedLength, 10);
            const savedCommitMessageRecommendedLength = Number.isFinite(parsedCommitMessageRecommendedLength)
                ? Math.max(0, parsedCommitMessageRecommendedLength)
                : DEFAULT_COMMIT_MESSAGE_RECOMMENDED_LENGTH;
            await invoke("set_commit_date_mode", {commitDateMode});
            await invoke("set_commit_message_recommended_length", {commitMessageRecommendedLength: savedCommitMessageRecommendedLength});
            await invoke("set_push_follow_tags", {pushFollowTags});
            await invoke("set_auto_fetch_interval_minutes", {autoFetchIntervalMinutes});
            await invoke("set_auto_check_for_updates_on_launch", {autoCheckForUpdatesOnLaunch});
            await invoke("set_auto_install_updates", {autoInstallUpdates});
            await setUpdateEndpoint(updateEndpoint);
            await invoke<Settings>("set_gpg_keyserver_verification_enabled", {
                enabled: gpgKeyserverVerificationEnabled,
            });
            if (isLinux) {
                await invoke("set_linux_graphics_mode", {mode: linuxGraphicsMode});
                await invoke("set_linux_terminal_emulator", {linuxTerminalEmulator});
                await invoke("set_linux_terminal_custom_command", {linuxTerminalCustomCommand});
            }
            await invoke("set_repo_open_behaviour", {repoOpenBehaviour});
            const savedAiCommitContextLimitKib = normaliseAiContextLimit(
                aiCommitContextLimitKib,
                DEFAULT_AI_COMMIT_CONTEXT_LIMIT_KIB,
            );
            const savedAiConflictContextLimitKib = normaliseAiContextLimit(
                aiConflictContextLimitKib,
                DEFAULT_AI_CONFLICT_CONTEXT_LIMIT_KIB,
            );
            if (!aiFieldManaged("commitContextLimitKib")) {
                await invoke<Settings>("set_ai_commit_context_limit_kib", {
                    aiCommitContextLimitKib: savedAiCommitContextLimitKib,
                });
            }
            if (!aiFieldManaged("conflictContextLimitKib")) {
                await invoke<Settings>("set_ai_conflict_context_limit_kib", {
                    aiConflictContextLimitKib: savedAiConflictContextLimitKib,
                });
            }
            const savedAiCommitMessageMaxTokens = normaliseAiOutputTokens(
                aiCommitMessageMaxTokens,
                DEFAULT_AI_COMMIT_MESSAGE_MAX_TOKENS,
            );
            const savedAiConflictResolutionMaxTokens = normaliseAiOutputTokens(
                aiConflictResolutionMaxTokens,
                DEFAULT_AI_CONFLICT_RESOLUTION_MAX_TOKENS,
            );
            if (!aiFieldManaged("commitMessageMaxTokens")) {
                await invoke<Settings>("set_ai_commit_message_max_tokens", {
                    aiCommitMessageMaxTokens: savedAiCommitMessageMaxTokens,
                });
            }
            if (!aiFieldManaged("conflictResolutionMaxTokens")) {
                await invoke<Settings>("set_ai_conflict_resolution_max_tokens", {
                    aiConflictResolutionMaxTokens: savedAiConflictResolutionMaxTokens,
                });
            }
            if (!aiFieldManaged("commitMessagePrompt")) {
                await invoke<Settings>("set_ai_commit_message_prompt", {aiCommitMessagePrompt});
            }
            if (!aiFieldManaged("conflictResolutionPrompt")) {
                await invoke<Settings>("set_ai_conflict_resolution_prompt", {aiConflictResolutionPrompt});
            }
            await setAiPrivacySettings(
                aiIncludeCommitHistory,
                aiGlobalExclusions.split("\n").map(value => value.trim()).filter(Boolean),
            );
            const savedAi = await saveCurrentAiConfiguration();
            const settings = await invoke<Settings>("get_settings");
            setCommitMessageRecommendedLength(String(settings.commitMessageRecommendedLength ?? DEFAULT_COMMIT_MESSAGE_RECOMMENDED_LENGTH));
            setErrorToastClearDelayMs(String(settings.errorToastClearDelayMs ?? DEFAULT_ERROR_TOAST_CLEAR_DELAY_MS));
            setUiTextScale(normaliseUiTextScale(settings.uiTextScale));
            setAiCommitContextLimitKib(String(savedAi.commitContextLimitKib));
            setAiConflictContextLimitKib(String(savedAi.conflictContextLimitKib));
            setAiCommitMessageMaxTokens(String(savedAi.commitMessageMaxTokens));
            setAiConflictResolutionMaxTokens(String(savedAi.conflictResolutionMaxTokens));
            setAiCommitMessagePrompt(savedAi.commitMessagePrompt);
            setAiConflictResolutionPrompt(savedAi.conflictResolutionPrompt);
            setAiIncludeCommitHistory(savedAi.includeCommitHistory);
            setAiGlobalExclusions(settings.extensions.ai.globalExclusions.join("\n"));

            localStorage.setItem(BACKEND_MODE_KEY, settings.backendMode);
            localStorage.setItem(SHOW_RESULT_LOG_KEY, String(openResultLogOnLaunch));
            localStorage.setItem(THEME_MODE_KEY, settings.themeMode);
            await applyThemeMode(settings.themeMode);
            applyUiTextScale(settings.uiTextScale);

            if (isWindows && requiresWindowsDiffToolPath(externalDiffTool)) {
                setExternalDiffToolPath(await getGlobalDiffToolPath(externalDiffTool) ?? "");
            }
            const savedDiffTool = await invoke<ExternalDiffTool>("get_global_diff_tool");
            setLoadedExternalDiffTool(savedDiffTool);
            setExternalDiffToolPathEdited(false);
            const savedDefaultBranch = await invoke<string | null>("get_global_default_branch");
            setLoadedGlobalDefaultBranch(savedDefaultBranch ?? "");
            const savedFileMode = await invoke<boolean | null>("get_global_file_mode");
            setLoadedGlobalFileMode(savedFileMode ?? true);
            const savedPullRebase = normaliseChoice<PullRebaseMode>(
                await invoke<string | null>("get_global_pull_rebase"),
                ["", "false", "true", "merges", "interactive"],
            );
            setGlobalPullRebase(savedPullRebase);
            setLoadedGlobalPullRebase(savedPullRebase);
            const savedPullFastForward = normaliseChoice<PullFastForwardMode>(
                await invoke<string | null>("get_global_pull_ff"),
                ["", "true", "false", "only"],
            );
            setGlobalPullFastForward(savedPullFastForward);
            setLoadedGlobalPullFastForward(savedPullFastForward);
            const savedPullAutostash = normaliseChoice<GitBooleanConfig>(
                await invoke<string | null>("get_global_pull_autostash"),
                ["", "true", "false"],
            );
            setGlobalPullAutostash(savedPullAutostash);
            setLoadedGlobalPullAutostash(savedPullAutostash);
            const savedFetchPrune = normaliseChoice<GitBooleanConfig>(
                await invoke<string | null>("get_global_fetch_prune"),
                ["", "true", "false"],
            );
            setGlobalFetchPrune(savedFetchPrune);
            setLoadedGlobalFetchPrune(savedFetchPrune);
            const savedSubmoduleRecurse = normaliseChoice<GitBooleanConfig>(
                await invoke<string | null>("get_global_submodule_recurse"),
                ["", "true", "false"],
            );
            setGlobalSubmoduleRecurse(savedSubmoduleRecurse);
            setLoadedGlobalSubmoduleRecurse(savedSubmoduleRecurse);
            const savedPushDefault = normaliseChoice<PushDefaultMode>(
                await invoke<string | null>("get_global_push_default"),
                ["", "nothing", "current", "upstream", "simple", "matching"],
            );
            setGlobalPushDefault(savedPushDefault);
            setLoadedGlobalPushDefault(savedPushDefault);
            const savedPushAutoSetupRemote = normaliseChoice<GitBooleanConfig>(
                await invoke<string | null>("get_global_push_auto_setup_remote"),
                ["", "true", "false"],
            );
            setGlobalPushAutoSetupRemote(savedPushAutoSetupRemote);
            setLoadedGlobalPushAutoSetupRemote(savedPushAutoSetupRemote);
            const savedCoreEditor = await invoke<string | null>("get_global_core_editor");
            setGlobalCoreEditor(savedCoreEditor ?? "");
            setLoadedGlobalCoreEditor(savedCoreEditor ?? "");
            const savedLineEndings = normaliseChoice<LineEndingMode>(
                await invoke<string | null>("get_global_core_autocrlf"),
                ["", "false", "true", "input"],
            );
            setGlobalLineEndings(savedLineEndings);
            setLoadedGlobalLineEndings(savedLineEndings);
            const savedCredentialHelper = await invoke<string | null>("get_global_credential_helper");
            setGlobalCredentialHelper(savedCredentialHelper ?? "");
            setLoadedGlobalCredentialHelper(savedCredentialHelper ?? "");
            setGitExecutableConfiguredPath(settings.gitExecutablePath ?? "");
            setGitExecutableEdited(false);
            await refreshGitExecutable();
            const savedGpgProgram = await invoke<string | null>("get_global_gpg_program");
            setGlobalGpgProgramConfigured(savedGpgProgram ?? "");
            setGlobalGpgProgramEdited(false);
            setGlobalGpgProgram(await getGlobalGpgProgramPath() ?? "");
            setLoadedGpgKeyserverVerificationEnabled(settings.gpgKeyserverVerificationEnabled ?? false);

            await emit("settings-updated", settings);
            if (signatureSettingsChanged) {
                await emit("signature-settings-updated");
            }
            setStatus(t("status.saved", {
                message: gitConfigMessages.length > 0
                    ? gitConfigMessages.join("; ")
                    : t("status.noGitConfigChanges"),
            }));
        } catch (e) {
            const message = typeof e === "object" && e !== null && "code" in e
                ? t(`aiErrors.${aiErrorCode(e)}`)
                : String(e);
            setStatus(t("status.saveFailed", {message}));
        } finally {
            setSaving(false);
        }
    }, [
        backendMode,
        themeMode,
        uiTextScale,
        openResultLogOnLaunch,
        wrapDiffLines,
        rowStriping,
        enableLocalCopy,
        persistentErrorToasts,
        errorToastClearDelayMs,
        avatarProvider,
        tryPlatformFirst,
        defaultCloneDir,
        gitExecutableConfiguredPath,
        gitExecutablePath,
        gitExecutableEdited,
        externalDiffTool,
        loadedExternalDiffTool,
        externalDiffToolPathEdited,
        globalDefaultBranch,
        loadedGlobalDefaultBranch,
        globalFileMode,
        loadedGlobalFileMode,
        globalPullRebase,
        loadedGlobalPullRebase,
        globalPullFastForward,
        loadedGlobalPullFastForward,
        globalPullAutostash,
        loadedGlobalPullAutostash,
        globalFetchPrune,
        loadedGlobalFetchPrune,
        globalSubmoduleRecurse,
        loadedGlobalSubmoduleRecurse,
        globalPushDefault,
        loadedGlobalPushDefault,
        globalPushAutoSetupRemote,
        loadedGlobalPushAutoSetupRemote,
        globalCoreEditor,
        loadedGlobalCoreEditor,
        globalLineEndings,
        loadedGlobalLineEndings,
        globalCredentialHelper,
        loadedGlobalCredentialHelper,
        commitDateMode,
        commitMessageRecommendedLength,
        pushFollowTags,
        autoFetchIntervalMinutes,
        autoCheckForUpdatesOnLaunch,
        autoInstallUpdates,
        updateEndpoint,
        isLinux,
        isWindows,
        linuxGraphicsMode,
        linuxTerminalEmulator,
        linuxTerminalCustomCommand,
        repoOpenBehaviour,
        aiCommitContextLimitKib,
        aiConflictContextLimitKib,
        aiCommitMessageMaxTokens,
        aiConflictResolutionMaxTokens,
        aiCommitMessagePrompt,
        aiConflictResolutionPrompt,
        aiIncludeCommitHistory,
        aiGlobalExclusions,
        aiConfiguration,
        gpgKeyserverVerificationEnabled,
        externalDiffToolPath,
        globalGpgProgram,
        globalGpgProgramConfigured,
        globalGpgProgramEdited,
        loadedGpgKeyserverVerificationEnabled,
        refreshGitExecutable,
        saveCurrentAiConfiguration,
        saveGlobalGpgProgram,
        t,
    ]);

    const handleOpenResultLog = useCallback(async () => {
        try {
            await openResultLogWindow();
            setStatus(t("status.openedResultLog"));
        } catch (e) {
            setStatus(t("status.openResultLogFailed", {message: String(e)}));
        }
    }, [t]);

    const handleUiTextScaleChange = useCallback((value: string) => {
        const scale = UI_TEXT_SCALE_VALUES[Number(value)] ?? 1;
        setUiTextScale(scale);
        applyUiTextScale(scale);
    }, []);

    const handleResetLayout = useCallback(async () => {
        try {
            localStorage.removeItem(LEFT_PANE_RATIO_KEY);
            localStorage.removeItem(RIGHT_PANE_RATIO_KEY);
            const settings = await invoke<Settings>("set_panel_layout", {
                leftPaneWidth: DEFAULT_LEFT_PANE_WIDTH,
                rightPaneWidth: DEFAULT_RIGHT_PANE_WIDTH,
            });
            await emit("settings-updated", settings);
            setStatus(t("status.resetLayout"));
        } catch (e) {
            setStatus(t("status.resetLayoutFailed", {message: String(e)}));
        }
    }, [t]);

    const handleBrowseCloneDir = useCallback(async () => {
        try {
            const selected = await openDialog({
                directory: true,
                multiple: false,
                title: t("picker.cloneDestination"),
                defaultPath: defaultCloneDir || undefined,
            });
            if (typeof selected === "string") setDefaultCloneDir(selected);
        } catch (e) {
            setStatus(t("picker.cloneDestinationFailed", {message: String(e)}));
        }
    }, [defaultCloneDir, t]);

    const handleBrowseDiffToolPath = useCallback(async () => {
        try {
            const selected = await openDialog({
                directory: false,
                multiple: false,
                title: t("picker.diffToolExecutable", {tool: labelDiffTool(externalDiffTool)}),
                defaultPath: externalDiffToolPath || undefined,
                filters: [{name: t("picker.windowsExecutables"), extensions: ["exe"]}],
            });
            if (typeof selected === "string") {
                setExternalDiffToolPath(selected);
                setExternalDiffToolPathEdited(true);
            }
        } catch (e) {
            setStatus(t("picker.cloneDestinationFailed", {message: String(e)}));
        }
    }, [externalDiffTool, externalDiffToolPath, labelDiffTool, t]);

    const handleBrowseGitExecutable = useCallback(async () => {
        try {
            const selected = await openDialog({
                directory: false,
                multiple: false,
                title: t("picker.gitExecutable"),
                defaultPath: gitExecutablePath || undefined,
                ...(isWindows ? {filters: [{name: t("picker.windowsExecutables"), extensions: ["exe"]}]} : {}),
            });
            if (typeof selected === "string") {
                setGitExecutablePath(selected);
                setGitExecutableEdited(true);
            }
        } catch (e) {
            setStatus(t("picker.gitExecutableFailed", {message: String(e)}));
        }
    }, [gitExecutablePath, isWindows, t]);

    const handleResetGitExecutable = useCallback(async () => {
        try {
            const settings = await invoke<Settings>("set_git_executable_path", {gitExecutablePath: ""});
            setGitExecutableConfiguredPath("");
            setGitExecutableEdited(false);
            await refreshGitExecutable();
            await emit("settings-updated", settings);
            await emit("signature-settings-updated");
            setStatus(t("status.gitExecutableReset"));
        } catch (e) {
            setStatus(t("status.gitExecutableResetFailed", {message: String(e)}));
        }
    }, [refreshGitExecutable, t]);

    const handleBrowseGpgProgram = useCallback(async () => {
        try {
            const options = {
                directory: false,
                multiple: false,
                title: t("picker.gpgExecutable"),
                defaultPath: globalGpgProgram || undefined,
                ...(isWindows ? {filters: [{name: t("picker.windowsExecutables"), extensions: ["exe"]}]} : {}),
            };
            const selected = await openDialog(options);
            if (typeof selected === "string") {
                setGlobalGpgProgram(selected);
                setGlobalGpgProgramEdited(true);
            }
        } catch (e) {
            setStatus(t("picker.gpgExecutableFailed", {message: String(e)}));
        }
    }, [globalGpgProgram, isWindows, t]);

    const handleOpenConfigFolder = useCallback(async () => {
        if (!configFolderPath) return;
        try {
            await openPath(configFolderPath);
            setStatus(t("status.openedConfigFolder"));
        } catch (e) {
            setStatus(t("status.openConfigFolderFailed", {message: String(e)}));
        }
    }, [configFolderPath, t]);

    const handleClose = useCallback(() => {
        getCurrentWindow().close();
    }, []);

    const activeAiModelFilterCount = [
        aiProgrammingModelsOnly,
        aiZdrModelsOnly,
        aiModelSort !== "Popularity",
        aiModelAuthor.trim() !== "",
        aiModelHostingProvider.trim() !== "",
        aiModelMinimumContext.trim() !== "",
        aiModelMaximumPromptPrice.trim() !== "",
        aiModelMaximumCompletionPrice.trim() !== "",
    ].filter(Boolean).length;

    return (
        <div className="settings-window">
            {!useNativeWindowBar && (
                <div className="settings-window__header">
                    <span className="settings-window__title">{t("labels.settings")}</span>
                    <button className="settings-window__close" onClick={handleClose}>
                        <CloseIcon/>
                    </button>
                </div>
            )}

            <div className="settings-window__body" aria-busy={loadState.status === "loading"}>

                <div className="settings-window__tabs">
                    <button
                        className={`settings-window__tab ${tab === "application" ? "settings-window__tab--active" : ""}`}
                        onClick={() => setTab("application")}
                    >
                        {t("labels.application")}
                    </button>
                    <button
                        className={`settings-window__tab ${tab === "git" ? "settings-window__tab--active" : ""}`}
                        onClick={() => setTab("git")}
                    >
                        {t("labels.git")}
                    </button>
                    {aiEnabled && (
                        <button
                            className={`settings-window__tab ${tab === "ai" ? "settings-window__tab--active" : ""}`}
                            onClick={() => setTab("ai")}
                        >
                            {t("labels.ai")}
                        </button>
                    )}
                </div>

                {loadState.status === "loading" && (
                    <SettingsSkeleton
                        tab={tab}
                        isLinux={os === "linux"}
                    />
                )}

                {loadState.status === "error" && (
                    <SettingsLoadError message={loadState.message} onRetry={loadSettings}/>
                )}

                {loadState.status === "loaded" && tab === "application" && (
                <div className="settings-window__column">
                    <section className="settings-window__section">
                        <div className="settings-window__section-title">{t("labels.appGroupGeneral")}</div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">{t("labels.openRepositories")}</label>
                            <select
                                className="settings-window__select"
                                value={repoOpenBehaviour}
                                onChange={e => setRepoOpenBehaviour(e.target.value as RepoOpenBehaviour)}
                            >
                                <option value="Ask">{t("options.repoOpenAsk")}</option>
                                <option value="ExistingWindow">{t("options.repoOpenExisting")}</option>
                                <option value="NewWindow">{t("options.repoOpenNew")}</option>
                            </select>
                            <div className="settings-window__section-note">
                                {t("notes.repoOpenBehaviour")}
                            </div>
                        </div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">{t("labels.errorMessages")}</label>
                            <label className="settings-window__switch-row">
                  <span className="settings-window__switch">
                    <input
                        type="checkbox"
                        checked={persistentErrorToasts}
                        onChange={e => setPersistentErrorToasts(e.target.checked)}
                    />
                    <span className="settings-window__switch-track"/>
                  </span>
                                <span className="settings-window__switch-label">{t("switches.persistentErrorToasts")}</span>
                            </label>
                            <div className="settings-window__section-note">
                                {t("notes.persistentErrorToasts")}
                            </div>
                        </div>

                        <div className="settings-window__row">
                            <label className="settings-window__label" htmlFor="settings-error-toast-delay">
                                {t("labels.errorToastClearDelayMs")}
                            </label>
                            <input
                                id="settings-error-toast-delay"
                                className="settings-window__input"
                                type="number"
                                min={MIN_ERROR_TOAST_CLEAR_DELAY_MS}
                                step={500}
                                disabled={persistentErrorToasts}
                                value={errorToastClearDelayMs}
                                onChange={e => {
                                    if (/^\d*$/.test(e.target.value)) {
                                        setErrorToastClearDelayMs(e.target.value);
                                    }
                                }}
                                onBlur={() => {
                                    const next = Number.parseInt(errorToastClearDelayMs, 10);
                                    setErrorToastClearDelayMs(String(Number.isFinite(next)
                                        ? Math.max(MIN_ERROR_TOAST_CLEAR_DELAY_MS, next)
                                        : DEFAULT_ERROR_TOAST_CLEAR_DELAY_MS));
                                }}
                            />
                            <div className="settings-window__section-note">
                                {t("notes.errorToastClearDelayMs")}
                            </div>
                        </div>

                        {isLinux && (
                            <div className="settings-window__row">
                                <label className="settings-window__label" htmlFor="settings-linux-terminal">
                                    {t("labels.terminal")}
                                </label>
                                <select
                                    id="settings-linux-terminal"
                                    className="settings-window__select"
                                    value={linuxTerminalEmulator}
                                    onChange={e => setLinuxTerminalEmulator(e.target.value)}
                                >
                                    {linuxTerminalOptions.map(option => (
                                        <option key={option.id} value={option.id}>{labelLinuxTerminal(option)}</option>
                                    ))}
                                </select>
                                {linuxTerminalEmulator === "custom" && (
                                    <input
                                        className="settings-window__input"
                                        type="text"
                                        value={linuxTerminalCustomCommand}
                                        onChange={e => setLinuxTerminalCustomCommand(e.target.value)}
                                        placeholder={t("placeholders.linuxTerminalCustomCommand")}
                                        spellCheck={false}
                                        autoCapitalize="off"
                                        autoCorrect="off"
                                    />
                                )}
                                <div className="settings-window__section-note">
                                    {t("notes.linuxTerminal")}
                                </div>
                            </div>
                        )}

                        <div className="settings-window__row">
                            <label className="settings-window__label">{t("labels.cloneDestination")}</label>
                            <div className="settings-window__inline-controls" style={{gap: "6px", flexWrap: "nowrap"}}>
                                <input
                                    className="settings-window__input"
                                    type="text"
                                    value={defaultCloneDir}
                                    onChange={e => setDefaultCloneDir(e.target.value)}
                                    placeholder={cloneDestinationPlaceholder}
                                />
                                <button
                                    className="settings-window__btn settings-window__btn--secondary settings-window__icon-btn"
                                    onClick={handleBrowseCloneDir}>
                                    <FolderIcon/>
                                </button>
                            </div>
                        </div>

                        {updateChannel === "SelfManaged" ? (
                            <div className="settings-window__row">
                                <label className="settings-window__label">{t("labels.updates")}</label>
                                <label className="settings-window__switch-row">
                  <span className="settings-window__switch">
                    <input
                        type="checkbox"
                        checked={autoCheckForUpdatesOnLaunch}
                        onChange={e => setAutoCheckForUpdatesOnLaunch(e.target.checked)}
                    />
                    <span className="settings-window__switch-track"/>
                  </span>
                                    <span className="settings-window__switch-label">{t("switches.autoCheckUpdates")}</span>
                                </label>
                                <div className="settings-window__section-note">
                                    {t("notes.autoUpdates")}
                                </div>

                                <div className="settings-window__row">
                                    <label className="settings-window__label">{t("labels.updateFeedUrl")}</label>
                                    <input
                                        className="settings-window__input"
                                        type="url"
                                        value={updateEndpoint}
                                        onChange={e => setUpdateEndpointState(e.target.value)}
                                        spellCheck={false}
                                        autoCapitalize="off"
                                        autoCorrect="off"
                                    />
                                    <div className="settings-window__section-note">
                                        {t("notes.updateEndpoint")}
                                    </div>
                                </div>
                            </div>
                        ) : updateChannel === "MicrosoftStore" ? (
                            <div className="settings-window__row">
                                <label className="settings-window__label">{t("labels.updates")}</label>
                                <label className="settings-window__switch-row">
                  <span className="settings-window__switch">
                    <input
                        type="checkbox"
                        checked={autoCheckForUpdatesOnLaunch}
                        onChange={e => setAutoCheckForUpdatesOnLaunch(e.target.checked)}
                    />
                    <span className="settings-window__switch-track"/>
                  </span>
                                    <span className="settings-window__switch-label">{t("switches.autoCheckUpdates")}</span>
                                </label>
                                <div className="settings-window__section-note">
                                    {t("notes.updatesMicrosoftStore")}
                                </div>
                            </div>
                        ) : (
                            <div className="settings-window__row">
                                <label className="settings-window__label">{t("labels.updates")}</label>
                                <div className="settings-window__section-note">
                                    {t("notes.updatesManaged")}
                                </div>
                            </div>
                        )}
                    </section>

                    <section className="settings-window__section">
                        <div className="settings-window__section-title">{t("labels.appGroupAppearance")}</div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">{t("labels.theme")}</label>
                            <select
                                className="settings-window__select"
                                value={themeMode}
                                onChange={e => setThemeMode(e.target.value as ThemeMode)}
                            >
                                <option value="System">{t("options.themeSystem")}</option>
                                <option value="Light">{t("options.themeLight")}</option>
                                <option value="Dark">{t("options.themeDark")}</option>
                            </select>
                        </div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">{t("labels.textScale")}</label>
                            <div className="settings-window__range-row">
                                <input
                                    className="settings-window__range"
                                    type="range"
                                    min={0}
                                    max={UI_TEXT_SCALE_VALUES.length - 1}
                                    step={1}
                                    value={UI_TEXT_SCALE_VALUES.indexOf(uiTextScale)}
                                    onChange={e => handleUiTextScaleChange(e.target.value)}
                                    aria-valuetext={t(`options.textScale.${String(uiTextScale).replace(".", "_")}`)}
                                />
                                <span className="settings-window__range-value">
                                {t(`options.textScale.${String(uiTextScale).replace(".", "_")}`)}
                            </span>
                            </div>
                        </div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">{t("labels.avatars")}</label>
                            <div className="settings-window__sub-section">
                                <select
                                    className="settings-window__select"
                                    value={avatarProvider}
                                    onChange={e => setAvatarProvider(e.target.value as AvatarProviderMode)}
                                >
                                    <option value="Libravatar">{t("options.avatarLibravatar")}</option>
                                    <option value="Off">{t("options.avatarDisabled")}</option>
                                </select>
                                <label
                                    className="settings-window__switch-row"
                                    style={{
                                        opacity: avatarProvider === "Off" ? 0.4 : 1,
                                        cursor: avatarProvider === "Off" ? "default" : "pointer",
                                        pointerEvents: avatarProvider === "Off" ? "none" : "auto",
                                    }}
                                >
                <span className="settings-window__switch">
                  <input
                      type="checkbox"
                      checked={tryPlatformFirst}
                      disabled={avatarProvider === "Off"}
                      onChange={e => setTryPlatformFirst(e.target.checked)}
                  />
                  <span className="settings-window__switch-track"/>
                </span>
                                    <span className="settings-window__switch-label">
                  {t("switches.platformAvatars")}
                </span>
                                </label>
                            </div>
                        </div>
                    </section>

                    <section className="settings-window__section">
                        <div className="settings-window__section-title">{t("labels.appGroupViews")}</div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">{t("labels.diffPanel")}</label>
                            <label className="settings-window__switch-row">
              <span className="settings-window__switch">
                <input
                    type="checkbox"
                    checked={wrapDiffLines}
                    onChange={e => setWrapDiffLines(e.target.checked)}
                />
                <span className="settings-window__switch-track"/>
              </span>
                                <span className="settings-window__switch-label">{t("switches.wrapDiffLines")}</span>
                            </label>
                        </div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">{t("labels.commitLogDate")}</label>
                            <select
                                className="settings-window__select"
                                value={commitDateMode}
                                onChange={e => setCommitDateMode(e.target.value as CommitDateMode)}
                            >
                                <option value="AuthorDate">{t("options.commitDateAuthor")}</option>
                                <option value="CommitterDate">{t("options.commitDateCommitter")}</option>
                            </select>
                        </div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">{t("labels.rowStriping")}</label>
                            <select
                                className="settings-window__select"
                                value={rowStriping}
                                onChange={e => setRowStriping(e.target.value as RowStriping)}
                            >
                                <option value="Off">{t("options.rowStripingOff")}</option>
                                <option value="Subtle">{t("options.rowStripingSubtle")}</option>
                                <option value="Strong">{t("options.rowStripingStrong")}</option>
                            </select>
                            <div className="settings-window__section-note">
                                {t("notes.rowStriping")}
                            </div>
                        </div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">{t("labels.layout")}</label>
                            <div className="settings-window__inline-controls">
                                <button className="settings-window__btn settings-window__btn--secondary"
                                        onClick={handleResetLayout}>
                                    {t("actions.resetLayout")}
                                </button>
                            </div>
                        </div>
                    </section>

                    <section className="settings-window__section">
                        <div className="settings-window__section-title">{t("labels.appGroupExperimental")}</div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">{t("labels.localCopy")}</label>
                            <label className="settings-window__switch-row">
              <span className="settings-window__switch">
                <input
                    type="checkbox"
                    checked={enableLocalCopy}
                    onChange={event => setEnableLocalCopy(event.target.checked)}
                />
                <span className="settings-window__switch-track"/>
              </span>
                                <span className="settings-window__switch-label">{t("switches.enableLocalCopy")}</span>
                            </label>
                            <div className="settings-window__section-note">
                                {t("notes.localCopyExperimental")}
                            </div>
                        </div>

                        <div className="settings-window__row">
                            <label className="settings-window__switch-row">
                                <span className="settings-window__switch">
                                    <input
                                        id="settings-ai-enabled"
                                        type="checkbox"
                                        checked={aiEnabled}
                                        onChange={event => setAiEnabled(event.target.checked)}
                                        disabled={aiFieldManaged("enabled")}
                                    />
                                    <span className="settings-window__switch-track"/>
                                </span>
                                <span className="settings-window__switch-label">{t("labels.aiEnabled")}</span>
                            </label>
                            <div className="settings-window__section-note">
                                {aiFieldManaged("enabled") ? t("notes.aiEnvironmentManaged") : t("notes.aiExperimental")}
                            </div>
                        </div>
                    </section>

                    <section className="settings-window__section">
                        <div className="settings-window__section-title">{t("labels.appGroupDiagnostics")}</div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">{t("labels.resultLog")}</label>
                            <button className="settings-window__btn settings-window__btn--secondary"
                                    onClick={handleOpenResultLog}>
                                {t("actions.openResultLog")}
                            </button>
                            <label className="settings-window__switch-row">
                <span className="settings-window__switch">
                  <input
                      type="checkbox"
                      checked={openResultLogOnLaunch}
                      onChange={e => setOpenResultLogOnLaunch(e.target.checked)}
                  />
                  <span className="settings-window__switch-track"/>
                </span>
                                <span className="settings-window__switch-label">{t("labels.openAtLaunch")}</span>
                            </label>
                        </div>

                        {isLinux && (
                            <div className="settings-window__row">
                                <label className="settings-window__label">{t("labels.graphicsMode")}</label>
                                <select
                                    className="settings-window__select"
                                    value={linuxGraphicsMode}
                                    onChange={e => setLinuxGraphicsMode(e.target.value as LinuxGraphicsMode)}
                                >
                                    <option value="Auto">{t("options.graphicsAuto")}</option>
                                    <option value="Safe">{t("options.graphicsSafe")}</option>
                                    <option value="Native">{t("options.graphicsNative")}</option>
                                </select>
                                <div className="settings-window__section-note">
                                    {t("notes.linuxGraphics")}
                                </div>
                            </div>
                        )}

                        {configFilePath && (
                            <div className="settings-window__section-note settings-window__path-note">
                                <span>{t("labels.configFile")}<code>{configFilePath}</code></span>
                                <button
                                    className="settings-window__btn settings-window__btn--secondary settings-window__icon-btn"
                                    title={t("actions.openConfigFolder")}
                                    aria-label={t("actions.openConfigFolder")}
                                    onClick={handleOpenConfigFolder}
                                    disabled={!configFolderPath}>
                                    <FolderIcon/>
                                </button>
                            </div>
                        )}
                        {buildVersion && (
                            <div className="settings-window__section-note">
                                {t("labels.buildVersion")}<code>{buildVersion}</code>
                            </div>
                        )}
                    </section>
                </div>
                )}

                {loadState.status === "loaded" && aiEnabled && tab === "ai" && (
                <div className="settings-window__column">
                    <section className="settings-window__section">
                        <div className="settings-window__section-title">{t("labels.aiGroupProvider")}</div>

                        <div className="settings-window__row">
                            <label className="settings-window__label" htmlFor="settings-ai-profile">{t("labels.aiProfile")}</label>
                            <select
                                id="settings-ai-profile"
                                className="settings-window__select"
                                value={aiProfileId}
                                onChange={event => handleAiProfileChange(event.target.value)}
                            >
                                {!aiProfileId && <option value="">{t("options.aiProfileNew")}</option>}
                                {aiConfiguration?.profiles?.map(profile => (
                                    <option key={profile.id} value={profile.id}>{profile.name || profile.id}</option>
                                ))}
                            </select>
                            <div className="settings-window__inline-controls">
                                <button type="button" className="settings-window__btn settings-window__btn--secondary" onClick={handleNewAiProfile}>
                                    {t("actions.newAiProfile")}
                                </button>
                                {aiProfileId && (
                                    <button type="button" className="settings-window__btn settings-window__btn--secondary" onClick={handleDeleteAiProfile}>
                                        {t("actions.deleteAiProfile")}
                                    </button>
                                )}
                            </div>
                        </div>

                        <div className="settings-window__row">
                            <label className="settings-window__label" htmlFor="settings-ai-profile-name">{t("labels.aiProfileName")}</label>
                            <input id="settings-ai-profile-name" className="settings-window__input" value={aiProfileName} onChange={event => setAiProfileName(event.target.value)}/>
                        </div>

                        <div className="settings-window__row">
                            <label className="settings-window__label" htmlFor="settings-ai-provider">{t("labels.aiProvider")}</label>
                            <select
                                id="settings-ai-provider"
                                className="settings-window__select"
                                value={aiProvider}
                            onChange={event => handleAiProviderChange(event.target.value as AiProvider)}
                                disabled={aiFieldManaged("provider")}
                            >
                                <option value="Bedrock">{t("options.aiProviderBedrock")}</option>
                                <option value="AzureOpenAi">{t("options.aiProviderAzure")}</option>
                                <option value="ChatGpt">{t("options.aiProviderChatGpt")}</option>
                                <option value="Claude">{t("options.aiProviderClaude")}</option>
                                <option value="GoogleGemini">{t("options.aiProviderGemini")}</option>
                                <option value="LmStudio">{t("options.aiProviderLmStudio")}</option>
                                <option value="Mistral">{t("options.aiProviderMistral")}</option>
                                <option value="Ollama">{t("options.aiProviderOllama")}</option>
                                <option value="OpenAi">{t("options.aiProviderOpenAi")}</option>
                                <option value="OpenAiCompatible">{t("options.aiProviderCompatible")}</option>
                                <option value="OpenRouter">{t("options.aiProviderOpenRouter")}</option>
                            </select>
                            <div className="settings-window__section-note">{t("notes.aiVisibility")}</div>
                        </div>

                        {aiProvider !== "Disabled" && (
                            <>
                                {aiProvider === "Bedrock" && (
                                    <>
                                        <div className="settings-window__row">
                                            <label className="settings-window__label" htmlFor="settings-ai-bedrock-auth">{t("labels.aiAuthentication")}</label>
                                            <select
                                                id="settings-ai-bedrock-auth"
                                                className="settings-window__select"
                                                value={aiAuthMode}
                                                onChange={event => setAiAuthMode(event.target.value as AiAuthMode)}
                                                disabled={aiFieldManaged("authMode")}
                                            >
                                                <option value="Bearer">{t("options.aiAuthBearer")}</option>
                                                <option value="AwsSigV4">{t("options.aiAuthAwsSigV4")}</option>
                                            </select>
                                            <div className="settings-window__section-note">{t("notes.aiBedrockAuthentication")}</div>
                                        </div>
                                        <div className="settings-window__row">
                                            <label className="settings-window__label" htmlFor="settings-ai-bedrock-endpoint">{t("labels.aiBedrockRuntimeEndpoint")}</label>
                                            <select
                                                id="settings-ai-bedrock-endpoint"
                                                className="settings-window__select"
                                                value={aiUsesCustomBedrockEndpoint ? "custom" : aiEndpoint}
                                                onChange={event => setAiEndpoint(event.target.value === "custom" ? "" : event.target.value)}
                                                disabled={aiFieldManaged("endpoint")}
                                            >
                                                {BEDROCK_RUNTIME_ENDPOINTS.map(endpoint => (
                                                    <option key={endpoint} value={endpoint}>{endpoint.replace("https://bedrock-runtime.", "").replace(".amazonaws.com", "")}</option>
                                                ))}
                                                <option value="custom">{t("options.aiBedrockRuntimeCustom")}</option>
                                            </select>
                                            {aiUsesCustomBedrockEndpoint && (
                                                <input
                                                    className="settings-window__input"
                                                    type="url"
                                                    aria-label={t("labels.aiCustomEndpoint")}
                                                    value={aiEndpoint}
                                                    onChange={event => setAiEndpoint(event.target.value)}
                                                    readOnly={aiFieldManaged("endpoint")}
                                                    placeholder={t("placeholders.aiBedrockRuntimeCustom")}
                                                    spellCheck={false}
                                                    autoCapitalize="off"
                                                    autoCorrect="off"
                                                />
                                            )}
                                            <div className="settings-window__section-note">{t("notes.aiBedrockRuntimeEndpoint")}</div>
                                        </div>
                                    </>
                                )}
                                {aiProvider === "ChatGpt" && (
                                    <div className="settings-window__row">
                                        <div className="settings-window__label">{t("labels.aiChatGptAccount")}</div>
                                        {aiConfiguration?.chatGptAccount && <div className="settings-window__section-note">{aiConfiguration.chatGptAccount.label}</div>}
                                        <div className="settings-window__section-note">{aiConfiguration?.chatGptAccount ? t(aiConfiguration.chatGptAccount.signedIn ? (aiConfiguration.chatGptAccount.planEnabled ? "notes.aiChatGptConnected" : "notes.aiChatGptPlanDisabled") : "notes.aiChatGptSignedOut") : t("notes.aiChatGptSignIn")}</div>
                                        <div className="settings-window__section-note">{t("notes.aiChatGptProfile")}</div>
                                        {aiConfiguration?.chatGptError && <div className="settings-window__section-note" role="alert">{localiseAiSettingsError(aiConfiguration.chatGptError, t, tAi)}</div>}
                                        {chatGptOperation.startsWith("chatgpt-") && <div className="settings-window__section-note" role="status">{t("notes.aiChatGptConnecting")}</div>}
                                        <div className="settings-window__inline-controls">
                                            {!aiConfiguration?.chatGptAccount?.signedIn && <button type="button" data-oai-siwc-button className="settings-window__btn settings-window__chatgpt-button" disabled={Boolean(chatGptOperation)} onClick={() => void handleChatGptConnect()}><OpenAiLogo size={18} aria-hidden="true"/>{t("actions.aiChatGptContinue")}</button>}
                                            {aiConfiguration?.chatGptAccount?.signedIn && <>
                                                <button type="button" className="settings-window__btn settings-window__btn--secondary" disabled={Boolean(chatGptOperation)} onClick={() => void handleChatGptConnect(!aiConfiguration.chatGptAccount!.planEnabled)}>{t(aiConfiguration.chatGptAccount.planEnabled ? "actions.aiChatGptReconnect" : "actions.aiChatGptEnable")}</button>
                                                <button type="button" className="settings-window__btn settings-window__btn--secondary" disabled={Boolean(chatGptOperation)} onClick={() => void handleChatGptDisconnect()}>{t("actions.aiChatGptDisconnect")}</button>
                                            </>}
                                            {chatGptOperation.startsWith("chatgpt-") && <button type="button" className="settings-window__btn settings-window__btn--secondary" onClick={handleChatGptCancel}>{t("actions.aiChatGptCancel")}</button>}
                                            <AiManageUsageButton key={aiProfileId} destination={getAiUsageDestination(aiProvider)} accountId={aiConfiguration?.chatGptAccount?.id} className="settings-window__btn settings-window__btn--secondary"/>
                                        </div>
                                    </div>
                                )}
                                {aiProvider !== "ChatGpt" && (
                                <div className="settings-window__row">
                                    <label className="settings-window__label" htmlFor="settings-ai-key">
                                        {aiProvider === "OpenRouter" || (aiProvider === "Bedrock" && aiAuthMode === "AwsSigV4") ? t("labels.aiAuthentication") : t("labels.aiApiKey")}
                                    </label>
                                    <div className="settings-window__sub-section settings-window__credential-panel">
                                        {aiProvider === "OpenRouter" && !aiCredentialManagedByEnvironment && (
                                            <>
                                                <div className="settings-window__credential-sign-in">
                                                    <button
                                                        type="button"
                                                        className="settings-window__btn settings-window__btn--secondary"
                                                        onClick={handleConnectOpenRouter}
                                                        disabled={connectingOpenRouter || saving}
                                                    >
                                                        {connectingOpenRouter
                                                            ? t("actions.connectingOpenRouter")
                                                            : aiHasStoredCredential
                                                                ? t("actions.reconnectOpenRouter")
                                                                : t("actions.connectOpenRouter")}
                                                    </button>
                                                    <span className="settings-window__section-note">{t("notes.aiOpenRouterOAuth")}</span>
                                                </div>
                                                <div className="settings-window__credential-divider">
                                                    <span>{t("labels.aiOrApiKey")}</span>
                                                </div>
                                            </>
                                        )}
                                        <div className="settings-window__credential-entry">
                                            {aiProvider === "Bedrock" && aiAuthMode === "AwsSigV4" ? (
                                                <>
                                                    <input id="settings-ai-bedrock-access-key" aria-label={t("labels.aiBedrockAccessKeyId")} className="settings-window__input" type="password" value={aiBedrockAccessKeyId} onChange={event => setAiBedrockAccessKeyId(event.target.value)} readOnly={aiCredentialManagedByEnvironment} placeholder={t("labels.aiBedrockAccessKeyId")} autoComplete="off" spellCheck={false}/>
                                                    <input id="settings-ai-bedrock-secret-key" aria-label={t("labels.aiBedrockSecretAccessKey")} className="settings-window__input" type="password" value={aiBedrockSecretAccessKey} onChange={event => setAiBedrockSecretAccessKey(event.target.value)} readOnly={aiCredentialManagedByEnvironment} placeholder={t("labels.aiBedrockSecretAccessKey")} autoComplete="off" spellCheck={false}/>
                                                    <input id="settings-ai-bedrock-session-token" aria-label={t("labels.aiBedrockSessionToken")} className="settings-window__input" type="password" value={aiBedrockSessionToken} onChange={event => setAiBedrockSessionToken(event.target.value)} readOnly={aiCredentialManagedByEnvironment} placeholder={t("labels.aiBedrockSessionToken")} autoComplete="off" spellCheck={false}/>
                                                </>
                                            ) : (
                                                <input
                                                    id="settings-ai-key"
                                                    aria-label={t("labels.aiApiKey")}
                                                    className="settings-window__input"
                                                    type="password"
                                                    value={aiApiKey}
                                                    onChange={event => setAiApiKeyState(event.target.value)}
                                                    readOnly={aiCredentialManagedByEnvironment}
                                                    placeholder={aiHasStoredCredential ? t("placeholders.aiKeyConfigured") : t("placeholders.aiKeyRequired")}
                                                    autoComplete="off"
                                                    spellCheck={false}
                                                />
                                            )}
                                            <button
                                                type="button"
                                                className="settings-window__btn settings-window__btn--secondary"
                                                onClick={handleStoreAiApiKey}
                                                disabled={!aiCredentialValue || aiCredentialManagedByEnvironment}
                                            >
                                                {aiHasStoredCredential ? t("actions.replaceAiKey") : t("actions.storeAiKey")}
                                            </button>
                                        </div>
                                        <div className="settings-window__credential-footer">
                                            <span className="settings-window__section-note">
                                                {aiCredentialManagedByEnvironment
                                                    ? t("notes.aiKeyEnvironmentManaged")
                                                    : aiKeyOptional
                                                    ? t("notes.aiKeyOptional")
                                                    : aiHasStoredCredential
                                                        ? t("notes.aiKeyConfigured")
                                                        : t("notes.aiKeyMissing")}
                                            </span>
                                            {aiHasStoredCredential && !aiCredentialManagedByEnvironment && (
                                                <button
                                                    type="button"
                                                    className="settings-window__btn settings-window__btn--secondary"
                                                    onClick={handleClearAiApiKey}
                                                >
                                                    {t("actions.clearAiKey")}
                                                </button>
                                            )}
                                        </div>
                                    </div>
                                </div>

                                )}
                                {aiProvider !== "Bedrock" && aiProvider !== "ChatGpt" && (
                                <div className="settings-window__row">
                                    <label className="settings-window__label" htmlFor="settings-ai-endpoint">{t("labels.aiEndpoint")}</label>
                                    <input
                                        id="settings-ai-endpoint"
                                        className="settings-window__input"
                                        type="url"
                                        value={aiEndpoint}
                                        onChange={event => setAiEndpoint(event.target.value)}
                                        readOnly={aiFieldManaged("endpoint")}
                                        spellCheck={false}
                                        autoCapitalize="off"
                                        autoCorrect="off"
                                    />
                                    <div className="settings-window__section-note">{t("notes.aiEndpoint")}</div>
                                    {aiEndpoint.trim().startsWith("http://") && (
                                        <div className="settings-window__warning">{t("notes.aiInsecureEndpoint")}</div>
                                    )}
                                </div>
                                )}

                                <div className="settings-window__row">
                                    <label className="settings-window__label" htmlFor="settings-ai-model">{t("labels.aiModel")}</label>
                                    <input
                                        id="settings-ai-model"
                                        className="settings-window__input"
                                        type="text"
                                        value={aiModel}
                                        onChange={event => setAiModel(event.target.value)}
                                        readOnly={aiFieldManaged("model")}
                                        placeholder={t("placeholders.aiModel")}
                                        spellCheck={false}
                                        autoCapitalize="off"
                                        autoCorrect="off"
                                    />
                                    <div className="settings-window__section-note">{t("notes.aiModel")}</div>
                                </div>

                                {aiProvider !== "AzureOpenAi" && (
                                    <div className="settings-window__row">
                                        <label className="settings-window__label" htmlFor="settings-ai-model-search">{t("labels.aiModelDiscovery")}</label>
                                        {aiSplitCommitModel && (
                                            <div className="settings-window__inline-controls">
                                                <label className="settings-window__label" htmlFor="settings-ai-model-target">{t("labels.aiModelCatalogueTarget")}</label>
                                                <select
                                                    id="settings-ai-model-target"
                                                    className="settings-window__select"
                                                    value={aiModelCatalogueTarget}
                                                    onChange={event => setAiModelCatalogueTarget(event.target.value as "model" | "commitMessageModel")}
                                                >
                                                    <option value="model">{t("options.aiModelTargetDefault")}</option>
                                                    <option value="commitMessageModel">{t("options.aiModelTargetCommitMessage")}</option>
                                                </select>
                                            </div>
                                        )}
                                        {aiProvider === "OpenRouter" && (
                                            <details className="settings-window__model-filter-panel">
                                                <summary>
                                                    {t("labels.aiModelFilters")}
                                                    {activeAiModelFilterCount > 0 && (
                                                        <span>{t("notes.aiModelFiltersActive", {count: activeAiModelFilterCount})}</span>
                                                    )}
                                                </summary>
                                                <div className="settings-window__inline-controls">
                                                    <button type="button" className="settings-window__filter-toggle" aria-pressed={aiProgrammingModelsOnly} onClick={() => setAiProgrammingModelsOnly(current => !current)}>{t("labels.aiProgrammingModels")}</button>
                                                    <button type="button" className="settings-window__filter-toggle" aria-pressed={aiZdrModelsOnly} onClick={() => setAiZdrModelsOnly(current => !current)}>{t("labels.aiZdrModels")}</button>
                                                </div>
                                                <label className="settings-window__model-sort">
                                                    <span>{t("labels.aiModelSort")}</span>
                                                    <select className="settings-window__select" value={aiModelSort} onChange={event => setAiModelSort(event.target.value as AiModelSort)}>
                                                        <option value="Popularity">{t("options.aiModelSortPopularity")}</option>
                                                        <option value="PromptPrice">{t("options.aiModelSortPromptPrice")}</option>
                                                        <option value="CompletionPrice">{t("options.aiModelSortCompletionPrice")}</option>
                                                        <option value="Context">{t("options.aiModelSortContext")}</option>
                                                        <option value="Latency">{t("options.aiModelSortLatency")}</option>
                                                        <option value="Throughput">{t("options.aiModelSortThroughput")}</option>
                                                        <option value="CodingScore">{t("options.aiModelSortCoding")}</option>
                                                        <option value="Newest">{t("options.aiModelSortNewest")}</option>
                                                    </select>
                                                </label>
                                                <div className="settings-window__model-filters">
                                                    <input aria-label={t("labels.aiModelAuthor")} placeholder={t("placeholders.aiModelAuthor")} value={aiModelAuthor} onChange={event => setAiModelAuthor(event.target.value)}/>
                                                    <input aria-label={t("labels.aiModelHostingProvider")} placeholder={t("placeholders.aiModelHostingProvider")} value={aiModelHostingProvider} onChange={event => setAiModelHostingProvider(event.target.value)}/>
                                                    <input aria-label={t("labels.aiModelMinimumContext")} placeholder={t("placeholders.aiModelMinimumContext")} inputMode="numeric" value={aiModelMinimumContext} onChange={event => setAiModelMinimumContext(event.target.value)}/>
                                                    <input aria-label={t("labels.aiModelMaximumPromptPrice")} placeholder={t("placeholders.aiModelMaximumPromptPrice")} inputMode="decimal" value={aiModelMaximumPromptPrice} onChange={event => setAiModelMaximumPromptPrice(event.target.value)}/>
                                                    <input aria-label={t("labels.aiModelMaximumCompletionPrice")} placeholder={t("placeholders.aiModelMaximumCompletionPrice")} inputMode="decimal" value={aiModelMaximumCompletionPrice} onChange={event => setAiModelMaximumCompletionPrice(event.target.value)}/>
                                                </div>
                                            </details>
                                        )}
                                        <div className="settings-window__model-search-row">
                                            <input
                                                id="settings-ai-model-search"
                                                type="search"
                                                className="settings-window__input"
                                                value={aiModelSearch}
                                                onChange={event => setAiModelSearch(event.target.value)}
                                                placeholder={t("placeholders.aiModelSearch")}
                                            />
                                            <button type="button" className="settings-window__btn settings-window__btn--secondary" onClick={() => handleDiscoverAiModels(1)} disabled={discoveringAiModels}>
                                                {discoveringAiModels ? t("actions.discoveringAiModels") : t("actions.discoverAiModels")}
                                            </button>
                                        </div>
                                        {aiModels.length > 0 && (
                                            <div className="settings-window__model-results" role="listbox" aria-label={t("labels.aiModelsAvailable")}>
                                                {aiModels.map(model => (
                                                    <button type="button" key={model.id} role="option" aria-selected={(aiSplitCommitModel && aiModelCatalogueTarget === "commitMessageModel" ? aiCommitMessageModel : aiModel) === model.id} onClick={() => handleSelectAiModel(model)}>
                                                        <strong>{model.name}</strong>
                                                        <code>{model.id}</code>
                                                        <span>
                                                            {model.contextLength ? t("notes.aiModelContext", {count: model.contextLength.toLocaleString()}) : ""}
                                                            {model.reasoning ? ` · ${t("notes.aiModelReasoning")}` : ""}
                                                            {model.structuredOutput ? ` · ${t("notes.aiModelStructuredOutput")}` : ""}
                                                        </span>
                                                        {(model.promptPrice || model.completionPrice) && (
                                                            <span>{t("notes.aiModelPrices", {
                                                                prompt: formatAiPricePerMillionTokens(model.promptPrice, t),
                                                                completion: formatAiPricePerMillionTokens(model.completionPrice, t),
                                                            })}</span>
                                                        )}
                                                        {(model.availableProviders.length > 0 || model.quantisations.length > 0) && (
                                                            <span>{t("notes.aiModelEndpoints", {
                                                                providers: model.availableProviders.join(", ") || t("notes.aiModelUnknown"),
                                                                quantisations: model.quantisations.join(", ") || t("notes.aiModelUnknown"),
                                                            })}</span>
                                                        )}
                                                        {(model.latency != null || model.throughput != null || model.uptime != null) && (
                                                            <span>{t("notes.aiModelPerformance", {
                                                                latency: formatAiMetric(model.latency, 2) ?? t("notes.aiModelUnknown"),
                                                                throughput: formatAiMetric(model.throughput, 1) ?? t("notes.aiModelUnknown"),
                                                                uptime: formatAiUptime(model.uptime) ?? t("notes.aiModelUnknown"),
                                                            })}</span>
                                                        )}
                                                    </button>
                                                ))}
                                            </div>
                                        )}
                                        {(aiModelPage > 1 || aiModelsHaveMore) && (
                                            <div className="settings-window__inline-controls">
                                                <button type="button" className="settings-window__btn settings-window__btn--secondary" disabled={discoveringAiModels || aiModelPage <= 1} onClick={() => handleDiscoverAiModels(aiModelPage - 1)}>{t("actions.previousAiModels")}</button>
                                                <span>{t("notes.aiModelPage", {count: aiModelPage})}</span>
                                                <button type="button" className="settings-window__btn settings-window__btn--secondary" disabled={discoveringAiModels || !aiModelsHaveMore} onClick={() => handleDiscoverAiModels(aiModelPage + 1)}>{t("actions.nextAiModels")}</button>
                                            </div>
                                        )}
                                        <div className="settings-window__section-note">{t("notes.aiManualModelFallback")}</div>
                                    </div>
                                )}

                                <div className="settings-window__row">
                                    <label className="settings-window__switch-row">
                                        <span className="settings-window__switch">
                                            <input
                                                id="settings-ai-split-commit-model"
                                                type="checkbox"
                                                checked={aiSplitCommitModel}
                                                onChange={event => setAiSplitCommitModel(event.target.checked)}
                                                disabled={aiFieldManaged("commitMessageModel")}
                                            />
                                            <span className="settings-window__switch-track"/>
                                        </span>
                                        <span className="settings-window__switch-label">{t("labels.aiSplitCommitModel")}</span>
                                    </label>
                                    <div className="settings-window__section-note">{t("notes.aiSplitCommitModel")}</div>
                                </div>

                                {aiSplitCommitModel && (
                                    <div className="settings-window__row">
                                        <label className="settings-window__label" htmlFor="settings-ai-commit-model">{t("labels.aiCommitMessageModel")}</label>
                                        <input
                                            id="settings-ai-commit-model"
                                            className="settings-window__input"
                                            type="text"
                                            value={aiCommitMessageModel}
                                            onChange={event => setAiCommitMessageModel(event.target.value)}
                                            readOnly={aiFieldManaged("commitMessageModel")}
                                            placeholder={t("placeholders.aiCommitMessageModel")}
                                            spellCheck={false}
                                            autoCapitalize="off"
                                            autoCorrect="off"
                                        />
                                        <div className="settings-window__section-note">{t("notes.aiCommitMessageModel")}</div>
                                    </div>
                                )}

                            </>
                        )}
                    </section>

                    {aiProvider === "OpenRouter" && (
                        <section className="settings-window__section">
                            <div className="settings-window__section-title">{t("labels.aiGroupOpenRouter")}</div>
                            <div className="settings-window__row">
                                <label className="settings-window__label" htmlFor="settings-ai-openrouter-privacy">{t("labels.aiOpenRouterPrivacy")}</label>
                                <select id="settings-ai-openrouter-privacy" className="settings-window__select" value={aiOpenRouter.privacy} onChange={event => setAiOpenRouter(current => ({...current, privacy: event.target.value as OpenRouterSettings["privacy"]}))}>
                                    <option value="NoDataCollection">{t("options.aiOpenRouterNoCollection")}</option>
                                    <option value="StrictZdr">{t("options.aiOpenRouterStrictZdr")}</option>
                                    <option value="AccountDefault">{t("options.aiOpenRouterAccountDefault")}</option>
                                </select>
                            </div>
                            <div className="settings-window__row">
                                <label className="settings-window__switch-row">
                                    <span className="settings-window__switch">
                                        <input type="checkbox" checked={aiOpenRouter.allowFallbacks} onChange={event => setAiOpenRouter(current => ({...current, allowFallbacks: event.target.checked}))}/>
                                        <span className="settings-window__switch-track"/>
                                    </span>
                                    <span className="settings-window__switch-label">{t("labels.aiOpenRouterFallbacks")}</span>
                                </label>
                                <label className="settings-window__switch-row">
                                    <span className="settings-window__switch">
                                        <input type="checkbox" checked={aiOpenRouter.requireParameters} onChange={event => setAiOpenRouter(current => ({...current, requireParameters: event.target.checked}))}/>
                                        <span className="settings-window__switch-track"/>
                                    </span>
                                    <span className="settings-window__switch-label">{t("labels.aiOpenRouterRequireParameters")}</span>
                                </label>
                                <label className="settings-window__switch-row">
                                    <span className="settings-window__switch">
                                        <input type="checkbox" checked={aiOpenRouter.diagnostics} onChange={event => setAiOpenRouter(current => ({...current, diagnostics: event.target.checked}))}/>
                                        <span className="settings-window__switch-track"/>
                                    </span>
                                    <span className="settings-window__switch-label">{t("labels.aiOpenRouterDiagnostics")}</span>
                                </label>
                            </div>
                            <div className="settings-window__row">
                                <label className="settings-window__label" htmlFor="settings-ai-openrouter-routing">{t("labels.aiOpenRouterRouting")}</label>
                                <select id="settings-ai-openrouter-routing" className="settings-window__select" value={aiOpenRouter.routingStrategy} onChange={event => setAiOpenRouter(current => ({...current, routingStrategy: event.target.value as OpenRouterSettings["routingStrategy"]}))}>
                                    <option value="Default">{t("options.aiOpenRouterRoutingDefault")}</option>
                                    <option value="Price">{t("options.aiOpenRouterRoutingPrice")}</option>
                                    <option value="Latency">{t("options.aiOpenRouterRoutingLatency")}</option>
                                    <option value="Throughput">{t("options.aiOpenRouterRoutingThroughput")}</option>
                                </select>
                            </div>
                            <div className="settings-window__row">
                                <label className="settings-window__label" htmlFor="settings-ai-openrouter-prompt-price">{t("labels.aiOpenRouterMaxPromptPrice")}</label>
                                <input id="settings-ai-openrouter-prompt-price" className="settings-window__input" inputMode="decimal" value={aiOpenRouter.maxPromptPrice} onChange={event => setAiOpenRouter(current => ({...current, maxPromptPrice: event.target.value}))}/>
                                <label className="settings-window__label" htmlFor="settings-ai-openrouter-completion-price">{t("labels.aiOpenRouterMaxCompletionPrice")}</label>
                                <input id="settings-ai-openrouter-completion-price" className="settings-window__input" inputMode="decimal" value={aiOpenRouter.maxCompletionPrice} onChange={event => setAiOpenRouter(current => ({...current, maxCompletionPrice: event.target.value}))}/>
                                <div className="settings-window__section-note">{t("notes.aiOpenRouterPriceUnits")}</div>
                            </div>
                            <div className="settings-window__row">
                                <label className="settings-window__label" htmlFor="settings-ai-openrouter-preferred">{t("labels.aiOpenRouterPreferredProviders")}</label>
                                <input id="settings-ai-openrouter-preferred" className="settings-window__input" value={aiOpenRouter.preferredProviders.join(", ")} onChange={event => setAiOpenRouter(current => ({...current, preferredProviders: event.target.value.split(",").map(value => value.trim()).filter(Boolean)}))}/>
                                <label className="settings-window__label" htmlFor="settings-ai-openrouter-allowed">{t("labels.aiOpenRouterAllowedProviders")}</label>
                                <input id="settings-ai-openrouter-allowed" className="settings-window__input" value={aiOpenRouter.allowedProviders.join(", ")} onChange={event => setAiOpenRouter(current => ({...current, allowedProviders: event.target.value.split(",").map(value => value.trim()).filter(Boolean)}))}/>
                                <label className="settings-window__label" htmlFor="settings-ai-openrouter-ignored">{t("labels.aiOpenRouterIgnoredProviders")}</label>
                                <input id="settings-ai-openrouter-ignored" className="settings-window__input" value={aiOpenRouter.ignoredProviders.join(", ")} onChange={event => setAiOpenRouter(current => ({...current, ignoredProviders: event.target.value.split(",").map(value => value.trim()).filter(Boolean)}))}/>
                            </div>
                            <div className="settings-window__row">
                                <label className="settings-window__label" htmlFor="settings-ai-openrouter-latency">{t("labels.aiOpenRouterLatency")}</label>
                                <input id="settings-ai-openrouter-latency" className="settings-window__input" inputMode="decimal" value={aiOpenRouter.preferredMaxLatency} onChange={event => setAiOpenRouter(current => ({...current, preferredMaxLatency: event.target.value}))}/>
                                <label className="settings-window__label" htmlFor="settings-ai-openrouter-throughput">{t("labels.aiOpenRouterThroughput")}</label>
                                <input id="settings-ai-openrouter-throughput" className="settings-window__input" inputMode="decimal" value={aiOpenRouter.preferredMinThroughput} onChange={event => setAiOpenRouter(current => ({...current, preferredMinThroughput: event.target.value}))}/>
                            </div>
                        </section>
                    )}

                    {aiProvider === "AzureOpenAi" && (
                        <section className="settings-window__section">
                            <div className="settings-window__section-title">{t("labels.aiGroupAzure")}</div>
                            <div className="settings-window__row">
                                <label className="settings-window__label" htmlFor="settings-ai-azure-deployment">{t("labels.aiAzureDeployment")}</label>
                                <input id="settings-ai-azure-deployment" className="settings-window__input" value={aiAzureDeployment} onChange={event => setAiAzureDeployment(event.target.value)} readOnly={aiFieldManaged("azureDeployment")}/>
                                <label className="settings-window__label" htmlFor="settings-ai-azure-version">{t("labels.aiAzureApiVersion")}</label>
                                <input id="settings-ai-azure-version" className="settings-window__input" value={aiAzureApiVersion} onChange={event => setAiAzureApiVersion(event.target.value)} readOnly={aiFieldManaged("azureApiVersion")}/>
                            </div>
                        </section>
                    )}

                    {aiProvider === "OpenAiCompatible" && (
                        <section className="settings-window__section">
                            <div className="settings-window__section-title">{t("labels.aiGroupCompatible")}</div>
                            <div className="settings-window__row">
                                <label className="settings-window__label" htmlFor="settings-ai-api-style">{t("labels.aiApiStyle")}</label>
                                <select id="settings-ai-api-style" className="settings-window__select" value={aiApiStyle} onChange={event => setAiApiStyle(event.target.value as AiApiStyle)}>
                                    <option value="ChatCompletions">{t("options.aiApiStyleChat")}</option>
                                    <option value="Responses">{t("options.aiApiStyleResponses")}</option>
                                </select>
                                <label className="settings-window__label" htmlFor="settings-ai-request-path">{t("labels.aiRequestPath")}</label>
                                <input id="settings-ai-request-path" className="settings-window__input" value={aiRequestPath} onChange={event => setAiRequestPath(event.target.value)} placeholder="/chat/completions"/>
                                <label className="settings-window__label" htmlFor="settings-ai-models-path">{t("labels.aiModelsPath")}</label>
                                <input id="settings-ai-models-path" className="settings-window__input" value={aiModelsPath} onChange={event => setAiModelsPath(event.target.value)} placeholder="/models"/>
                                <label className="settings-window__label" htmlFor="settings-ai-auth-mode">{t("labels.aiAuthMode")}</label>
                                <select id="settings-ai-auth-mode" className="settings-window__select" value={aiAuthMode} onChange={event => setAiAuthMode(event.target.value as AiAuthMode)}>
                                    <option value="Bearer">{t("options.aiAuthBearer")}</option>
                                    <option value="Header">{t("options.aiAuthHeader")}</option>
                                    <option value="None">{t("options.aiAuthNone")}</option>
                                </select>
                                {aiAuthMode === "Header" && (
                                    <>
                                        <label className="settings-window__label" htmlFor="settings-ai-auth-header">{t("labels.aiAuthHeader")}</label>
                                        <input id="settings-ai-auth-header" className="settings-window__input" value={aiAuthHeader} onChange={event => setAiAuthHeader(event.target.value)}/>
                                    </>
                                )}
                                <label className="settings-window__label" htmlFor="settings-ai-max-tokens-field">{t("labels.aiMaxTokensField")}</label>
                                <input id="settings-ai-max-tokens-field" className="settings-window__input" value={aiMaxTokensField} onChange={event => setAiMaxTokensField(event.target.value)} placeholder="max_tokens"/>
                            </div>
                        </section>
                    )}

                    {aiProvider !== "Disabled" && (
                        <section className="settings-window__section">
                            <div className="settings-window__section-title">{t("labels.aiGroupAdvanced")}</div>
                            <div className="settings-window__row">
                                <label className="settings-window__label" htmlFor="settings-ai-reasoning">{t("labels.aiReasoning")}</label>
                                <select
                                    id="settings-ai-reasoning"
                                    className="settings-window__select"
                                    value={aiReasoningPreference}
                                    onChange={event => setAiReasoningPreference(event.target.value as AiReasoningPreference)}
                                >
                                    <option value="Automatic">{t("options.aiReasoningAutomatic")}</option>
                                    <option value="Off">{t("options.aiReasoningOff")}</option>
                                    <option value="ProviderDefault">{t("options.aiReasoningProviderDefault")}</option>
                                    <option value="Low" disabled={aiReasoningUnavailable("Low")}>{t("options.aiReasoningLow")}</option>
                                    <option value="Medium" disabled={aiReasoningUnavailable("Medium")}>{t("options.aiReasoningMedium")}</option>
                                    <option value="High" disabled={aiReasoningUnavailable("High")}>{t("options.aiReasoningHigh")}</option>
                                </select>
                                <div className="settings-window__section-note">{t("notes.aiReasoning")}</div>
                                {currentAiCapability.status === "unsupported" && (
                                    <div className="settings-window__warning">{t("notes.aiReasoningUnsupported")}</div>
                                )}
                                {currentAiCapability.status === "accepted" && (
                                    <div className="settings-window__section-note">{t("notes.aiReasoningAccepted")}</div>
                                )}
                                {currentAiCapability.status === "supported" && (
                                    <div className="settings-window__section-note">
                                        {t("notes.aiReasoningSupported", {
                                            levels: currentAiCapability.levels
                                                .map(level => t(`options.aiReasoning${level}`))
                                                .join(", "),
                                        })}
                                    </div>
                                )}
                            </div>

                            <div className="settings-window__row">
                                <label className="settings-window__label">{t("labels.aiConnection")}</label>
                                <button
                                    type="button"
                                    className="settings-window__btn settings-window__btn--secondary settings-window__btn--full-width"
                                    onClick={handleTestAiConnection}
                                    disabled={testingAi || !aiEndpoint.trim() || !aiModel.trim() || (!aiKeyOptional && !aiCredentialValue && !aiHasStoredCredential && !aiHasChatGptSession)}
                                >
                                    {testingAi ? t("actions.testingAi") : t("actions.testAi")}
                                </button>
                            </div>

                            <div className="settings-window__row">
                                <label className="settings-window__label" htmlFor="settings-ai-commit-prompt">
                                    {t("labels.aiCommitMessagePrompt")}
                                </label>
                                <textarea
                                    id="settings-ai-commit-prompt"
                                    className="settings-window__input settings-window__textarea"
                                    rows={5}
                                    value={aiCommitMessagePrompt}
                                    onChange={event => setAiCommitMessagePrompt(event.target.value)}
                                    disabled={aiFieldManaged("commitMessagePrompt")}
                                />
                                <div className="settings-window__section-note">{t("notes.aiCommitMessagePrompt")}</div>
                            </div>

                            <div className="settings-window__row">
                                <label className="settings-window__label" htmlFor="settings-ai-conflict-prompt">
                                    {t("labels.aiConflictResolutionPrompt")}
                                </label>
                                <textarea
                                    id="settings-ai-conflict-prompt"
                                    className="settings-window__input settings-window__textarea"
                                    rows={5}
                                    value={aiConflictResolutionPrompt}
                                    onChange={event => setAiConflictResolutionPrompt(event.target.value)}
                                    disabled={aiFieldManaged("conflictResolutionPrompt")}
                                />
                                <div className="settings-window__section-note">{t("notes.aiConflictResolutionPrompt")}</div>
                            </div>
                        </section>
                    )}

                    {aiProvider !== "Disabled" && (
                        <section className="settings-window__section">
                            <div className="settings-window__section-title">{t("labels.aiGroupContextLimits")}</div>
                            <div className="settings-window__row">
                                <label className="settings-window__label" htmlFor="settings-ai-commit-context-limit">
                                    {t("labels.aiCommitContextLimit")}
                                </label>
                                <input
                                    id="settings-ai-commit-context-limit"
                                    className="settings-window__input"
                                    type="number"
                                    min={MIN_AI_CONTEXT_LIMIT_KIB}
                                    max={MAX_AI_CONTEXT_LIMIT_KIB}
                                    step={8}
                                    value={aiCommitContextLimitKib}
                                    disabled={aiFieldManaged("commitContextLimitKib")}
                                    onChange={event => setAiCommitContextLimitKib(event.target.value.replace(/\D/g, ""))}
                                    onBlur={() => setAiCommitContextLimitKib(String(normaliseAiContextLimit(
                                        aiCommitContextLimitKib,
                                        DEFAULT_AI_COMMIT_CONTEXT_LIMIT_KIB,
                                    )))}
                                />
                                <div className="settings-window__section-note">
                                    {t("notes.aiContextLimit")} {t("notes.aiCommitContextLimit")}
                                </div>
                                {Number(aiCommitContextLimitKib) > AI_CONTEXT_LIMIT_WARNING_KIB && (
                                    <div className="settings-window__warning">{t("notes.aiContextLimitWarning")}</div>
                                )}
                            </div>

                            <div className="settings-window__row">
                                <label className="settings-window__label" htmlFor="settings-ai-conflict-context-limit">
                                    {t("labels.aiConflictContextLimit")}
                                </label>
                                <input
                                    id="settings-ai-conflict-context-limit"
                                    className="settings-window__input"
                                    type="number"
                                    min={MIN_AI_CONTEXT_LIMIT_KIB}
                                    max={MAX_AI_CONTEXT_LIMIT_KIB}
                                    step={8}
                                    value={aiConflictContextLimitKib}
                                    disabled={aiFieldManaged("conflictContextLimitKib")}
                                    onChange={event => setAiConflictContextLimitKib(event.target.value.replace(/\D/g, ""))}
                                    onBlur={() => setAiConflictContextLimitKib(String(normaliseAiContextLimit(
                                        aiConflictContextLimitKib,
                                        DEFAULT_AI_CONFLICT_CONTEXT_LIMIT_KIB,
                                    )))}
                                />
                                <div className="settings-window__section-note">{t("notes.aiContextLimit")}</div>
                                {Number(aiConflictContextLimitKib) > AI_CONTEXT_LIMIT_WARNING_KIB && (
                                    <div className="settings-window__warning">{t("notes.aiContextLimitWarning")}</div>
                                )}
                            </div>

                            {aiProvider === "ChatGpt" ? <div className="settings-window__section-note">{t("notes.aiChatGptOutputLimit")}</div> : <>
                            <div className="settings-window__row">
                                <label className="settings-window__label" htmlFor="settings-ai-commit-max-tokens">
                                    {t("labels.aiCommitMessageMaxTokens")}
                                </label>
                                <input
                                    id="settings-ai-commit-max-tokens"
                                    className="settings-window__input"
                                    type="number"
                                    min={MIN_AI_OUTPUT_TOKENS}
                                    max={MAX_AI_OUTPUT_TOKENS}
                                    step={1}
                                    value={aiCommitMessageMaxTokens}
                                    disabled={aiFieldManaged("commitMessageMaxTokens")}
                                    onChange={event => setAiCommitMessageMaxTokens(event.target.value.replace(/\D/g, ""))}
                                    onBlur={() => setAiCommitMessageMaxTokens(String(normaliseAiOutputTokens(
                                        aiCommitMessageMaxTokens,
                                        DEFAULT_AI_COMMIT_MESSAGE_MAX_TOKENS,
                                    )))}
                                />
                                <div className="settings-window__section-note">{t("notes.aiOutputTokens")}</div>
                            </div>

                            <div className="settings-window__row">
                                <label className="settings-window__label" htmlFor="settings-ai-conflict-max-tokens">
                                    {t("labels.aiConflictResolutionMaxTokens")}
                                </label>
                                <input
                                    id="settings-ai-conflict-max-tokens"
                                    className="settings-window__input"
                                    type="number"
                                    min={MIN_AI_OUTPUT_TOKENS}
                                    max={MAX_AI_OUTPUT_TOKENS}
                                    step={1}
                                    value={aiConflictResolutionMaxTokens}
                                    disabled={aiFieldManaged("conflictResolutionMaxTokens")}
                                    onChange={event => setAiConflictResolutionMaxTokens(event.target.value.replace(/\D/g, ""))}
                                    onBlur={() => setAiConflictResolutionMaxTokens(String(normaliseAiOutputTokens(
                                        aiConflictResolutionMaxTokens,
                                        DEFAULT_AI_CONFLICT_RESOLUTION_MAX_TOKENS,
                                    )))}
                                />
                                <div className="settings-window__section-note">{t("notes.aiOutputTokens")}</div>
                            </div>
                            </>}
                        </section>
                    )}

                    <section className="settings-window__section">
                        <div className="settings-window__section-title">{t("labels.aiGroupPrivacy")}</div>
                        <div className="settings-window__note">{t("notes.aiPrivacy")}</div>
                        <label className="settings-window__switch-row">
                            <span className="settings-window__switch">
                                <input id="settings-ai-include-history" type="checkbox" checked={aiIncludeCommitHistory} onChange={event => setAiIncludeCommitHistory(event.target.checked)} disabled={aiFieldManaged("includeCommitHistory")}/>
                                <span className="settings-window__switch-track"/>
                            </span>
                            <span className="settings-window__switch-label">{t("labels.aiIncludeCommitHistory")}</span>
                        </label>
                        <div className="settings-window__row">
                            <label className="settings-window__label" htmlFor="settings-ai-global-exclusions">{t("labels.aiGlobalExclusions")}</label>
                            <textarea id="settings-ai-global-exclusions" className="settings-window__input settings-window__textarea" rows={4} value={aiGlobalExclusions} onChange={event => setAiGlobalExclusions(event.target.value)} placeholder={t("placeholders.aiGlobalExclusions")}/>
                            <div className="settings-window__section-note">{t("notes.aiGlobalExclusions")}</div>
                        </div>
                    </section>

                    <section className="settings-window__section">
                        <div className="settings-window__section-title">{t("labels.aiGroupUsage")}</div>
                        {aiUsageHistory.length === 0 ? (
                            <div className="settings-window__note">{t("notes.aiUsageEmpty")}</div>
                        ) : (
                            <div className="settings-window__usage-history">
                                {aiUsageHistory.slice().reverse().map((record, index) => (
                                    <div className="settings-window__usage-record" key={`${record.timestamp}-${record.requestId ?? index}`}>
                                        <strong>{record.task} · {record.provider} · {record.model}</strong>
                                        <span>{new Date(record.timestamp * 1000).toLocaleString()} · {record.durationMs} ms · {record.status}</span>
                                        <span>{t("notes.aiUsageTokens", {
                                            input: record.inputTokens ?? 0,
                                            output: record.outputTokens ?? 0,
                                            cost: record.cost == null ? t("notes.aiUsageCostUnavailable") : `$${record.cost.toFixed(6)}`,
                                        })}</span>
                                        {(record.routedProvider || record.routedModel || record.requestId) && (
                                            <span>{t("notes.aiUsageRoute", {
                                                provider: record.routedProvider ?? record.provider,
                                                model: record.routedModel ?? record.model,
                                                requestId: record.requestId ?? t("notes.aiModelUnknown"),
                                            })}</span>
                                        )}
                                        <AiManageUsageButton destination={getAiUsageDestination(record.provider)} className="settings-window__btn settings-window__btn--secondary"/>
                                    </div>
                                ))}
                            </div>
                        )}
                        <div className="settings-window__inline-controls">
                            <button type="button" className="settings-window__btn settings-window__btn--secondary" onClick={handleCopyAiDiagnostics} disabled={!aiConfiguration}>
                                {t("actions.copyAiDiagnostics")}
                            </button>
                            <button type="button" className="settings-window__btn settings-window__btn--secondary" onClick={handleClearAiUsageHistory} disabled={aiUsageHistory.length === 0}>
                                {t("actions.clearAiUsageHistory")}
                            </button>
                        </div>
                    </section>
                </div>
                )}

                {loadState.status === "loaded" && tab === "git" && (
                <div className="settings-window__column">
                    <section className="settings-window__section">
                        <div className="settings-window__section-title">{t("labels.gitGroupRuntime")}</div>

                        <div className="settings-window__section-note">
                            {t("notes.gitOptions")}
                        </div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">{t("labels.gitBackendMode")}</label>
                            <select
                                className="settings-window__select"
                                value={backendMode}
                                onChange={e => setBackendMode(e.target.value as BackendMode)}
                            >
                                <option value="Default">{t("options.backendDefault")}</option>
                                <option value="GitCliOnly">{t("options.backendGitCli")}</option>
                            </select>
                        </div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">{t("labels.gitExecutable")}</label>
                            <div className="settings-window__inline-controls" style={{gap: "6px", flexWrap: "nowrap"}}>
                                <input
                                    className="settings-window__input"
                                    type="text"
                                    value={gitExecutablePath}
                                    onChange={e => {
                                        setGitExecutablePath(e.target.value);
                                        setGitExecutableEdited(true);
                                    }}
                                    placeholder={t("placeholders.gitExecutable")}
                                    spellCheck={false}
                                    autoCapitalize="off"
                                    autoCorrect="off"
                                />
                                <button
                                    className="settings-window__btn settings-window__btn--secondary settings-window__icon-btn"
                                    title={t("actions.browse")}
                                    aria-label={t("actions.browse")}
                                    onClick={handleBrowseGitExecutable}>
                                    <FileIcon/>
                                </button>
                                <button
                                    className="settings-window__btn settings-window__btn--secondary settings-window__icon-btn"
                                    title={t("actions.resetGitExecutable")}
                                    aria-label={t("actions.resetGitExecutable")}
                                    onClick={handleResetGitExecutable}>
                                    <CloseIcon/>
                                </button>
                            </div>
                            <div className="settings-window__section-note">
                                {t("notes.gitExecutable")}
                                {gitVersion && <><br/>{t("labels.gitVersion")}<code>{gitVersion}</code></>}
                            </div>
                        </div>
                    </section>

                    <section className="settings-window__section">
                        <div className="settings-window__section-title">{t("labels.gitGroupGitmunBehaviour")}</div>

                        <div className="settings-window__row">
                            <label className="settings-window__label" htmlFor="settings-auto-fetch">{t("labels.autoFetch")}</label>
                            <select
                                id="settings-auto-fetch"
                                className="settings-window__select"
                                value={autoFetchIntervalMinutes}
                                onChange={e => setAutoFetchIntervalMinutes(Number(e.target.value))}
                            >
                                <option value={0}>{t("options.autoFetchOff")}</option>
                                <option value={5}>{t("options.autoFetchMinutes", {count: 5})}</option>
                                <option value={10}>{t("options.autoFetchMinutes", {count: 10})}</option>
                                <option value={30}>{t("options.autoFetchMinutes", {count: 30})}</option>
                                <option value={60}>{t("options.autoFetchMinutes", {count: 60})}</option>
                            </select>
                            <div className="settings-window__section-note">{t("notes.autoFetch")}</div>
                        </div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">{t("labels.pushBehaviour")}</label>
                            <label className="settings-window__switch-row">
                  <span className="settings-window__switch">
                    <input
                        type="checkbox"
                        checked={pushFollowTags}
                        onChange={e => setPushFollowTags(e.target.checked)}
                    />
                    <span className="settings-window__switch-track"/>
                  </span>
                                <span className="settings-window__switch-label">{t("switches.followTags")}</span>
                            </label>
                        </div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">{t("labels.commitMessageRecommendedLength")}</label>
                            <input
                                className="settings-window__input"
                                type="number"
                                min={0}
                                step={1}
                                value={commitMessageRecommendedLength}
                                onChange={e => {
                                    if (/^\d*$/.test(e.target.value)) {
                                        setCommitMessageRecommendedLength(e.target.value);
                                    }
                                }}
                                onBlur={() => {
                                    const next = Number.parseInt(commitMessageRecommendedLength, 10);
                                    setCommitMessageRecommendedLength(String(Number.isFinite(next) ? Math.max(0, next) : DEFAULT_COMMIT_MESSAGE_RECOMMENDED_LENGTH));
                                }}
                            />
                            <div className="settings-window__section-note">
                                {t("notes.commitMessageRecommendedLength")}
                            </div>
                        </div>
                    </section>

                    <section className="settings-window__section">
                        <div className="settings-window__section-title">{t("labels.gitGroupCore")}</div>
                        <div className="settings-window__section-note">
                            {t("notes.gitConfiguration")}
                        </div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">
                                <GitConfigLabel configKey="core.editor">{t("labels.gitEditor")}</GitConfigLabel>
                            </label>
                            <input
                                className="settings-window__input"
                                type="text"
                                value={globalCoreEditor}
                                onChange={e => setGlobalCoreEditor(e.target.value)}
                                placeholder={t("placeholders.gitEditor")}
                                spellCheck={false}
                                autoCapitalize="off"
                                autoCorrect="off"
                            />
                        </div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">
                                <GitConfigLabel configKey="core.autocrlf">{t("labels.lineEndings")}</GitConfigLabel>
                            </label>
                            <select
                                className="settings-window__select"
                                value={globalLineEndings}
                                onChange={e => setGlobalLineEndings(e.target.value as LineEndingMode)}
                            >
                                <option value="">{t("options.lineEndingsDefault")}</option>
                                <option value="false">{t("options.lineEndingsFalse")}</option>
                                <option value="input">{t("options.lineEndingsInput")}</option>
                                <option value="true">{t("options.lineEndingsTrue")}</option>
                            </select>
                            <div className="settings-window__section-note">
                                {t("notes.lineEndings")}
                            </div>
                        </div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">
                                <GitConfigLabel configKey="core.fileMode">{t("labels.fileMode")}</GitConfigLabel>
                            </label>
                            <label className="settings-window__switch-row">
                                <span className="settings-window__switch">
                                    <input
                                        type="checkbox"
                                        checked={globalFileMode}
                                        onChange={e => setGlobalFileMode(e.target.checked)}
                                    />
                                    <span className="settings-window__switch-track"/>
                                </span>
                                <span className="settings-window__switch-label">{t("switches.trackFilePermissions")}</span>
                            </label>
                        </div>
                    </section>

                    <section className="settings-window__section">
                        <div className="settings-window__section-title">{t("labels.gitGroupSetup")}</div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">
                                <GitConfigLabel configKey="credential.helper">{t("labels.credentialHelper")}</GitConfigLabel>
                            </label>
                            <input
                                className="settings-window__input"
                                type="text"
                                value={globalCredentialHelper}
                                onChange={e => setGlobalCredentialHelper(e.target.value)}
                                placeholder={t("placeholders.credentialHelper")}
                                spellCheck={false}
                                autoCapitalize="off"
                                autoCorrect="off"
                            />
                            <div className="settings-window__section-note">
                                {t("notes.credentialHelper")}
                            </div>
                        </div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">
                                <GitConfigLabel configKey="init.defaultBranch">{t("labels.defaultBranch")}</GitConfigLabel>
                            </label>
                            <input
                                className="settings-window__input"
                                type="text"
                                value={globalDefaultBranch}
                                onChange={e => setGlobalDefaultBranch(e.target.value)}
                                placeholder={t("placeholders.defaultBranch")}
                            />
                        </div>
                    </section>

                    <section className="settings-window__section">
                        <div className="settings-window__section-title">{t("labels.gitGroupTools")}</div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">
                                <GitConfigLabel configKey="diff.tool / merge.tool">{t("labels.diffTool")}</GitConfigLabel>
                            </label>
                            <select
                                className="settings-window__select"
                                value={externalDiffTool}
                                onChange={e => setExternalDiffTool(e.target.value as ExternalDiffTool)}
                            >
                                {allowedDiffTools.map(tool => (
                                    <option key={tool} value={tool}>{labelDiffTool(tool)}</option>
                                ))}
                            </select>
                            {externalDiffTool === "Other" && (
                                <div className="settings-window__warning">
                                    {t("notes.diffToolNotConfigured")}
                                    {suggestedTools.length > 0 && t("notes.diffToolSuggestion", {tools: suggestedTools.map(labelDiffTool).join(", ")})}
                                </div>
                            )}
                            {(externalDiffTool === "VsCode" || externalDiffTool === "VsCodium") && (
                                <div className="settings-window__note">
                                    {t("notes.vscodeMergeEditor", {tool: labelDiffTool(externalDiffTool)})}
                                </div>
                            )}
                            {isWindows && requiresWindowsDiffToolPath(externalDiffTool) && (
                                <div className="settings-window__row">
                                    <label className="settings-window__label">{t("labels.diffToolExecutable")}</label>
                                    <div className="settings-window__inline-controls"
                                         style={{gap: "6px", flexWrap: "nowrap"}}>
                                        <input
                                            className="settings-window__input"
                                            type="text"
                                            value={externalDiffToolPath}
                                            onChange={e => {
                                                setExternalDiffToolPath(e.target.value);
                                                setExternalDiffToolPathEdited(true);
                                            }}
                                            placeholder={t("placeholders.diffToolPath", {tool: labelDiffTool(externalDiffTool)})}
                                            spellCheck={false}
                                            autoCapitalize="off"
                                            autoCorrect="off"
                                        />
                                        <button
                                            className="settings-window__btn settings-window__btn--secondary settings-window__icon-btn"
                                            onClick={handleBrowseDiffToolPath}>
                                            <FolderIcon/>
                                        </button>
                                    </div>
                                    <div className="settings-window__section-note">
                                        {t("notes.toolPathSearch")}
                                    </div>
                                    {!externalDiffToolPath && (
                                        <div className="settings-window__warning">
                                            {t("notes.toolPathMissing", {tool: labelDiffTool(externalDiffTool)})}
                                        </div>
                                    )}
                                </div>
                            )}
                        </div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">
                                <GitConfigLabel configKey="gpg.program">{t("labels.gpgProgram")}</GitConfigLabel>
                            </label>
                            <div className="settings-window__inline-controls"
                                 style={{gap: "6px", flexWrap: "nowrap"}}>
                                <input
                                    className="settings-window__input"
                                    type="text"
                                    value={globalGpgProgram}
                                    onChange={e => {
                                        setGlobalGpgProgram(e.target.value);
                                        setGlobalGpgProgramEdited(true);
                                    }}
                                    placeholder={t("placeholders.gpgProgram")}
                                    spellCheck={false}
                                    autoCapitalize="off"
                                    autoCorrect="off"
                                />
                                <button
                                    className="settings-window__btn settings-window__btn--secondary settings-window__icon-btn"
                                    onClick={handleBrowseGpgProgram}>
                                    <FileIcon/>
                                </button>
                            </div>
                            <div className="settings-window__section-note">
                                {t("notes.gpgProgram")}
                            </div>
                        </div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">{t("labels.gpgKeyserverVerification")}</label>
                            <label className="settings-window__switch-row">
                                <span className="settings-window__switch">
                                    <input
                                        type="checkbox"
                                        checked={gpgKeyserverVerificationEnabled}
                                        onChange={e => setGpgKeyserverVerificationEnabledState(e.target.checked)}
                                    />
                                    <span className="settings-window__switch-track"/>
                                </span>
                                <span className="settings-window__switch-label">{t("switches.gpgKeyserverVerification")}</span>
                            </label>
                            <div className="settings-window__section-note">
                                {t("notes.gpgKeyserverVerification")}
                            </div>
                        </div>
                    </section>

                    <section className="settings-window__section">
                        <div className="settings-window__section-title">{t("labels.gitGroupSync")}</div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">
                                <GitConfigLabel configKey="pull.rebase">{t("labels.pullRebase")}</GitConfigLabel>
                            </label>
                            <select
                                className="settings-window__select"
                                value={globalPullRebase}
                                onChange={e => setGlobalPullRebase(e.target.value as PullRebaseMode)}
                            >
                                <option value="">{t("options.pullRebaseDefault")}</option>
                                <option value="false">{t("options.pullRebaseFalse")}</option>
                                <option value="true">{t("options.pullRebaseTrue")}</option>
                                <option value="merges">{t("options.pullRebaseMerges")}</option>
                                <option value="interactive">{t("options.pullRebaseInteractive")}</option>
                            </select>
                        </div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">
                                <GitConfigLabel configKey="pull.ff">{t("labels.pullFastForward")}</GitConfigLabel>
                            </label>
                            <select
                                className="settings-window__select"
                                value={globalPullFastForward}
                                onChange={e => setGlobalPullFastForward(e.target.value as PullFastForwardMode)}
                            >
                                <option value="">{t("options.pullFastForwardDefault")}</option>
                                <option value="true">{t("options.pullFastForwardTrue")}</option>
                                <option value="false">{t("options.pullFastForwardFalse")}</option>
                                <option value="only">{t("options.pullFastForwardOnly")}</option>
                            </select>
                        </div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">
                                <GitConfigLabel configKey="pull.autostash">{t("labels.pullAutostash")}</GitConfigLabel>
                            </label>
                            <select
                                className="settings-window__select"
                                value={globalPullAutostash}
                                onChange={e => setGlobalPullAutostash(e.target.value as GitBooleanConfig)}
                            >
                                <option value="">{t("options.booleanDefault")}</option>
                                <option value="true">{t("options.booleanTrue")}</option>
                                <option value="false">{t("options.booleanFalse")}</option>
                            </select>
                        </div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">
                                <GitConfigLabel configKey="fetch.prune">{t("labels.fetchBehaviour")}</GitConfigLabel>
                            </label>
                            <select
                                className="settings-window__select"
                                value={globalFetchPrune}
                                onChange={e => setGlobalFetchPrune(e.target.value as GitBooleanConfig)}
                            >
                                <option value="">{t("options.booleanDefault")}</option>
                                <option value="true">{t("options.booleanTrue")}</option>
                                <option value="false">{t("options.booleanFalse")}</option>
                            </select>
                        </div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">
                                <GitConfigLabel configKey="submodule.recurse">{t("labels.submoduleRecurse")}</GitConfigLabel>
                            </label>
                            <select
                                className="settings-window__select"
                                value={globalSubmoduleRecurse}
                                onChange={e => setGlobalSubmoduleRecurse(e.target.value as GitBooleanConfig)}
                            >
                                <option value="">{t("options.booleanDefault")}</option>
                                <option value="true">{t("options.booleanTrue")}</option>
                                <option value="false">{t("options.booleanFalse")}</option>
                            </select>
                        </div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">
                                <GitConfigLabel configKey="push.default">{t("labels.pushDefault")}</GitConfigLabel>
                            </label>
                            <select
                                className="settings-window__select"
                                value={globalPushDefault}
                                onChange={e => setGlobalPushDefault(e.target.value as PushDefaultMode)}
                            >
                                <option value="">{t("options.pushDefaultDefault")}</option>
                                <option value="simple">{t("options.pushDefaultSimple")}</option>
                                <option value="current">{t("options.pushDefaultCurrent")}</option>
                                <option value="upstream">{t("options.pushDefaultUpstream")}</option>
                                <option value="nothing">{t("options.pushDefaultNothing")}</option>
                                <option value="matching">{t("options.pushDefaultMatching")}</option>
                            </select>
                        </div>

                        <div className="settings-window__row">
                            <label className="settings-window__label">
                                <GitConfigLabel configKey="push.autoSetupRemote">{t("labels.pushUpstream")}</GitConfigLabel>
                            </label>
                            <select
                                className="settings-window__select"
                                value={globalPushAutoSetupRemote}
                                onChange={e => setGlobalPushAutoSetupRemote(e.target.value as GitBooleanConfig)}
                            >
                                <option value="">{t("options.booleanDefault")}</option>
                                <option value="true">{t("options.booleanTrue")}</option>
                                <option value="false">{t("options.booleanFalse")}</option>
                            </select>
                        </div>
                    </section>
                </div>
                )}

            </div>

            <div className="settings-window__footer">
                <div className="settings-window__actions">
                    <button className="settings-window__btn settings-window__btn--primary" onClick={handleSave}
                            disabled={saving || loadState.status !== "loaded"}>
                        {saving ? t("actions.saving") : t("actions.save")}
                    </button>
                    <button className="settings-window__btn settings-window__btn--secondary" onClick={handleClose}>
                        {t("actions.close")}
                    </button>
                </div>
                <span className="settings-window__status">{status}</span>
            </div>
        </div>
    );
}
