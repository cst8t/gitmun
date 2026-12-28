import {useEffect, useMemo, useState} from "react";
import {getOpenWorktrees, getWorktreeStatus} from "../api/commands";
import type {WorktreeList, WorktreeStatus} from "../types";

export function useWorktreeManagement(repoPath: string, list?: WorktreeList) {
  const [statuses, setStatuses] = useState<Map<string, WorktreeStatus | null>>(new Map());
  const [open, setOpen] = useState<Set<string> | null>();
  const trees = useMemo(() => {
    const rank = (tree: WorktreeList["worktrees"][number]) => tree.isMain ? 0 : tree.isAvailable ? 1 : 2;
    return (list?.worktrees ?? []).filter(tree => !tree.isBare).sort((a,b) =>
      rank(a) - rank(b) || a.path.localeCompare(b.path));
  }, [list]);

  useEffect(() => {
    let cancelled = false;
    setStatuses(new Map());
    setOpen(undefined);
    const queue = trees.filter(tree => tree.isAvailable).sort((a,b) => Number(b.isActive) - Number(a.isActive));
    async function worker() {
      while (!cancelled) {
        const tree = queue.shift();
        if (!tree) return;
        const status = await getWorktreeStatus(repoPath, tree.path).catch(() => null);
        if (!cancelled) setStatuses(previous => new Map(previous).set(tree.path, status));
      }
    }
    void getOpenWorktrees(repoPath).then(paths => {
      if (!cancelled) setOpen(new Set(paths));
    }, () => { if (!cancelled) setOpen(null); });
    for (let i = 0; i < 3; i++) void worker();
    return () => {cancelled = true;};
  }, [repoPath, trees]);
  return {trees, statuses, open};
}
