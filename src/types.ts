export type BackendMode = "Default" | "GitCliOnly";
export type ThemeMode = "System" | "Light" | "Dark";
export type ExternalDiffTool = "Other" | "Meld" | "Kompare" | "WinMerge" | "VsCode" | "VsCodium";
export type AvatarProviderMode = "Off" | "Libravatar";
export type CommitDateMode = "AuthorDate" | "CommitterDate";
export type CommitLogScope = "currentCheckout" | "allRefs";
export type CommitPrimaryAction = "commit" | "commitAndPush";
export type StagingOperationKind = "stage" | "stageAll" | "unstage" | "unstageAll" | "revert";
export type LongRunningOperationKind = StagingOperationKind | CommitPrimaryAction | "submodule" | "conflict";

export type StagingOperation = {
    kind: StagingOperationKind;
    count?: number;
};

export type LongRunningOperation = {
    id: number;
    kind: LongRunningOperationKind;
    count?: number;
    startedAt: number;
};

export type OperationFeedbackContent = {
    kind: LongRunningOperationKind;
    title: string;
    message: string;
};
export type LinuxGraphicsMode = "Auto" | "Safe" | "Native";
export type LinuxTerminalId = string;
export type LinuxTerminalOption = {
    id: LinuxTerminalId;
    label: string;
};
export type RepoOpenBehaviour = "Ask" | "ExistingWindow" | "NewWindow";
export type RowStriping = "Off" | "Subtle" | "Strong";
export type UiTextScale = 0.9 | 1 | 1.1 | 1.2 | 1.3;
export type AppUpdateChannel = "SelfManaged" | "MicrosoftStore" | "SystemManaged";
export type ExportPatchScope = "staged" | "unstaged" | "all" | "selected";

export type GitErrorCategory =
    | "auth"
    | "network"
    | "non-fast-forward"
    | "no-upstream"
    | "upstream-missing"
    | "conflict-in-progress"
    | "index-lock"
    | "repo-state"
    | "unmerged-branch-delete"
    | "invalid-input"
    | "tool-unavailable"
    | "permission"
    | "other";

export type GitBackendSource = "git-cli" | "gix";

export type InterpretedGitError = {
    category: GitErrorCategory;
    summary: string;
    suggestedActions: string[];
    confidence: number;
    backend: GitBackendSource;
    rawMessage: string;
    operation?: string | null;
};

export type Settings = {
    backendMode: BackendMode;
    showResultLog: boolean;
    themeMode: ThemeMode;
    uiTextScale: UiTextScale;
    wrapDiffLines: boolean;
    rowStriping: RowStriping;
    enableLocalCopy: boolean;
    persistentErrorToasts: boolean;
    errorToastClearDelayMs: number;
    leftPaneWidth: number;
    rightPaneWidth: number;
    confirmRevert: boolean;
    avatarProvider: AvatarProviderMode;
    tryPlatformFirst: boolean;
    defaultCloneDir: string;
    commitDateMode: CommitDateMode;
    commitPrimaryAction: CommitPrimaryAction;
    commitMessageRecommendedLength: number;
    pushFollowTags: boolean;
    autoFetchIntervalMinutes?: number;
    autoCheckForUpdatesOnLaunch: boolean;
    autoInstallUpdates: boolean;
    updateEndpoint: string;
    linuxGraphicsMode: LinuxGraphicsMode;
    linuxTerminalEmulator: LinuxTerminalId;
    linuxTerminalCustomCommand: string;
    repoOpenBehaviour: RepoOpenBehaviour;
    gitExecutablePath: string;
    gpgKeyserverVerificationEnabled: boolean;
    extensions: {ai: AiExtensionSettings};
};

export type ThemeBundle = {
    light: ThemeDefinition;
    dark: ThemeDefinition;
};

export type ThemeDefinition = {
    name: string;
    mode: "light" | "dark";
    font: {
        uiFamily: string;
        monoFamily: string;
        regularWeight: string;
        mediumWeight: string;
        semiboldWeight: string;
        boldWeight: string;
    };
    background: {
        base: string;
        surface: string;
        elevated: string;
        hover: string;
        subtle: string;
        rowAlternate: string;
        rowAlternateStrong: string;
    };
    border: {
        default: string;
        subtle: string;
    };
    text: {
        primary: string;
        secondaryStrong: string;
        secondary: string;
        muted: string;
        onAccent: string;
    };
    accent: {
        default: string;
        hover: string;
        dim: string;
        selectionBg: string;
        selectionBorder: string;
        focusRing: string;
    };
    semantic: {
        green: string;
        greenDim: string;
        red: string;
        redDim: string;
        yellow: string;
    };
    diff: {
        addBg: string;
        addText: string;
        addBorder: string;
        delBg: string;
        delText: string;
        delBorder: string;
    };
    shadow: {
        popover: string;
        dialog: string;
    };
};

