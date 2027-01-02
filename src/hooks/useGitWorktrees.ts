import {useCallback, useEffect, useMemo, useRef, useState} from "react";
import {useTranslation} from "react-i18next";
import * as api from "../api/commands";
import type {WorktreeList} from "../types";
import {appendResultLog} from "../utils/resultLog";

export function useGitWorktrees(repoPath: string | null, focused: boolean) {
  const [list, setList] = useState<WorktreeList>();
  const [failed, setFailed] = useState(false);
  const generation = useRef(0);
  const active = useRef(false);

  const refresh = useCallback(async () => {
    if (!repoPath || !active.current) return;
    const id = ++generation.current;
    try {
      const data = await api.getWorktrees(repoPath);
      if (id !== generation.current) return;
      setList(data);
      setFailed(false);
      return data;
    } catch {
      if (id !== generation.current) return;
      setFailed(true);
      return null;
    }
  }, [repoPath]);

  useEffect(() => {
    active.current = true;
    setList(undefined);
    setFailed(false);
    void refresh();
    return () => { active.current = false; generation.current++; };
  }, [refresh]);

  const wasFocused = useRef(focused);
  useEffect(() => {
    if (focused && !wasFocused.current) void refresh();
    wasFocused.current = focused;
  }, [focused, refresh]);

  const owners = useMemo(() => {
    const map = new Map<string, WorktreeList["worktrees"][number]>();
    for (const tree of list?.worktrees ?? []) {
      if (tree.branch && !tree.isActive) map.set(tree.branch, tree);
    }
    return map;
  }, [list]);

  return {list, owners, failed, refresh};
}

export function useWorktreeActions(discovery: ReturnType<typeof useGitWorktrees>, repoPath: string | null, blocked: boolean,
  onSelect: ((path: string) => void) | undefined,
  showToast: (message: string, type: "error" | "success") => void) {
  const {t} = useTranslation("worktrees");
  const {refresh} = discovery;
  const [opening, setOpening] = useState(false);
  const [dialog, setDialog] = useState<"manage" | {branch: string; returnToManager: boolean} | null>(null);
  const creatingFor = dialog && dialog !== "manage" ? dialog.branch : null;
  const pending = useRef(false);
  const blockedRef = useRef(blocked);
  blockedRef.current = blocked;
  const active = useRef(false);
  useEffect(() => {
    active.current = true;
    return () => { active.current = false; };
  }, []);

  const open = useCallback(async (target: string, newWindow = false, created = false) => {
    if (!repoPath || !onSelect || !active.current || pending.current) return;
    pending.current = true;
    setOpening(true);
    try {
      if (blockedRef.current) throw new Error("GITMUN_WORKTREE_BUSY");
      const path = await api.validateWorktree(repoPath, target);
      if (!active.current) return;
      if (blockedRef.current) throw new Error("GITMUN_WORKTREE_BUSY");
      if (newWindow) await api.openRepoInNewWindow(path);
      else onSelect(path);
    } catch (error) {
      if (!active.current) return;
      const key = created ? "createdClosed"
        : blockedRef.current ? "errors.BUSY"
        : String(error).includes("GITMUN_WORKTREE_WHITESPACE") ? "errors.WHITESPACE" : "openFailed";
      const message = t(key, {path: target});
      showToast(message, "error");
      appendResultLog("error", message, "git-cli", repoPath, String(error));
      void refresh();
    } finally {
      pending.current = false;
      if (active.current) setOpening(false);
    }
  }, [repoPath, onSelect, refresh, showToast, t]);

  const busy = blocked || opening;
  const canCreate = !!discovery.list && !busy && !discovery.failed;
  return {...discovery, open, busy, canCreate, creatingFor,
    managing: dialog === "manage",
    manage: () => setDialog("manage"),
    create: (branch = "") => setDialog({branch, returnToManager: dialog === "manage"}),
    close: () => setDialog(dialog && dialog !== "manage" && dialog.returnToManager ? "manage" : null),
    dismiss: () => setDialog(null)};
}

export type WorktreeActions = ReturnType<typeof useWorktreeActions>;
