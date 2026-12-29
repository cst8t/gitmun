import {ask} from "@tauri-apps/plugin-dialog";
import {useCallback, useRef, useState} from "react";
import type {TFunction} from "i18next";
import {useTranslation} from "react-i18next";
import * as api from "../api/commands";
import type {
  BranchInfo,
  BranchRemoteOperation,
  PullAnalysis,
  PullStrategy,
  PullResult,
  PushRejectionAnalysis,
  PushRequest,
  PushResult,
} from "../types";
import {buildPushFailureDisplay} from "../utils/gitErrorDisplay";
import {localiseGitSafetyError, localiseMergeHookRollbackError} from "../utils/gitSafetyError";
import {splitUpstreamRef, type RemoteActionKind} from "../utils/remoteActionState";
import {appendResultLog} from "../utils/resultLog";
import type {ToastType} from "./useToast";

const AUTO_FETCH_TIMEOUT_MS = 90_000;

function localiseBranchRemoteError(error: unknown, branchName: string, t: TFunction<"projectView">): string {
  const rawMessage = String(error);
  const code = rawMessage.match(/GITMUN_BRANCH_[A-Z_]+/)?.[0];
  return code && t(`branchRemote.errors.${code}`, {branch: branchName, defaultValue: ""})
    || t("branchRemote.failed", {branch: branchName, message: rawMessage});
}

type UpstreamDialogMode = "publish" | "repair" | "change";

type UseRemoteOperationsOptions = {
  repoPath: string | null;
  isMutationBlocked?: (commitAndPushId?: number) => boolean;
  isBranchMutationBlocked?: () => boolean;
  currentBranchInfo: BranchInfo | null | undefined;
  remoteActionKind: RemoteActionKind;
  remoteActionTitle?: string;
  forceWithLeaseAfterRebase: boolean;
  pushFollowTags: boolean;
  refreshAll: () => Promise<void>;
  refreshAfterPush?: () => Promise<unknown>;
  showToast: (message: string, type?: ToastType) => void;
  onForcePushComplete: () => void;
  onFetchAttemptComplete?: (repoPath: string) => void;
  pushChanges: (request: PushRequest) => Promise<PushResult | null>;
  pullWithStrategy: (strategy: PullStrategy, quickPull: boolean, analysis: PullAnalysis, onStage: (stage: string) => void) => Promise<PullResult | null>;
};

export function buildPushRequestForCurrentBranch(
  repoPath: string,
  currentBranchInfo: BranchInfo | null | undefined,
  forceWithLease: boolean,
  pushFollowTags: boolean,
): PushRequest {
  const request: PushRequest = {repoPath, forceWithLease, pushFollowTags};
  if (currentBranchInfo?.upstreamStatus !== "tracked") return request;

  const upstream = splitUpstreamRef(currentBranchInfo.upstream);
  if (!upstream) return request;

  return {
    ...request,
    remote: upstream.remote,
    remoteBranch: upstream.branch,
  };
}

// Native message boxes do not scroll, so a long list would hide the buttons.
const REVIEWED_COMMIT_LIMIT = 15;

