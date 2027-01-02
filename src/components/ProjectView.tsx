/**
 * ProjectView - all per-project state and logic.
 *
 * This component is keyed by repoPath in App.tsx. Whenever the active
 * repository changes, React completely unmounts the old instance and mounts a
 * fresh one. That guarantees that no state, hook value, interval, or
 * in-flight async result from a previous project can ever survive into the
 * new one.
 */
import React, { useState, useCallback, useEffect, useRef, useMemo } from "react";
import { ask, open, save } from "@tauri-apps/plugin-dialog";
import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { createRefreshCoalescer } from "../hooks/useRefreshCoalescer";
import {ManageWorktreesDialog} from "./worktrees/ManageWorktreesDialog";
import {WorktreeSwitcher} from "./worktrees/WorktreeSwitcher";
import {CreateWorktreeDialog} from "./worktrees/CreateWorktreeDialog";
import {useGitWorktrees, useWorktreeActions} from "../hooks/useGitWorktrees";
import { Titlebar } from "./Titlebar";
import { Sidebar } from "./sidebar/Sidebar";
import { CentrePanel, type CentreTab } from "./centre/CentrePanel";
import { DiffPanel } from "./diff/DiffPanel";
import { IdentityPanel } from "./identity/IdentityPanel";
import { ConfirmRevertDialog } from "./centre/ConfirmRevertDialog";
import { DivergentPullDialog } from "./centre/DivergentPullDialog";
import { QuickPullDialog, QuickPullRecoveryDialog } from "./centre/QuickPullDialog";
import { PushRejectedDialog } from "./centre/PushRejectedDialog";
import { NoDiffToolWarning } from "./NoDiffToolWarning";
import { MergeDialog, type MergeStrategy } from "./sidebar/MergeDialog";
import { AddRemoteDialog } from "./sidebar/AddRemoteDialog";
import { EditRemoteDialog } from "./sidebar/EditRemoteDialog";
import { CreateTagDialog } from "./sidebar/CreateTagDialog";
import { CreateBranchDialog } from "./sidebar/CreateBranchDialog";
import { RenameBranchDialog } from "./sidebar/RenameBranchDialog";
import { StashPushDialog } from "./sidebar/StashPushDialog";
import { UpstreamDialog } from "./sidebar/UpstreamDialog";
import { ChevLeftIcon, ChevRightIcon, CloseIcon, FolderIcon, GitIcon } from "./icons";
import { useConflictQueue } from "../hooks/useConflictQueue";
import { useGitStatus } from "../hooks/useGitStatus";
import { useGitBranches } from "../hooks/useGitBranches";
import { useGitLog } from "../hooks/useGitLog";
import { useCommitSearch } from "../hooks/useCommitSearch";
import { useGitDiff } from "../hooks/useGitDiff";
import { useCommitFiles } from "../hooks/useCommitFiles";
import { useGitIdentity } from "../hooks/useGitIdentity";
import { useGitTags } from "../hooks/useGitTags";
import { useGitRemotes } from "../hooks/useGitRemotes";
import { useGitStashes } from "../hooks/useGitStashes";
import { useSubmoduleOperations } from "../hooks/useSubmoduleOperations";
import { useStagingOperations } from "../hooks/useStagingOperations";
import { useProjectKeyboardShortcuts } from "../hooks/useProjectKeyboardShortcuts";
import { useRemoteOperations } from "../hooks/useRemoteOperations";
import { localiseGitSafetyError, localiseMergeHookRollbackError } from "../utils/gitSafetyError";
import { useAutoFetch } from "../hooks/useAutoFetch";
export { buildPushRequestForCurrentBranch } from "../hooks/useRemoteOperations";
import * as api from "../api/commands";
import type { ResetMode } from "../api/commands";
import type {
  BranchInfo,
  ShellStartupAction,
  CommitLogScope,
  CommitMarkers,
  CommitPrimaryAction,
  CommitProgressEvent,
  CreateBranchRequest,
  ExportPatchFileSelection,
  ExportPatchScope,
  IdentityChanges,
  GitHookAttemptResult,
  GitHookFailure,
  GitHookOperation,
  GitHookProgressEvent,
  GitHookProgressState,
  ImportPatchRequest,
  LongRunningOperation,
  LongRunningOperationKind,
  OperationResult,
  QuickPullRecovery,
  RemoteInfo,
  RepoOpenLocationKind,
  RowStriping,
  StagingOperation,
  StagingOperationKind,
  StashEntry,
} from "../types";
import type { ResultLogEntry, ResultLogLevel } from "../utils/resultLog";
import { appendResultLog } from "../utils/resultLog";
import type { PlatformType } from "../hooks/usePlatform";
import type { ToastType } from "../hooks/useToast";
import { getRemoteActionState, splitUpstreamRef } from "../utils/remoteActionState";
import { displayNameForRepoPath } from "../utils/repoDisplayName";
import { isNewFileStatus } from "../utils/fileStatus";
import {AiConflictProposalDialog, AiWritingDialog, useAiConflictResolution} from "../features/ai";

// Tracks whether the no-diff-tool warning has already been shown this session
// (lives outside the component so repo switches don't reset it).
let noDiffToolWarnedThisSession = false;

const EMPTY_COMMIT_MARKERS: CommitMarkers = {
  localHead: null,
  upstreamHead: null,
  upstreamRef: null,
};

const SHOW_COMMIT_GRAPH_KEY = "gitmun.showCommitGraph";

function readShowCommitGraphPreference(): boolean {
  try {
    return localStorage.getItem(SHOW_COMMIT_GRAPH_KEY) === "true";
  } catch {
    return false;
  }
}

function isStagingOperationKind(kind: LongRunningOperationKind): kind is StagingOperationKind {
  return kind === "stage" || kind === "stageAll" || kind === "unstage" || kind === "unstageAll" || kind === "revert";
}

function deriveLocalBranchName(remoteBranchName: string): string | null {
  const slashIndex = remoteBranchName.indexOf("/");
  if (slashIndex <= 0 || slashIndex >= remoteBranchName.length - 1) {
    return null;
  }

  const localBranchName = remoteBranchName.slice(slashIndex + 1).trim();
  if (!localBranchName || localBranchName === "HEAD") {
    return null;
  }

  return localBranchName;
}

function extractStashRef(output: string | null | undefined): string | null {
  if (!output) {
    return null;
  }

  const match = output.match(/stash@\{\d+}/);
  return match ? match[0] : null;
}

function getFileName(path: string): string {
  return path.split("/").pop() ?? path;
}

const BUNDLED_GIT_EXTERNAL_TOOL_ERROR = "GITMUN_BUNDLED_GIT_EXTERNAL_TOOL_UNSUPPORTED::";
const DIFF_NO_PREVIOUS_VERSION = "GITMUN_ERROR_DIFF_NO_PREVIOUS_VERSION";
const UNMERGED_BRANCH_DELETE_ERROR = "GITMUN_ERROR_UNMERGED_BRANCH_DELETE";
const PATCH_EXPORT_NO_CHANGES = "GITMUN_ERROR_PATCH_EXPORT_NO_CHANGES";
const PATCH_EXPORT_NO_COMMITS_SELECTED = "GITMUN_ERROR_PATCH_EXPORT_NO_COMMITS_SELECTED";
const PATCH_EXPORT_ERROR_CODES = [
  "GITMUN_ERROR_PATCH_EXPORT_COMMIT_HASH_EMPTY",
  "GITMUN_ERROR_PATCH_EXPORT_COMMIT_HASH_INVALID",
  "GITMUN_ERROR_PATCH_EXPORT_COMMIT_HASH_INVALID_CHARACTER",
  "GITMUN_ERROR_PATCH_EXPORT_FILENAME_ENCODING",
] as const;
const PATCH_IMPORT_APPLIED = "GITMUN_PATCH_IMPORT_APPLIED";
const PATCH_IMPORT_CONFLICTS = "GITMUN_PATCH_IMPORT_CONFLICTS";
const PATCH_IMPORT_MESSAGE_CODES = [
  PATCH_IMPORT_APPLIED,
  PATCH_IMPORT_CONFLICTS,
  "GITMUN_ERROR_PATCH_IMPORT_THREE_WAY_BLOCKED",
] as const;

function localiseExternalToolError(error: unknown, t: TFunction<"projectView">): string {
  const message = String(error);
  if (message.includes(DIFF_NO_PREVIOUS_VERSION)) return t("toast.diffNoPreviousVersion");
  const markerIndex = message.indexOf(BUNDLED_GIT_EXTERNAL_TOOL_ERROR);
  if (markerIndex === -1) {
    return message;
  }

  const tool = message.slice(markerIndex + BUNDLED_GIT_EXTERNAL_TOOL_ERROR.length).trim();
  return t("toast.bundledGitExternalToolUnsupported", { tool });
}

export function localisePatchExportError(message: string, t: TFunction<"projectView">): string {
  const code = PATCH_EXPORT_ERROR_CODES.find(code => message.includes(code));
  return code ? t(`patch.errors.${code}`) : message;
}

function localisePatchImportMessage(message: string, t: TFunction<"projectView">): string {
  const code = PATCH_IMPORT_MESSAGE_CODES.find(code => message.includes(code));
  return code ? t(`patch.import.${code}`) : message;
}

export function buildStashDropPrompt(
  stash: Pick<StashEntry, "index" | "message">,
  t: TFunction<"projectView">,
): string {
  const trimmedMessage = stash.message.trim();
  const stashLabel = trimmedMessage
    ? t("ask.dropStash.stashLabelWithMessage", { index: stash.index, message: trimmedMessage })
    : t("ask.dropStash.stashLabel", { index: stash.index });
  return t("ask.dropStash.message", { stashLabel });
}

export function getEffectiveCommitAction(
  selectedAction: CommitPrimaryAction,
  canCommitAndPush: boolean,
): CommitPrimaryAction {
  return canCommitAndPush ? selectedAction : "commit";
}

export function shouldForceWithLeaseAfterRebase(
  rebasedBranchAwaitingPush: string | null,
  currentBranch: string | null,
): boolean {
  return rebasedBranchAwaitingPush !== null && rebasedBranchAwaitingPush === currentBranch;
}

export type PatchImportOutcome = "applied" | "conflicts" | "cancelled" | "failed";

export type PatchImportRecoveryDependencies = {
  checkPatchFile: (request: ImportPatchRequest) => Promise<OperationResult>;
  importPatchFile: (request: ImportPatchRequest) => Promise<OperationResult>;
  confirmThreeWayApply: (message: string) => Promise<boolean>;
  formatFailureMessage: (message: string) => string;
  formatResultMessage: (message: string) => string;
  appendLog: (level: ResultLogLevel, message: string, backend: ResultLogEntry["backend"]) => void;
  onApplied: (result: OperationResult) => Promise<void>;
  onConflicts: (result: OperationResult) => Promise<void>;
  onError: (message: string) => void;
};

export function isPatchConflictResult(result: Pick<OperationResult, "message">): boolean {
  return result.message.includes(PATCH_IMPORT_CONFLICTS);
}

export async function importPatchWithRecovery(
  repoPath: string,
  patchPath: string,
  deps: PatchImportRecoveryDependencies,
): Promise<PatchImportOutcome> {
  const request = { repoPath, patchPath };

  try {
    await deps.checkPatchFile(request);
    const result = await deps.importPatchFile(request);
    deps.appendLog("success", deps.formatResultMessage(result.message), result.backendUsed);
    await deps.onApplied(result);
    return "applied";
  } catch (error) {
    const message = String(error);
    deps.appendLog("error", deps.formatFailureMessage(message), "unknown");

    const retry = await deps.confirmThreeWayApply(message);
    if (!retry) {
      return "cancelled";
    }

    try {
      const result = await deps.importPatchFile({ ...request, threeWay: true });
      const conflicts = isPatchConflictResult(result);
      deps.appendLog(conflicts ? "info" : "success", deps.formatResultMessage(result.message), result.backendUsed);
      if (conflicts) {
        await deps.onConflicts(result);
        return "conflicts";
      }

      await deps.onApplied(result);
      return "applied";
    } catch (retryError) {
      const retryMessage = String(retryError);
      const displayMessage = deps.formatResultMessage(retryMessage);
      deps.onError(displayMessage);
      deps.appendLog("error", deps.formatFailureMessage(displayMessage), "unknown");
      return "failed";
    }
  }
}

type FullProjectViewProps = {
  shellAction?: ShellStartupAction;
  initialShellFile?: {path: string; staged: boolean};
  standaloneChanges?: false;
  onShellActionComplete: () => void;
  /** The active repository path. Changing this key causes a full remount. */
  repoPath: string | null;
  repoDisplayName: string | null;
  /** Increments each time settings are saved - triggers a full data refresh. */
  settingsRevision: number;
  lastFetchAttemptAt: number | null;
  onFetchAttemptComplete: (repoPath: string) => void;
  platform: PlatformType;
  showToast: (message: string, type?: ToastType) => void;
  recentRepos: string[];
  recentRepoDisplayNames: Record<string, string>;
  identityOpen: boolean;
  onIdentityToggle: () => void;
  onWorktreeSelect?: (path: string) => void;
  onRepoSelect: (path: string, reportFailure?: boolean) => void | Promise<void>;
  onRemoveRecentRepo: (path: string) => void;
  onOpenRepoLocation: (kind: RepoOpenLocationKind) => void;
  onOpenExistingClick: () => void;
  onCloneClick: () => void;
  onInitRepoClick: () => void;
  onAboutClick: () => void;
  onSettingsClick: () => void;
  leftPaneWidth: number;
  rightPaneWidth: number;
  leftPaneCollapsed: boolean;
  onSetLeftPaneCollapsed: (collapsed: boolean) => void;
  draggingPane: "left" | "right" | null;
  onSetDraggingPane: (pane: "left" | "right" | null) => void;
  /** Ref pointing to div.app__body - owned by App for the resize observer. */
  appBodyRef: React.RefObject<HTMLDivElement | null>;
  confirmRevert: boolean;
  onSetConfirmRevert: (v: boolean) => void;
  isNative: boolean;
  winRadius: number;
};

type SharedProjectViewProps = Pick<FullProjectViewProps,
  "repoPath" | "repoDisplayName" | "settingsRevision" | "lastFetchAttemptAt" | "platform" | "showToast" | "appBodyRef" | "confirmRevert" | "onSetConfirmRevert" | "isNative" | "winRadius"
>;

type StandaloneProjectViewProps = SharedProjectViewProps & {
  standaloneChanges: true;
  repoPath: string;
} & { [K in Exclude<keyof FullProjectViewProps, keyof SharedProjectViewProps | "standaloneChanges">]?: never };

export type ProjectViewProps = FullProjectViewProps | StandaloneProjectViewProps;

export function EmptyRecentRepositories({
  paths,
  displayNames,
  onRepoSelect,
  onRemoveRecentRepo,
}: {
  paths: string[];
  displayNames: Record<string, string>;
  onRepoSelect: (path: string, reportFailure?: boolean) => void | Promise<void>;
  onRemoveRecentRepo: (path: string) => void;
}) {
  const {t} = useTranslation("projectView");
  if (paths.length === 0) return null;

  return (
    <div className="app__empty-recent" aria-label={t("emptyState.recentRepositories")}>
      <div className="app__empty-recent-divider" />
      <div className="app__empty-recent-title">{t("emptyState.recentRepositories")}</div>
      <div className="app__empty-recent-list">
        {paths.map(path => {
          const name = displayNameForRepoPath(path, displayNames[path]);
          return (
            <div key={path} className="app__empty-recent-item">
              <button
                type="button"
                className="app__empty-recent-select"
                onClick={() => onRepoSelect(path)}
                title={path}
              >
                <FolderIcon size={15} />
                <span className="app__empty-recent-text">
                  <span className="app__empty-recent-name">{name}</span>
                  <span className="app__empty-recent-path">{path}</span>
                </span>
              </button>
              <button
                type="button"
                className="app__empty-recent-remove"
                onClick={event => {
                  event.stopPropagation();
                  onRemoveRecentRepo(path);
                }}
                aria-label={t("recentRepositories.remove", {ns: "app", name})}
                title={t("recentRepositories.remove", {ns: "app", name})}
              >
                <CloseIcon size={14} />
              </button>
            </div>
          );
        })}
      </div>
    </div>
  );
}

function sameCheckout(a: string, b: string) {
  return a === b || (/^(?:[A-Za-z]:[\\/]|[\\/]{2})/.test(b) && a.replace(/\\/g, "/") === b.replace(/\\/g, "/"));
}