export type AvailableUpdate = {
    currentVersion: string;
    version: string;
    date: number | null;
    body: string | null;
};

export type MicrosoftStoreUpdate = {
    currentVersion: string;
    packageCount: number;
    mandatory: boolean;
};

export type AppAvailableUpdate =
    | (AvailableUpdate & { source: "selfManaged" })
    | (MicrosoftStoreUpdate & { source: "microsoftStore" });

export type UpdateDownloadEvent =
    | {
        event: "Started";
        data: {
            contentLength: number | null;
        };
    }
    | {
        event: "Progress";
        data: {
            chunkLength: number;
        };
    }
    | {
        event: "Finished";
    };

export type OperationResult = {
    message: string;
    output?: string | null;
    repoPath?: string | null;
    backendUsed: "gix" | "git-cli" | "gix+cli-fallback";
    interpretedError?: InterpretedGitError | null;
};

export type RepoOpenLocationKind = "fileExplorer" | "terminal" | "gitBash";

export type RepoOpenLocation = {
    kind: RepoOpenLocationKind;
    label: string;
    fallbackLabel: string;
    iconDataUrl?: string | null;
};

export type RepoRequest = {
    repoPath: string;
};

export type ImportPatchRequest = RepoRequest & {
    patchPath: string;
    threeWay?: boolean;
};

export type ExportPatchFileSelection = {
    path: string;
    staged: boolean;
};

export type ExportPatchRequest = RepoRequest & {
    patchPath: string;
    scope: ExportPatchScope;
    files?: ExportPatchFileSelection[];
};

export type ExportCommitPatchRequest = RepoRequest & {
    patchPath: string;
    commitHashes: string[];
};

export type CommitRequest = RepoRequest & {
    message: string;
    amend?: boolean;
    skipHooks?: boolean;
};

export type CommitProgressEvent =
    | { event: "output"; stream: "stdout" | "stderr"; text: string; truncated: boolean }
    | { event: "hookStarted"; hookName: string }
    | { event: "hookFinished"; hookName: string; exitStatus: number | null };

export type GitHookProgressEvent = CommitProgressEvent;

export type GitHookFailure = {
    hookName: string;
    exitStatus: number | null;
    output: string | null;
    outputTruncated: boolean;
    bypassSupported: boolean;
};

export type GitHookAttemptResult<T> =
    | { status: "completed"; result: T; hookWarning: GitHookFailure | null; outputTruncated: boolean }
    | ({ status: "hookRejected" } & GitHookFailure);

export type GitHookOperation = "commit" | "push" | "checkout" | "pull" | "merge" | "rebase";

export type GitHookProgressState = {
    operation: GitHookOperation;
    startedAt: number;
    phase: "running" | "awaitingDecision" | "warning";
    hookName: string | null;
    output: string;
    outputTruncated: boolean;
    expanded: boolean;
};

export type CommitProgressState = {
    startedAt: number;
    phase: "running" | "awaitingDecision";
    hookName: string | null;
    output: string;
    outputTruncated: boolean;
    expanded: boolean;
};

export type CommitHookRejection = {
    hookName: string;
    exitStatus: number | null;
    output: string | null;
    outputTruncated: boolean;
    bypassSupported: boolean;
};

export type CommitAttemptResult =
    | { status: "committed"; result: OperationResult; outputTruncated: boolean }
    | ({ status: "hookRejected" } & CommitHookRejection);

export type CommitMessageRecovery = {
    message: string;
    updatedAt: number;
};

export type CommitHistoryRequest = RepoRequest & {
    limit?: number;
    afterHash?: string;
    offset?: number;
    scope?: CommitLogScope;
    topoOrder?: boolean;
};

export type CommitFilesRequest = RepoRequest & {
    commitHash: string;
};

export type ExternalDiffRequest = RepoRequest & {
    commitHash: string;
    filePath: string;
};

export type StageFilesRequest = RepoRequest & {
    files: string[];
};

export type SubmoduleActionRequest = RepoRequest & {
    path: string;
    recursive?: boolean;
};