export function useRemoteOperations({
  repoPath,
  isMutationBlocked,
  isBranchMutationBlocked,
  currentBranchInfo,
  remoteActionKind,
  remoteActionTitle,
  forceWithLeaseAfterRebase,
  pushFollowTags,
  refreshAll,
  refreshAfterPush,
  showToast,
  onForcePushComplete,
  onFetchAttemptComplete,
  pushChanges,
  pullWithStrategy,
}: UseRemoteOperationsOptions) {
  const {t} = useTranslation("projectView");
  const {t: tGitAdvice} = useTranslation("gitAdvice");
  const [remoteOp, setRemoteOpState] = useState<"fetch" | "pull" | "push" | null>(null);
  const remoteOpRef = useRef<typeof remoteOp>(null);
  const setRemoteOp = useCallback((operation: typeof remoteOp) => {
    remoteOpRef.current = operation;
    setRemoteOpState(operation);
  }, []);
  const [branchRemoteOperation, setBranchRemoteOperation] = useState<BranchRemoteOperation | null>(null);
  const branchBusyRef = useRef(false);
  const isBranchRemoteOperationRunning = useCallback(() => branchBusyRef.current, []);
  const [divergentPullAnalysis, setDivergentPullAnalysis] = useState<PullAnalysis | null>(null);
  const [quickPullAnalysis, setQuickPullAnalysis] = useState<PullAnalysis | null>(null);
  const [quickPullChoice, setQuickPullChoice] = useState(false);
  const [pullStage, setPullStage] = useState<string | null>(null);
  const [pushRejectionAnalysis, setPushRejectionAnalysis] = useState<PushRejectionAnalysis | null>(null);
  const [upstreamDialog, setUpstreamDialog] = useState<{
    mode: UpstreamDialogMode;
    repoPath: string;
    branch: BranchInfo;
  } | null>(null);

  const fetchRemote = useCallback(async (remote?: string) => {
    if (!repoPath || remoteOpRef.current || isMutationBlocked?.()) return false;
    setRemoteOp("fetch");
    try {
      const result = remote ? await api.fetchRemote(repoPath, remote) : await api.fetchRemote(repoPath);
      showToast(t("toast.fetchComplete"));
      appendResultLog("success", t("toast.fetchComplete"), result.backendUsed);
      await refreshAll();
      return true;
    } catch (error) {
      showToast(String(error), "error");
      appendResultLog("error", t("log.fetchFailed", {message: String(error)}), "unknown");
      return false;
    } finally {
      onFetchAttemptComplete?.(repoPath);
      setRemoteOp(null);
    }
  }, [isMutationBlocked, onFetchAttemptComplete, repoPath, remoteOp, refreshAll, showToast, t]);

  const autoFetchRemote = useCallback(async () => {
    if (!repoPath || remoteOpRef.current || isMutationBlocked?.()) return;
    setRemoteOp("fetch");
    const fetchPromise = api.fetchRemote(repoPath);
    let timeoutId: ReturnType<typeof setTimeout>;
    try {
      const result = await Promise.race([
        fetchPromise,
        new Promise<never>((_, reject) => {
          timeoutId = setTimeout(() => reject(new Error(t("log.autoFetchTimedOut"))), AUTO_FETCH_TIMEOUT_MS);
        }),
      ]);
      appendResultLog("success", t("log.autoFetchComplete"), result.backendUsed);
      await refreshAll();
    } catch (error) {
      const message = String(error);
      appendResultLog("error", t("log.autoFetchFailed", {message}), "unknown");
    } finally {
      clearTimeout(timeoutId!);
      await fetchPromise.catch(() => undefined);
      onFetchAttemptComplete?.(repoPath);
      setRemoteOp(null);
    }
  }, [isMutationBlocked, onFetchAttemptComplete, repoPath, remoteOp, refreshAll, t]);

  const fetchSingleRemote = useCallback(async (remoteName: string) => {
    if (!repoPath || remoteOpRef.current || isMutationBlocked?.()) return;
    setRemoteOp("fetch");
    try {
      const result = await api.fetchRemote(repoPath, remoteName);
      showToast(t("toast.fetchedFrom", {remote: remoteName}), "success");
      appendResultLog("success", result.message, result.backendUsed);
      await refreshAll();
    } catch (error) {
      showToast(String(error), "error");
      appendResultLog("error", t("log.fetchRemoteFailed", {remote: remoteName, message: String(error)}), "unknown");
    } finally {
      onFetchAttemptComplete?.(repoPath);
      setRemoteOp(null);
    }
  }, [isMutationBlocked, onFetchAttemptComplete, repoPath, remoteOp, refreshAll, showToast, t]);

  const runPullWithStrategy = useCallback(async (strategy: PullStrategy, analysis: PullAnalysis, quickPull: boolean) => {
    if (!repoPath || remoteOpRef.current || isMutationBlocked?.()) return;
    setRemoteOp("pull");
    setPullStage(quickPull ? "stashing" : "pulling");
    try {
      const result = await pullWithStrategy(strategy, quickPull, analysis, stage => {
        setPullStage(stage);
        if (["stashing", "pulling", "restoring"].includes(stage)) appendResultLog("info", t(`quickPull.${stage}`), "git-cli");
      });
      if (!result) return;
      const failed = result.outcome === "pull_failed" || result.restore === "restore_failed";
      const retained = result.restore === "retained" || result.restore === "restored_retained";
      const level = failed ? "error" : retained || result.outcome === "conflicts" ? "info" : "success";
      const integration = result.outcome === "pull_failed" ? t("quickPull.pullFailed")
        : result.outcome === "conflicts" ? t("quickPull.conflicts")
        : strategy === "ff-only" ? t("toast.pullComplete") : t("toast.integrationComplete");
      const message = result.restore && (result.restore !== "restored" || failed)
        ? [integration, t(`quickPull.restoreResults.${result.restore}`)].join(" ")
        : integration;
      showToast(message, level);
      const details = [result.message, result.output, result.stashOid].filter(Boolean).join("\n");
      appendResultLog(level, message, result.backendUsed, undefined, details);
      await refreshAll();
    } catch (error) {
      const message = localiseMergeHookRollbackError(error, t);
      await refreshAll().catch(() => undefined);
      const code = String(error).match(/GITMUN_QUICK_PULL_(PENDING|CHANGED|STASH_FAILED)/)?.[1];
      showToast(code ? t(`quickPull.errors.${code}`) : message, "error");
      appendResultLog("error", t("log.pullFailed", {message}), "unknown");
    } finally {
      onFetchAttemptComplete?.(repoPath);
      setPullStage(null);
      setRemoteOp(null);
    }
  }, [isMutationBlocked, onFetchAttemptComplete, pullWithStrategy, repoPath, refreshAll, showToast, t, setRemoteOp]);

  const startPullFlow = useCallback(async (alreadyFetched = false) => {
    if (!repoPath || remoteOpRef.current || isMutationBlocked?.()) return;
    setRemoteOp("pull");
    setPullStage(alreadyFetched ? null : "fetching");
    try {
      if (!alreadyFetched) appendResultLog("info", t("quickPull.fetching"), "git-cli");
      const analysis = await api.analyzePull(repoPath, !alreadyFetched);
      if (!alreadyFetched) await refreshAll();
      setRemoteOp(null);
      setPullStage(null);
      setPushRejectionAnalysis(null);
      switch (analysis.state) {
        case "up_to_date":
          showToast(t("toast.alreadyUpToDate"), "info");
          appendResultLog("info", analysis.message, "unknown");
          return;
        case "behind_only":
        case "divergent":
          if (analysis.hasWorkingTreeChanges) setQuickPullAnalysis(analysis);
          else if (analysis.state === "divergent") { setQuickPullChoice(false); setDivergentPullAnalysis(analysis); }
          else await runPullWithStrategy("ff-only", analysis, false);
          return;
        case "ahead_only":
          showToast(analysis.message, "info");
          appendResultLog("info", analysis.message, "unknown");
          return;
        case "no_upstream":
        case "detached_head":
        case "operation_in_progress":
          showToast(analysis.message, "error");
          appendResultLog("error", analysis.message, "unknown");
      }
    } catch (error) {
      showToast(String(error), "error");
      appendResultLog("error", t("log.pullAnalysisFailed", {message: String(error)}), "unknown");
    } finally {
      setPullStage(null);
      setRemoteOp(null);
      onFetchAttemptComplete?.(repoPath);
    }
  }, [isMutationBlocked, repoPath, runPullWithStrategy, showToast, t, setRemoteOp, onFetchAttemptComplete, refreshAll]);

  const chooseQuickPull = useCallback(async (quickPull: boolean) => {
    const analysis = quickPullAnalysis;
    setQuickPullAnalysis(null);
    if (!analysis) return;
    if (analysis.state === "divergent") {
      setQuickPullChoice(quickPull);
      setDivergentPullAnalysis(analysis);
    } else await runPullWithStrategy("ff-only", analysis, quickPull);
  }, [quickPullAnalysis, runPullWithStrategy]);

  const handlePushFailure = useCallback((result: PushResult) => {
    const display = buildPushFailureDisplay(result, tGitAdvice);
    if (display.dialogRejection) {
      setPushRejectionAnalysis(display.dialogRejection);
      appendResultLog("error", display.logMessage, result.backendUsed, undefined, display.logDetails);
      return;
    }
    showToast(display.toastMessage ?? result.message, "error");
    appendResultLog("error", display.logMessage, result.backendUsed, undefined, display.logDetails);
  }, [showToast, tGitAdvice]);

  const runPushRequest = useCallback(async (
    request: PushRequest,
    successToast: string,
    failurePrefix: string,
    commitAndPushId?: number,
  ) => {
    if (!repoPath || remoteOpRef.current || isMutationBlocked?.(commitAndPushId)) return;
    setRemoteOp("push");
    try {
      const result = await pushChanges(request);
      if (!result) return;
      if (!result.success) {
        if (request.branchName) {
          const display = buildPushFailureDisplay(result, tGitAdvice);
          const message = result.rejection?.kind === "non-fast-forward"
            ? t("branchRemote.pushRejected", {branch: request.branchName})
            : t("branchRemote.failed", {branch: request.branchName, message: display.toastMessage ?? result.message});
          showToast(message, "error");
          appendResultLog("error", message, result.backendUsed, undefined, display.logDetails ?? result.output);
        } else {
          handlePushFailure(result);
          await refreshAll().catch(() => undefined);
        }
        return;
      }
      showToast(successToast);
      appendResultLog("success", request.branchName ? successToast : result.message, result.backendUsed);
      if (request.forceWithLease && forceWithLeaseAfterRebase) onForcePushComplete();
      if (!request.branchName) {
        if (commitAndPushId !== undefined && refreshAfterPush) await refreshAfterPush();
        else await refreshAll();
      }
    } catch (error) {
      const message = request.branchName
        ? localiseBranchRemoteError(error, request.branchName, t)
        : localiseGitSafetyError(error, t);
      showToast(message, "error");
      appendResultLog("error", t("log.pushFailed", {prefix: failurePrefix, message}), "unknown");
    } finally {
      if (request.branchName) await refreshAll().catch(() => undefined);
      setRemoteOp(null);
    }
  }, [tGitAdvice, forceWithLeaseAfterRebase, isMutationBlocked, handlePushFailure, onForcePushComplete, pushChanges, refreshAll, refreshAfterPush, remoteOp, repoPath, showToast, t]);

  const push = useCallback(async (mode?: "force-with-lease", commitAndPushId?: number) => {
    if (!repoPath || remoteOpRef.current || isMutationBlocked?.(commitAndPushId)) return;
    if (remoteActionKind === "publish") {
      setPushRejectionAnalysis(null);
      if (currentBranchInfo) setUpstreamDialog({mode: "publish", repoPath, branch: currentBranchInfo});
      return;
    }
    if (remoteActionKind === "repair-upstream") {
      setPushRejectionAnalysis(null);
      if (currentBranchInfo) setUpstreamDialog({mode: "repair", repoPath, branch: currentBranchInfo});
      return;
    }
    if (remoteActionKind === "detached") {
      showToast(remoteActionTitle ?? t("toast.pushDetached"), "error");
      return;
    }
    const request = buildPushRequestForCurrentBranch(repoPath, currentBranchInfo, mode === "force-with-lease", pushFollowTags);
    if (request.forceWithLease) {
      if (!request.remote || !request.remoteBranch) return;
      try {
        const review = await api.reviewRemote(repoPath, request.remote, `refs/heads/${request.remoteBranch}`, true);
        if (review.branch !== `refs/heads/${currentBranchInfo?.name}`) {
          showToast(t("rewrite.branchChanged"), "error");
          return;
        }
        const commits = review.commits ? review.commits.split("\n") : [t("rewrite.none")];
        const hidden = commits.length - REVIEWED_COMMIT_LIMIT;
        if (hidden > 0) commits.splice(REVIEWED_COMMIT_LIMIT, hidden, t("rewrite.moreCommits", {count: hidden}));
        const message = t("rewrite.message", {
          remote: review.remote, destination: review.destination, oid: review.oid,
          branch: review.branch, source: review.source, commits: commits.join("\n"),
        });
        if (!await ask(message, {
          kind: "warning", title: t("rewrite.title"),
          okLabel: t("rewrite.confirm"), cancelLabel: t("actions.cancel"),
        })) return;
        request.review = review;
      } catch (error) {
        showToast(localiseGitSafetyError(error, t), "error");
        return;
      }
    }
    await runPushRequest(
      request,
      t("toast.pushComplete"),
      t("toast.pushFailed"),
      commitAndPushId,
    );
  }, [isMutationBlocked, currentBranchInfo, pushFollowTags, remoteActionKind, remoteActionTitle, remoteOp, repoPath, runPushRequest, showToast, t]);

  const beginBranchOperation = useCallback((branch: BranchInfo, kind: BranchRemoteOperation["kind"]) => {
    if (!repoPath || remoteOpRef.current || branchBusyRef.current || isMutationBlocked?.() || isBranchMutationBlocked?.()) return false;
    branchBusyRef.current = true;
    setBranchRemoteOperation({repoPath, branchName: branch.name, kind, startedAt: Date.now()});
    return true;
  }, [repoPath, isMutationBlocked, isBranchMutationBlocked]);

  const finishBranchOperation = useCallback(() => {
    branchBusyRef.current = false;
    setBranchRemoteOperation(null);
  }, []);

  const openUpstreamDialog = useCallback((mode: UpstreamDialogMode, branch = currentBranchInfo) => {
    if (!repoPath || !branch || remoteOpRef.current || branchBusyRef.current || isMutationBlocked?.() || isBranchMutationBlocked?.()) return;
    setPushRejectionAnalysis(null);
    setUpstreamDialog({mode, repoPath, branch});
  }, [repoPath, currentBranchInfo, isMutationBlocked, isBranchMutationBlocked]);

  const confirmUpstream = useCallback(async (selection: {remote: string; remoteBranch: string}) => {
    if (!upstreamDialog || upstreamDialog.repoPath !== repoPath || !beginBranchOperation(upstreamDialog.branch, upstreamDialog.mode === "publish" ? "push" : "upstream")) return;
    const {mode, branch, repoPath: targetRepoPath} = upstreamDialog;
    setUpstreamDialog(null);
    try {
      if (mode === "publish") {
        await runPushRequest({
          repoPath: targetRepoPath,
          branchName: branch.name,
          remote: selection.remote,
          remoteBranch: selection.remoteBranch,
          setUpstream: true,
          pushFollowTags,
        }, t("branchRemote.published", {branch: branch.name}), t("toast.publishFailed"));
        return;
      }
      setRemoteOp("push");
      const result = await api.setBranchUpstream({
        repoPath: targetRepoPath,
        branchName: branch.name,
        remote: selection.remote,
        remoteBranch: selection.remoteBranch,
      });
      const message = t("branchRemote.upstreamChanged", {branch: branch.name});
      showToast(message);
      appendResultLog("success", message, result.backendUsed);
    } catch (error) {
      const message = localiseBranchRemoteError(error, branch.name, t);
      showToast(message, "error");
      appendResultLog("error", message, "unknown");
    } finally {
      if (mode !== "publish") await refreshAll().catch(() => undefined);
      setRemoteOp(null);
      finishBranchOperation();
    }
  }, [beginBranchOperation, finishBranchOperation, repoPath, pushFollowTags, refreshAll, runPushRequest, setRemoteOp, showToast, t, upstreamDialog]);

  const pushBranch = useCallback(async (branch: BranchInfo) => {
    if (branch.isCurrent) return push();
    if (branch.upstreamStatus !== "tracked") {
      openUpstreamDialog(branch.upstreamStatus === "none" ? "publish" : "repair", branch);
      return;
    }
    if (!beginBranchOperation(branch, "push") || !repoPath) return;
    try {
      await runPushRequest({repoPath, branchName: branch.name, pushFollowTags},
        t("branchRemote.pushed", {branch: branch.name}), t("toast.pushFailed"));
    } finally {
      finishBranchOperation();
    }
  }, [beginBranchOperation, finishBranchOperation, openUpstreamDialog, push, pushFollowTags, repoPath, runPushRequest, t]);

  const pullBranch = useCallback(async (branch: BranchInfo) => {
    if (branch.isCurrent) return startPullFlow();
    if (!beginBranchOperation(branch, "pull") || !repoPath) return;
    setRemoteOp("pull");
    try {
      const result = await api.pullBranch({repoPath, branchName: branch.name});
      const message = t(`branchRemote.${result.state}`, {branch: branch.name});
      showToast(message, result.state === "updated" ? "success" : "info");
      appendResultLog(result.state === "updated" ? "success" : "info", message, result.backendUsed);
    } catch (error) {
      const rawMessage = String(error);
      const message = localiseBranchRemoteError(error, branch.name, t);
      showToast(message, "error");
      appendResultLog("error", message, "unknown", undefined, rawMessage);
    } finally {
      await refreshAll().catch(() => undefined);
      onFetchAttemptComplete?.(repoPath);
      setRemoteOp(null);
      finishBranchOperation();
    }
  }, [beginBranchOperation, finishBranchOperation, onFetchAttemptComplete, refreshAll, repoPath, setRemoteOp, showToast, startPullFlow, t]);

  const confirmDivergentPull = useCallback(async (strategy: PullStrategy) => {
    const analysis = divergentPullAnalysis;
    setDivergentPullAnalysis(null);
    if (analysis) await runPullWithStrategy(strategy, analysis, quickPullChoice);
  }, [divergentPullAnalysis, quickPullChoice, runPullWithStrategy]);

  const cancelDivergentPull = useCallback(() => setDivergentPullAnalysis(null), []);
  const cancelUpstream = useCallback(() => setUpstreamDialog(null), []);
  const openPublish = useCallback(() => openUpstreamDialog("publish"), [openUpstreamDialog]);
  const openRepairUpstream = useCallback(() => openUpstreamDialog("repair"), [openUpstreamDialog]);
  const openChangeUpstream = useCallback(() => openUpstreamDialog("change"), [openUpstreamDialog]);
  const pushRejectedFetch = useCallback(async () => {
    setPushRejectionAnalysis(null);
    await fetchRemote();
  }, [fetchRemote]);
  const pushRejectedIntegrate = useCallback(async () => {
    setPushRejectionAnalysis(null);
    const remote = splitUpstreamRef(currentBranchInfo?.upstream)?.remote;
    if (await fetchRemote(remote)) await startPullFlow(Boolean(remote));
  }, [currentBranchInfo, fetchRemote, startPullFlow]);
  const cancelPushRejection = useCallback(() => setPushRejectionAnalysis(null), []);

  return {
    remoteOp,
    pullStage,
    quickPullAnalysis,
    chooseQuickPull,
    cancelQuickPull: () => setQuickPullAnalysis(null),
    divergentPullAnalysis,
    pushRejectionAnalysis,
    upstreamDialog,
    branchRemoteOperation,
    isBranchRemoteOperationRunning,
    pushBranch,
    pullBranch,
    openBranchUpstream: openUpstreamDialog,
    fetch: fetchRemote,
    autoFetch: autoFetchRemote,
    fetchSingleRemote,
    pull: startPullFlow,
    push,
    confirmDivergentPull,
    cancelDivergentPull,
    confirmUpstream,
    cancelUpstream,
    openPublish,
    openRepairUpstream,
    openChangeUpstream,
    pushRejectedFetch,
    pushRejectedIntegrate,
    pushRejectedPublish: openPublish,
    pushRejectedRepairUpstream: openRepairUpstream,
    cancelPushRejection,
  };
}
