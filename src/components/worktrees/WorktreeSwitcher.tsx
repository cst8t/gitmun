import {useEffect, useId, useRef, useState} from "react";
import {useTranslation} from "react-i18next";
import {SettingsIcon, CheckIcon, ChevDownIcon, OpenExternalIcon, StageHunkIcon, WorktreeIcon} from "../icons";
import type {WorktreeActions} from "../../hooks/useGitWorktrees";
import "./Worktrees.css";

export function WorktreeSwitcher({worktrees}: {worktrees: WorktreeActions}) {
  const {t} = useTranslation("worktrees");
  const {list, busy, failed, open, refresh, create} = worktrees;
  const root = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const [expanded, setExpanded] = useState(false);
  const id = useId();
  const dismiss = () => {
    setExpanded(false);
    trigger.current?.focus();
  };

  useEffect(() => {
    if (!expanded) return;
    const outside = (e: PointerEvent) => {
      if (!root.current?.contains(e.target as Node)) setExpanded(false);
    };
    document.addEventListener("pointerdown", outside);
    panel.current?.focus();
    return () => document.removeEventListener("pointerdown", outside);
  }, [expanded]);

  return <div ref={root} className="worktree-switcher"
    onBlur={event => {
      if (event.relatedTarget && !event.currentTarget.contains(event.relatedTarget)) setExpanded(false);
    }}
    onKeyDown={event => {
      if (!expanded) return;
      if (event.key === "Escape") {
        event.stopPropagation();
        dismiss();
      }
      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        const buttons = Array.from(panel.current!.querySelectorAll<HTMLButtonElement>("button:enabled"));
        const index = buttons.findIndex(button => document.activeElement === button);
        event.preventDefault();
        const next = event.key === "ArrowDown" ? index + 1 : (index < 0 ? 0 : index) - 1;
        buttons[(next + buttons.length) % buttons.length]?.focus();
      }
    }}>
    <button className="worktree-trigger" ref={trigger} aria-expanded={expanded} aria-controls={expanded ? id : undefined}
      title={t("title")} aria-label={t("title")} disabled={busy} onClick={() => setExpanded(!expanded)}>
      <WorktreeIcon/><ChevDownIcon size={10}/>
    </button>
    {expanded && <div className="worktree-panel" ref={panel} id={id} tabIndex={-1} role="group" aria-label={t("title")}>
      <strong>{t("title")}</strong>
      {failed ? <div role="alert">{t("errors.LIST")} <button onClick={() => void refresh()}>{t("retry")}</button></div>
        : !list ? <div role="status">{t("loading")}</div>
        : list.worktrees.filter(tree => !tree.isBare).map(tree => (
          <div key={tree.path} className="worktree-row" data-active={tree.isActive} title={tree.path}>
            <button className="worktree-row__select" aria-current={tree.isActive}
              aria-disabled={tree.isActive || !tree.isAvailable || busy}
              onClick={() => {
                if (tree.isActive || !tree.isAvailable || busy) return;
                dismiss();
                void open(tree.path);
              }}>
              <span>{tree.isActive && <CheckIcon size={14}/>}</span>
              <span className="worktree-row__text">
                <b>{tree.path.split(/[\\/]/).pop() || tree.path}</b>
                <span>{tree.branch ?? t("detached", {hash: tree.head?.slice(0, 8)})}</span>
                <span className="worktree-row__path">{tree.path}</span>
              </span>
              {tree.isMain && <small>{t("main")}</small>}
              {!tree.isAvailable ? <small>{t("unavailable")}</small> :
                tree.isLocked && <small title={tree.lockReason === "GITMUN_WORKTREE_RECONNECT" ? t("reconnect") : tree.lockReason ?? undefined}>{t("locked")}</small>}
            </button>
            {!tree.isActive && tree.isAvailable && <button disabled={busy}
              aria-label={t("newWindow") + " · " + tree.path} title={t("newWindow")}
              onClick={() => { dismiss(); void open(tree.path, true); }}>
              <OpenExternalIcon size={14}/>
            </button>}
          </div>
        ))}
      <button className="worktree-panel__new" disabled={!worktrees.canCreate}
        onClick={() => { dismiss(); create(); }}><StageHunkIcon size={14}/>{t("new")}</button>
      <button className="worktree-panel__manage" disabled={busy}
        onClick={() => { dismiss(); worktrees.manage(); }}><SettingsIcon size={14}/>{t("manage")}</button>
    </div>}
  </div>;
}