export type SubmoduleRemotePreview = {
    path: string;
    remote: string;
    branch: string;
    currentCommit: string | null;
    targetCommit: string;
    indexCommit: string | null;
    parentHeadCommit: string | null;
    alreadyCheckedOut: boolean;
    willDetachHead: boolean;
    recursive: boolean;
    configurationToken: string;
};

export type SubmoduleApplyRequest = SubmoduleActionRequest & {
    currentCommit: string | null;
    targetCommit: string;
    indexCommit: string | null;
    parentHeadCommit: string | null;
    remote: string;
    branch: string;
    configurationToken: string;
};

export type SubmoduleAction = "initialise" | "checkout" | "prepareRemote" | "applyRemote" | "sync" | "fetch" | "pull" | "open" | "stage" | "unstage";
export type SubmoduleOperationState = {
    action: SubmoduleAction;
    phase: "running" | "refreshing" | "success" | "error";
    message?: string;
    error?: string;
    startedAt: number;
};

export type CloneRequest = {
    repoUrl: string;
    destination: string;
    branch?: string | null;
};

export type LocalCopyMode = "completeRepository" | "filesOnly";
export type LocalCopyDestinationMode = "deleteExisting" | "dropOnTop";

export type LocalCopyRequest = {
    source: string;
    destination: string;
    copyMode: LocalCopyMode;
    destinationMode: LocalCopyDestinationMode;
    branch?: string | null;
};

export type LocalCopyWarning = {
    code: string;
    path?: string | null;
    detail?: string | null;
};

export type LocalCopyResult = {
    destinationPath: string;
    backend: "git-cli" | "gix" | "gix+cli-fallback";
    warning?: LocalCopyWarning | null;
};

export type LocalCopyError = {
    code: string;
    path?: string | null;
    detail?: string | null;
};

export type LocalCopyProgress =
    | {kind: "phase"; phase: "preparing" | "scanning" | "cloning" | "copying" | "initialising" | "finalising" | "rollingBack"}
    | {kind: "externalOutput"; line: string};

export type DiffRequest = {
    repoPath: string;
    filePath: string;
    staged: boolean;
};

export type FileRequest = {
    repoPath: string;
    filePath: string;
};

export type HunkStageRequest = {
    repoPath: string;
    filePath: string;
    hunkIndex: number;
};

export type IdentityRequest = {
    repoPath: string;
    scope: IdentityScope;
};

export type FetchRequest = {
    repoPath: string;
    remote?: string | null;
};

export type RemoteReview = {
    remote: string;
    destination: string;
    endpoint: string;
    oid: string;
    branch: string | null;
    source: string | null;
    commits: string;
};

export type PushRequest = {
    review?: RemoteReview;
    repoPath: string;
    branchName?: string;
    remote?: string | null;
    remoteBranch?: string | null;
    setUpstream?: boolean;
    forceWithLease?: boolean;
    pushFollowTags: boolean;
};

export type PullBranchRequest = RepoRequest & {
    branchName: string;
};

export type BranchPullResult = {
    state: "updated" | "up-to-date" | "ahead-only";
    backendUsed: "git-cli";
};

export type BranchRemoteOperation = {
    repoPath: string;
    branchName: string;
    kind: "push" | "pull" | "upstream";
    startedAt: number;
};

export type SetBranchUpstreamRequest = RepoRequest & {
    branchName: string;
    remote: string;
    remoteBranch: string;
};

export type PullState =
    | "up_to_date"
    | "behind_only"
    | "ahead_only"
    | "divergent"
    | "no_upstream"
    | "detached_head"
    | "operation_in_progress";

export type PullRecommendedAction =
    | "none"
    | "ff-only-pull"
    | "push"
    | "rebase"
    | "merge";

export type PullAnalysis = {
    repoPath: string;
    currentBranch: string | null;
    upstreamBranch: string | null;
    ahead: number;
    behind: number;
    hasWorkingTreeChanges: boolean;
    hasStagedChanges: boolean;
    mergeInProgress: boolean;
    rebaseInProgress: boolean;
    cherryPickInProgress: boolean;
    revertInProgress: boolean;
    state: PullState;
    recommendedAction: PullRecommendedAction;
    message: string;
};

