import {useEffect, useRef, useState} from "react";
import {Channel} from "@tauri-apps/api/core";
import {open} from "@tauri-apps/plugin-dialog";
import {useTranslation} from "react-i18next";
import {createWorktree} from "../../api/commands";
import {appendResultLog} from "../../utils/resultLog";
import type {BranchInfo, CreateWorktreeRequest, GitHookFailure, GitHookProgressEvent} from "../../types";
import type {WorktreeActions} from "../../hooks/useGitWorktrees";
import {getBranchNameError} from "../../utils/branchValidation";
import {FolderIcon} from "../icons";

export function suggestedLocation(main: string, branch: string) {
  const suffix = branch.replace(/[<>:"/\\|?*\x00-\x1f]+/g, "-").replace(/[. ]+$/, "");
  return suffix ? main + "-" + suffix : "";
}

type Props = {
  repoPath: string;
  branches: BranchInfo[];
  worktrees: WorktreeActions;
  onCreated: (path: string, switchAfter: boolean, warning: GitHookFailure | null) => void;
};

export function CreateWorktreeDialog({repoPath, branches, worktrees, onCreated}: Props) {
  const {t} = useTranslation("worktrees");
  const {list, owners, busy, creatingFor, close, refresh} = worktrees;
  const dialog = useRef<HTMLDialogElement>(null);
  const available = branches.filter(b => !b.isRemote && !b.isCurrent && !owners.has(b.name));
  const [isNew, setNew] = useState(!creatingFor && !available.length);
  const [selected, setSelected] = useState(creatingFor || available[0]?.name || "");
  const [name, setName] = useState("");
  const [startPoint, setStartPoint] = useState("HEAD");
  const [custom, setCustom] = useState<string>();
  const [switchAfter, setSwitchAfter] = useState(true);
  const [saving, setSaving] = useState(false);
  const [runningHook, setRunningHook] = useState<string | null>(null);
  const [error, setError] = useState("");
  const branch = isNew ? name.trim() : selected;
  const main = list?.worktrees.find(tree => tree.isMain)?.path ?? repoPath;
  const destination = custom ?? suggestedLocation(list?.locationBase ?? main, branch);
  const nameError = isNew && getBranchNameError(branch);
  const validation = nameError ? t(nameError, {ns: "git"})
    : isNew && branches.some(b => !b.isRemote && b.name === branch) ? t("errors.EXISTS") : "";
  const valid = !validation && !!branch && !!destination.trim() && (isNew || available.some(b => b.name === selected));

  useEffect(() => {
    const modal = dialog.current!;
    modal.showModal();
    return () => modal.close();
  }, []);

  async function browse() {
    try {
      const path = await open({directory: true, multiple: false, title: t("browse")});
      if (path) setCustom(path);
    } catch { setError(t("browseFailed")); }
  }

  async function submit(event: React.FormEvent) {
    event.preventDefault();
    if (saving || busy || !valid) return;
    setSaving(true);
    setError("");
    const request: CreateWorktreeRequest = isNew
      ? {repoPath, branch, destination, mode: "new", startPoint}
      : {repoPath, branch, destination, mode: "existing"};
    let attempt;
    try {
      const progress = new Channel<GitHookProgressEvent>();
      progress.onmessage = event => {
        if (event.event === "hookStarted") setRunningHook(event.hookName);
        if (event.event === "hookFinished") setRunningHook(null);
      };
      attempt = await createWorktree(request, progress);
      if (attempt.status === "hookRejected") throw new Error(attempt.output ?? attempt.hookName);
    } catch (err) {
      const code = String(err).match(/GITMUN_WORKTREE_([A-Z]+)/)?.[1];
      const message = code ? t("errors." + code, {defaultValue: t("failed")}) : t("failed");
      setError(message);
      appendResultLog("error", message, "git-cli", repoPath, String(err));
      setRunningHook(null);
      setSaving(false);
      void refresh();
      return;
    }
    const {result, hookWarning} = attempt;
    const path = result.repoPath ?? destination;
    appendResultLog(hookWarning ? "error" : "success", t(hookWarning ? "hookWarning" : "created", {path}),
      result.backendUsed, repoPath, hookWarning?.output);
    onCreated(path, switchAfter, hookWarning);
  }

  return <dialog ref={dialog} aria-labelledby="worktree-title" className="dialog worktree-dialog"
    onCancel={event => {event.preventDefault(); if (!saving) close();}}>
    <h2 id="worktree-title" className="dialog__title">{t("create")}</h2>
    <form onSubmit={submit} onChange={() => setError("")}>
      <fieldset disabled={saving}>
        <div className="worktree-mode">
          {[false, true].map(value => <button type="button" key={String(value)} aria-pressed={isNew === value}
            onClick={() => {setNew(value); setError("");}}>{t(value ? "newBranch" : "existing")}</button>)}
        </div>
        {isNew ? <>
          <label className="dialog__field"><span className="dialog__label">{t("name")}</span>
            <input className="dialog__input" value={name} onChange={e => setName(e.target.value)} required/>
          </label>
          <label className="dialog__field"><span className="dialog__label">{t("from")}</span>
            <select className="dialog__input" value={startPoint} onChange={e => setStartPoint(e.target.value)}>
              <option value="HEAD">{t("head")}</option>
              {branches.map(b => {
                const ref = (b.isRemote ? "refs/remotes/" : "refs/heads/") + b.name;
                return <option key={ref} value={ref}>{b.name}</option>;
              })}
            </select>
          </label>
        </> : !available.length ? <p>{t("noBranches")}</p> :
          <label className="dialog__field"><span className="dialog__label">{t("branch")}</span>
            <select className="dialog__input" value={selected} onChange={e => setSelected(e.target.value)}>
              {!available.some(b => b.name === selected) && <option value={selected} disabled>{t("unavailable")}</option>}
              {available.map(b => <option key={b.name}>{b.name}</option>)}
            </select>
          </label>}
        <div className="dialog__field">
          <label htmlFor="worktree-path" className="dialog__label">{t("location")}</label>
          <div className="worktree-location">
            <input id="worktree-path" className="dialog__input" value={destination} required
              onChange={e => setCustom(e.target.value)}/>
            <button type="button" className="dialog__btn dialog__btn--cancel" title={t("browse")} aria-label={t("browse")}
              onClick={browse}><FolderIcon size={16}/></button>
          </div>
        </div>
        <label><input type="checkbox" checked={switchAfter} onChange={e => setSwitchAfter(e.target.checked)}/> {t("openAfter")}</label>
      </fieldset>
      {saving && runningHook && <div role="status">{t("runningHook", {hook: runningHook})}</div>}
      {(validation || error) && <div role="alert" className="dialog__error">{validation || error}</div>}
      <div className="dialog__actions">
        <button type="button" className="dialog__btn dialog__btn--cancel" disabled={saving} onClick={close}>{t("cancel")}</button>
        <button className="dialog__btn dialog__btn--confirm" disabled={!valid || saving || busy}>
          {t(saving ? "creating" : "create")}
        </button>
      </div>
    </form>
  </dialog>;
}
