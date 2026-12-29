import {useCallback, useState} from "react";
import {useTranslation} from "react-i18next";
import * as api from "../api/commands";
import type {LongRunningOperation, StagingOperationKind} from "../types";
import {appendResultLog} from "../utils/resultLog";
import type {ToastType} from "./useToast";

type UseStagingOperationsOptions = {
  repoPath: string | null;
  confirmRevert: boolean;
  directories?: string[];
  onSetConfirmRevert: (confirmRevert: boolean) => void;
  refreshStatus: (options?: {throwOnError?: boolean}) => Promise<void>;
  showToast: (message: string, type?: ToastType) => void;
  startOperation: (kind: StagingOperationKind, count?: number) => LongRunningOperation | null;
  finishOperation: (operation: LongRunningOperation) => void;
};

function getFileName(path: string): string {
  return path.split("/").pop() ?? path;
}

export function useStagingOperations({
  repoPath,
  confirmRevert,
  directories = [],
  onSetConfirmRevert,
  refreshStatus,
  showToast,
  startOperation,
  finishOperation,
}: UseStagingOperationsOptions) {
  const {t} = useTranslation("projectView");
  const [pending, setPending] = useState<{repo: string; paths: string[]; version: string} | null>(null);
  const revertPendingPaths = pending?.repo === repoPath ? pending.paths : null;

  const runStagingOperation = useCallback(async (
    kind: StagingOperationKind,
    count: number | undefined,
    task: () => Promise<void>,
  ) => {
    const operation = startOperation(kind, count);
    if (!operation) {
      return;
    }

    try {
      await task();
    } finally {
      finishOperation(operation);
    }
  }, [finishOperation, startOperation]);

  const stageFile = useCallback(async (path: string) => {
    if (!repoPath) return;
    await runStagingOperation("stage", 1, async () => {
      const result = await api.stageFiles(repoPath, [path]);
      showToast(t("toast.stagedFiles", {count: 1, file: getFileName(path)}));
      appendResultLog("success", t("log.stagedFiles", {count: 1, path}), result.backendUsed);
      await refreshStatus();
    }).catch(error => {
      showToast(String(error), "error");
      appendResultLog("error", t("log.stageFailed", {message: String(error)}), "unknown");
    });
  }, [repoPath, refreshStatus, runStagingOperation, showToast, t]);

  const stageFiles = useCallback(async (paths: string[]) => {
    if (!repoPath || paths.length === 0) return;
    await runStagingOperation("stage", paths.length, async () => {
      const result = await api.stageFiles(repoPath, paths);
      showToast(t("toast.stagedFiles", {count: paths.length, file: getFileName(paths[0])}));
      appendResultLog("success", t("log.stagedFiles", {count: paths.length, path: paths[0]}), result.backendUsed);
      await refreshStatus();
    }).catch(error => {
      showToast(String(error), "error");
      appendResultLog("error", t("log.stageFailed", {message: String(error)}), "unknown");
    });
  }, [repoPath, refreshStatus, runStagingOperation, showToast, t]);

  const unstageFile = useCallback(async (path: string) => {
    if (!repoPath) return;
    await runStagingOperation("unstage", 1, async () => {
      const result = await api.unstageFile(repoPath, path);
      showToast(t("toast.unstagedFiles", {count: 1, file: getFileName(path)}), "info");
      appendResultLog("info", t("log.unstagedFiles", {count: 1, path}), result.backendUsed);
      await refreshStatus();
    }).catch(error => {
      showToast(String(error), "error");
      appendResultLog("error", t("log.unstageFailed", {message: String(error)}), "unknown");
    });
  }, [repoPath, refreshStatus, runStagingOperation, showToast, t]);

  const unstageFiles = useCallback(async (paths: string[]) => {
    if (!repoPath || paths.length === 0) return;
    await runStagingOperation("unstage", paths.length, async () => {
      const result = await api.unstageFiles(repoPath, paths);
      showToast(t("toast.unstagedFiles", {count: paths.length, file: getFileName(paths[0])}), "info");
      const backendUsed = result.backendUsed ?? "unknown";
      appendResultLog("info", t("log.unstagedFiles", {count: paths.length, path: paths[0]}), backendUsed);
      await refreshStatus();
    }).catch(error => {
      showToast(String(error), "error");
      appendResultLog("error", t("log.unstageFailed", {message: String(error)}), "unknown");
    });
  }, [repoPath, refreshStatus, runStagingOperation, showToast, t]);

  const revertFiles = useCallback(async (paths: string[], version: string) => {
    if (!repoPath || paths.length === 0) return;
    await runStagingOperation("revert", paths.length, async () => {
      try {
        const result = await api.discardFiles(repoPath, paths, version);
        showToast(t("toast.revertedFiles", {count: paths.length, file: getFileName(paths[0])}), "error");
        const message = t("log.revertedFiles", {count: paths.length, path: paths[0]});
        appendResultLog(
          "info",
          result.output ? t("log.revertedFilesRecovery", {message, path: result.output}) : message,
          result.backendUsed,
        );
      } catch (error) {
        const recovery = String(error).match(/^GITMUN_DISCARD_RECOVERY:([\s\S]+)$/);
        const message = recovery ? t("toast.revertRecovery", {path: recovery[1]})
          : String(error).includes("GITMUN_DISCARD_UNSAFE")
          ? t("toast.revertUnsafe")
          : t("toast.revertFailed");
        showToast(message, "error");
        appendResultLog("error", t("log.revertFailed", {message}), "unknown");
      } finally {
        try {
          await refreshStatus({throwOnError: true});
        } catch {
          showToast(t("toast.revertRefreshFailed"), "error");
        }
      }
    });
  }, [repoPath, refreshStatus, runStagingOperation, showToast, t]);

  const prepareDiscard = useCallback(async (paths: string[], alwaysConfirm = false) => {
    if (!repoPath || !paths.length) return;
    try {
      const version = await api.previewDiscard(repoPath, paths, directories);
      if (alwaysConfirm || confirmRevert || paths.length > 1) setPending({repo: repoPath, paths, version});
      else await revertFiles(paths, version);
    } catch {
      showToast(t("toast.revertUnsafe"), "error");
    }
  }, [repoPath, directories, confirmRevert, revertFiles, showToast, t]);

  const discardFile = (path: string) => prepareDiscard([path]);
  const discardFiles = (paths: string[]) => prepareDiscard(paths);
  const discardAll = (paths: string[]) => prepareDiscard(paths, true);

  const confirmDiscard = useCallback(async (dontShowAgain: boolean) => {
    setPending(null);
    if (!pending || pending.repo !== repoPath) return;
    if (dontShowAgain) {
      onSetConfirmRevert(false);
      await api.setConfirmRevert(false).catch(() => {});
    }
    await revertFiles(pending.paths, pending.version);
  }, [onSetConfirmRevert, revertFiles, pending, repoPath]);

  const cancelDiscard = useCallback(() => setPending(null), []);

  const stageAll = useCallback(async () => {
    if (!repoPath) return;
    await runStagingOperation("stageAll", undefined, async () => {
      const result = await api.stageAll(repoPath);
      showToast(t("toast.stagedAll"));
      appendResultLog("success", t("log.stagedAll"), result.backendUsed);
      await refreshStatus();
    }).catch(error => {
      showToast(String(error), "error");
      appendResultLog("error", t("log.stageAllFailed", {message: String(error)}), "unknown");
    });
  }, [repoPath, refreshStatus, runStagingOperation, showToast, t]);

  const unstageAll = useCallback(async () => {
    if (!repoPath) return;
    await runStagingOperation("unstageAll", undefined, async () => {
      const result = await api.unstageAll(repoPath);
      showToast(t("toast.unstagedAll"), "info");
      appendResultLog("info", t("log.unstagedAll"), result.backendUsed);
      await refreshStatus();
    }).catch(error => {
      showToast(String(error), "error");
      appendResultLog("error", t("log.unstageAllFailed", {message: String(error)}), "unknown");
    });
  }, [repoPath, refreshStatus, runStagingOperation, showToast, t]);

  return {
    revertPendingPaths,
    stageFile,
    stageFiles,
    unstageFile,
    unstageFiles,
    discardFile,
    discardFiles,
    discardAll,
    confirmDiscard,
    cancelDiscard,
    stageAll,
    unstageAll,
  };
}