export type PullStrategy = "ff-only" | "rebase" | "merge";
export type QuickPullRestore = "restored" | "restored_retained" | "retained" | "restore_failed" | "kept";
export type PullResult = OperationResult & {
    outcome: "integrated" | "conflicts" | "pull_failed";
    restore: QuickPullRestore | null;
    stashOid: string | null;
};
export type QuickPullRecovery = {
    id: string;
    branch: string;
    head: string;
    stashOid: string | null;
    canRestore: boolean;
    interrupted: boolean;
};

export type PushFailureKind =
    | "non-fast-forward"
    | "no-upstream"
    | "upstream-missing"
    | "auth"
    | "network"
    | "other";

export type PushRejectionAnalysis = {
    repoPath: string;
    currentBranch: string | null;
    upstreamBranch: string | null;
    kind: PushFailureKind;
    message: string;
    suggestedNextActions: string[];
};

export type PushResult = {
    message: string;
    output?: string | null;
    repoPath?: string | null;
    backendUsed: "gix" | "git-cli" | "gix+cli-fallback";
    success: boolean;
    rejection?: PushRejectionAnalysis | null;
    interpretedError?: InterpretedGitError | null;
};

export type FileStatusItem = {
    path: string;
    status: string;
    additions: number | null;
    deletions: number | null;
    kind?: "file" | "directory" | "submodule";
};

export type UnversionedItem = {
    path: string;
    kind: "file" | "directory";
};

export type ConflictFileItem = {
    path: string;
    conflictType: string;
};

export type SubmoduleState =
    | "clean"
    | "uninitialised"
    | "missing"
    | "dirty"
    | "outOfSync"
    | "conflict"
    | "syncRequired";

export type SubmoduleStatus = {
    path: string;
    name: string;
    configuredUrl: string | null;
    localUrl: string | null;
    branch: string | null;
    currentBranch: string | null;
    parentHeadCommit: string | null;
    stagedGitlink: boolean;
    unstagedGitlink: boolean;
    upstreamBranch: string | null;
    expectedCommit: string | null;
    checkedOutCommit: string | null;
    initialised: boolean;
    missing: boolean;
    dirty: boolean;
    outOfSync: boolean;
    syncRequired: boolean;
    state: SubmoduleState;
};

export type RepoStatus = {
    changedFiles: FileStatusItem[];
    stagedFiles: FileStatusItem[];
    unversionedFiles: string[];
    unversionedItems?: UnversionedItem[];
    submodules: SubmoduleStatus[];
    currentBranch: string | null;
    detachedHead: boolean;
    shallow: boolean;
    mergeInProgress: boolean;
    mergeHeadBranch: string | null;
    conflictedFiles: ConflictFileItem[];
    mergeMessage: string | null;
    rebaseInProgress: boolean;
    rebaseOnto: string | null;
    cherryPickInProgress: boolean;
    cherryPickHead: string | null;
    revertInProgress: boolean;
    revertHead: string | null;
};

export type MergeRequest = RepoRequest & {
    branchName: string;
    noFf?: boolean;
    ffOnly?: boolean;
    message?: string;
};

export type MergeResult = {
    message: string;
    output?: string | null;
    repoPath?: string | null;
    backendUsed: "gix" | "git-cli" | "gix+cli-fallback";
    interpretedError?: InterpretedGitError | null;
    success: boolean;
    hasConflicts: boolean;
    conflictedFiles: string[];
};

export type RebaseRequest = RepoRequest & {
    onto: string;
};

export type RebaseResult = {
    message: string;
    output?: string | null;
    repoPath?: string | null;
    backendUsed: "gix" | "git-cli" | "gix+cli-fallback";
    interpretedError?: InterpretedGitError | null;
    success: boolean;
    hasConflicts: boolean;
    conflictedFiles: string[];
    rebaseInProgress: boolean;
};

export type CherryPickRequest = RepoRequest & {
    commitHash: string;
};

export type CherryPickResult = {
    message: string;
    output?: string | null;
    repoPath?: string | null;
    backendUsed: "gix" | "git-cli" | "gix+cli-fallback";
    interpretedError?: InterpretedGitError | null;
    success: boolean;
    hasConflicts: boolean;
    conflictedFiles: string[];
};

export type NumstatResult = {
    filePath: string;
    additions: number;
    deletions: number;
};

export type SignatureStatus =
    | "none"
    | "signed"
    | "verified"
    | "unknownTrust"
    | "expiredSignature"
    | "expiredKey"
    | "revokedKey"
    | "unknownKey"
    | "bad";

export type CommitRefKind = "localBranch" | "remoteBranch" | "tag";