export function ProjectView(props: ProjectViewProps) {
  const {
    shellAction,
    initialShellFile,
    standaloneChanges,
    onShellActionComplete,
    repoPath,
    repoDisplayName,
    settingsRevision,
    lastFetchAttemptAt,
    onFetchAttemptComplete,
    platform,
    showToast,
    recentRepos,
    recentRepoDisplayNames,
    identityOpen,
    onIdentityToggle,
    onWorktreeSelect,
    onRepoSelect,
    onRemoveRecentRepo,
    onOpenRepoLocation,
    onOpenExistingClick,
    onCloneClick,
    onInitRepoClick,
    onAboutClick,
    onSettingsClick,
    leftPaneWidth,
    rightPaneWidth,
    leftPaneCollapsed,
    onSetLeftPaneCollapsed,
    draggingPane,
    onSetDraggingPane,
    appBodyRef,
    confirmRevert,
    onSetConfirmRevert,
    isNative,
    winRadius,
  } = props;
  const { t } = useTranslation("projectView");
  const { t: tGitAdvice } = useTranslation("gitAdvice");
  const shellError = useCallback((error: unknown) => {
    const detail = String(error);
    const code = detail.match(/^(?:Invalid input: )?shell\.(\w+)$/)?.[1];
    return code ? t(code, {ns: "shell", defaultValue: detail}) : detail;
  }, [t]);
  const emptyStateRecentRepos = !standaloneChanges && !repoPath ? recentRepos.slice(0, 5) : [];
  const collapsedRightPaneBonus = leftPaneCollapsed
    ? Math.max(0, leftPaneWidth + 6 - 22)
    : 0;
  const effectiveRightPaneWidth = (rightPaneWidth ?? 0) + collapsedRightPaneBonus;

  const { status, error: statusError, refresh: refreshStatus, indexSnapshot } = useGitStatus(repoPath, standaloneChanges);
  const reviewedIndexSnapshotRef = useRef<string | null>(null);
  useEffect(() => {
    if (!standaloneChanges || !indexSnapshot) return;
    if (reviewedIndexSnapshotRef.current === null) {
      reviewedIndexSnapshotRef.current = indexSnapshot;
    }
  }, [standaloneChanges, indexSnapshot]);
  const { branches, refresh: refreshBranches } = useGitBranches(repoPath);
  const { tags, refresh: refreshTags } = useGitTags(standaloneChanges ? null : repoPath);
  const { remotes, refresh: refreshRemotes } = useGitRemotes(repoPath);
  const { stashes, refresh: refreshStashes } = useGitStashes(standaloneChanges ? null : repoPath);
  const [logScope, setLogScope] = useState<CommitLogScope>("currentCheckout");
  const [autoFetchIntervalMinutes, setAutoFetchIntervalMinutes] = useState(0);

  const [selectedFile, setSelectedFile] = useState<string | null>(initialShellFile?.path ?? null);
  const [selectedFileStaged, setSelectedFileStaged] = useState(initialShellFile?.staged ?? false);
  const [selectedUnstagedFiles, setSelectedUnstagedFiles] = useState<Record<string, boolean>>({});
  const [selectedStagedFiles, setSelectedStagedFiles] = useState<Record<string, boolean>>({});
  const [selectedSubmodulePath, setSelectedSubmodulePath] = useState<string | null>(null);
  const [diffRefreshKey, setDiffRefreshKey] = useState(0);
  const [centreTab, setCentreTab] = useState<CentreTab>("changes");
  const [selectedCommitHash, setSelectedCommitHash] = useState<string | null>(null);
  const [commitMarkers, setCommitMarkers] = useState<CommitMarkers>(EMPTY_COMMIT_MARKERS);
  const [repoDiffToolName, setRepoDiffToolName] = useState<string | null>(null);
  const [showNoDiffToolWarning, setShowNoDiffToolWarning] = useState(false);
  const { diff, loading: diffLoading } = useGitDiff(
    repoPath,
    standaloneChanges || selectedSubmodulePath || status?.submodules.some(module => module.path === selectedFile) ? null : selectedFile,
    selectedFileStaged,
    diffRefreshKey,
  );
  const { files: commitFiles, loading: commitFilesLoading } = useCommitFiles(
    repoPath,
    centreTab === "log" ? selectedCommitHash : null,
  );

  const [mergePendingBranch, setMergePendingBranch] = useState<string | null>(null);
  const [renamePendingBranch, setRenamePendingBranch] = useState<string | null>(null);
  const [showAddRemoteDialog, setShowAddRemoteDialog] = useState(false);
  const [editingRemote, setEditingRemote] = useState<RemoteInfo | null>(null);
  const [showCreateTagDialog, setShowCreateTagDialog] = useState(false);
  const [createTagTarget, setCreateTagTarget] = useState<string | null>(null);
  const [createBranchFromTagName, setCreateBranchFromTagName] = useState<string | null>(null);
  const [operationLock, setOperationLock] = useState<LongRunningOperation | null>(null);
  const [standalonePushPending, setStandalonePushPending] = useState<string | null>(null);
  const [indexPublishFailed, setIndexPublishFailed] = useState(false);
  const [standaloneRetrying, setStandaloneRetrying] = useState(false);
  const standaloneRetryingRef = useRef(false);
  const operationLockRef = useRef<LongRunningOperation | null>(null);
  const nextOperationIdRef = useRef(1);
  useEffect(() => {
    if (!standaloneChanges) return;
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    void import("@tauri-apps/api/window").then(({getCurrentWindow}) => getCurrentWindow().onCloseRequested(event => {
      if (operationLockRef.current || standaloneRetryingRef.current) event.preventDefault();
    })).then(dispose => { if (cancelled) dispose(); else unlisten = dispose; });
    return () => { cancelled = true; unlisten?.(); };
  }, [standaloneChanges]);
  const [hookProgress, setHookProgress] = useState<GitHookProgressState | null>(null);
  const [hookRejection, setHookRejection] = useState<(GitHookFailure & {operation: GitHookOperation}) | null>(null);
  const hookDecisionRef = useRef<((skipHooks: boolean) => void) | null>(null);

  useEffect(() => () => {
    operationLockRef.current = null;
    hookDecisionRef.current?.(false);
    hookDecisionRef.current = null;
  }, []);
  const [isRebaseActionRunning, setIsRebaseActionRunning] = useState(false);
  const [isCherryPickActionRunning, setIsCherryPickActionRunning] = useState(false);
  const [isRevertActionRunning, setIsRevertActionRunning] = useState(false);
  const [showStashDialog, setShowStashDialog] = useState(false);
  const [stashBusy, setStashBusy] = useState(false);
  const [hunkActionBusy, setHunkActionBusy] = useState(false);
  const [commitPrimaryAction, setCommitPrimaryActionState] = useState<CommitPrimaryAction>("commit");
  const [commitMessageRecommendedLength, setCommitMessageRecommendedLength] = useState(72);
  const [pushFollowTags, setPushFollowTags] = useState(false);
  const [rebasedBranchAwaitingPush, setRebasedBranchAwaitingPush] = useState<string | null>(null);
  const [wrapDiffLines, setWrapDiffLines] = useState(false);
  const [rowStriping, setRowStriping] = useState<RowStriping>("Off");
  const [showCommitGraph, setShowCommitGraph] = useState(readShowCommitGraphPreference);
  const [showAiWriting, setShowAiWriting] = useState(false);
  const [searchQuery, setSearchQuery] = useState("");
  const [searchSettingsKey, setSearchSettingsKey] = useState("AuthorDate:");
  const [verificationRevision, setVerificationRevision] = useState(0);
  const [windowFocused, setWindowFocused] = useState(() => (
    typeof document === "undefined" ? true : document.hasFocus()
  ));
  const searchInputRef = useRef<HTMLInputElement>(null);
  const {
    enabled: aiEnabled,
    configured: aiConfigured,
    resolvingPath: aiResolvingPath,
    operationId: aiConflictOperationId,
    reviewItems: aiConflictReviewItems,
    batchProgress: aiConflictBatchProgress,
    batchFailure: aiConflictBatchFailure,
    operation: aiConflictOperation,
    getConflictEligibility: getAiConflictEligibility,
    resolveWithAi: handleConflictResolveWithAi,
    resolveAllWithAi: handleConflictResolveAllWithAi,
    cancel: handleCancelAiConflict,
    skipBatchFailure: handleSkipAiConflictBatchFailure,
    stopBatchFailure: handleStopAiConflictBatchFailure,
    applyProposal: handleApplyAiConflictProposal,
    regenerateProposal: handleRegenerateAiConflictProposal,
    retryFile: handleRetryAiConflictFile,
    undoProposal: handleUndoAiConflictProposal,
    undoBatch: handleBatchUndoAiConflictProposal,
    closeReview: handleCloseAiConflictReview,
  } = useAiConflictResolution({repoPath, settingsRevision, showToast, refreshStatus});

  const { identity: localIdentity, saving: localIdentitySaving, saveIdentity: saveLocalIdentity, refreshIdentity: refreshLocalIdentity } =
    useGitIdentity(repoPath, "Local");
  const { identity: globalIdentity, saving: globalIdentitySaving, saveIdentity: saveGlobalIdentity, refreshIdentity: refreshGlobalIdentity } =
    useGitIdentity(repoPath, "Global");
  const [identityScope, setIdentityScope] = useState<"local" | "global">(() => {
    const stored = localStorage.getItem("gitmun.identityScope");
    return stored === "global" ? "global" : "local";
  });
  useEffect(() => {
    localStorage.setItem("gitmun.identityScope", identityScope);
  }, [identityScope]);
  const activeIdentity = identityScope === "local" ? localIdentity : globalIdentity;
  const displayName = activeIdentity?.name || (identityScope === "local" ? globalIdentity?.name : null);
  const identityName = displayName ?? "?";
  const [identityAvatar, setIdentityAvatar] = useState<string | null>(null);
  const handleCommitGraphVisibilityChange = useCallback((visible: boolean) => {
    setShowCommitGraph(visible);
  }, []);

  const currentBranch = status?.currentBranch ?? null;
  const {
    commits,
    loadMore,
    hasMore,
    loading: logLoading,
    loadingMore: logLoadingMore,
    error: logError,
    loadMoreError: logLoadMoreError,
    pageSize: logPageSize,
    refresh: refreshLog,
  } = useGitLog(repoPath, logScope, windowFocused, showCommitGraph, standaloneChanges ? 1 : undefined);
  const commitSearch = useCommitSearch(repoPath, searchQuery, logScope, showCommitGraph, searchSettingsKey);
  const searching = commitSearch.active;
  const visibleCommits = searching ? commitSearch.commits : commits;
  const stagedFiles = status?.stagedFiles ?? [];
  const unstagedFiles = status?.changedFiles ?? [];
  const unversionedFiles = status?.unversionedFiles ?? [];
  const unversionedItems = status?.unversionedItems;
  const selectedStagedPaths = stagedFiles
    .filter(file => selectedStagedFiles[file.path])
    .map(file => file.path);
  const unstagedExportPaths = [
    ...unstagedFiles.map(file => file.path),
    ...unversionedFiles,
  ];
  const selectedUnstagedPaths = unstagedExportPaths.filter(path => selectedUnstagedFiles[path]);
  const selectedPatchFiles: ExportPatchFileSelection[] = [
    ...selectedStagedPaths.map(path => ({ path, staged: true })),
    ...selectedUnstagedPaths.map(path => ({ path, staged: false })),
  ];
  const submodules = status?.submodules ?? [];
  const selectedSubmodule = submodules.find(submodule => submodule.path === (selectedSubmodulePath ?? selectedFile)) ?? null;
  const conflictedFiles = status?.conflictedFiles ?? [];
  const mergeInProgress = status?.mergeInProgress ?? false;
  const mergeHeadBranch = status?.mergeHeadBranch ?? null;
  const mergeMessage = status?.mergeMessage ?? null;
  const rebaseInProgress = status?.rebaseInProgress ?? false;
  const rebaseOnto = status?.rebaseOnto ?? null;
  const cherryPickInProgress = status?.cherryPickInProgress ?? false;
  const cherryPickHead = status?.cherryPickHead ?? null;
  const revertInProgress = status?.revertInProgress ?? false;
  const revertHead = status?.revertHead ?? null;
  const hasWorkingTreeChanges =
    stagedFiles.length > 0 || unstagedFiles.length > 0 || unversionedFiles.length > 0
    || submodules.some(submodule => submodule.state !== "clean");
  const lastCommitMessage = commits[0]?.message ?? "";
  const currentBranchInfo = branches.find(b => b.isCurrent && !b.isRemote);
  const remoteBranches = branches.filter(b => b.isRemote);
  const remoteActionState = getRemoteActionState(currentBranch, currentBranchInfo);
  const forceWithLeaseAfterRebase = shouldForceWithLeaseAfterRebase(rebasedBranchAwaitingPush, currentBranch);
  const canCommitAndPush = currentBranchInfo?.upstreamStatus === "tracked";
  const effectiveCommitAction = getEffectiveCommitAction(commitPrimaryAction, canCommitAndPush);
  const stagingOperation: StagingOperation | null =
    operationLock && isStagingOperationKind(operationLock.kind)
      ? { kind: operationLock.kind, count: operationLock.count }
      : null;
  const isCommitting = operationLock?.kind === "commit" || operationLock?.kind === "commitAndPush";
  const remoteActionLabel = remoteActionState.kind === "publish"
    ? t("remoteAction.publish", { ns: "git" })
    : remoteActionState.kind === "repair-upstream"
      ? t("remoteAction.repairUpstream", { ns: "git" })
      : t("remoteAction.push", { ns: "git" });
  const remoteActionTitle = remoteActionState.kind === "detached"
    ? t("remoteAction.detachedTitle", { ns: "git" })
    : remoteActionState.kind === "repair-upstream"
      ? t("remoteAction.repairUpstreamTitle", { ns: "git" })
      : forceWithLeaseAfterRebase
        ? t("remoteAction.forceWithLeaseTitle", { ns: "git" })
        : undefined;

  useEffect(() => {
    setLogScope("currentCheckout");
  }, [repoPath]);

  const commitMarkersKey = [
    commits[0]?.hash ?? "",
    currentBranchInfo?.upstream ?? "",
    String(currentBranchInfo?.ahead ?? 0),
    String(currentBranchInfo?.behind ?? 0),
  ].join("|");
  const isUnstaged =
    unstagedFiles.some(f => f.path === selectedFile) ||
    unversionedFiles.includes(selectedFile ?? "");

  useEffect(() => {
    if (!repoPath || standaloneChanges) {
      setCommitMarkers(EMPTY_COMMIT_MARKERS);
      return;
    }
    let cancelled = false;
    api.getCommitMarkers(repoPath)
      .then(markers => { if (!cancelled) setCommitMarkers(markers); })
      .catch(() => { if (!cancelled) setCommitMarkers(EMPTY_COMMIT_MARKERS); });
    return () => { cancelled = true; };
  }, [repoPath, commitMarkersKey, standaloneChanges]);

  // Keep selectedFile in sync when the file disappears from the working tree.
  useEffect(() => {
    if (!selectedFile || !status) return;
    const inStaged = status.stagedFiles.some(f => f.path === selectedFile);
    const inUnstaged = status.changedFiles.some(f => f.path === selectedFile);
    const inUnversioned = status.unversionedFiles.includes(selectedFile);
    if (!inStaged && !inUnstaged && !inUnversioned) {
      setSelectedFile(null);
      setSelectedFileStaged(false);
      return;
    }
    if (selectedFileStaged && !inStaged && (inUnstaged || inUnversioned)) {
      setSelectedFileStaged(false);
      return;
    }
    if (!selectedFileStaged && inStaged && !inUnstaged && !inUnversioned) {
      setSelectedFileStaged(true);
    }
  }, [selectedFile, selectedFileStaged, status]);

  useEffect(() => {
    if (!status) {
      setSelectedStagedFiles({});
      setSelectedUnstagedFiles({});
      return;
    }

    const staged = new Set(status.stagedFiles.map(file => file.path));
    const unstaged = new Set([
      ...status.changedFiles.map(file => file.path),
      ...status.unversionedFiles,
    ]);

    setSelectedStagedFiles(prev => {
      const next: Record<string, boolean> = {};
      for (const path of Object.keys(prev)) {
        if (prev[path] && staged.has(path)) next[path] = true;
      }
      return Object.keys(next).length === Object.keys(prev).length ? prev : next;
    });
    setSelectedUnstagedFiles(prev => {
      const next: Record<string, boolean> = {};
      for (const path of Object.keys(prev)) {
        if (prev[path] && unstaged.has(path)) next[path] = true;
      }
      return Object.keys(next).length === Object.keys(prev).length ? prev : next;
    });
  }, [status]);

  useEffect(() => {
    if (!selectedSubmodulePath || !status) return;
    const stillPresent = status.submodules.some(submodule => submodule.path === selectedSubmodulePath);
    if (!stillPresent) {
      setSelectedSubmodulePath(null);
    }
  }, [selectedSubmodulePath, status]);

  const selectionBeforeSearch = useRef<string | null>(null);
  const wasSearching = useRef(false);
  useEffect(() => {
    if (searching && !wasSearching.current) selectionBeforeSearch.current = selectedCommitHash;
    const restoredSelection = !searching && wasSearching.current ? selectionBeforeSearch.current : null;
    wasSearching.current = searching;
    if (visibleCommits.length === 0) { setSelectedCommitHash(null); return; }
    setSelectedCommitHash(prev => {
      const candidate = restoredSelection ?? prev;
      return visibleCommits.some(commit => commit.hash === candidate) ? candidate : visibleCommits[0].hash;
    });
  }, [visibleCommits, searching]);

  useEffect(() => {
    let cancelled = false;
    if (!repoPath || standaloneChanges) { setRepoDiffToolName(null); return; }
    api.getRepoDiffTool(repoPath)
      .then(tool => {
        if (cancelled) return;
        setRepoDiffToolName(tool);
        if (!tool && !noDiffToolWarnedThisSession && !localStorage.getItem("gitmun.hideNoDiffToolWarning")) {
          noDiffToolWarnedThisSession = true;
          setShowNoDiffToolWarning(true);
        }
      })
      .catch(() => { if (!cancelled) setRepoDiffToolName(null); });
    return () => { cancelled = true; };
  }, [repoPath, standaloneChanges]);

  useEffect(() => {
    let cancelled = false;
    api.getSettings()
      .then((settings) => {
        if (!cancelled) {
          setCommitPrimaryActionState(settings.commitPrimaryAction ?? "commit");
          setCommitMessageRecommendedLength(settings.commitMessageRecommendedLength ?? 72);
          setPushFollowTags(settings.pushFollowTags ?? false);
          setWrapDiffLines(settings.wrapDiffLines ?? false);
          setRowStriping(settings.rowStriping ?? "Off");
          setSearchSettingsKey(`${settings.commitDateMode ?? "AuthorDate"}:${settings.gitExecutablePath ?? ""}`);
        }
      })
      .catch(() => {
        if (!cancelled) {
          setCommitPrimaryActionState("commit");
          setCommitMessageRecommendedLength(72);
          setPushFollowTags(false);
          setWrapDiffLines(false);
          setRowStriping("Off");
        }
      });

    return () => {
      cancelled = true;
    };
  }, [settingsRevision]);

  useEffect(() => {
    // Respect the user's scope choice; fall back to global email when local
    // scope is selected but has no email configured (very common).
    const email = identityScope === "local"
      ? (localIdentity?.email || globalIdentity?.email)
      : globalIdentity?.email;
    if (standaloneChanges || !email || !repoPath) { setIdentityAvatar(null); return; }
    let cancelled = false;
    api.fetchAvatar(email, repoPath)
      .then(url => { if (!cancelled) setIdentityAvatar(url); })
      .catch(() => { if (!cancelled) setIdentityAvatar(null); });
    return () => { cancelled = true; };
  }, [localIdentity?.email, globalIdentity?.email, identityScope, repoPath, settingsRevision, standaloneChanges]);

  const discovery = useGitWorktrees(standaloneChanges ? null : repoPath, windowFocused);
  const {refresh: refreshWorktrees} = discovery;
  const refreshAll = useCallback(async () => {
    if (standaloneChanges) {
      await Promise.all([refreshStatus(), refreshBranches(), refreshLog()]);
      return;
    }
    commitSearch.refresh();
    await Promise.all([refreshStatus(), refreshBranches(), refreshWorktrees(), refreshTags(), refreshRemotes(), refreshLog(), refreshStashes()]);
  }, [refreshStatus, refreshBranches, refreshWorktrees, refreshTags, refreshRemotes, refreshLog, refreshStashes, commitSearch.refresh, standaloneChanges]);

  // A watcher event may arrive while the reads covering its generation are still running.
  const coveredIndex = useRef<Promise<number | null>>(Promise.resolve(null));
  const coveredChanges = useRef<Promise<number | null>>(Promise.resolve(null));
  const refreshAfterCommit = useCallback(async (pushPending = false) => {
    if (!repoPath) return;
    const refresh = async () => {
      const generation = await api.repoChangeGeneration(repoPath).catch(() => null);
      commitSearch.refresh();
      if (generation === null) {
        void Promise.all([refreshTags(), refreshRemotes(), refreshStashes()]);
      }
      const [, updatedBranches] = await Promise.all([
        refreshStatus({throwOnError: true}),
        refreshBranches({throwOnError: true}),
        refreshLog({force: true, throwOnError: true}),
      ]);
      return {generation, branch: updatedBranches?.find(branch => branch.isCurrent && !branch.isRemote)};
    };
    const pending = refresh();
    coveredChanges.current = pending.then(result => result.generation, () => null);
    try {
      return await pending;
    } catch {
      const warning = pushPending ? t("toast.commitPushRefreshFailed") : t("toast.commitRefreshFailed");
      showToast(warning, "error");
      appendResultLog("error", warning, "unknown");
    }
  }, [repoPath, commitSearch.refresh, refreshStatus, refreshBranches, refreshLog, refreshTags, refreshRemotes, refreshStashes, showToast, t]);

  const createHookProgressChannel = useCallback((operation: GitHookOperation) => {
    const progress = new Channel<GitHookProgressEvent>();
    setHookProgress({operation, startedAt: Date.now(), phase: "running", hookName: null, output: "", outputTruncated: false, expanded: false});
    progress.onmessage = event => {
      setHookProgress(current => {
        if (!current || current.operation !== operation) return current;
        if (event.event === "output") {
          return {...current, output: `${current.output}${event.text}`.slice(-1024 * 1024), outputTruncated: current.outputTruncated || event.truncated};
        }
        if (event.event === "hookStarted") return {...current, hookName: event.hookName};
        return current.hookName === event.hookName ? {...current, hookName: null} : current;
      });
    };
    return progress;
  }, []);

  const runBlockingHookOperation = useCallback(async <T extends Pick<OperationResult, "backendUsed">,>(
    hookOperation: Exclude<GitHookOperation, "checkout">,
    operation: (progress: Channel<GitHookProgressEvent>, skipHooks: boolean) => Promise<GitHookAttemptResult<T>>,
    refreshOnCompletion = true,
  ): Promise<T | null> => {
    let skipHooks = false;
    for (;;) {
      let attempt: GitHookAttemptResult<T>;
      try {
        attempt = await operation(createHookProgressChannel(hookOperation), skipHooks);
      } catch (error) {
        setHookProgress(null);
        throw error;
      }
      if (attempt.status === "completed") {
        if (refreshOnCompletion) await refreshAll().catch(() => undefined);
        if (attempt.hookWarning) {
          setHookProgress(current => ({
            operation: hookOperation,
            startedAt: current?.startedAt ?? Date.now(),
            phase: "warning",
            hookName: attempt.hookWarning?.hookName ?? null,
            output: attempt.hookWarning?.output ?? current?.output ?? "",
            outputTruncated: attempt.hookWarning?.outputTruncated ?? false,
            expanded: true,
          }));
          showToast(t("toast.hookWarning", {operation: t(`hookOperationNames.${hookOperation}`)}), "info");
          appendResultLog("error", t("log.hookWarning", {operation: t(`hookOperationNames.${hookOperation}`), hook: attempt.hookWarning.hookName}), attempt.result.backendUsed, undefined, attempt.hookWarning.output ?? undefined);
        } else {
          setHookProgress(null);
        }
        if (skipHooks) appendResultLog("info", t("log.hooksSkipped", {operation: t(`hookOperationNames.${hookOperation}`)}), "git-cli");
        return attempt.result;
      }
      setHookProgress(current => current ? {...current, phase: "awaitingDecision", hookName: attempt.hookName, output: attempt.output ?? current.output, outputTruncated: attempt.outputTruncated, expanded: true} : current);
      await refreshAll().catch(() => undefined);
      setHookRejection({...attempt, operation: hookOperation});
      skipHooks = await new Promise<boolean>(resolve => { hookDecisionRef.current = resolve; });
      if (!skipHooks) {
        appendResultLog("error", t("log.hookRejected", {operation: t(`hookOperationNames.${hookOperation}`), hook: attempt.hookName}), "git-cli", undefined, attempt.output ?? undefined);
        setHookProgress(null);
        return null;
      }
    }
  }, [createHookProgressChannel, refreshAll, showToast, t]);

  const runPushHookOperation = useCallback(<T extends Pick<OperationResult, "backendUsed">>(
    operation: (progress: Channel<GitHookProgressEvent>, skipHooks: boolean) => Promise<GitHookAttemptResult<T>>,
  ) => runBlockingHookOperation("push", operation), [runBlockingHookOperation]);

  const runCheckoutHookOperation = useCallback(async (
    operation: (progress: Channel<GitHookProgressEvent>) => Promise<GitHookAttemptResult<OperationResult>>,
  ) => {
    let attempt: GitHookAttemptResult<OperationResult>;
    try {
      attempt = await operation(createHookProgressChannel("checkout"));
    } catch (error) {
      setHookProgress(null);
      throw error;
    }
    if (attempt.status === "hookRejected") {
      throw new Error(attempt.output ?? t("toast.checkoutHookFailed"));
    }
    if (attempt.hookWarning) {
      setHookProgress(current => ({
        operation: "checkout",
        startedAt: current?.startedAt ?? Date.now(),
        phase: "warning",
        hookName: attempt.hookWarning?.hookName ?? null,
        output: attempt.hookWarning?.output ?? current?.output ?? "",
        outputTruncated: attempt.hookWarning?.outputTruncated ?? false,
        expanded: true,
      }));
      showToast(t("toast.checkoutHookWarning"), "info");
      appendResultLog("error", t("log.checkoutHookWarning"), attempt.result.backendUsed, undefined, attempt.hookWarning.output ?? undefined);
    } else {
      setHookProgress(null);
    }
    return attempt.result;
  }, [createHookProgressChannel, showToast, t]);

  const [quickPullRecovery, setQuickPullRecovery] = useState<QuickPullRecovery | null>(null);
  const [quickPullRecoveryBusy, setQuickPullRecoveryBusy] = useState(false);
  const handleForcePushComplete = useCallback(() => setRebasedBranchAwaitingPush(null), []);
  const {
    remoteOp,
    pullStage,
    quickPullAnalysis,
    chooseQuickPull,
    cancelQuickPull,
    divergentPullAnalysis,
    pushRejectionAnalysis,
    upstreamDialog,
    branchRemoteOperation,
    isBranchRemoteOperationRunning,
    pushBranch: handlePushBranch,
    pullBranch: handlePullBranch,
    openBranchUpstream,
    fetch: handleFetch,
    autoFetch: handleAutoFetch,
    fetchSingleRemote: handleFetchSingleRemote,
    pull: handlePull,
    push: handlePush,
    confirmDivergentPull: handleDivergentPullConfirm,
    cancelDivergentPull: handleDivergentPullCancel,
    confirmUpstream: handleUpstreamDialogConfirm,
    cancelUpstream: handleUpstreamDialogCancel,
    pushRejectedFetch: handlePushRejectedFetch,
    pushRejectedIntegrate: handlePushRejectedIntegrate,
    pushRejectedPublish: handlePushRejectedPublish,
    pushRejectedRepairUpstream: handlePushRejectedRepairUpstream,
    cancelPushRejection: handlePushRejectionCancel,
  } = useRemoteOperations({
    repoPath,
    isMutationBlocked: commitAndPushId => {
      const lock = operationLockRef.current;
      const blockedByLock = commitAndPushId === undefined
        ? lock !== null
        : lock?.kind !== "commitAndPush" || lock.id !== commitAndPushId;
      return Boolean(blockedByLock || quickPullRecoveryBusy || quickPullRecovery || hunkActionBusy
        || isRebaseActionRunning || isCherryPickActionRunning || isRevertActionRunning);
    },
    isBranchMutationBlocked: () => Boolean(operationLockRef.current || hunkActionBusy || hookProgress?.phase === "running" || isRebaseActionRunning || isCherryPickActionRunning || isRevertActionRunning),
    currentBranchInfo,
    remoteActionKind: remoteActionState.kind,
    remoteActionTitle,
    forceWithLeaseAfterRebase,
    pushFollowTags,
    refreshAll,
    showToast,
    onForcePushComplete: handleForcePushComplete,
    onFetchAttemptComplete,
    refreshAfterPush: refreshAfterCommit,
    pushChanges: request => runBlockingHookOperation("push", (progress, skipHooks) => api.pushChanges(request, progress, skipHooks), false),
    pullWithStrategy: async (strategy, quickPull, analysis, onStage) => {
      const stageProgress = new Channel<string>();
      stageProgress.onmessage = onStage;
      const result = await runBlockingHookOperation("pull", (progress, skipHooks) =>
        api.pullWithStrategy(repoPath!, strategy, quickPull, analysis.currentBranch!, analysis.upstreamBranch!, progress, stageProgress, skipHooks)
      );
      if (result?.outcome === "conflicts" || result?.restore === "restore_failed") setCentreTab("changes");
      return result;
    },
  });

  const pullLocked = remoteOp === "pull" || quickPullRecoveryBusy
    || Boolean(quickPullAnalysis || divergentPullAnalysis || quickPullRecovery);
  useEffect(() => {
    if (!repoPath || !status || remoteOp || quickPullRecoveryBusy || standaloneChanges) return;
    let cancelled = false;
    api.inspectQuickPull(repoPath).then(recovery => {
      if (!cancelled) setQuickPullRecovery(recovery && (recovery.canRestore || recovery.interrupted) ? recovery : null);
    }).catch(error => {
      if (!cancelled) appendResultLog("error", String(error), "unknown");
    });
    return () => { cancelled = true; };
  }, [repoPath, status, remoteOp, quickPullRecoveryBusy, standaloneChanges]);

  const handleQuickPullRecovery = useCallback(async (restore: boolean) => {
    if (!repoPath || !quickPullRecovery || quickPullRecoveryBusy) return;
    setQuickPullRecoveryBusy(true);
    try {
      const result = await api.decideQuickPull(repoPath, quickPullRecovery.id, restore);
      setQuickPullRecovery(null);
      if (result === "restore_failed") setCentreTab("changes");
      const message = t(`quickPull.restoreResults.${result}`);
      const level = result === "restore_failed" || result === "retained" ? "error"
        : result === "restored" ? "success" : "info";
      if (result !== "kept") showToast(message, level);
      appendResultLog(level, message, "git-cli", undefined, quickPullRecovery.stashOid ?? undefined);
      await refreshAll();
    } catch (error) {
      showToast(localiseGitSafetyError(error, t), "error");
    } finally {
      setQuickPullRecoveryBusy(false);
    }
  }, [repoPath, quickPullRecovery, quickPullRecoveryBusy, refreshAll, showToast, t]);

  useEffect(() => {
    let cancelled = false;
    api.getSettings().then(settings => {
      if (!cancelled) setAutoFetchIntervalMinutes(settings.autoFetchIntervalMinutes ?? 0);
    }).catch(() => {
      if (!cancelled) setAutoFetchIntervalMinutes(0);
    });
    return () => { cancelled = true; };
  }, [settingsRevision]);

  useAutoFetch(
    autoFetchIntervalMinutes,
    Boolean(!standaloneChanges && repoPath && windowFocused && !operationLock && !remoteOp && !shellAction),
    repoPath,
    lastFetchAttemptAt,
    handleAutoFetch,
  );

  const handleSaveLocalIdentity = useCallback(async (payload: IdentityChanges) => {
    try {
      await saveLocalIdentity(payload);
    } finally {
      await refreshAll();
    }
  }, [saveLocalIdentity, refreshAll]);

  const handleSaveGlobalIdentity = useCallback(async (payload: IdentityChanges) => {
    try {
      await saveGlobalIdentity(payload);
    } finally {
      await refreshAll();
    }
  }, [saveGlobalIdentity, refreshAll]);

  const refreshAllRef = useRef(refreshAll);
  refreshAllRef.current = refreshAll;
  const refreshCoalescerRef = useRef(createRefreshCoalescer(() => refreshAllRef.current()));

  // Refresh all data when settings change (e.g. avatar provider toggle).
  const isFirstSettingsRevision = useRef(true);
  useEffect(() => {
    if (isFirstSettingsRevision.current) { isFirstSettingsRevision.current = false; return; }
    refreshCoalescerRef.current.trigger();
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [settingsRevision]);

  // Watch the .git directory for external changes (other git clients, CLI).
  // Uses a ref so the listener always calls the latest refreshAll without
  // needing to re-subscribe when its dependencies change.
  const windowFocusedRef = useRef(windowFocused);
  windowFocusedRef.current = windowFocused;
  const pendingFocusRefreshRef = useRef(false);
  useEffect(() => {
    const setFocused = (focused: boolean) => {
      if (focused && !windowFocusedRef.current) setVerificationRevision(value => value + 1);
      setWindowFocused(focused);
      windowFocusedRef.current = focused;
      if (focused && pendingFocusRefreshRef.current) {
        pendingFocusRefreshRef.current = false;
        refreshCoalescerRef.current.trigger();
      }
    };
    const handleFocus = () => setFocused(true);
    const handleBlur = () => setFocused(false);
    window.addEventListener("focus", handleFocus);
    window.addEventListener("blur", handleBlur);
    let cancelled = false;
    let unlisten: (() => void) | null = null;
    import("@tauri-apps/api/window").then(({ getCurrentWindow }) => {
      if (cancelled) return;
      const currentWindow = getCurrentWindow();
      currentWindow.isFocused().then(focused => {
        if (!cancelled) setFocused(focused);
      }).catch(() => {});
      currentWindow.onFocusChanged(({ payload }) => {
        setFocused(payload);
      }).then(fn => {
        if (cancelled) fn();
        else unlisten = fn;
      }).catch(() => {});
    }).catch(() => {});
    return () => {
      cancelled = true;
      window.removeEventListener("focus", handleFocus);
      window.removeEventListener("blur", handleBlur);
      unlisten?.();
    };
  }, []);
  useEffect(() => {
    if (!repoPath) return;
    let cancelled = false;
    let unlisten: (() => void) | null = null;

    api.watchRepo(repoPath).catch(() => {/* ignore - watcher is best-effort */});

    listen<api.RepoChange>("git-fs-changed", async ({payload}) => {
      if (cancelled || payload.repoPath !== repoPath) return;
      if (payload.indexOnly) {
        const index = await coveredIndex.current;
        if (index !== null && payload.generation <= index) return;
      }
      const covered = await coveredChanges.current;
      if (cancelled || (!payload.requiresFullRefresh && covered !== null && payload.generation <= covered)) return;
      if (!windowFocusedRef.current) {
        pendingFocusRefreshRef.current = true;
        return;
      }
      if (payload.requiresFullRefresh) setVerificationRevision(value => value + 1);
      refreshCoalescerRef.current.trigger();
    }).then(fn => { if (cancelled) fn(); else unlisten = fn; });

    return () => {
      cancelled = true;
      refreshCoalescerRef.current.reset();
      api.unwatchRepo().catch(() => {});
      unlisten?.();
    };
  }, [repoPath]);

  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    listen<string>("shell-refresh", event => {
      if (repoPath && sameCheckout(event.payload, repoPath)) refreshCoalescerRef.current.trigger();
    }).then(dispose => { if (cancelled) dispose(); else unlisten = dispose; });
    return () => { cancelled = true; unlisten?.(); };
  }, [repoPath]);

  const startOperation = useCallback((kind: LongRunningOperationKind, count?: number) => {
    if (operationLockRef.current || remoteOp || isBranchRemoteOperationRunning() || hookProgress || isRebaseActionRunning || isCherryPickActionRunning || isRevertActionRunning) {
      return null;
    }

    const operation: LongRunningOperation = {
      id: nextOperationIdRef.current,
      kind,
      count,
      startedAt: Date.now(),
    };
    nextOperationIdRef.current += 1;
    operationLockRef.current = operation;
    setOperationLock(operation);
    return operation;
  }, [remoteOp, hookProgress, isRebaseActionRunning, isCherryPickActionRunning, isRevertActionRunning, standaloneChanges]);

  const finishOperation = useCallback((operation: LongRunningOperation) => {
    if (operationLockRef.current?.id !== operation.id) {
      return;
    }

    operationLockRef.current = null;
    setOperationLock(null);
    if (standaloneChanges && repoPath) void invoke("shell_refresh", {repoPath}).catch(error => showToast(String(error), "error"));
  }, [standaloneChanges, repoPath, showToast]);

  const {queue: conflictQueue, resolved: resolvedConflicts, enqueue} = useConflictQueue({
    repoPath, refreshStatus, startOperation, finishOperation, showToast, coveredIndex,
    blocked: Boolean(aiResolvingPath || pullLocked || hunkActionBusy || stashBusy),
  });
  const conflictBusy = operationLock?.kind === "conflict";

  useEffect(() => {
    if (shellAction?.action !== "log" || shellAction.path !== repoPath) return;
    setCentreTab("log");
    onShellActionComplete?.();
  }, [shellAction, repoPath, onShellActionComplete]);

  const refreshSubmoduleStatus = useCallback(() => refreshStatus({throwOnError: true}), [refreshStatus]);
  const startSubmoduleOperation = useCallback(() => startOperation("submodule"), [startOperation]);
  const openSubmoduleRepository = useCallback((path: string) => onRepoSelect?.(path, true), [onRepoSelect]);
  const submoduleOperations = useSubmoduleOperations({
    repoPath, refreshStatus: refreshSubmoduleStatus, showToast,
    startOperation: startSubmoduleOperation, finishOperation, openRepository: openSubmoduleRepository,
  });

  const worktrees = useWorktreeActions(discovery, repoPath,
    Boolean(operationLock || remoteOp || branchRemoteOperation || pullLocked || stashBusy || hunkActionBusy
      || hookProgress?.phase === "running" || submoduleOperations.busy || aiResolvingPath || shellAction
      || isRebaseActionRunning || isCherryPickActionRunning || isRevertActionRunning),
    onWorktreeSelect, showToast);
  const {
    revertPendingPaths,
    stageFile: ordinaryStageFile,
    stageFiles: ordinaryStageFiles,
    unstageFile: ordinaryUnstageFile,
    unstageFiles: ordinaryUnstageFiles,
    discardFile: handleDiscardFile,
    discardFiles: handleDiscardFiles,
    discardAll: handleDiscardAll,
    confirmDiscard: handleRevertConfirm,
    cancelDiscard: handleRevertCancel,
    stageAll: ordinaryStageAll,
    unstageAll: ordinaryUnstageAll,
  } = useStagingOperations({
    directories: unversionedItems?.filter(item => item.kind === "directory").map(item => item.path),
    repoPath,
    confirmRevert,
    onSetConfirmRevert,
    refreshStatus,
    showToast,
    startOperation,
    finishOperation,
  });

  const runGitlinkStaging = (paths: string[], action: "stage" | "unstage", task: () => Promise<StagingResult>) =>
    submoduleOperations.run(paths.filter(path => submodules.some(module => module.path === path)), action, task);
  type StagingResult = Awaited<ReturnType<typeof api.stageFiles>>;
  const handleStageFiles = (paths: string[]) => paths.some(path => submodules.some(module => module.path === path))
    ? runGitlinkStaging(paths, "stage", () => api.stageFiles(repoPath!, paths)) : ordinaryStageFiles(paths);
  const handleStageFile = (path: string) => submodules.some(module => module.path === path)
    ? runGitlinkStaging([path], "stage", () => api.stageFiles(repoPath!, [path])) : ordinaryStageFile(path);
  const handleUnstageFiles = (paths: string[]) => paths.some(path => submodules.some(module => module.path === path))
    ? runGitlinkStaging(paths, "unstage", () => api.unstageFiles(repoPath!, paths)) : ordinaryUnstageFiles(paths);
  const handleUnstageFile = (path: string) => submodules.some(module => module.path === path)
    ? runGitlinkStaging([path], "unstage", () => api.unstageFile(repoPath!, path)) : ordinaryUnstageFile(path);
  const handleStageAll = () => submodules.some(module => module.unstagedGitlink)
    ? runGitlinkStaging(submodules.filter(module => module.unstagedGitlink).map(module => module.path), "stage", () => api.stageAll(repoPath!)) : ordinaryStageAll();
  const handleUnstageAll = () => submodules.some(module => module.stagedGitlink)
    ? runGitlinkStaging(submodules.filter(module => module.stagedGitlink).map(module => module.path), "unstage", () => api.unstageAll(repoPath!)) : ordinaryUnstageAll();

  const handleFileSelect = useCallback((path: string, staged: boolean) => {
    setSelectedSubmodulePath(null);
    setSelectedFile(path);
    setSelectedFileStaged(staged);
  }, []);

  const handleSubmoduleSelect = useCallback((path: string) => {
    setSelectedFile(null);
    setSelectedFileStaged(false);
    setSelectedSubmodulePath(path);
  }, []);

  const handleDismissNoDiffToolWarning = useCallback((dontShowAgain: boolean) => {
    setShowNoDiffToolWarning(false);
    if (dontShowAgain) localStorage.setItem("gitmun.hideNoDiffToolWarning", "1");
  }, []);

  const handleSelectCommitAction = useCallback(async (action: CommitPrimaryAction) => {
    if (action === commitPrimaryAction) {
      return;
    }

    const previousAction = commitPrimaryAction;
    setCommitPrimaryActionState(action);
    try {
      const settings = await api.setCommitPrimaryAction(action);
      setCommitPrimaryActionState(settings.commitPrimaryAction ?? action);
    } catch (e) {
      setCommitPrimaryActionState(previousAction);
      showToast(String(e), "error");
      appendResultLog("error", t("log.saveCommitActionFailed", { message: String(e) }), "unknown");
    }
  }, [commitPrimaryAction, showToast, t]);

  const handleHookRejectionClose = useCallback(() => {
    hookDecisionRef.current?.(false);
    hookDecisionRef.current = null;
    setHookRejection(null);
    setHookProgress(null);
  }, []);

  const handleHookRejectionBypass = useCallback(() => {
    hookDecisionRef.current?.(true);
    hookDecisionRef.current = null;
    setHookRejection(null);
  }, []);

  const runCommitRequest = useCallback(async (message: string, amend: boolean, pushAfterCommit = false) => {
    if (!repoPath) return false;
    if (standaloneChanges && (!indexSnapshot || mergeInProgress || conflictedFiles.length > 0)) {
      showToast(t("indexChanged", {ns: "shell"}), "error");
      await refreshStatus();
      return false;
    }
    if (standaloneChanges && reviewedIndexSnapshotRef.current !== indexSnapshot) {
      const reviewed = await ask(t("reviewIndex", {ns: "shell", count: stagedFiles.length}), {
        title: t("commitTitle", {ns: "shell"}),
        okLabel: t("confirmIndex", {ns: "shell"}),
        cancelLabel: t("actions.cancel"),
      });
      if (!reviewed) return false;
      reviewedIndexSnapshotRef.current = indexSnapshot;
    }
    if (rebaseInProgress) {
      showToast(t("toast.commitBlockedByRebase"), "error");
      return false;
    }
    if (cherryPickInProgress) {
      showToast(t("toast.commitBlockedByCherryPick"), "error");
      return false;
    }
    if (revertInProgress) {
      showToast(t("toast.commitBlockedByRevert"), "error");
      return false;
    }
    try {
      let skipHooks = false;
      for (;;) {
        let capturedOutput = "";
        const progress = new Channel<CommitProgressEvent>();
        progress.onmessage = event => {
          setHookProgress(current => {
            if (!current || current.operation !== "commit") return current;
            if (event.event === "output") {
              capturedOutput = `${capturedOutput}${event.text}`.slice(-1024 * 1024);
              return {...current, output: capturedOutput, outputTruncated: current.outputTruncated || event.truncated};
            }
            if (event.event === "hookStarted") {
              return {...current, hookName: event.hookName};
            }
            return current.hookName === event.hookName ? {...current, hookName: null} : current;
          });
        };
        setHookProgress({operation: "commit", startedAt: Date.now(), phase: "running", hookName: null, output: "", outputTruncated: false, expanded: false});
        type CommitOutcome = [Awaited<ReturnType<typeof api.commitChanges>>, string | null];
        const [attempt, pushSnapshot]: CommitOutcome = standaloneChanges
          ? await invoke<CommitOutcome>("shell_commit_changes", {
            request: {repoPath, message, amend, skipHooks}, expectedSnapshot: indexSnapshot, pushAfterCommit, onProgress: progress,
          })
          : [await api.commitChanges(repoPath, message, amend, progress, skipHooks), null];
        if (attempt.status === "committed") {
          const { result } = attempt;
          showToast(amend ? t("toast.amendedCommit") : t("toast.commitCreated"));
          appendResultLog(
            "success",
            amend ? t("toast.amendedLatestCommit") : t("toast.createdCommit"),
            result.backendUsed,
            undefined,
            `${result.output ?? capturedOutput}${attempt.outputTruncated ? `\n${t("commitHooks.outputTruncated")}` : ""}` || undefined,
          );
          if (skipHooks) {
            appendResultLog("info", t("log.commitHooksSkipped"), result.backendUsed);
          }
          const refresh = await refreshAfterCommit(pushAfterCommit);
          return {pushSnapshot, refresh};
        }

        setHookProgress(current => current ? {...current, phase: "awaitingDecision", hookName: attempt.hookName, output: attempt.output ?? capturedOutput, outputTruncated: Boolean(attempt.outputTruncated), expanded: true} : current);
        setHookRejection({...attempt, operation: "commit"});
        skipHooks = await new Promise<boolean>(resolve => {
          hookDecisionRef.current = resolve;
        });
        if (!skipHooks) {
          appendResultLog(
            "error",
            t("log.commitHookRejected", {
              hook: attempt.hookName,
              exitStatus: attempt.exitStatus ?? t("commitHooks.unknownExitStatus"),
            }),
            "git-cli",
            undefined,
            `${attempt.output ?? capturedOutput}${attempt.outputTruncated ? `\n${t("commitHooks.outputTruncated")}` : ""}` || undefined,
          );
          return false;
        }
      }
    } catch (e) {
      if (standaloneChanges && String(e).startsWith("shell.indexPublishFailed")) {
        setIndexPublishFailed(true);
        appendResultLog("error", String(e), "git-cli");
        return false;
      }
      showToast(shellError(e), "error");
      if (standaloneChanges && String(e).includes("shell.indexChanged")) await refreshStatus();
      appendResultLog("error", t("log.commitFailed", { message: String(e) }), "unknown");
      return false;
    } finally {
      setHookProgress(null);
      hookDecisionRef.current = null;
    }
  }, [repoPath, rebaseInProgress, cherryPickInProgress, revertInProgress, refreshAfterCommit, refreshStatus, showToast, t, standaloneChanges, indexSnapshot, mergeInProgress, conflictedFiles.length, stagedFiles.length, shellError]);

  const handleCommit = useCallback(async (message: string, amend: boolean) => {
    const operation = startOperation("commit");
    if (!operation) {
      return false;
    }

    try {
      const committed = await runCommitRequest(message, amend);
      if (committed && standaloneChanges) {
        setTimeout(() => { void import("@tauri-apps/api/window").then(({getCurrentWindow}) => getCurrentWindow().close()); }, 0);
      }
      return Boolean(committed);
    } finally {
      finishOperation(operation);
    }
  }, [finishOperation, runCommitRequest, startOperation, standaloneChanges]);

  const handleCommitAndPush = useCallback(async (message: string, amend: boolean) => {
    const operation = startOperation("commitAndPush");
    if (!operation) {
      return false;
    }

    try {
      const committed = await runCommitRequest(message, amend, true);
      if (!committed) {
        return false;
      }
      if (standaloneChanges && repoPath) {
        if (!committed.pushSnapshot) {
          showToast(t("pushUnverified", {ns: "shell"}), "error");
          return true;
        }
        try {
          await invoke("shell_push", {repoPath, expectedSnapshot: committed.pushSnapshot});
          setTimeout(() => { void import("@tauri-apps/api/window").then(({getCurrentWindow}) => getCurrentWindow().close()); }, 0);
        } catch (error) {
          setStandalonePushPending(committed.pushSnapshot);
          showToast(`${t("commitCreatedPushFailed", {ns: "shell"})} ${shellError(error)}`, "error");
        }
        return true;
      }
      if (!committed.refresh || operationLockRef.current !== operation) return true;
      const branch = committed.refresh.branch;
      if (!branch || branch.name !== currentBranchInfo?.name || branch.upstreamStatus !== "tracked"
        || !branch.upstream || branch.upstream !== currentBranchInfo.upstream || !splitUpstreamRef(branch.upstream)) {
        showToast(t("toast.commitPushTargetChanged"), "error");
        return true;
      }
      await handlePush(undefined, operation.id);
      return true;
    } finally {
      finishOperation(operation);
    }
  }, [currentBranchInfo, standaloneChanges, repoPath, shellError, finishOperation, handlePush, runCommitRequest, showToast, startOperation, t]);

  const reportGitFailure = useCallback((error: unknown, describe: (message: string) => string) => {
    const message = localiseGitSafetyError(error, t);
    showToast(message, "error");
    appendResultLog("error", describe(message), "unknown");
  }, [showToast, t]);

  const mutationBlocked = () => {
    const kind = operationLockRef.current?.kind;
    return kind === "conflict" || kind === "submodule" || isBranchRemoteOperationRunning();
  };

  const handleStash = useCallback(() => {
    if (mutationBlocked()) return;
    if (!repoPath) return;
    if (!hasWorkingTreeChanges) {
      showToast(t("toast.noLocalChangesToStash"), "info");
      return;
    }
    setShowStashDialog(true);
  }, [repoPath, hasWorkingTreeChanges, showToast, t]);

  const handleStashConfirm = useCallback(async (opts: {
    message: string | null;
    includeUntracked: boolean;
    paths: string[];
  }) => {
    if (mutationBlocked()) return;
    if (!repoPath) return;
    try {
      const result = await api.stash(repoPath, opts.message, opts.includeUntracked, opts.paths);
      const output = result.output?.trim();
      const noChanges = output ? /no local changes to save/i.test(output) : false;
      if (noChanges) {
        showToast(t("toast.noLocalChangesToStash"), "info");
        appendResultLog("info", output ?? result.message, result.backendUsed);
      } else {
        showToast(t("toast.changesStashed"), "success");
        appendResultLog("success", output || result.message, result.backendUsed);
      }
      setShowStashDialog(false);
      await Promise.all([refreshStatus(), refreshStashes()]);
    } catch (e) {
      const message = localiseGitSafetyError(e, t);
      appendResultLog("error", t("log.stashFailed", { message }), "unknown");
      const cleanupFailed = String(e).includes("stash_saved_cleanup_failed");
      // The stash exists after these errors, so another attempt would duplicate it.
      if (cleanupFailed || /GITMUN_STASH_(?:NOT_CLEARED|SAVED_NEWER|RECOVERY)/.test(String(e))) {
        setShowStashDialog(false);
        showToast(cleanupFailed ? t("stashPush.cleanupFailed", { ns: "sidebar" }) : message, "error");
        await Promise.all([refreshStatus(), refreshStashes()]);
        return;
      }
      throw message;
    }
  }, [repoPath, refreshStatus, refreshStashes, showToast, t]);

  const handleStashApply = useCallback(async (stash: StashEntry) => {
    if (mutationBlocked()) return;
    if (!repoPath || stashBusy) return;
    setStashBusy(true);
    try {
      const result = await api.stashApply(repoPath, stash);
      showToast(result.message, "success");
      appendResultLog("success", result.message, result.backendUsed);
      await refreshStatus();
    } catch (e) {
      reportGitFailure(e, message => t("log.stashApplyFailed", { message }));
    }
    finally { setStashBusy(false); }
  }, [repoPath, stashBusy, refreshStatus, reportGitFailure, showToast, t]);

  const handleStashPop = useCallback(async (stash: StashEntry) => {
    if (mutationBlocked()) return;
    if (!repoPath || stashBusy) return;
    setStashBusy(true);
    try {
      const result = await api.stashPop(repoPath, stash);
      showToast(result.message, "success");
      appendResultLog("success", result.message, result.backendUsed);
      await Promise.all([refreshStatus(), refreshStashes()]);
    } catch (e) {
      reportGitFailure(e, message => t("log.stashPopFailed", { message }));
      // The changes may be applied even though the stash was kept.
      await Promise.all([refreshStatus(), refreshStashes()]);
    }
    finally { setStashBusy(false); }
  }, [repoPath, stashBusy, refreshStatus, refreshStashes, reportGitFailure, showToast, t]);

  const handleStashDrop = useCallback(async (stash: StashEntry) => {
    if (mutationBlocked()) return;
    if (!repoPath || stashBusy) return;
    const confirmed = await ask(buildStashDropPrompt(stash, t), {
      title: t("ask.dropStash.title"), kind: "warning", okLabel: t("actions.drop"), cancelLabel: t("actions.cancel"),
    });
    if (!confirmed) return;
    setStashBusy(true);
    try {
      const result = await api.stashDrop(repoPath, stash);
      showToast(result.message, "success");
      appendResultLog("success", result.message, result.backendUsed);
      await refreshStashes();
    } catch (e) {
      reportGitFailure(e, message => t("log.stashDropFailed", { message }));
    }
    finally { setStashBusy(false); }
  }, [repoPath, stashBusy, refreshStashes, reportGitFailure, showToast, t]);

  const handleHunkAction = useCallback(async (hunkIndex: number) => {
    if (!repoPath || !selectedFile || !diff?.version || diff.filePath !== selectedFile || hunkActionBusy || selectedSubmodule || mutationBlocked()) return;
    setHunkActionBusy(true);
    try {
      if (selectedFileStaged) {
        await api.unstageHunk(repoPath, selectedFile, hunkIndex, diff.version);
        showToast(t("toast.unstagedHunk"));
      } else {
        await api.stageHunk(repoPath, selectedFile, hunkIndex, diff.version);
        showToast(t("toast.stagedHunk"));
      }
      await refreshStatus();
      setDiffRefreshKey(prev => prev + 1);
    } catch (e) {
      showToast(localiseGitSafetyError(e, t), "error");
      setDiffRefreshKey(prev => prev + 1);
    }
    finally { setHunkActionBusy(false); }
  }, [repoPath, selectedFile, diff, selectedFileStaged, hunkActionBusy, refreshStatus, showToast, t]);

  const handleOpenCommitFileDiff = useCallback(async (filePath: string) => {
    if (!repoPath || !selectedCommitHash) return;
    try {
      const result = await api.openExternalDiff(repoPath, selectedCommitHash, filePath);
      showToast(result.message || t("toast.openedDiffFor", { file: getFileName(filePath) }));
    } catch (e) { showToast(localiseExternalToolError(e, t), "error"); }
  }, [repoPath, selectedCommitHash, showToast, t]);

  const selectedFileIsNew = !!selectedFile && !selectedFileStaged
    ? unversionedFiles.includes(selectedFile)
    : !!selectedFile && status?.stagedFiles.some(file =>
      file.path === selectedFile && isNewFileStatus(file.status),
    );
  const handleCompareCurrentFile = useCallback(async () => {
    if (!repoPath || !selectedFile || selectedSubmodule || selectedFileIsNew) return;
    try {
      const result = await api.openWorkingTreeDiff(repoPath, selectedFile, selectedFileStaged);
      showToast(result.message || t("toast.openedDiffFor", { file: getFileName(selectedFile) }));
    } catch (e) { showToast(localiseExternalToolError(e, t), "error"); }
  }, [repoPath, selectedFile, selectedSubmodule, selectedFileStaged, selectedFileIsNew, showToast, t]);

  const stashBeforeBranchSwitch = useCallback(async (targetRef: string): Promise<{ proceed: boolean; stashedRef: string | null }> => {
    if (!repoPath || !hasWorkingTreeChanges) {
      return { proceed: true, stashedRef: null };
    }

    const confirmed = await ask(
      t("ask.stashBeforeSwitch.message", { target: targetRef }),
      {
        title: t("ask.stashBeforeSwitch.title"),
        kind: "warning",
        okLabel: t("actions.stashAndSwitch"),
        cancelLabel: t("actions.cancel"),
      },
    );

    if (!confirmed) {
      return { proceed: false, stashedRef: null };
    }

    try {
      const stashResult = await api.stash(repoPath, null, false, []);
      const stashOutput = stashResult.output?.trim();
      const stashedRef = extractStashRef(stashOutput);
      const noChanges = stashOutput ? /no local changes to save/i.test(stashOutput) : false;

      if (noChanges) {
        appendResultLog("info", stashOutput ?? stashResult.message, stashResult.backendUsed);
      } else {
        appendResultLog("success", stashOutput || t("log.branchSwitchStash"), stashResult.backendUsed);
      }

      return { proceed: true, stashedRef };
    } catch (e) {
      showToast(t("toast.stashFailedBranchNotSwitched"), "error");
      appendResultLog("error", t("log.stashBeforeSwitchFailed", { message: localiseGitSafetyError(e, t) }), "unknown");
      return { proceed: false, stashedRef: null };
    }
  }, [repoPath, hasWorkingTreeChanges, showToast, t]);

  const switchRequest = useRef(0);
  useEffect(() => () => { switchRequest.current++; }, []);
  const handleSwitchBranch = useCallback(async (branchName: string) => {
    if (mutationBlocked()) return;
    if (!repoPath) return;
    // Only another switch supersedes this lookup. Background refreshes must not cancel the click.
    const request = ++switchRequest.current;
    const list = await api.getWorktrees(repoPath).catch(() => null);
    if (request !== switchRequest.current || mutationBlocked()) return;
    // Git still refuses an occupied branch when discovery is unavailable.
    const owner = list?.worktrees.find(tree => !tree.isActive && tree.branch === branchName);
    if (owner) {
      await worktrees.open(owner.path);
      return;
    }
    if (cherryPickInProgress) {
      showToast(t("toast.cannotSwitchDuringCherryPick"), "error");
      return;
    }
    if (rebaseInProgress) {
      showToast(t("toast.cannotSwitchDuringRebase"), "error");
      return;
    }
    if (mergeInProgress) {
      showToast(t("toast.cannotSwitchDuringMerge"), "error");
      return;
    }

    if (currentBranch === branchName) {
      return;
    }

    const { proceed, stashedRef } = await stashBeforeBranchSwitch(branchName);
    if (!proceed) {
      return;
    }

    try {
      const result = await runCheckoutHookOperation(progress => api.switchBranch(repoPath, branchName, progress));
      if (stashedRef) {
        showToast(t("toast.switchedWithStash", { message: result.message, stashRef: stashedRef }), "success");
      } else {
        showToast(result.message, "success");
      }
      appendResultLog("success", result.message, result.backendUsed);
      await refreshAll();
    } catch (e) {
      if (stashedRef) {
        const recoveryMessage = t("toast.switchFailedAfterStash", { stashRef: stashedRef });
        showToast(recoveryMessage, "error");
        appendResultLog("error", t("log.switchFailedAfterStash", { recoveryMessage, message: String(e) }), "unknown");
      } else if (hasWorkingTreeChanges) {
        const recoveryMessage = t("toast.switchFailedAfterGenericStash");
        showToast(recoveryMessage, "error");
        appendResultLog("error", t("log.switchFailedAfterStash", { recoveryMessage, message: String(e) }), "unknown");
      } else {
        showToast(String(e), "error");
        appendResultLog("error", t("log.switchBranchFailed", { message: String(e) }), "unknown");
      }
      await refreshStatus();
    }
  }, [repoPath, worktrees.open, cherryPickInProgress, rebaseInProgress, mergeInProgress, currentBranch, hasWorkingTreeChanges, refreshAll, refreshStatus, runCheckoutHookOperation, showToast, stashBeforeBranchSwitch, t]);

  const handleCreateBranch = useCallback(async (request: CreateBranchRequest) => {
    if (mutationBlocked()) return;
    if (!repoPath) return;
    try {
      const result = await runCheckoutHookOperation(progress => api.createBranch(request, progress));
      showToast(result.message, "success");
      appendResultLog("success", result.message, result.backendUsed);
      await refreshAll();
    } catch (e) {
      showToast(String(e), "error");
      appendResultLog("error", t("log.createBranchFailed", { message: String(e) }), "unknown");
    }
  }, [repoPath, refreshAll, runCheckoutHookOperation, showToast, t]);

  const handleDeleteBranch = useCallback(async (branchName: string) => {
    if (mutationBlocked()) return;
    if (!repoPath) return;
    const confirmed = await ask(t("ask.deleteBranch.message", { branch: branchName }), {
      title: t("ask.deleteBranch.title"), kind: "warning", okLabel: t("actions.delete"), cancelLabel: t("actions.cancel"),
    });
    if (!confirmed) return;
    try {
      const result = await api.deleteBranch({ repoPath, branchName });
      showToast(result.message, "success");
      appendResultLog("success", result.message, result.backendUsed);
      await refreshAll();
    } catch (e) {
      const message = String(e);
      const firstLine = message.split("\n", 1)[0] || message;
      const summary = firstLine === UNMERGED_BRANCH_DELETE_ERROR
        ? tGitAdvice("summaries.unmerged-branch-delete")
        : firstLine;
      const logMessage = firstLine === UNMERGED_BRANCH_DELETE_ERROR
        ? `${summary}${message.slice(UNMERGED_BRANCH_DELETE_ERROR.length)}`
        : message;
      showToast(summary, "error");
      appendResultLog("error", t("log.deleteBranchFailed", { message: logMessage }), "unknown");
    }
  }, [repoPath, refreshAll, showToast, t, tGitAdvice]);

  const handleBeginRenameBranch = useCallback((branchName: string) => {
    setRenamePendingBranch(branchName);
  }, []);

  const handleRenameBranchConfirm = useCallback(async (newName: string) => {
    if (mutationBlocked()) return;
    if (!repoPath || !renamePendingBranch) return;
    const oldName = renamePendingBranch;
    setRenamePendingBranch(null);

    try {
      const result = await api.renameBranch({ repoPath, oldName, newName });
      showToast(result.message, "success");
      appendResultLog("success", result.message, result.backendUsed);
      await refreshAll();
    } catch (e) {
      showToast(String(e), "error");
      appendResultLog("error", t("log.renameBranchFailed", { message: String(e) }), "unknown");
    }
  }, [repoPath, renamePendingBranch, refreshAll, showToast, t]);

  const handleForceDeleteBranch = useCallback(async (branchName: string) => {
    if (mutationBlocked()) return;
    if (!repoPath) return;
    const confirmed = await ask(
      t("ask.forceDeleteBranch.message", { branch: branchName }),
      { title: t("ask.forceDeleteBranch.title"), kind: "warning", okLabel: t("actions.forceDelete"), cancelLabel: t("actions.cancel") },
    );
    if (!confirmed) return;
    try {
      const result = await api.deleteBranch({ repoPath, branchName, force: true });
      showToast(result.message, "success");
      appendResultLog("success", result.message, result.backendUsed);
      await refreshAll();
    } catch (e) {
      showToast(String(e), "error");
      appendResultLog("error", t("log.forceDeleteBranchFailed", { message: String(e) }), "unknown");
    }
  }, [repoPath, refreshAll, showToast, t]);

  const handleDeleteTag = useCallback(async (tagName: string) => {
    if (mutationBlocked()) return;
    if (!repoPath) return;
    const confirmed = await ask(t("ask.deleteTag.message", { tag: tagName }), {
      title: t("ask.deleteTag.title"), kind: "warning", okLabel: t("actions.delete"), cancelLabel: t("actions.cancel"),
    });
    if (!confirmed) return;
    try {
      const result = await api.deleteTag({ repoPath, tagName });
      showToast(result.message, "success");
      appendResultLog("success", result.message, result.backendUsed);
      await refreshAll();
    } catch (e) {
      showToast(String(e), "error");
      appendResultLog("error", t("log.deleteTagFailed", { message: String(e) }), "unknown");
    }
  }, [repoPath, refreshAll, showToast, t]);

  const handleCreateTag = useCallback(async (tagName: string, message: string | null) => {
    if (mutationBlocked()) return;
    if (!repoPath) return;
    setShowCreateTagDialog(false);
    setCreateTagTarget(null);
    try {
      const result = await api.createTag({ repoPath, tagName, message, target: createTagTarget });
      showToast(result.message, "success");
      appendResultLog("success", result.message, result.backendUsed);
      await refreshAll();
    } catch (e) {
      showToast(String(e), "error");
      appendResultLog("error", t("log.createTagFailed", { message: String(e) }), "unknown");
    }
  }, [repoPath, createTagTarget, refreshAll, showToast, t]);

  const handlePushTag = useCallback(async (tagName: string) => {
    if (mutationBlocked()) return;
    if (!repoPath) return;
    const remote = remotes[0]?.name;
    if (!remote) { showToast(t("toast.noRemotesConfigured"), "error"); return; }
    try {
      const result = await runPushHookOperation((progress, skipHooks) => api.pushTag({ repoPath, remote, tagName }, progress, skipHooks));
      if (!result) return;
      showToast(result.message, "success");
      appendResultLog("success", result.message, result.backendUsed);
    } catch (e) {
      showToast(String(e), "error");
      appendResultLog("error", t("log.pushTagFailed", { message: String(e) }), "unknown");
    }
  }, [repoPath, remotes, runPushHookOperation, showToast, t]);

  const handleDeleteRemoteTag = useCallback(async (tagName: string) => {
    if (mutationBlocked()) return;
    if (!repoPath) return;
    const remote = remotes[0]?.name;
    if (!remote) { showToast(t("toast.noRemotesConfigured"), "error"); return; }
    try {
      const review = await api.reviewRemote(repoPath, remote, `refs/tags/${tagName}`, false);
      const confirmed = await ask(t("ask.deleteRemoteTag.message", { tag: tagName, remote }) + "\n" + review.oid, {
        title: t("ask.deleteRemoteTag.title"), kind: "warning", okLabel: t("actions.delete"), cancelLabel: t("actions.cancel"),
      });
      if (!confirmed) return;
      const result = await runPushHookOperation((progress, skipHooks) => api.deleteRemoteTag({ repoPath, remote, tagName, review }, progress, skipHooks));
      if (!result) return;
      showToast(result.message, "success");
      appendResultLog("success", result.message, result.backendUsed);
      await refreshAll();
    } catch (e) {
      reportGitFailure(e, message => t("log.deleteRemoteTagFailed", { message }));
    }
  }, [repoPath, remotes, refreshAll, runPushHookOperation, reportGitFailure, showToast, t]);

  const handleCreateBranchFromTag = useCallback((tagName: string) => {
    setCreateBranchFromTagName(tagName);
  }, []);

  const handleCreateTagAtCommit = useCallback((commitHash: string) => {
    setCreateTagTarget(commitHash);
    setShowCreateTagDialog(true);
  }, []);

  const handleCherryPickAtCommit = useCallback(async (commitHash: string) => {
    if (mutationBlocked()) return;
    if (!repoPath) return;
    if (mergeInProgress) {
      showToast(t("toast.cannotCherryPickDuringMerge"), "error");
      return;
    }
    if (rebaseInProgress) {
      showToast(t("toast.cannotCherryPickDuringRebase"), "error");
      return;
    }
    if (cherryPickInProgress) {
      showToast(t("toast.cherryPickAlreadyInProgress"), "error");
      return;
    }
    if (hasWorkingTreeChanges) {
      showToast(t("toast.cherryPickBlockedByChanges"), "error");
      return;
    }

    const confirmed = await ask(
      t("ask.cherryPickCommit.message", { commit: commitHash.slice(0, 7), branch: currentBranch ?? t("labels.currentBranch") }),
      { title: t("ask.cherryPickCommit.title"), kind: "warning", okLabel: t("actions.cherryPick"), cancelLabel: t("actions.cancel") },
    );
    if (!confirmed) return;

    setIsCherryPickActionRunning(true);
    try {
      const result = await api.cherryPickStart({ repoPath, commitHash });
      if (result.hasConflicts) {
        showToast(t("toast.cherryPickConflicts", { count: result.conflictedFiles.length }), "error");
        appendResultLog("error", result.message, result.backendUsed);
        setCentreTab("changes");
      } else {
        showToast(result.message, "success");
        appendResultLog("success", result.message, result.backendUsed);
      }
      await refreshAll();
    } catch (e) {
      reportGitFailure(e, message => t("log.cherryPickFailed", { message }));
    } finally {
      setIsCherryPickActionRunning(false);
    }
  }, [repoPath, mergeInProgress, rebaseInProgress, cherryPickInProgress, hasWorkingTreeChanges, currentBranch, refreshAll, reportGitFailure, showToast, t]);

  const handleDeleteRemoteBranch = useCallback(async (remote: string, branch: string) => {
    if (mutationBlocked()) return;
    if (!repoPath) return;
    try {
      const review = await api.reviewRemote(repoPath, remote, `refs/heads/${branch}`, false);
      const confirmed = await ask(t("ask.deleteRemoteBranch.message", { remote, branch }) + "\n" + review.oid, {
        title: t("ask.deleteRemoteBranch.title"), kind: "warning", okLabel: t("actions.delete"), cancelLabel: t("actions.cancel"),
      });
      if (!confirmed) return;
      const result = await runPushHookOperation((progress, skipHooks) => api.deleteRemoteBranch({ repoPath, remote, branch, review }, progress, skipHooks));
      if (!result) return;
      showToast(result.message, "success");
      appendResultLog("success", result.message, result.backendUsed);
      await refreshAll();
    } catch (e) {
      reportGitFailure(e, message => t("log.deleteRemoteBranchFailed", { message }));
    }
  }, [repoPath, refreshAll, runPushHookOperation, reportGitFailure, showToast, t]);

  const handleCheckoutRemoteBranch = useCallback(async (remoteBranchName: string) => {
    if (mutationBlocked()) return;
    if (!repoPath) return;
    if (cherryPickInProgress) {
      showToast(t("toast.cannotSwitchDuringCherryPick"), "error");
      return;
    }
    if (rebaseInProgress) {
      showToast(t("toast.cannotSwitchDuringRebase"), "error");
      return;
    }
    if (mergeInProgress) {
      showToast(t("toast.cannotSwitchDuringMerge"), "error");
      return;
    }

    const localBranchName = deriveLocalBranchName(remoteBranchName);
    if (!localBranchName) {
      showToast(t("toast.cannotCheckoutRemoteRef", { remoteBranch: remoteBranchName }), "error");
      return;
    }

    const existingLocal = branches.find(b => !b.isRemote && b.name === localBranchName);
    if (existingLocal) {
      await handleSwitchBranch(localBranchName);
      return;
    }

    const { proceed, stashedRef } = await stashBeforeBranchSwitch(remoteBranchName);
    if (!proceed) {
      return;
    }

    try {
      const result = await runCheckoutHookOperation(progress => api.createBranch({
        repoPath,
        branchName: localBranchName,
        baseRef: remoteBranchName,
        checkoutAfterCreation: true,
        trackRemote: true,
        matchTrackingBranch: true,
      }, progress));
      if (stashedRef) {
        showToast(t("toast.switchedWithStash", { message: result.message, stashRef: stashedRef }), "success");
      } else {
        showToast(result.message, "success");
      }
      appendResultLog("success", result.message, result.backendUsed);
      await refreshAll();
    } catch (e) {
      if (stashedRef) {
        const recoveryMessage = t("toast.checkoutFailedAfterStash", { stashRef: stashedRef });
        showToast(recoveryMessage, "error");
        appendResultLog("error", t("log.switchFailedAfterStash", { recoveryMessage, message: String(e) }), "unknown");
      } else {
        showToast(String(e), "error");
        appendResultLog("error", t("log.checkoutFailed", { message: String(e) }), "unknown");
      }
      await refreshStatus();
    }
  }, [repoPath, cherryPickInProgress, rebaseInProgress, mergeInProgress, branches, handleSwitchBranch, refreshAll, refreshStatus, runCheckoutHookOperation, showToast, stashBeforeBranchSwitch, t]);

  const handleAddRemote = useCallback(async (name: string, url: string) => {
    if (mutationBlocked()) return;
    if (!repoPath) return;
    setShowAddRemoteDialog(false);
    try {
      const result = await api.addRemote({ repoPath, name, url });
      showToast(result.message, "success");
      appendResultLog("success", result.message, result.backendUsed);
      await refreshAll();
    } catch (e) {
      showToast(String(e), "error");
      appendResultLog("error", t("log.addRemoteFailed", { message: String(e) }), "unknown");
    }
  }, [repoPath, refreshAll, showToast, t]);

  const handleRemoveRemote = useCallback(async (remoteName: string) => {
    if (mutationBlocked()) return;
    if (!repoPath) return;
    const confirmed = await ask(
      t("ask.removeRemote.message", { remote: remoteName }),
      { title: t("ask.removeRemote.title"), kind: "warning", okLabel: t("actions.remove"), cancelLabel: t("actions.cancel") },
    );
    if (!confirmed) return;
    try {
      const result = await api.removeRemote({ repoPath, name: remoteName });
      showToast(result.message, "success");
      appendResultLog("success", result.message, result.backendUsed);
      await refreshAll();
    } catch (e) {
      showToast(String(e), "error");
      appendResultLog("error", t("log.removeRemoteFailed", { message: String(e) }), "unknown");
    }
  }, [repoPath, refreshAll, showToast, t]);

  const handleEditRemoteConfirm = useCallback(async (newName: string, newUrl: string) => {
    if (mutationBlocked()) return;
    if (!repoPath || !editingRemote) return;
    const remote = editingRemote;
    setEditingRemote(null);
    let renamedTo: string | null = null;
    try {
      if (remote.name !== newName) {
        const result = await api.renameRemote({ repoPath, oldName: remote.name, newName });
        renamedTo = newName;
        appendResultLog("success", result.message, result.backendUsed);
      }
      const effectiveName = renamedTo ?? remote.name;
      if (remote.url !== newUrl) {
        const result = await api.setRemoteUrl({ repoPath, name: effectiveName, url: newUrl });
        appendResultLog("success", result.message, result.backendUsed);
      }
      showToast(t("toast.remoteUpdated"), "success");
      await refreshAll();
    } catch (e) {
      const failureMessage = renamedTo
        ? t("log.remoteRenamedUrlFailed", { remote: renamedTo, message: String(e) })
        : t("log.editRemoteFailed", { message: String(e) });
      showToast(failureMessage, "error");
      appendResultLog("error", failureMessage, "unknown");
      await refreshAll();
    }
  }, [repoPath, editingRemote, refreshAll, showToast, t]);

  const handlePruneRemote = useCallback(async (remoteName: string) => {
    if (mutationBlocked()) return;
    if (!repoPath) return;
    try {
      const result = await api.pruneRemote({ repoPath, name: remoteName });
      showToast(result.message, "success");
      appendResultLog("success", result.message, result.backendUsed);
      await refreshAll();
    } catch (e) {
      showToast(String(e), "error");
      appendResultLog("error", t("log.pruneRemoteFailed", { message: String(e) }), "unknown");
    }
  }, [repoPath, refreshAll, showToast, t]);

  const handleExternalDiff = useCallback(async (path: string, staged: boolean) => {
    if (status?.submodules.some(module => module.path === path)) return;
    if (!repoPath) return;
    try {
      const result = await api.openWorkingTreeDiff(repoPath, path, staged);
      showToast(result.message || t("toast.openedDiffFor", { file: getFileName(path) }));
    } catch (e) { showToast(localiseExternalToolError(e, t), "error"); }
  }, [repoPath, showToast, t]);

  const handleImportPatch = useCallback(async () => {
    if (mutationBlocked()) return;
    if (!repoPath) return;
    const selected = await open({
      multiple: false,
      directory: false,
      title: t("patch.importPickerTitle"),
      filters: [{ name: t("patch.patchFilesFilter"), extensions: ["patch", "diff"] }],
    });
    if (typeof selected !== "string") return;

    const confirmed = await ask(t("ask.importPatch.message"), {
      title: t("ask.importPatch.title"),
      kind: "warning",
      okLabel: t("actions.importPatch"),
      cancelLabel: t("actions.cancel"),
    });
    if (!confirmed) return;

    await importPatchWithRecovery(repoPath, selected, {
      checkPatchFile: api.checkPatchFile,
      importPatchFile: api.importPatchFile,
      confirmThreeWayApply: (message) => ask(t("ask.importPatchThreeWay.message", { message }), {
        title: t("ask.importPatchThreeWay.title"),
        kind: "warning",
        okLabel: t("actions.tryThreeWayApply"),
        cancelLabel: t("actions.cancel"),
      }),
      formatFailureMessage: (message) => t("log.importPatchFailed", { message }),
      formatResultMessage: (message) => localisePatchImportMessage(message, t),
      appendLog: appendResultLog,
      onApplied: async () => {
        showToast(t("toast.patchImported"), "success");
        setCentreTab("changes");
        await refreshAll();
      },
      onConflicts: async () => {
        showToast(t("toast.patchImportedWithConflicts"), "info");
        setCentreTab("changes");
        await refreshAll();
      },
      onError: (message) => showToast(message, "error"),
    });
  }, [repoPath, refreshAll, showToast, t]);

  const handleExportPatch = useCallback(async (scope: ExportPatchScope) => {
    if (!repoPath) return;

    const files = scope === "selected" ? selectedPatchFiles : undefined;
    if (scope === "selected" && (!files || files.length === 0)) {
      showToast(t("toast.noPatchChanges"), "info");
      return;
    }

    const selected = await save({
      title: t("patch.exportPickerTitle"),
      defaultPath: "changes.patch",
      filters: [{ name: t("patch.patchFilesFilter"), extensions: ["patch"] }],
    });
    if (!selected) return;

    try {
      const result = await api.exportPatchFile({ repoPath, patchPath: selected, scope, files });
      const patchName = getFileName(selected);
      showToast(t("toast.patchExported", { file: patchName }), "success");
      appendResultLog("success", t("toast.patchExported", { file: patchName }), result.backendUsed);
    } catch (e) {
      const message = String(e);
      if (message.includes(PATCH_EXPORT_NO_CHANGES)) {
        showToast(t("toast.noPatchChanges"), "info");
        appendResultLog("info", t("log.noPatchChanges"), "git-cli");
        return;
      }
      const displayMessage = localisePatchExportError(message, t);
      showToast(displayMessage, "error");
      appendResultLog("error", t("log.exportPatchFailed", { message: displayMessage }), "unknown");
    }
  }, [repoPath, selectedPatchFiles, showToast, t]);

  const handleExportCommitPatch = useCallback(async (commitHashes: string[]) => {
    if (!repoPath) return;
    if (commitHashes.length === 0) {
      showToast(t("toast.noPatchChanges"), "info");
      return;
    }

    const selected = await save({
      title: t("patch.exportPickerTitle"),
      defaultPath: "commits.patch",
      filters: [{ name: t("patch.patchFilesFilter"), extensions: ["patch"] }],
    });
    if (!selected) return;

    try {
      const result = await api.exportCommitPatchFile({ repoPath, patchPath: selected, commitHashes });
      const patchName = getFileName(selected);
      showToast(t("toast.patchExported", { file: patchName }), "success");
      appendResultLog("success", t("toast.patchExported", { file: patchName }), result.backendUsed);
    } catch (e) {
      const message = String(e);
      if (message.includes(PATCH_EXPORT_NO_CHANGES) || message.includes(PATCH_EXPORT_NO_COMMITS_SELECTED)) {
        showToast(t("toast.noPatchChanges"), "info");
        appendResultLog("info", t("log.noPatchChanges"), "git-cli");
        return;
      }
      const displayMessage = localisePatchExportError(message, t);
      showToast(displayMessage, "error");
      appendResultLog("error", t("log.exportPatchFailed", { message: displayMessage }), "unknown");
    }
  }, [repoPath, showToast, t]);

  const handleSubmoduleInit = (path: string) => { void submoduleOperations.perform(path, "initialise"); };
  const handleSubmoduleUpdate = (path: string) => { void submoduleOperations.perform(path, "checkout"); };
  const handleSubmoduleSync = (path: string) => { void submoduleOperations.perform(path, "sync"); };
  const handleSubmoduleFetch = (path: string) => { void submoduleOperations.perform(path, "fetch"); };
  const handleSubmodulePull = (path: string) => { void submoduleOperations.perform(path, "pull"); };
  const handleSubmoduleOpen = (path: string) => { void submoduleOperations.open(path); };

  const handleMergeBranch = useCallback((branchName: string) => {
    if (mutationBlocked()) return;
    if (!repoPath) return;
    if (cherryPickInProgress) {
      showToast(t("toast.cannotMergeDuringCherryPick"), "error");
      return;
    }
    if (rebaseInProgress) {
      showToast(t("toast.cannotMergeDuringRebase"), "error");
      return;
    }
    if (stagedFiles.length > 0 || unstagedFiles.length > 0 || unversionedFiles.length > 0) {
      showToast(t("toast.mergeBlockedByChanges"), "error");
      return;
    }
    setMergePendingBranch(branchName);
  }, [repoPath, cherryPickInProgress, rebaseInProgress, stagedFiles, unstagedFiles, unversionedFiles, showToast, t]);

  const handleRebaseBranch = useCallback(async (ontoBranch: string) => {
    if (mutationBlocked()) return;
    if (!repoPath) return;
    if (cherryPickInProgress) {
      showToast(t("toast.cannotRebaseDuringCherryPick"), "error");
      return;
    }
    if (mergeInProgress) {
      showToast(t("toast.cannotRebaseDuringMerge"), "error");
      return;
    }
    if (rebaseInProgress) {
      showToast(t("toast.rebaseAlreadyInProgress"), "error");
      return;
    }
    if (!currentBranch || currentBranch === ontoBranch) {
      showToast(t("toast.chooseDifferentRebaseBranch"), "error");
      return;
    }
    if (hasWorkingTreeChanges) {
      showToast(t("toast.rebaseBlockedByChanges"), "error");
      return;
    }

    const confirmed = await ask(
      t("ask.startRebase.message", { branch: currentBranch, onto: ontoBranch }),
      { title: t("ask.startRebase.title"), kind: "warning", okLabel: t("actions.rebase"), cancelLabel: t("actions.cancel") },
    );
    if (!confirmed) return;

    setIsRebaseActionRunning(true);
    try {
      const result = await runBlockingHookOperation("rebase", progress => api.rebaseStart({ repoPath, onto: ontoBranch }, progress));
      if (!result) return;
      if (result.hasConflicts) {
        showToast(t("toast.rebaseConflicts", { count: result.conflictedFiles.length }), "error");
        appendResultLog("error", result.message, result.backendUsed);
        setCentreTab("changes");
      } else {
        showToast(result.message, "success");
        appendResultLog("success", result.message, result.backendUsed);
        setRebasedBranchAwaitingPush(currentBranch);
      }
      await refreshAll();
    } catch (e) {
      await refreshAll().catch(() => undefined);
      reportGitFailure(e, message => t("log.rebaseFailed", { message }));
    } finally {
      setIsRebaseActionRunning(false);
    }
  }, [repoPath, cherryPickInProgress, mergeInProgress, rebaseInProgress, currentBranch, hasWorkingTreeChanges, refreshAll, runBlockingHookOperation, reportGitFailure, showToast, t]);

  const handleRebaseContinue = useCallback(async () => {
    if (mutationBlocked()) return;
    if (!repoPath || !rebaseInProgress) return;
    setIsRebaseActionRunning(true);
    try {
      const result = await runBlockingHookOperation("rebase", progress => api.rebaseContinue(repoPath, progress));
      if (!result) return;
      if (result.hasConflicts) {
        showToast(t("toast.rebaseConflicts", { count: result.conflictedFiles.length }), "error");
        appendResultLog("error", result.message, result.backendUsed);
        setCentreTab("changes");
      } else {
        showToast(result.message, "success");
        appendResultLog("success", result.message, result.backendUsed);
        if (!result.rebaseInProgress) {
          setRebasedBranchAwaitingPush(currentBranch);
        }
      }
      await refreshAll();
    } catch (e) {
      await refreshAll().catch(() => undefined);
      showToast(String(e), "error");
      appendResultLog("error", t("log.rebaseContinueFailed", { message: String(e) }), "unknown");
    } finally {
      setIsRebaseActionRunning(false);
    }
  }, [repoPath, rebaseInProgress, currentBranch, refreshAll, runBlockingHookOperation, showToast, t]);

  const handleRebaseAbort = useCallback(async () => {
    if (mutationBlocked()) return;
    if (!repoPath || !rebaseInProgress) return;
    const confirmed = await ask(
      t("ask.abortRebase.message"),
      { title: t("ask.abortRebase.title"), kind: "warning", okLabel: t("actions.abort"), cancelLabel: t("actions.cancel") },
    );
    if (!confirmed) return;

    setIsRebaseActionRunning(true);
    try {
      const result = await api.rebaseAbort(repoPath);
      showToast(result.message, "info");
      appendResultLog("info", result.message, result.backendUsed);
      await refreshAll();
    } catch (e) {
      showToast(String(e), "error");
      appendResultLog("error", t("log.rebaseAbortFailed", { message: String(e) }), "unknown");
    } finally {
      setIsRebaseActionRunning(false);
    }
  }, [repoPath, rebaseInProgress, refreshAll, showToast, t]);

  const handleCherryPickContinue = useCallback(async () => {
    if (mutationBlocked()) return;
    if (!repoPath || !cherryPickInProgress) return;
    setIsCherryPickActionRunning(true);
    try {
      const result = await api.cherryPickContinue(repoPath);
      if (result.hasConflicts) {
        showToast(t("toast.cherryPickConflicts", { count: result.conflictedFiles.length }), "error");
        appendResultLog("error", result.message, result.backendUsed);
        setCentreTab("changes");
      } else {
        showToast(result.message, "success");
        appendResultLog("success", result.message, result.backendUsed);
      }
      await refreshAll();
    } catch (e) {
      showToast(String(e), "error");
      appendResultLog("error", t("log.cherryPickContinueFailed", { message: String(e) }), "unknown");
    } finally {
      setIsCherryPickActionRunning(false);
    }
  }, [repoPath, cherryPickInProgress, refreshAll, showToast, t]);

  const handleCherryPickAbort = useCallback(async () => {
    if (mutationBlocked()) return;
    if (!repoPath || !cherryPickInProgress) return;
    const confirmed = await ask(
      t("ask.abortCherryPick.message"),
      { title: t("ask.abortCherryPick.title"), kind: "warning", okLabel: t("actions.abort"), cancelLabel: t("actions.cancel") },
    );
    if (!confirmed) return;

    setIsCherryPickActionRunning(true);
    try {
      const result = await api.cherryPickAbort(repoPath);
      showToast(result.message, "info");
      appendResultLog("info", result.message, result.backendUsed);
      await refreshAll();
    } catch (e) {
      showToast(String(e), "error");
      appendResultLog("error", t("log.cherryPickAbortFailed", { message: String(e) }), "unknown");
    } finally {
      setIsCherryPickActionRunning(false);
    }
  }, [repoPath, cherryPickInProgress, refreshAll, showToast, t]);

  const handleRevertAtCommit = useCallback(async (commitHash: string) => {
    if (mutationBlocked()) return;
    if (!repoPath) return;
    if (mergeInProgress) {
      showToast(t("toast.cannotRevertDuringMerge"), "error");
      return;
    }
    if (rebaseInProgress) {
      showToast(t("toast.cannotRevertDuringRebase"), "error");
      return;
    }
    if (cherryPickInProgress) {
      showToast(t("toast.cannotRevertDuringCherryPick"), "error");
      return;
    }
    if (revertInProgress) {
      showToast(t("toast.revertAlreadyInProgress"), "error");
      return;
    }
    if (hasWorkingTreeChanges) {
      showToast(t("toast.revertBlockedByChanges"), "error");
      return;
    }

    const confirmed = await ask(
      t("ask.revertCommit.message", { commit: commitHash.slice(0, 7), branch: currentBranch ?? t("labels.currentBranch") }),
      { title: t("ask.revertCommit.title"), kind: "warning", okLabel: t("actions.revert"), cancelLabel: t("actions.cancel") },
    );
    if (!confirmed) return;

    setIsRevertActionRunning(true);
    try {
      const result = await api.revertCommitStart(repoPath, commitHash);
      if (result.hasConflicts) {
        showToast(t("toast.revertConflicts", { count: result.conflictedFiles.length }), "error");
        appendResultLog("error", result.message, result.backendUsed);
        setCentreTab("changes");
      } else {
        showToast(result.message, "success");
        appendResultLog("success", result.message, result.backendUsed);
      }
      await refreshAll();
    } catch (e) {
      reportGitFailure(e, message => t("log.revertFailed", { message }));
    } finally {
      setIsRevertActionRunning(false);
    }
  }, [repoPath, mergeInProgress, rebaseInProgress, cherryPickInProgress, revertInProgress, hasWorkingTreeChanges, currentBranch, refreshAll, reportGitFailure, showToast, t]);

  const handleRevertContinue = useCallback(async () => {
    if (mutationBlocked()) return;
    if (!repoPath || !revertInProgress) return;
    setIsRevertActionRunning(true);
    try {
      const result = await api.revertContinue(repoPath);
      if (result.hasConflicts) {
        showToast(t("toast.revertConflicts", { count: result.conflictedFiles.length }), "error");
        appendResultLog("error", result.message, result.backendUsed);
        setCentreTab("changes");
      } else {
        showToast(result.message, "success");
        appendResultLog("success", result.message, result.backendUsed);
      }
      await refreshAll();
    } catch (e) {
      showToast(String(e), "error");
      appendResultLog("error", t("log.revertContinueFailed", { message: String(e) }), "unknown");
    } finally {
      setIsRevertActionRunning(false);
    }
  }, [repoPath, revertInProgress, refreshAll, showToast, t]);

  const handleRevertAbort = useCallback(async () => {
    if (mutationBlocked()) return;
    if (!repoPath || !revertInProgress) return;
    const confirmed = await ask(
      t("ask.abortRevert.message"),
      { title: t("ask.abortRevert.title"), kind: "warning", okLabel: t("actions.abort"), cancelLabel: t("actions.cancel") },
    );
    if (!confirmed) return;

    setIsRevertActionRunning(true);
    try {
      const result = await api.revertAbort(repoPath);
      showToast(result.message, "info");
      appendResultLog("info", result.message, result.backendUsed);
      await refreshAll();
    } catch (e) {
      showToast(String(e), "error");
      appendResultLog("error", t("log.revertAbortFailed", { message: String(e) }), "unknown");
    } finally {
      setIsRevertActionRunning(false);
    }
  }, [repoPath, revertInProgress, refreshAll, showToast, t]);

  const handleResetToCommit = useCallback(async (commitHash: string, mode: "soft" | "mixed") => {
    if (mutationBlocked()) return;
    if (!repoPath) return;
    const modeLabel = mode === "soft" ? t("ask.resetToCommit.softMode") : t("ask.resetToCommit.mixedMode");
    const modeDesc = mode === "soft"
      ? t("ask.resetToCommit.softDescription")
      : t("ask.resetToCommit.mixedDescription");
    const confirmed = await ask(
      t("ask.resetToCommit.message", { mode: modeLabel, commit: commitHash.slice(0, 7), description: modeDesc }),
      { title: t("ask.resetToCommit.title", { mode: modeLabel }), kind: "warning", okLabel: t("actions.reset"), cancelLabel: t("actions.cancel") },
    );
    if (!confirmed) return;
    try {
      const result = await api.resetTo(repoPath, commitHash, mode);
      showToast(result.message, "success");
      appendResultLog("success", result.message, result.backendUsed);
      await refreshAll();
    } catch (e) {
      reportGitFailure(e, message => t("log.resetFailed", { message }));
    }
  }, [repoPath, refreshAll, reportGitFailure, showToast, t]);

  const handleResetHead = useCallback(async (mode: Extract<ResetMode, "mixed" | "hard">) => {
    if (mutationBlocked()) return;
    if (!repoPath) return;
    const confirmed = await ask(
      mode === "hard" ? t("ask.resetHead.hardMessage") : t("ask.resetHead.mixedMessage"),
      {
        title: mode === "hard" ? t("ask.resetHead.hardTitle") : t("ask.resetHead.mixedTitle"),
        kind: "warning",
        okLabel: t("actions.reset"),
        cancelLabel: t("actions.cancel"),
      },
    );
    if (!confirmed) return;
    try {
      const result = await api.resetTo(repoPath, "HEAD", mode);
      showToast(result.message, "success");
      appendResultLog("success", result.message, result.backendUsed);
      await refreshAll();
    } catch (e) {
      reportGitFailure(e, message => t("log.resetFailed", { message }));
    }
  }, [repoPath, refreshAll, reportGitFailure, showToast, t]);

  const handleMergeConfirm = useCallback(async (strategy: MergeStrategy) => {
    if (mutationBlocked()) return;
    if (!repoPath || !mergePendingBranch) return;
    setMergePendingBranch(null);
    try {
      const options = {
        noFf: strategy === "no-ff",
        ffOnly: strategy === "ff-only",
      };
      const result = await runBlockingHookOperation("merge", (progress, skipHooks) => api.mergeBranch(repoPath, mergePendingBranch, options, progress, skipHooks));
      if (!result) return;
      if (result.hasConflicts) {
        showToast(t("toast.mergeConflicts", { count: result.conflictedFiles.length }), "error");
        appendResultLog("error", result.message, result.backendUsed);
      } else {
        showToast(result.message, "success");
        appendResultLog("success", result.message, result.backendUsed);
      }
      await refreshAll();
      setCentreTab("changes");
    } catch (e) {
      await refreshAll().catch(() => undefined);
      const message = localiseMergeHookRollbackError(e, t);
      showToast(message, "error");
      appendResultLog("error", t("log.mergeFailed", { message }), "unknown");
    }
  }, [repoPath, mergePendingBranch, refreshAll, runBlockingHookOperation, showToast, t]);

  const handleMergeAbort = useCallback(async () => {
    if (mutationBlocked()) return;
    if (!repoPath) return;
    const confirmed = await ask(
      t("ask.abortMerge.message"),
      { title: t("ask.abortMerge.title"), kind: "warning", okLabel: t("actions.abort"), cancelLabel: t("actions.cancel") },
    );
    if (!confirmed) return;
    try {
      const result = await api.mergeAbort(repoPath);
      showToast(result.message, "info");
      appendResultLog("info", result.message, result.backendUsed);
      await refreshAll();
    } catch (e) {
      showToast(String(e), "error");
      appendResultLog("error", t("log.mergeAbortFailed", { message: String(e) }), "unknown");
    }
  }, [repoPath, refreshAll, showToast, t]);

  const handleOpenMergeTool = useCallback(async (path: string) => {
    if (mutationBlocked()) return;
    if (!repoPath) return;
    try {
      await api.openMergeTool(repoPath, path);
    } catch (e) {
      showToast(localiseExternalToolError(e, t), "error");
    }
  }, [repoPath, showToast, t]);

  const compareCurrentFileLabel = repoDiffToolName
    ? t("labels.compareInTool", { tool: repoDiffToolName })
    : t("labels.compareInDiffTool");
  const handleShowLogSearch = useCallback(() => setCentreTab("log"), []);
  useProjectKeyboardShortcuts({
    enabled: !standaloneChanges && !worktrees.managing && worktrees.creatingFor === null,
    platform,
    selectedFile,
    isUnstaged,
    searchInputRef,
    onShowLog: handleShowLogSearch,
    onStageFile: path => { if (!pullLocked) handleStageFile(path); },
    onUnstageFile: path => { if (!pullLocked) handleUnstageFile(path); },
    onStageAll: () => { if (!pullLocked) handleStageAll(); },
    onPush: () => { if (!pullLocked) void handlePush(); },
    onFetch: () => { if (!pullLocked) void handleFetch(); },
    onPull: () => { if (!pullLocked) void handlePull(); },
    onOpenSettings: onSettingsClick,
    onRefresh: () => {
      setVerificationRevision(value => value + 1);
      return refreshAll();
    },
  });

  return (
    <>
      {!standaloneChanges && <IdentityPanel
        open={identityOpen}
        onClose={onIdentityToggle}
        localIdentity={localIdentity}
        globalIdentity={globalIdentity}
        localIdentitySaving={localIdentitySaving}
        globalIdentitySaving={globalIdentitySaving}
        onSaveLocalIdentity={handleSaveLocalIdentity}
        onSaveGlobalIdentity={handleSaveGlobalIdentity}
        onRefreshLocalIdentity={refreshLocalIdentity}
        onRefreshGlobalIdentity={refreshGlobalIdentity}
        onScopeChange={setIdentityScope}
        repoPath={repoPath}
      />}

      {!standaloneChanges && showNoDiffToolWarning && (
        <NoDiffToolWarning
          platform={platform}
          onDismiss={handleDismissNoDiffToolWarning}
          onOpenSettings={onSettingsClick}
        />
      )}

      {revertPendingPaths && (
        <ConfirmRevertDialog
          filePaths={revertPendingPaths}
          onConfirm={handleRevertConfirm}
          onCancel={handleRevertCancel}
        />
      )}

      {mergePendingBranch && (
        <MergeDialog
          sourceBranch={mergePendingBranch}
          targetBranch={currentBranch ?? t("labels.currentBranch")}
          onConfirm={handleMergeConfirm}
          onCancel={() => setMergePendingBranch(null)}
        />
      )}

      {quickPullAnalysis && <QuickPullDialog onChoose={chooseQuickPull} onCancel={cancelQuickPull} />}
      {quickPullRecovery && !remoteOp && !quickPullRecoveryBusy && <QuickPullRecoveryDialog canRestore={quickPullRecovery.canRestore} interrupted={quickPullRecovery.interrupted} onChoose={handleQuickPullRecovery} />}
      {(pullStage || quickPullRecoveryBusy) && !hookRejection && (
        <div role="status" className="quick-pull-progress">{t(`quickPull.${pullStage ?? "restoring"}`)}</div>
      )}

      {divergentPullAnalysis && (
        <DivergentPullDialog
          analysis={divergentPullAnalysis}
          onConfirm={handleDivergentPullConfirm}
          onCancel={handleDivergentPullCancel}
        />
      )}

      {pushRejectionAnalysis && (
        <PushRejectedDialog
          analysis={pushRejectionAnalysis}
          onFetch={handlePushRejectedFetch}
          onIntegrate={handlePushRejectedIntegrate}
          onPublish={handlePushRejectedPublish}
          onRepairUpstream={handlePushRejectedRepairUpstream}
          onCancel={handlePushRejectionCancel}
        />
      )}

      {upstreamDialog && upstreamDialog.repoPath === repoPath && (
        <UpstreamDialog
          key={`${upstreamDialog.repoPath}:${upstreamDialog.branch.name}:${upstreamDialog.mode}`}
          mode={upstreamDialog.mode}
          branchName={upstreamDialog.branch.name}
          remotes={remotes}
          remoteBranches={remoteBranches}
          initialUpstream={upstreamDialog.branch.upstream}
          onConfirm={handleUpstreamDialogConfirm}
          onCancel={handleUpstreamDialogCancel}
        />
      )}

      {renamePendingBranch && repoPath && (
        <RenameBranchDialog
          currentName={renamePendingBranch}
          existingBranchNames={branches.filter(b => !b.isRemote).map(b => b.name)}
          onConfirm={handleRenameBranchConfirm}
          onCancel={() => setRenamePendingBranch(null)}
        />
      )}

      {showAddRemoteDialog && repoPath && (
        <AddRemoteDialog
          existingRemoteNames={remotes.map(r => r.name)}
          onConfirm={handleAddRemote}
          onCancel={() => setShowAddRemoteDialog(false)}
        />
      )}

      {editingRemote && repoPath && (
        <EditRemoteDialog
          currentName={editingRemote.name}
          currentUrl={editingRemote.url}
          existingRemoteNames={remotes.map(r => r.name)}
          onConfirm={handleEditRemoteConfirm}
          onCancel={() => setEditingRemote(null)}
        />
      )}

      {showCreateTagDialog && repoPath && (
        <CreateTagDialog
          existingTagNames={tags.map(t => t.name)}
          targetCommit={createTagTarget}
          onConfirm={handleCreateTag}
          onCancel={() => { setShowCreateTagDialog(false); setCreateTagTarget(null); }}
        />
      )}

      {createBranchFromTagName && repoPath && (
        <CreateBranchDialog
          repoPath={repoPath}
          branches={branches}
          tags={tags}
          initialRevisionType="tag"
          initialRevision={createBranchFromTagName}
          onConfirm={handleCreateBranch}
          onCancel={() => setCreateBranchFromTagName(null)}
        />
      )}

      {showStashDialog && repoPath && (
        <StashPushDialog
          repoPath={repoPath}
          stagedFiles={stagedFiles}
          unstagedFiles={unstagedFiles}
          unversionedFiles={unversionedFiles}
          onConfirm={handleStashConfirm}
          onCancel={() => setShowStashDialog(false)}
        />
      )}

      {!standaloneChanges && repoPath && worktrees.managing && <ManageWorktreesDialog
        repoPath={repoPath} worktrees={worktrees}
        onRemoved={path => {
          // Git reports forward slashes on Windows, including for UNC paths.
          for (const recent of recentRepos) {
            if (sameCheckout(recent, path)) {
              onRemoveRecentRepo(recent);
            }
          }
        }}
        onChanged={() => { void refreshBranches(); void refreshWorktrees(); }}
      />}

      {repoPath && worktrees.creatingFor !== null && <CreateWorktreeDialog
        repoPath={repoPath} branches={branches} worktrees={worktrees}
        onCreated={(path, switchAfter, warning) => {
          if (switchAfter) worktrees.dismiss();
          else worktrees.close();
          if (warning) showToast(t("hookWarning", {ns: "worktrees", path}), "info");
          else if (!switchAfter) showToast(t("created", {ns: "worktrees", path}), "success");
          if (switchAfter) void worktrees.open(path, false, true);
          void refreshBranches();
          void refreshWorktrees();
        }}
      />}

      <div className="app__frame" style={{
        overflow: "hidden",
        display: "flex",
        flexDirection: "column",
        flex: 1,
        borderRadius: winRadius,
        border: "none",
        boxShadow: "none",
      }}>
        {!standaloneChanges && <Titlebar
          worktreeSwitcher={<WorktreeSwitcher worktrees={worktrees}/>}
          platform={platform}
          native={isNative}
          repoPath={repoPath}
          repoDisplayName={repoDisplayName}
          currentBranch={currentBranch}
          branches={branches}
          identityName={identityName}
          identityAvatarUrl={identityAvatar}
          onAboutClick={onAboutClick}
          onSettingsClick={onSettingsClick}
          onIdentityClick={onIdentityToggle}
          recentRepos={recentRepos}
          searchQuery={searchQuery}
          searchInputRef={searchInputRef}
          onSearchChange={(q) => {
            setSearchQuery(q);
            if (q) setCentreTab("log");
          }}
          onCloneClick={onCloneClick}
          onInitRepoClick={onInitRepoClick}
          onOpenExistingClick={onOpenExistingClick}
          onRepoSelect={onRepoSelect}
          onRemoveRecentRepo={onRemoveRecentRepo}
          onOpenRepoLocation={onOpenRepoLocation}
          onFetch={() => { void handleFetch(); }}
          onPull={() => { void handlePull(); }}
          onPush={() => handlePush()}
          onPushWithLease={remoteActionState.kind === "push" && currentBranchInfo?.upstreamStatus === "tracked"
            ? () => handlePush("force-with-lease")
            : undefined}
          pushLabel={remoteActionLabel}
          pushDisabled={remoteActionState.disabled}
          pushTitle={remoteActionTitle}
          onStash={handleStash}
          onReset={handleResetHead}
          onImportPatch={handleImportPatch}
          onExportPatch={handleExportPatch}
          selectedPatchExportEnabled={selectedPatchFiles.length > 0}
          remoteOp={remoteOp}
          mutationBusy={submoduleOperations.busy || conflictBusy || pullLocked}
          identityOpen={identityOpen}
          aiEnabled={aiEnabled}
          aiConfigured={aiConfigured}
          onAiWriting={() => setShowAiWriting(true)}
        />}

        {standaloneChanges && <div className="standalone-changes__header">
          <span title={repoPath}>{displayNameForRepoPath(repoPath, repoDisplayName)}</span>
          <span title={currentBranch ?? undefined}>{currentBranch}</span>
          {standalonePushPending && <button type="button" disabled={standaloneRetrying} onClick={() => {
            if (standaloneRetryingRef.current) return;
            standaloneRetryingRef.current = true;
            setStandaloneRetrying(true);
            void invoke("shell_push", {repoPath, expectedSnapshot: standalonePushPending}).then(async () => {
              standaloneRetryingRef.current = false;
              const {getCurrentWindow} = await import("@tauri-apps/api/window");
              await getCurrentWindow().close();
            }).catch(error => showToast(shellError(error), "error")).finally(() => {
              standaloneRetryingRef.current = false;
              setStandaloneRetrying(false);
            });
          }}>{t("retryPush", {ns: "shell"})}</button>}
          <button type="button" onClick={() => void invoke("open_shell_changes", {repoPath, path: selectedFile, staged: selectedFileStaged}).catch(error => showToast(String(error), "error"))}>{t("openInGitmun", {ns: "shell"})}</button>
        </div>}

        {standaloneChanges && <>
          {indexPublishFailed && <div className="standalone-changes__notice" role="alert">{t("indexPublishFailed", {ns: "shell"})}</div>}
          {statusError && <div className="standalone-changes__notice" role="alert">{statusError.includes("shell.indexChanged") ? t("indexChanged", {ns: "shell"}) : statusError}</div>}
          {(mergeInProgress || rebaseInProgress || cherryPickInProgress || revertInProgress || conflictedFiles.length > 0) && <div className="standalone-changes__notice" role="alert">{t("operationInProgress", {ns: "shell"})}</div>}
        </>}

        <div className="app__body" ref={appBodyRef}>
          {repoPath ? (
            <>
              {!standaloneChanges && !leftPaneCollapsed && (
                <>
                  <div className="app__pane app__pane--left" style={{ width: leftPaneWidth }}>
                    <div className="app__pane app__pane--left-content" inert={submoduleOperations.busy || conflictBusy || pullLocked}>
                      <Sidebar
                        worktrees={worktrees}
                        branches={branches}
                        tags={tags}
                        remotes={remotes}
                        stashes={stashes}
                        repoPath={repoPath}
                        onSwitchBranch={handleSwitchBranch}
                        onCreateBranch={handleCreateBranch}
                        onRenameBranch={handleBeginRenameBranch}
                        onDeleteBranch={handleDeleteBranch}
                        onForceDeleteBranch={handleForceDeleteBranch}
                        onPushBranch={handlePushBranch}
                        onPullBranch={handlePullBranch}
                        branchRemoteOperation={branchRemoteOperation}
                        remoteBusy={Boolean(remoteOp || operationLock || hunkActionBusy || hookProgress?.phase === "running")}
                        onPublishBranch={branch => openBranchUpstream("publish", branch)}
                        onRepairUpstream={branch => openBranchUpstream("repair", branch)}
                        onChangeUpstream={branch => openBranchUpstream("change", branch)}
                        onDeleteTag={handleDeleteTag}
                        onCreateTag={() => { setCreateTagTarget(null); setShowCreateTagDialog(true); }}
                        onPushTag={handlePushTag}
                        onDeleteRemoteTag={handleDeleteRemoteTag}
                        onCreateBranchFromTag={handleCreateBranchFromTag}
                        onMergeBranch={handleMergeBranch}
                        onRebaseBranch={handleRebaseBranch}
                        onCheckoutRemoteBranch={handleCheckoutRemoteBranch}
                        onDeleteRemoteBranch={handleDeleteRemoteBranch}
                        onAddRemote={() => setShowAddRemoteDialog(true)}
                        onFetchRemote={handleFetchSingleRemote}
                        onPruneRemote={handlePruneRemote}
                        onEditRemote={remote => setEditingRemote(remote)}
                        onRemoveRemote={handleRemoveRemote}
                        onStashApply={handleStashApply}
                        onStashPop={handleStashPop}
                        onStashDrop={handleStashDrop}
                        stashBusy={stashBusy}
                      />
                    </div>
                  </div>

                  <div
                    className={`app__left-divider ${draggingPane === "left" ? "app__left-divider--active" : ""}`}
                  >
                    <div
                      className="app__splitter"
                      onMouseDown={() => onSetDraggingPane("left")}
                      role="separator"
                      aria-label={t("labels.resizeLeftPanel")}
                    />
                    <button
                      className="app__left-pane-toggle"
                      type="button"
                      onClick={() => {
                        onSetDraggingPane(null);
                        onSetLeftPaneCollapsed(true);
                      }}
                      aria-label={t("labels.hideSidebar")}
                    >
                      <ChevLeftIcon size={14} />
                    </button>
                  </div>
                </>
              )}

              {!standaloneChanges && leftPaneCollapsed && (
                <button
                  className="app__left-divider app__left-divider--collapsed"
                  type="button"
                  onClick={() => onSetLeftPaneCollapsed(false)}
                  aria-label={t("labels.showSidebar")}
                >
                  <ChevRightIcon size={14} />
                </button>
              )}

              <div className="app__pane app__pane--centre">
                <CentrePanel
                  standaloneChanges={standaloneChanges}
                  interactionLocked={pullLocked || (standaloneChanges && (!status || Boolean(statusError) || Boolean(standalonePushPending) || indexPublishFailed || mergeInProgress || rebaseInProgress || cherryPickInProgress || revertInProgress || conflictedFiles.length > 0))}
                  repoPath={repoPath}
                  currentBranch={currentBranch}
                  stagedFiles={stagedFiles}
                  unstagedFiles={unstagedFiles}
                  unversionedFiles={unversionedFiles}
                  unversionedItems={unversionedItems}
                  submodules={standaloneChanges ? [] : submodules}
                  conflictedFiles={standaloneChanges ? [] : conflictedFiles}
                  mergeInProgress={mergeInProgress}
                  mergeHeadBranch={mergeHeadBranch}
                  mergeMessage={mergeMessage}
                  rebaseInProgress={rebaseInProgress}
                  rebaseOnto={rebaseOnto}
                  cherryPickInProgress={cherryPickInProgress}
                  cherryPickHead={cherryPickHead}
                  revertInProgress={revertInProgress}
                  revertHead={revertHead}
                  commits={visibleCommits}
                  loadMore={searching ? commitSearch.loadMore : loadMore}
                  hasMore={searching ? commitSearch.status === "paused" : hasMore}
                  loadingMore={searching ? commitSearch.status === "scanning" : logLoadingMore}
                  loadMoreError={searching ? null : logLoadMoreError}
                  pageSize={searching ? commitSearch.pageSize : logPageSize}
                  logLoading={searching ? commitSearch.status === "scanning" : logLoading}
                  logError={searching ? null : logError}
                  searching={searching}
                  searchState={searching ? commitSearch.status : undefined}
                  searchScanned={commitSearch.scannedCount}
                  searchError={commitSearch.error}
                  searchSessionKey={commitSearch.sessionKey}
                  onRestartSearch={commitSearch.restart}
                  commitMarkers={commitMarkers}
                  logScope={logScope}
                  rowStriping={rowStriping}
                  onCommitGraphVisibilityChange={handleCommitGraphVisibilityChange}
                  onLogScopeChange={setLogScope}
                  detachedHead={status?.detachedHead ?? false}
                  shallow={status?.shallow ?? false}
                  activeTab={centreTab}
                  onTabChange={setCentreTab}
                  verificationRevision={verificationRevision}
                  selectedCommitHash={selectedCommitHash}
                  onSelectCommit={setSelectedCommitHash}
                  onCreateTagAtCommit={handleCreateTagAtCommit}
                  onCherryPickAtCommit={handleCherryPickAtCommit}
                  onRevertAtCommit={handleRevertAtCommit}
                  onResetToCommit={handleResetToCommit}
                  onExportCommitPatch={handleExportCommitPatch}
                  selectedFile={selectedFile}
                  selectedSubmodulePath={selectedSubmodulePath}
                  selectedStagedFiles={selectedStagedFiles}
                  selectedUnstagedFiles={selectedUnstagedFiles}
                  onSelectedStagedFilesChange={setSelectedStagedFiles}
                  onSelectedUnstagedFilesChange={setSelectedUnstagedFiles}
                  onFileSelect={handleFileSelect}
                  onSubmoduleSelect={handleSubmoduleSelect}
                  recursiveSubmodules={submoduleOperations.recursive}
                  onRecursiveSubmodulesChange={submoduleOperations.setRecursive}
                  submoduleOperations={submoduleOperations.states}
                  onDismissSubmoduleFeedback={submoduleOperations.dismiss}
                  submoduleBusy={submoduleOperations.busy || Boolean(operationLock) || Boolean(remoteOp)}
                  onSubmodulePrepareRemote={submoduleOperations.prepare}
                  onSubmoduleApplyRemote={submoduleOperations.apply}
                  remoteUpdatePreview={submoduleOperations.preview}
                  onRemoteUpdatePreviewClose={submoduleOperations.closePreview}
                  onSubmoduleInit={handleSubmoduleInit}
                  onSubmoduleUpdate={handleSubmoduleUpdate}
                  onSubmoduleSync={handleSubmoduleSync}
                  onSubmoduleFetch={handleSubmoduleFetch}
                  onSubmodulePull={handleSubmodulePull}
                  onSubmoduleOpen={handleSubmoduleOpen}
                  onStageFile={handleStageFile}
                  onStageFiles={handleStageFiles}
                  onUnstageFile={handleUnstageFile}
                  onUnstageFiles={handleUnstageFiles}
                  onDiscardFile={handleDiscardFile}
                  onDiscardFiles={handleDiscardFiles}
                  onDiscardAll={handleDiscardAll}
                  onExternalDiff={standaloneChanges ? (path, staged) => {
                    void invoke("open_shell_changes", {repoPath, path, staged}).catch(error => showToast(String(error), "error"));
                  } : handleExternalDiff}
                  onStageAll={handleStageAll}
                  onUnstageAll={handleUnstageAll}
                  selectedCommitAction={effectiveCommitAction}
                  commitMessageRecommendedLength={commitMessageRecommendedLength}
                  allowCommitAndPush={canCommitAndPush}
                  onSelectCommitAction={handleSelectCommitAction}
                  onCommit={(message, amend, action) => {
                    if (action === "commitAndPush") {
                      return handleCommitAndPush(message, amend);
                    }
                    return handleCommit(message, amend);
                  }}
                  onMergeAbort={handleMergeAbort}
                  onRebaseContinue={handleRebaseContinue}
                  onRebaseAbort={handleRebaseAbort}
                  onCherryPickContinue={handleCherryPickContinue}
                  onCherryPickAbort={handleCherryPickAbort}
                  onRevertContinue={handleRevertContinue}
                  onRevertAbort={handleRevertAbort}
                  conflictQueue={conflictQueue}
                  resolvedConflicts={resolvedConflicts}
                  onConflictAcceptTheirs={path => enqueue(path, "theirs")}
                  onConflictAcceptOurs={path => enqueue(path, "ours")}
                  onConflictMarkResolved={path => enqueue(path, "mark")}
                  onConflictResolveWithAi={handleConflictResolveWithAi}
                  getAiConflictEligibility={getAiConflictEligibility}
                  onConflictResolveAllWithAi={handleConflictResolveAllWithAi}
                  onCancelAiConflict={handleCancelAiConflict}
                  onOpenMergeTool={handleOpenMergeTool}
                  stagingOperation={stagingOperation}
                  operationLock={operationLock}
                  hookProgress={hookProgress}
                  hookRejection={hookRejection}
                  onHookRejectionClose={handleHookRejectionClose}
                  onHookRejectionBypass={handleHookRejectionBypass}
                  isCommitting={isCommitting}
                  isRebaseActionRunning={isRebaseActionRunning}
                  isCherryPickActionRunning={isCherryPickActionRunning}
                  isRevertActionRunning={isRevertActionRunning}
                  lastCommitMessage={lastCommitMessage}
                  aiEnabled={aiEnabled}
                  aiConfigured={aiConfigured}
                  aiResolvingPath={aiResolvingPath}
                   aiConflictOperationId={aiConflictOperationId}
                   aiConflictBatchProgress={aiConflictBatchProgress}
                   aiConflictBatchFailure={aiConflictBatchFailure}
                   onSkipAiConflictBatchFailure={handleSkipAiConflictBatchFailure}
                   onStopAiConflictBatchFailure={handleStopAiConflictBatchFailure}
                 />
              </div>

              {!standaloneChanges && <div
                className={`app__splitter ${draggingPane === "right" ? "app__splitter--active" : ""}`}
                onMouseDown={() => onSetDraggingPane("right")}
                role="separator"
                aria-label={t("labels.resizeRightPanel")}
              />}

              {!standaloneChanges && <div className="app__pane app__pane--right" style={{ width: effectiveRightPaneWidth }} inert={pullLocked || conflictBusy}>
                <DiffPanel
                  mode={centreTab}
                  diff={diff}
                  loading={diffLoading}
                  selectedFile={selectedFile}
                  selectedSubmodule={selectedSubmodule}
                  selectedSubmoduleStaged={selectedFile !== null && selectedFileStaged}
                  selectedCommitHash={selectedCommitHash}
                  repoPath={repoPath}
                  commitFiles={commitFiles}
                  commitFilesLoading={commitFilesLoading}
                  compareCurrentFileLabel={compareCurrentFileLabel}
                  compareCurrentFileDisabled={selectedFileIsNew}
                  compareCurrentFileTitle={selectedFileIsNew
                    ? t("toolbar.newFileNoDiff", { ns: "diffPanel" })
                    : undefined}
                  onCompareCurrentFile={handleCompareCurrentFile}
                  onOpenCommitFileDiff={handleOpenCommitFileDiff}
                  onSelectCommit={setSelectedCommitHash}
                  hunkAction={selectedFile && !selectedSubmodule && diff?.version ? (selectedFileStaged ? "unstage" : "stage") : null}
                  hunkActionBusy={hunkActionBusy || Boolean(branchRemoteOperation)}
                  wrapLines={wrapDiffLines}
                  rowStriping={rowStriping}
                  onHunkAction={handleHunkAction}
                />
              </div>}
            </>
          ) : !standaloneChanges && (
            <div className="app__empty-state">
              <div className="app__empty-card">
                <div className="app__empty-icon">
                  <GitIcon size={20} />
                </div>
                <h1 className="app__empty-title">{t("emptyState.title")}</h1>
                <p className="app__empty-subtitle">{t("emptyState.subtitle")}</p>
                <div className="app__empty-actions">
                  <button type="button" className="app__empty-btn app__empty-btn--primary" onClick={onCloneClick}>
                    <GitIcon size={14} />
                    <span>{t("emptyState.clone")}</span>
                  </button>
                  <button type="button" className="app__empty-btn app__empty-btn--secondary" onClick={onInitRepoClick}>
                    <GitIcon size={14} />
                    <span>{t("emptyState.init")}</span>
                  </button>
                  <button type="button" className="app__empty-btn app__empty-btn--secondary" onClick={onOpenExistingClick}>
                    <FolderIcon size={14} />
                    <span>{t("emptyState.openExisting")}</span>
                  </button>
                </div>
                <EmptyRecentRepositories
                  paths={emptyStateRecentRepos}
                  displayNames={recentRepoDisplayNames}
                  onRepoSelect={onRepoSelect}
                  onRemoveRecentRepo={onRemoveRecentRepo}
                />
              </div>
            </div>
          )}
        </div>
      </div>
      {aiEnabled && aiConflictReviewItems.length > 0 && (
        <AiConflictProposalDialog
          items={aiConflictReviewItems}
          operation={aiConflictOperation}
          onApply={handleApplyAiConflictProposal}
          onRegenerate={handleRegenerateAiConflictProposal}
          onRetry={handleRetryAiConflictFile}
          onUndo={handleUndoAiConflictProposal}
          onBatchUndo={handleBatchUndoAiConflictProposal}
          onClose={handleCloseAiConflictReview}
        />
      )}
      {aiEnabled && showAiWriting && repoPath && (
        <AiWritingDialog repoPath={repoPath} onClose={() => setShowAiWriting(false)} />
      )}
    </>
  );
}
