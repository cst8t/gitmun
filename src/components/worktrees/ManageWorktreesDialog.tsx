import {useEffect, useRef, useState} from "react";
import {useTranslation} from "react-i18next";
import * as api from "../../api/commands";
import type {WorktreeActions} from "../../hooks/useGitWorktrees";
import {useWorktreeManagement} from "../../hooks/useWorktreeManagement";
import type {WorktreeInfo, WorktreeArchiveCandidate, WorktreeArchive, WorktreeArchiveOutcome, WorktreeRemoval} from "../../types";
import {appendResultLog} from "../../utils/resultLog";
import {MoreIcon} from "../icons";
import {ContextMenu, type ContextMenuItem} from "../shared/ContextMenu";

type Review =
  | {kind: "lock" | "unlock"; tree: WorktreeInfo}
  | {kind: "remove"; tree: WorktreeRemoval}
  | {kind: "archive"; candidates: WorktreeArchiveCandidate[]}
  | {kind: "restore" | "delete"; tree: WorktreeArchive};

type Props = {
  repoPath: string;
  worktrees: WorktreeActions;
  onRemoved: (path: string) => void;
  onChanged: () => void;
};

export function ManageWorktreesDialog({repoPath, worktrees, onRemoved, onChanged}: Props) {
  const {t} = useTranslation("worktrees");
  const {trees, statuses, open} = useWorktreeManagement(repoPath, worktrees.list);
  const dialog = useRef<HTMLDialogElement>(null);
  const [menu, setMenu] = useState<{x: number; y: number; items: ContextMenuItem[]}>();
  const [review, setReview] = useState<Review>();
  const [archives, setArchives] = useState<WorktreeArchive[]>();
  const [selected, setSelected] = useState<string[]>([]);
  const [outcomes, setOutcomes] = useState<WorktreeArchiveOutcome[]>([]);
  const [reason, setReason] = useState("");
  const [acknowledged, setAcknowledged] = useState(false);
  const [acknowledgedCommits, setAcknowledgedCommits] = useState(false);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<{message: string; commit?: string}>();
  const [notice, setNotice] = useState("");
  const busy = pending || worktrees.busy;
  const disabled = busy || worktrees.failed;
  const ignored = review?.kind === "remove" ? review.tree.ignored : [];
  const commits = review?.kind === "remove" ? review.tree.privateCommits : [];
  const unacknowledged = ((!!ignored.length || review?.kind === "delete") && !acknowledged)
    || (!!commits.length && !acknowledgedCommits);
  const branch = (tree: Pick<WorktreeInfo, "branch" | "head">) =>
    tree.branch ?? t("detached", {hash: tree.head?.slice(0, 8)});

  const lockText = (tree: WorktreeInfo) => tree.lockReason === "GITMUN_WORKTREE_RECONNECT"
    ? t("reconnect") : tree.lockReason;
  function failure(value: unknown) {
    const [, code, commit, path] = String(value).match(/GITMUN_WORKTREE_([A-Z]+)(?: ([a-f0-9]{40}|[a-f0-9]{64}) (.+))?/s) ?? [];
    return {message: t("errors." + code, {path, defaultValue: t("managementFailed")}), commit};
  }

  useEffect(() => {
    const modal = dialog.current!;
    modal.showModal();
    return () => modal.close();
  }, []);
  useEffect(() => {dialog.current?.querySelector("h2")?.focus();}, [review, archives]);

  function cancel() {
    if (pending) return;
    if (review) setReview(undefined);
    else if (archives) setArchives(undefined);
    else worktrees.dismiss();
  }

  async function run(action: () => Promise<void>) {
    if (busy) return;
    setError(undefined);
    setNotice("");
    setOutcomes([]);
    setPending(true);
    try {
      await action();
    } catch (e) {
      const {message, commit} = failure(e);
      setError({message, commit});
      appendResultLog("error", message, "git-cli", repoPath, String(e));
      setReview(undefined);
      void worktrees.refresh();
    } finally {
      setPending(false);
    }
  }

  function confirm() {
    if (!review || disabled || unacknowledged) return;
    void run(async () => {
      let message: string;
      if (review.kind === "archive") {
        const selection = review.candidates.filter(tree => !tree.blocker && selected.includes(tree.id));
        if (!selection.length) return;
        const results = await api.archiveWorktrees(repoPath, selection);
        setOutcomes(results);
        for (const {path, error} of results) {
          appendResultLog(error ? "error" : "success", error ? failure("GITMUN_WORKTREE_" + error).message
            : t("archived", {path}), "git-cli", repoPath, path);
        }
        setReview(undefined);
        onChanged();
        return;
      } else if (review.kind === "restore" || review.kind === "delete") {
        if (review.kind === "restore") {
          await api.restoreWorktreeRegistration(repoPath, review.tree);
          message = t("restored", {path: review.tree.path});
        } else {
          await api.deleteWorktreeArchive(repoPath, review.tree, acknowledged);
          message = t("deleted", {path: review.tree.path});
        }
        setArchives(undefined);
      } else {
        const path = review.tree.path;
        if (review.kind === "remove") {
          await api.removeWorktree(repoPath, review.tree, acknowledged || acknowledgedCommits);
          onRemoved(path);
          message = t("removed", {path});
        } else if (review.kind === "lock") {
          await api.lockWorktree(repoPath, path, reason.trim());
          message = t("lockSuccess", {path});
        } else {
          if (review.kind !== "unlock" || !review.tree.registrationId) throw new Error("GITMUN_WORKTREE_STALELOCK");
          await api.unlockWorktree(repoPath, {path, registrationId: review.tree.registrationId, lockReason: review.tree.lockReason});
          message = t("unlockSuccess", {path});
        }
      }
      setNotice(message);
      appendResultLog("success", message, "git-cli", repoPath);
      setReview(undefined);
      onChanged();
    });
  }

  function showMenu(tree: WorktreeInfo, removable: boolean, x: number, y: number) {
    if (busy) return;
    const {path, isAvailable, isLocked, isMain} = tree;
    setMenu({x, y, items: [
      {label: t("newWindow"), enabled: isAvailable, onClick: () => void worktrees.open(path, true)},
      {label: t("reveal"), enabled: isAvailable, onClick: () => void run(async () => {
        await api.openRepoLocation(await api.validateWorktree(repoPath, path), "fileExplorer");
      })},
      {label: t("copy"), onClick: () => void run(async () => {
        await navigator.clipboard.writeText(path);
        setNotice(t("copied"));
      })},
      {type: "separator"},
      {label: t(isLocked ? "unlock" : "lock"), enabled: !disabled && !isMain && (isLocked ? !!tree.registrationId : isAvailable),
        onClick: () => {
          setOutcomes([]);
          setReason("");
          setError(undefined);
          setNotice("");
          setReview({kind: isLocked ? "unlock" : "lock", tree});
        }},
      {label: t("remove"), danger: true, enabled: !disabled && removable,
        onClick: () => void run(async () => {
          setAcknowledged(false);
          setAcknowledgedCommits(false);
          setReview({kind: "remove", tree: await api.previewRemoveWorktree(repoPath, path)});
        })},
    ]});
  }

  return <dialog ref={dialog} className="dialog worktree-dialog worktree-manager" aria-labelledby="manager-heading"
    onCancel={event => {event.preventDefault(); cancel();}}>
    <header>
      <h2 id="manager-heading" tabIndex={-1} className="dialog__title">
        {review ? t(review.kind) : t(archives ? "archives" : "manage")} {!review && worktrees.list && <small>({archives?.length ?? trees.length})</small>}
      </h2>
      {!review && <button className="dialog__btn dialog__btn--cancel" disabled={busy}
        onClick={() => void run(async () => {if (archives) setArchives(await api.listArchivedWorktrees(repoPath)); else await worktrees.refresh();})}>{t("refresh")}</button>}
    </header>
    {worktrees.failed && <div role="alert" className="dialog__error">{t("errors.LIST")}</div>}
    {error && <div role="alert" className="dialog__error">
      {error.message}
      {error.commit && <code>{error.commit}</code>}
    </div>}
    {notice && <div role="status">{notice}</div>}
    {pending && <div role="status">{t("working")}</div>}
    {outcomes.length > 0 && <div className="worktree-manager__outcomes" role={outcomes.some(r => r.error) ? "alert" : "status"}>
      {outcomes.map(({path, error}) => <div key={path} className={error ? "dialog__error" : undefined}>
        {error ? <>{failure("GITMUN_WORKTREE_" + error).message}<code>{path}</code></> : t("archived", {path})}
      </div>)}
    </div>}
    {!review && archives ? <>
      <p>{t("archivesHelp")}</p>
      {!archives.length ? <p>{t("emptyArchives")}</p> : <div className="worktree-manager__list">
        {archives.map(tree => <div className="worktree-manager__row" key={tree.archiveId}>
          <div className="worktree-manager__record">
            <b>{branch(tree)}</b><code>{tree.path}</code><code>{tree.head}</code>
            <small>{new Date(tree.createdAt * 1000).toLocaleString()}</small>
          </div>
          {(["restore", "delete"] as const).map(kind => <button key={kind} className="dialog__btn dialog__btn--cancel"
            disabled={disabled} onClick={() => {
              setError(undefined);
              setAcknowledged(false);
              setReview({kind, tree});
            }}>{t(kind)}</button>)}
        </div>)}
      </div>}
      <div className="dialog__actions">
        <button className="dialog__btn dialog__btn--cancel" disabled={pending} onClick={cancel}>{t("back")}</button>
      </div>
    </> : !review ? <>
      {open === null && <div className="dialog__error">{t("errors.REGISTRY")}</div>}
      <div className="worktree-manager__list">
        {!worktrees.list && !worktrees.failed && t("loading")}
        {trees.map(tree => {
          const {path, isAvailable, isActive, isMain, isLocked} = tree;
          const status = statuses.get(path);
          const elsewhere = open?.has(path);
          const blocker = !isAvailable ? t("unavailable") : elsewhere ? t("errors.OPEN")
            : open === null ? t("errors.REGISTRY") : status === null ? t("errors.STATUS")
            : !open || !status ? t("checking") : status.removalBlockers.length ?
              t("blockers." + status.removalBlockers[0]) : "";
          const details = status && t("breakdown", {...status});
          const state = !isAvailable ? t(tree.isPrunable ? "missing" : "unavailable")
            : status === null ? t("errors.STATUS") : !status ? t("checking")
            : status.conflicts ? t("conflicts", {count: status.conflicts})
            : status.changedFiles ? t("changes", {count: status.changedFiles}) : t("clean");
          const menuAt = (x: number, y: number) =>
            showMenu(tree, !blocker && !isActive && !isMain && !isLocked, x, y);
          return <div className="worktree-manager__row" key={path} data-active={isActive}
            onContextMenu={event => {event.preventDefault(); menuAt(event.clientX, event.clientY);}}>
            <div className="worktree-manager__info" tabIndex={0} title={path}>
              <div><b>{branch(tree)}</b>
                {isMain && <small>{t("main")}</small>}
                {isActive && <small>{t("current")}</small>}
                {elsewhere && <small>{t("elsewhere")}</small>}
                {isLocked && <small>{t("locked")}</small>}
              </div>
              <code>{path}</code>
              {tree.lockReason && <span>{lockText(tree)}</span>}
              {status?.operationInProgress && <span>{t("blockers.operation")}</span>}
              {status?.removalBlockers.includes("unreachable") && <span>{t("blockers.unreachable")}</span>}
            </div>
            <span className="worktree-manager__state" tabIndex={0} title={details ?? undefined}
              data-tone={status?.conflicts || status === null ? "error" : status?.changedFiles ? "changed" : ""}>
              {state}{details && <span>{details}</span>}
            </span>
            {status === null && <button className="dialog__btn dialog__btn--cancel" disabled={busy}
              onClick={() => void worktrees.refresh()}>{t("retry")}</button>}
            {!isActive && isAvailable && <button className="dialog__btn dialog__btn--cancel" disabled={disabled}
              aria-label={t("openPath", {path})} onClick={() => {
                worktrees.dismiss();
                void worktrees.open(path);
              }}>{t("switch")}</button>}
            <button className="dialog__btn dialog__btn--cancel" aria-haspopup="menu" disabled={busy}
              title={blocker ? t("blocked", {reason: blocker}) : t("actions", {path})}
              aria-label={t("actions", {path})} onClick={event => {
                const rect = event.currentTarget.getBoundingClientRect();
                menuAt(rect.left, rect.bottom);
              }}><MoreIcon/></button>
          </div>;
        })}
      </div>
      <div className="dialog__actions">
        <div className="worktree-manager__buttons">
          <button className="dialog__btn dialog__btn--cancel" disabled={disabled || !open || !worktrees.list}
            onClick={() => void run(async () => {
              setSelected([]);
              setReview({kind: "archive", candidates: await api.previewArchiveWorktrees(repoPath)});
            })}>{t("archiveMenu")}</button>
          <button className="dialog__btn dialog__btn--cancel" disabled={busy}
            onClick={() => void run(async () => setArchives(await api.listArchivedWorktrees(repoPath)))}>
            {t("archives")}
          </button>
        </div>
        <div className="worktree-manager__buttons">
          <button className="dialog__btn dialog__btn--confirm" disabled={busy || !worktrees.canCreate}
            onClick={() => worktrees.create()}>{t("new")}</button>
          <button className="dialog__btn dialog__btn--cancel" disabled={pending} onClick={cancel}>{t("close")}</button>
        </div>
      </div>
    </> : <>
      <div className="worktree-manager__review">
        {review.kind === "archive" ? <>
          <p>{t(review.candidates.length ? "archiveWarning" : "nothing")}</p>
          {review.candidates.map(tree => {
            const blocked = tree.blocker && failure("GITMUN_WORKTREE_" + tree.blocker);
            return <label className="worktree-manager__candidate" key={tree.id}>
              <input type="checkbox" disabled={pending || !!blocked} checked={selected.includes(tree.id)}
                onChange={event => setSelected(event.target.checked ? [...selected, tree.id] : selected.filter(id => id !== tree.id))}/>
              <span><b>{branch(tree)}</b><code>{tree.path}</code><code>{tree.head}</code>
                {blocked && <span className="dialog__error">{blocked.message}{blocked.commit && <code>{blocked.commit}</code>}</span>}
              </span>
            </label>;
          })}
        </> : <>
          <div><b>{branch(review.tree)}</b><code>{review.tree.path}</code>
            {"archiveId" in review.tree && <><code>{review.tree.head}</code><code>{t("archiveId", {id: review.tree.archiveId})}</code></>}
          </div>
          <p>{t(review.kind + "Warning")}</p>
          {review.kind === "lock" && <label className="dialog__field">{t("reason")}
            <input className="dialog__input" value={reason} onChange={e => setReason(e.target.value)}/>
          </label>}
          {review.kind === "unlock" && review.tree.lockReason && <p>{lockText(review.tree)}</p>}
          {review.kind === "delete" && <label><input type="checkbox" checked={acknowledged} disabled={pending}
            onChange={e => setAcknowledged(e.target.checked)}/> {t("deleteAcknowledgement")}</label>}
          {ignored.length > 0 && <>
            <details><summary>{t("ignored", {count: ignored.length})}</summary>
              {ignored.map(file => <code key={file}>{file}</code>)}
            </details>
            <label><input type="checkbox" checked={acknowledged}
              onChange={e => setAcknowledged(e.target.checked)}/> {t("acknowledge")}</label>
          </>}
          {commits.length > 0 && <>
            <details><summary>{t("privateCommits", {count: commits.length})}</summary>
              {commits.map(({id, subject}) => <code key={id}>{id.slice(0, 8)} {subject}</code>)}
            </details>
            <p>{t("privateCommitsHelp")}</p>
            <label><input type="checkbox" checked={acknowledgedCommits} disabled={pending}
              onChange={e => setAcknowledgedCommits(e.target.checked)}/> {t("acknowledgeCommits")}</label>
          </>}
        </>}
      </div>
      <div className="dialog__actions">
        <button className="dialog__btn dialog__btn--cancel" disabled={pending} onClick={cancel}>{t("cancel")}</button>
        <button className="dialog__btn dialog__btn--confirm" data-danger={review.kind === "remove" || review.kind === "delete"}
          disabled={disabled || unacknowledged || (review.kind === "archive" && !selected.length)}
          onClick={confirm}>{t(review.kind)}</button>
      </div>
    </>}
    {menu && <ContextMenu {...menu} onClose={() => setMenu(undefined)}/>}
  </dialog>;
}