export type CommitRefDecoration = {
    name: string;
    kind: CommitRefKind;
};

export type CommitHistoryItem = {
    hash: string;
    shortHash: string;
    author: string;
    authorEmail: string;
    date: string;
    message: string;
    parentHashes: string[];
    refDecorations: CommitRefDecoration[];
    signatureStatus: SignatureStatus;
    keyType: string | null;
};

export type CommitSearchStatus = "scanning" | "paused" | "complete" | "error";

export type CommitSearchError = {
    code: string;
    details?: string;
};

export type CommitSearchRequest = {
    repoPath: string;
    query: string;
    scope: CommitLogScope;
    topoOrder: boolean;
    sessionId: string;
};

export type CommitSearchEvent = {
    sessionId: string;
    commits: CommitHistoryItem[];
    scannedCount: number;
    status: CommitSearchStatus;
    error?: CommitSearchError | null;
};

export type CommitTrailer = {
    key: string;
    value: string;
};

export type CommitDetails = {
    hash: string;
    author: string;
    authorEmail: string;
    authorDate: string;
    committer: string;
    committerEmail: string;
    committerDate: string;
    body: string;
    parentHashes: string[];
    tags: string[];
    trailers: CommitTrailer[];
};

export type CommitVerification = {
    hash: string;
    status: SignatureStatus;
    signer: string | null;
    fingerprint: string | null;
};

export type CommitMarkers = {
    localHead: string | null;
    upstreamHead: string | null;
    upstreamRef: string | null;
};

export type CommitFileItem = {
    path: string;
    status: string;
};

export type DiffLineKind = "Add" | "Remove" | "Context" | "add" | "remove" | "context";

export type DiffLine = {
    kind: DiffLineKind;
    content: string;
    oldLineNo: number | null;
    newLineNo: number | null;
};

export type DiffHunk = {
    header: string;
    lines: DiffLine[];
};

export type LineEndingStyle = "lf" | "crlf" | "mixed" | "unknown";

export type FileDiff = {
    version?: string;
    filePath: string;
    hunks: DiffHunk[];
    isBinary: boolean;
    lineEnding: LineEndingStyle;
    detectedFileType?: string | null;
};

export type UpstreamStatus = "tracked" | "none" | "missing";

export type BranchInfo = {
    name: string;
    isCurrent: boolean;
    isRemote: boolean;
    upstream: string | null;
    upstreamStatus: UpstreamStatus;
    ahead: number;
    behind: number;
};

export type CreateBranchRequest = RepoRequest & {
    branchName: string;
    baseRef?: string;
    checkoutAfterCreation?: boolean;
    trackRemote?: boolean;
    matchTrackingBranch?: boolean;
};

export type DeleteBranchRequest = RepoRequest & {
    branchName: string;
    force?: boolean;
};

export type RenameBranchRequest = RepoRequest & {
    oldName: string;
    newName: string;
};

export type DeleteTagRequest = RepoRequest & {
    tagName: string;
};

export type CreateTagRequest = RepoRequest & {
    tagName: string;
    message?: string | null;
    target?: string | null;
};

export type PushTagRequest = RepoRequest & {
    remote: string;
    tagName: string;
};

export type DeleteRemoteTagRequest = RepoRequest & {
    review: RemoteReview;
    remote: string;
    tagName: string;
};

export type DeleteRemoteBranchRequest = RepoRequest & {
    review: RemoteReview;
    remote: string;
    branch: string;
};

export type AddRemoteRequest = RepoRequest & {
    name: string;
    url: string;
};

export type RemoveRemoteRequest = RepoRequest & {
    name: string;
};

export type RenameRemoteRequest = RepoRequest & {
    oldName: string;
    newName: string;
};

export type SetRemoteUrlRequest = RepoRequest & {
    name: string;
    url: string;
};

export type PruneRemoteRequest = RepoRequest & {
    name: string;
};

export type IdentityScope = "Local" | "Global";

export type GitIdentity = {
    name: string | null;
    email: string | null;
    signingKey: string | null;
    signingFormat: string | null;
    sshKeyPath: string | null;
    commitSigningEnabled: boolean | null;
};

export type IdentityField = keyof GitIdentity;

export type IdentityChanges = Omit<SetIdentityRequest, "repoPath" | "scope">;

export type IdentitySigningContextRequest = {
    repoPath: string;
    scope: IdentityScope;
    signingFormat?: string | null;
    clearSigningFormat?: boolean;
};

