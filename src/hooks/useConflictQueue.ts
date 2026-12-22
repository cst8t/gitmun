import {useEffect, useRef, useState, type RefObject} from "react";
import {useTranslation} from "react-i18next";
import * as api from "../api/commands";
import type {LongRunningOperation} from "../types";
import {appendResultLog} from "../utils/resultLog";
import type {ToastType} from "./useToast";

type Resolution = {path: string; side: "ours" | "theirs" | "mark"};
type Batch = {
  pending: Resolution[];
  submitted: Set<string>;
  failed: boolean;
};

type Options = {
  repoPath: string | null;
  blocked: boolean;
  refreshStatus: (options: {
    throwOnError: boolean;
    silent?: boolean;
    shouldPublish?: () => boolean;
  }) => Promise<void>;
  startOperation: (kind: "conflict") => LongRunningOperation | null;
  finishOperation: (operation: LongRunningOperation) => void;
  showToast: (message: string, type?: ToastType) => void;
  coveredIndex: RefObject<Promise<number | null>>;
};

export function useConflictQueue({
  repoPath, blocked, refreshStatus, startOperation, finishOperation, showToast, coveredIndex,
}: Options) {
  const {t} = useTranslation("projectView");
  const [queue, setQueue] = useState<string[]>([]);
  const [resolved, setResolved] = useState<ReadonlySet<string>>(new Set());
  const current = useRef<Batch | null>(null);

  useEffect(() => {
    setQueue([]);
    setResolved(new Set());
    coveredIndex.current = Promise.resolve(null);
    return () => {
      current.current = null;
    };
  }, [repoPath, coveredIndex]);

  async function drain(repo: string, batch: Batch, operation: LongRunningOperation) {
    let generation: number | null = null;
    let lastRefresh = performance.now();
    let intermediateRunning = false;
    let revision = 0;
    try {
      while (batch.pending.length && current.current === batch) {
        const {path, side} = batch.pending[0];
        try {
          const resolve = side === "mark" ? api.conflictMarkResolved
            : side === "ours" ? api.conflictAcceptOurs : api.conflictAcceptTheirs;
          const result = await resolve(repo, path);
          if (current.current !== batch) return null;
          const params = {path, file: path.split("/").pop(), count: 1};
          const key = side === "mark" ? "stagedFiles" : side === "ours" ? "acceptedOurs" : "acceptedTheirs";
          showToast(t(`toast.${key}`, params));
          appendResultLog("success", t(`log.${key}`, params), result.backendUsed);
          revision++;
          batch.pending.shift();
          setResolved(previous => new Set(previous).add(path));
        } catch (error) {
          if (current.current !== batch) return null;
          batch.failed = true;
          batch.pending.length = 0;
          const message = t("toast.conflictResolutionFailed", {path});
          showToast(message, "error");
          appendResultLog("error", [message, String(error)].join("\n"), "unknown");
        }
        if (!batch.pending.length && !batch.failed && batch.submitted.size > 1) {
          await new Promise(resolve => setTimeout(resolve, 16));
        }
        if (current.current !== batch) return null;
        if (batch.pending.length) {
          setQueue(batch.pending.map(item => item.path));
          if (!intermediateRunning && performance.now() - lastRefresh >= 2000) {
            lastRefresh = performance.now();
            intermediateRunning = true;
            const snapshot = revision;
            void refreshStatus({
              silent: true,
              throwOnError: false,
              shouldPublish: () => current.current === batch && revision === snapshot,
            }).finally(() => {intermediateRunning = false;});
          }
        } else {
          // Invalidate any outstanding snapshot before the final generation check.
          revision++;
          const beforeRead = await api.repoChangeGeneration(repo).catch(() => null);
          if (current.current !== batch) return null;
          try {
            await refreshStatus({throwOnError: true});
          } catch {
            if (current.current === batch) showToast(t("toast.conflictRefreshFailed"), "error");
            return null;
          }
          generation = beforeRead;
          lastRefresh = performance.now();
        }
      }
      return generation;
    } finally {
      if (current.current === batch) {
        current.current = null;
        setQueue([]);
        setResolved(new Set());
        finishOperation(operation);
      }
    }
  }

  function enqueue(path: string, side: Resolution["side"]) {
    if (!repoPath || blocked) return;
    const batch = current.current;
    if (batch) {
      if (batch.failed || batch.submitted.has(path)) return;
      batch.submitted.add(path);
      batch.pending.push({path, side});
      setQueue(batch.pending.map(item => item.path));
      return;
    }
    const operation = startOperation("conflict");
    if (!operation) return;
    const next = {pending: [{path, side}], submitted: new Set([path]), failed: false};
    current.current = next;
    setQueue([path]);
    coveredIndex.current = drain(repoPath, next, operation);
  }

  return {queue, resolved, enqueue};
}
