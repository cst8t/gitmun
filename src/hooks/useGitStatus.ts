import { useState, useEffect, useCallback, useRef } from "react";
import { getRepoStatus } from "../api/commands";
import type { RepoStatus } from "../types";
import { invoke } from "@tauri-apps/api/core";

export function useGitStatus(repoPath: string | null, trackIndex = false) {
  const [status, setStatus] = useState<RepoStatus | null>(null);
  const [indexSnapshot, setIndexSnapshot] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const currentRepoRef = useRef(repoPath);
  currentRepoRef.current = repoPath;

  const fetchId = useRef(0);
  const isRunningRef = useRef(false);

  useEffect(() => {
    setStatus(null);
    setIndexSnapshot(null);
    setError(null);
  }, [repoPath]);

  const refresh = useCallback(async (options?: { silent?: boolean; throwOnError?: boolean }) => {
    const silent = options?.silent === true;
    if (!repoPath) {
      setStatus(null);
      return;
    }
    if (silent && isRunningRef.current) return;
    const myId = ++fetchId.current;
    if (trackIndex && !silent) setIndexSnapshot(null);
    if (!silent) setLoading(true);
    setError(null);
    isRunningRef.current = true;
    try {
      const before = trackIndex ? await invoke<string>("shell_index_snapshot", {repoPath}) : null;
      const s = await getRepoStatus(repoPath);
      const after = trackIndex ? await invoke<string>("shell_index_snapshot", {repoPath}) : null;
      if (trackIndex && before !== after) throw new Error("shell.indexChanged");
      if (currentRepoRef.current === repoPath && fetchId.current === myId) {
        setStatus(s);
        setIndexSnapshot(after);
      }
    } catch (e) {
      if (currentRepoRef.current === repoPath && fetchId.current === myId) {
        setIndexSnapshot(null);
        setError(String(e));
      }
      if (options?.throwOnError) throw e;
    } finally {
      isRunningRef.current = false;
      if (currentRepoRef.current === repoPath && fetchId.current === myId && !silent) {
        setLoading(false);
      }
    }
  }, [repoPath, trackIndex]);

  // The Git metadata watcher cannot detect edits to ordinary working files.
  // Limit polling to the focused standalone window.
  useEffect(() => {
    refresh();
    const handleFocus = () => refresh({ silent: true });
    window.addEventListener("focus", handleFocus);
    const timer = trackIndex ? window.setInterval(() => {
      if (document.hasFocus()) void refresh({silent: true});
    }, 5000) : undefined;
    return () => {
      window.removeEventListener("focus", handleFocus);
      window.clearInterval(timer);
    };
  }, [refresh, trackIndex]);

  return { status, loading, error, refresh, indexSnapshot };
}