export type IdentitySigningContext = {
    format: string;
};

export type GpgSigningKey = {
    fingerprint: string;
    userIds: string[];
    expiresAt: number | null;
    hardwareBacked: boolean;
};

export type SshAllowedSignerStatus = {
    setupNeeded: boolean;
    targetPath?: string | null;
    blockingReason?: string | null;
    allowedSignersConfigured: boolean;
    allowedSignersExists: boolean;
    signingKeyPresent: boolean;
    signingKeyTrusted: boolean;
    resolvedPublicKeyFingerprint?: string | null;
    reason?: "notSsh" | "missingSigningKey" | "missingEmail" | "missingAllowedSignersFile" | "untrustedSigningKey" | "trusted" | "unresolvedSigningKey" | null;
};

export type SetIdentityRequest = {
    repoPath: string;
    scope: IdentityScope;
    name?: string | null;
    email?: string | null;
    signingKey?: string | null;
    signingFormat?: string | null;
    sshKeyPath?: string | null;
    commitSigningEnabled?: boolean;
    clearFields?: IdentityField[];
};

export type TagInfo = {
    name: string;
    hash: string;
    message: string | null;
};

export type RemoteInfo = {
    name: string;
    url: string;
};

export type ContextAction = "openRepo" | "cloneRepo" | "localCopyRepo" | "initialiseRepo" | "update" | "commit" | "push" | "add" | "log";
export type WindowRouting = "newWindow" | "reuseWindow";

export type ShellStartupAction = {
    action: ContextAction;
    path: string;
    paths?: string[];
    routing?: WindowRouting;
    windowOptions?: CloneWindowStartupOptions;
};

export type CloneStartupOptions = {
    repoUrl?: string;
    destination?: string;
    parentDirectory?: string;
    branch?: string;
    startClone?: boolean;
};

export type LocalCopyStartupOptions = {
    source?: string;
    destination?: string;
    copyMode?: LocalCopyMode;
    destinationMode: LocalCopyDestinationMode;
    branch?: string;
    startCopy?: boolean;
};

export type CloneWindowStartupOptions =
    | {operationMode: "clone"; options: CloneStartupOptions}
    | {operationMode: "copy"; options: LocalCopyStartupOptions};

export type RepositorySelectedPayload = {
    repoPath: string;
};

export type StashEntry = {
    oid: string;
    index: number;
    message: string;
    shortHash: string;
};
import type {AiExtensionSettings} from "./features/ai";

export type {
    AiCommitMessageResult,
    AiConfigurationView,
    AiConflictEligibility,
    AiConflictProposalResult,
    AiConflictResolutionResult,
    AiConnectionTestResult,
    AiEffortCapability,
    AiError,
    AiProfile,
    AiProvider,
    AiReasoningPreference,
    AiUsage,
    SaveAiConfigurationRequest,
} from "./features/ai";

export type WorktreeInfo = {
    path: string;
    head: string | null;
    branch: string | null;
    isMain: boolean;
    isActive: boolean;
    isDetached: boolean;
    isBare: boolean;
    isLocked: boolean;
    lockReason: string | null;
    registrationId?: string | null;
    isPrunable: boolean;
    pruneReason: string | null;
    isAvailable: boolean;
};

export type WorktreeList = { commonDir: string; locationBase?: string | null; worktrees: WorktreeInfo[] };

export type CreateWorktreeRequest = {
    repoPath: string;
    destination: string;
    branch: string;
} & ({mode: "existing"} | {mode: "new"; startPoint: string});

export type WorktreeStatus = {
    changedFiles: number;
    staged: number;
    unstaged: number;
    untracked: number;
    conflicts: number;
    operationInProgress: boolean;
    removalBlockers: string[];
};

export type WorktreeRemoval = Pick<WorktreeInfo, "path" | "branch" | "head"> & {
    registration: string;
    ignored: string[];
    ignoredDigest: string;
    linkDigest: string;
    privateCommits: {id: string; subject: string}[];
};
export type WorktreeArchiveCandidate = Pick<WorktreeInfo, "path" | "branch" | "head"> & {
    id: string;
    digest: string;
    blocker?: string | null;
};
export type WorktreeArchive = WorktreeArchiveCandidate & {
    archiveId: string;
    version: number;
    createdAt: number;
    checksum: string;
};
export type WorktreeArchiveOutcome = {path: string; error: string | null};
