import React, { useState, useEffect, useRef, useId, RefObject } from "react";
import { useTranslation } from "react-i18next";
import {
  GitIcon, BranchIcon, FetchIcon, PullIcon, PushIcon,
  StashIcon, SearchIcon, SettingsIcon, FolderIcon, CopyIcon, ChevDownIcon, InfoIcon, TerminalIcon, OpenExternalIcon,
  MoreIcon,
  CloseIcon,
} from "./icons";
import * as api from "../api/commands";
import type { ResetMode } from "../api/commands";
import type { PlatformType } from "../hooks/usePlatform";
import type { BranchInfo, RepoOpenLocation, RepoOpenLocationKind } from "../types";
import { displayNameForRepoPath } from "../utils/repoDisplayName";
import { generatedAvatarColourIndex, generatedAvatarInitials } from "../utils/generatedAvatar";
import "./Titlebar.css";

type TitlebarProps = {
  worktreeSwitcher?: React.ReactNode;
  platform: PlatformType;
  /** True when the OS provides native window decorations - hides drag region and window controls */
  native: boolean;
  repoPath: string | null;
  repoDisplayName: string | null;
  currentBranch: string | null;
  branches: BranchInfo[];
  identityName: string;
  identityAvatarUrl: string | null;
  recentRepos: string[];
  searchQuery: string;
  searchInputRef: RefObject<HTMLInputElement | null>;
  onSearchChange: (query: string) => void;
  onAboutClick: () => void;
  onSettingsClick: () => void;
  aiEnabled?: boolean;
  aiConfigured?: boolean;
  onAiWriting?: () => void;
  onIdentityClick: () => void;
  onCloneClick: () => void;
  onInitRepoClick: () => void;
  onOpenExistingClick: () => void;
  onRepoSelect: (path: string) => void;
  onRemoveRecentRepo: (path: string) => void;
  onOpenRepoLocation: (kind: RepoOpenLocationKind) => void;
  onFetch: () => void;
  onPull: () => void;
  onPush: () => void;
  onPushWithLease?: () => void;
  pushLabel?: string;
  pushDisabled?: boolean;
  pushTitle?: string;
  onStash: () => void;
  mutationBusy?: boolean;
  onReset: (mode: Extract<ResetMode, "mixed" | "hard">) => void;
  onImportPatch: () => void;
  onExportPatch: (scope: "staged" | "unstaged" | "all" | "selected") => void;
  selectedPatchExportEnabled: boolean;
  remoteOp?: "fetch" | "pull" | "push" | null;
  identityOpen: boolean;
};

export function Titlebar({
  worktreeSwitcher, platform, native, repoPath, currentBranch, branches,
  repoDisplayName,
  identityName, identityAvatarUrl, recentRepos, searchQuery, searchInputRef,
  onSearchChange, onAboutClick, onSettingsClick, onIdentityClick, onCloneClick, onInitRepoClick, onOpenExistingClick,
  onRepoSelect, onRemoveRecentRepo, onOpenRepoLocation, onFetch, onPull, onPush, onPushWithLease, pushLabel, pushDisabled = false, pushTitle, onStash,
  onReset, onImportPatch, onExportPatch, selectedPatchExportEnabled,
  identityOpen, remoteOp, mutationBusy = false, aiEnabled = false, aiConfigured = false, onAiWriting,
}: TitlebarProps) {
  const { t } = useTranslation("titlebar");
  const [searchFocused, setSearchFocused] = useState(false);
  const [repoPathCopied, setRepoPathCopied] = useState(false);
  const [openDisclosure, setOpenDisclosure] = useState<{ kind: "repo" | "branch"; truncated: boolean } | null>(null);
  const repoButtonRef = useRef<HTMLButtonElement>(null);
  const repoNameRef = useRef<HTMLSpanElement>(null);
  const branchNameRef = useRef<HTMLSpanElement>(null);
  const repoPathCopiedTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const repoDisclosureId = useId();
  const branchDisclosureId = useId();
  const pushActionLabel = pushLabel ?? t("actions.push");
  const pushUnavailable = !repoPath || pushDisabled || !!remoteOp || mutationBusy;
  const currentBranchInfo = branches.find(b => b.isCurrent);
  const ahead = currentBranchInfo?.ahead ?? 0;
  const behind = currentBranchInfo?.behind ?? 0;
  const searchDisabled = !repoPath;
  const searchShortcutLabel = platform === "macos" ? "\u2318F" : "Ctrl+F";
  const identityInitials = generatedAvatarInitials(identityName);
  const identityColourIndex = generatedAvatarColourIndex(identityName);

  const repoName = repoPath ? displayNameForRepoPath(repoPath, repoDisplayName) : "";

  const isOverflowing = (element: HTMLElement | null) => {
    if (!element) return false;
    return element.scrollWidth > element.clientWidth;
  };

  const showRepoDisclosure = () => {
    setOpenDisclosure({
      kind: "repo",
      truncated: isOverflowing(repoNameRef.current) || isOverflowing(repoButtonRef.current),
    });
  };

  const showBranchDisclosure = () => {
    if (isOverflowing(branchNameRef.current)) {
      setOpenDisclosure({ kind: "branch", truncated: true });
    } else {
      setOpenDisclosure(null);
    }
  };

  const closeDisclosure = () => setOpenDisclosure(null);

  const copyRepoPath = () => {
    if (!repoPath) return;
    setOpenDisclosure(null);
    setRepoPathCopied(true);
    if (repoPathCopiedTimerRef.current) clearTimeout(repoPathCopiedTimerRef.current);
    repoPathCopiedTimerRef.current = setTimeout(() => {
      setRepoPathCopied(false);
      repoPathCopiedTimerRef.current = null;
    }, 1200);
    navigator.clipboard?.writeText(repoPath).catch(() => {});
  };

  useEffect(() => {
    return () => {
      if (repoPathCopiedTimerRef.current) clearTimeout(repoPathCopiedTimerRef.current);
    };
  }, []);

  const dragRegionProps = native ? {} : { "data-tauri-drag-region": true };

  return (
    <div className={`titlebar titlebar--${platform}${native ? " titlebar--native" : ""}`}>
      {/* App branding - skip on Linux since the OS title bar already shows the app name */}
      {!native && (
        <>
          <div className="titlebar__brand" {...dragRegionProps}>
            <GitIcon /><span className="titlebar__name">Gitmun</span>
          </div>
          <div className="titlebar__sep" {...dragRegionProps} />
        </>
      )}

      {/* Repo + branch */}
      {repoPath ? (
        <div className="titlebar__repo-area">
          <div className="titlebar__repo-wrap" onMouseLeave={closeDisclosure}>
            <button
              ref={repoButtonRef}
              type="button"
              className="titlebar__repo"
              onClick={copyRepoPath}
              onMouseEnter={showRepoDisclosure}
              onFocus={showRepoDisclosure}
              onBlur={closeDisclosure}
              aria-label={t("actions.copyRepositoryPath")}
              aria-describedby={openDisclosure?.kind === "repo" ? repoDisclosureId : undefined}
            >
              <span ref={repoNameRef} className="titlebar__repo-name">{repoName}</span>
            </button>
            {openDisclosure?.kind === "repo" && repoPath && (
              <TitlebarDisclosure id={repoDisclosureId} compact={!openDisclosure.truncated} onMouseLeave={closeDisclosure}>
                {openDisclosure.truncated && (
                  <>
                    <DisclosureRow label={t("labels.project")} value={repoName} />
                    <DisclosureRow label={t("labels.repositoryPath")} value={repoPath} />
                  </>
                )}
                <div className="titlebar__disclosure-hint">{t("labels.copyRepositoryPathHint")}</div>
              </TitlebarDisclosure>
            )}
            <span className={`titlebar__repo-copied${repoPathCopied ? " titlebar__repo-copied--visible" : ""}`}>
              {t("labels.copied")}
            </span>
          </div>
          {worktreeSwitcher}
          {currentBranch && (
            <div
              className="titlebar__branch-pill"
              tabIndex={0}
              onMouseEnter={showBranchDisclosure}
              onMouseLeave={closeDisclosure}
              onFocus={showBranchDisclosure}
              onBlur={closeDisclosure}
              aria-describedby={openDisclosure?.kind === "branch" ? branchDisclosureId : undefined}
            >
              <BranchIcon size={16} className="titlebar__branch-icon" />
              <span ref={branchNameRef} className="titlebar__branch-name">{currentBranch}</span>
              {openDisclosure?.kind === "branch" && (
                <TitlebarDisclosure id={branchDisclosureId}>
                  <DisclosureRow label={t("labels.branch")} value={currentBranch} />
                </TitlebarDisclosure>
              )}
            </div>
          )}
        </div>
      ) : (
        <span className="titlebar__no-repo" {...dragRegionProps}>{t("labels.noRepositoryOpen")}</span>
      )}

      <div className="titlebar__spacer" {...dragRegionProps} />

      {/* Action buttons */}
      <div className="titlebar__actions">
        <ActionBtn icon={<FetchIcon size={18} className="titlebar__toolbar-icon" />} label={t("actions.fetch")} onClick={onFetch} disabled={!repoPath || !!remoteOp || mutationBusy} loading={remoteOp === "fetch"} />
        <ActionBtn icon={<PullIcon size={18} className="titlebar__toolbar-icon" />} label={t("actions.pull")} badge={behind > 0 ? String(behind) : undefined} onClick={onPull} disabled={!repoPath || !!remoteOp || mutationBusy} loading={remoteOp === "pull"} />
        <div className="titlebar__push-actions">
          <ActionBtn
            icon={<PushIcon size={18} className="titlebar__toolbar-icon" />}
            label={pushActionLabel}
            badge={pushActionLabel === t("actions.push") && ahead > 0 ? String(ahead) : undefined}
            onClick={onPush}
            disabled={pushUnavailable}
            loading={remoteOp === "push"}
            title={pushTitle}
          />
          {onPushWithLease && (
            <PushOptions key={JSON.stringify([repoPath, currentBranch, currentBranchInfo?.upstream, pushUnavailable])}
              disabled={pushUnavailable} onPushWithLease={onPushWithLease} />
          )}
        </div>
        <ActionBtn icon={<StashIcon size={18} className="titlebar__toolbar-icon" />} label={t("actions.stash")} onClick={onStash} disabled={!repoPath || mutationBusy} />
        <MoreDropdown
          repoPath={repoPath}
          mutationBusy={mutationBusy}
          onReset={onReset}
          onImportPatch={onImportPatch}
          onExportPatch={onExportPatch}
          selectedPatchExportEnabled={selectedPatchExportEnabled}
          aiEnabled={aiEnabled}
          aiConfigured={aiConfigured}
          onAiWriting={onAiWriting}
          onConfigureAi={onSettingsClick}
        />
      </div>
      <div className="titlebar__sep" />

      <div className="titlebar__repo-actions">
        <div className="titlebar__icon-btn titlebar__icon-btn--labeled" onClick={onInitRepoClick} title={t("actions.initialiseRepository")}>
          <GitIcon size={18} className="titlebar__toolbar-icon" /><span className="titlebar__btn-label">{t("actions.new")}</span>
        </div>
        <div className="titlebar__icon-btn titlebar__icon-btn--labeled" onClick={onCloneClick} title={t("actions.cloneRepository")}>
          <CopyIcon size={18} className="titlebar__toolbar-icon" /><span className="titlebar__btn-label">{t("actions.clone")}</span>
        </div>
        <OpenDropdown
          repoPath={repoPath}
          recentRepos={recentRepos}
          onOpenExistingClick={onOpenExistingClick}
          onRepoSelect={onRepoSelect}
          onRemoveRecentRepo={onRemoveRecentRepo}
        />
        <OpenInDropdown
          repoPath={repoPath}
          onOpenRepoLocation={onOpenRepoLocation}
        />
      </div>
      <div className="titlebar__sep" />

      {/* Search */}
      <div
        className={`titlebar__search${!searchDisabled && (searchQuery || searchFocused) ? " titlebar__search--active" : ""}${searchDisabled ? " titlebar__search--disabled" : ""}`}
        onClick={searchDisabled ? undefined : () => searchInputRef.current?.focus()}
        aria-disabled={searchDisabled}
        title={searchDisabled ? undefined : t("labels.searchCommitsShortcut", { shortcut: searchShortcutLabel })}
      >
        <SearchIcon size={18} className="titlebar__toolbar-icon" />
        <input
          ref={searchInputRef}
          type="search"
          className="titlebar__search-input"
          placeholder={t("labels.searchCommits")}
          value={searchQuery}
          disabled={searchDisabled}
          aria-label={t("labels.searchCommitsShortcut", { shortcut: searchShortcutLabel })}
          onChange={e => onSearchChange(e.target.value)}
          onFocus={() => setSearchFocused(true)}
          onBlur={() => setSearchFocused(false)}
          onKeyDown={e => {
            if (e.key === "Escape") { onSearchChange(""); e.currentTarget.blur(); }
          }}
        />
      </div>

      <div className="titlebar__icon-btn" onClick={onAboutClick} title={t("actions.about")}>
        <InfoIcon size={18} className="titlebar__toolbar-icon" />
      </div>
      <div className="titlebar__icon-btn" onClick={onSettingsClick}>
        <SettingsIcon size={18} className="titlebar__toolbar-icon" />
      </div>

      {/* Identity avatar */}
      <div
        className={`titlebar__avatar generated-avatar--colour-${identityColourIndex} ${identityOpen ? "titlebar__avatar--active" : ""}`}
        onClick={onIdentityClick}
      >
        {identityAvatarUrl
          ? <img className="titlebar__avatar-img" src={identityAvatarUrl} alt="" />
          : identityInitials}
      </div>

    </div>
  );
}

function TitlebarDisclosure({ id, children, compact = false, onMouseLeave }: {
  id: string;
  children: React.ReactNode;
  compact?: boolean;
  onMouseLeave?: () => void;
}) {
  return (
    <div
      id={id}
      className={`titlebar__disclosure${compact ? " titlebar__disclosure--compact" : ""}`}
      role="tooltip"
      onMouseLeave={onMouseLeave}
    >
      {children}
    </div>
  );
}

function DisclosureRow({ label, value }: { label: string; value: string }) {
  return (
    <div className="titlebar__disclosure-row">
      <span className="titlebar__disclosure-label">{label}</span>
      <span className="titlebar__disclosure-value">{value}</span>
    </div>
  );
}

function PushOptions({ disabled, onPushWithLease }: { disabled: boolean; onPushWithLease: () => void }) {
  const { t } = useTranslation("titlebar");
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);

  return (
    <div className="titlebar__open-dropdown titlebar__push-options"
      onBlur={event => {
        if (!event.currentTarget.contains(event.relatedTarget)) setOpen(false);
      }}
      onKeyDown={event => {
        if (open && event.key === "Escape") {
          setOpen(false);
          trigger.current?.focus();
        }
      }}
    >
      <button type="button" ref={trigger} className="titlebar__icon-btn" disabled={disabled}
        aria-label={t("actions.pushOptions")} title={t("actions.pushOptions")} aria-expanded={open}
        onClick={event => { event.currentTarget.focus(); setOpen(!open); }}
      >
        <ChevDownIcon />
      </button>
      {open && (
        <div className="titlebar__open-menu">
          <button type="button" className="titlebar__open-menu-item"
            onClick={() => { setOpen(false); trigger.current?.focus(); onPushWithLease(); }}
          >
            {t("actions.forcePushWithLease")}
          </button>
        </div>
      )}
    </div>
  );
}

function MoreDropdown({ repoPath, mutationBusy = false, onReset, onImportPatch, onExportPatch, selectedPatchExportEnabled, aiEnabled, aiConfigured, onAiWriting, onConfigureAi }: {
  repoPath: string | null;
  mutationBusy?: boolean;
  onReset: (mode: Extract<ResetMode, "mixed" | "hard">) => void;
  onImportPatch: () => void;
  onExportPatch: (scope: "staged" | "unstaged" | "all" | "selected") => void;
  selectedPatchExportEnabled: boolean;
  aiEnabled: boolean;
  aiConfigured: boolean;
  onAiWriting?: () => void;
  onConfigureAi: () => void;
}) {
  const { t } = useTranslation("titlebar");
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  const disabled = !repoPath;

  useEffect(() => {
    if (disabled) {
      setOpen(false);
    }
  }, [disabled]);

  useEffect(() => {
    if (!open) return;
    const handler = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    document.addEventListener("mousedown", handler);
    return () => document.removeEventListener("mousedown", handler);
  }, [open]);

  const run = (action: () => void) => {
    setOpen(false);
    action();
  };

  return (
    <div className="titlebar__open-dropdown" ref={ref}>
      <div
        className={`titlebar__icon-btn titlebar__icon-btn--labeled${disabled ? " titlebar__icon-btn--disabled" : ""}`}
        onClick={disabled ? undefined : () => setOpen(v => !v)}
        title={t("actions.more")}
        aria-disabled={disabled}
      >
        <MoreIcon size={18} className="titlebar__toolbar-icon" />
        <span className="titlebar__btn-label">{t("actions.more")}</span>
        <ChevDownIcon />
      </div>
      {open && !disabled && (
        <div className="titlebar__open-menu">
          <div className="titlebar__open-menu-heading">{t("patchFiles.heading")}</div>
          <div className="titlebar__open-menu-item" aria-disabled={mutationBusy} onClick={() => { if (!mutationBusy) run(onImportPatch); }}>
            <span>{t("patchFiles.import")}</span>
          </div>
          <div className="titlebar__open-menu-item titlebar__open-menu-item--submenu">
            <span>{t("patchFiles.export")}</span>
            <ChevDownIcon size={13} className="titlebar__submenu-chevron" />
            <div className="titlebar__open-submenu">
              <div className="titlebar__open-menu-item" onClick={() => run(() => onExportPatch("staged"))}>
                <span>{t("patchFiles.exportStaged")}</span>
              </div>
              <div className="titlebar__open-menu-item" onClick={() => run(() => onExportPatch("unstaged"))}>
                <span>{t("patchFiles.exportUnstaged")}</span>
              </div>
              <div className="titlebar__open-menu-item" onClick={() => run(() => onExportPatch("all"))}>
                <span>{t("patchFiles.exportAll")}</span>
              </div>
              <div
                className={`titlebar__open-menu-item${selectedPatchExportEnabled ? "" : " titlebar__open-menu-item--disabled"}`}
                aria-disabled={!selectedPatchExportEnabled}
                onClick={selectedPatchExportEnabled ? () => run(() => onExportPatch("selected")) : undefined}
              >
                <span>{t("patchFiles.exportSelected")}</span>
              </div>
            </div>
          </div>
          {aiEnabled && onAiWriting && (
            <>
              <div className="titlebar__open-menu-heading">{t("ai.heading")}</div>
              <div className="titlebar__open-menu-item" onClick={() => run(aiConfigured ? onAiWriting : onConfigureAi)}>
                <span>{t(aiConfigured ? "ai.writingTools" : "ai.configure")}</span>
              </div>
            </>
          )}
          <div className="titlebar__open-menu-heading">{t("reset.heading")}</div>
          <div className="titlebar__open-menu-item" aria-disabled={mutationBusy} onClick={() => { if (!mutationBusy) run(() => onReset("mixed")); }}>
            <span>{t("reset.mixed")}</span>
          </div>
          <div className="titlebar__open-menu-item" aria-disabled={mutationBusy} onClick={() => { if (!mutationBusy) run(() => onReset("hard")); }}>
            <span>{t("reset.hard")}</span>
          </div>
        </div>
      )}
    </div>
  );
}

function fallbackOpenLocations(t: ReturnType<typeof useTranslation<"titlebar">>["t"]): RepoOpenLocation[] {
  return [
    {
      kind: "fileExplorer",
      label: t("actions.fileManager"),
      fallbackLabel: t("actions.fileManager"),
      iconDataUrl: null,
    },
    {
      kind: "terminal",
      label: t("actions.terminal"),
      fallbackLabel: t("actions.terminal"),
      iconDataUrl: null,
    },
  ];
}

function OpenInDropdown({ repoPath, onOpenRepoLocation }: {
  repoPath: string | null;
  onOpenRepoLocation: (kind: RepoOpenLocationKind) => void;
}) {
  const { t } = useTranslation("titlebar");
  const [open, setOpen] = useState(false);
  const [locations, setLocations] = useState<RepoOpenLocation[]>(() => fallbackOpenLocations(t));
  const ref = useRef<HTMLDivElement>(null);
  const disabled = !repoPath;

  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    api.getRepoOpenLocations()
      .then(result => {
        if (!cancelled && result.length > 0) {
          setLocations(result);
        }
      })
      .catch(() => {
        if (!cancelled) {
          setLocations(fallbackOpenLocations(t));
        }
      });
    return () => { cancelled = true; };
  }, [open, t]);

  useEffect(() => {
    if (disabled) {
      setOpen(false);
    }
  }, [disabled]);

  useEffect(() => {
    if (!open) return;
    const handler = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    document.addEventListener("mousedown", handler);
    return () => document.removeEventListener("mousedown", handler);
  }, [open]);

  return (
    <div className="titlebar__open-dropdown" ref={ref}>
      <div
        className={`titlebar__icon-btn titlebar__icon-btn--labeled${disabled ? " titlebar__icon-btn--disabled" : ""}`}
        onClick={disabled ? undefined : () => setOpen(v => !v)}
        title={t("actions.openIn")}
        aria-disabled={disabled}
      >
        <OpenExternalIcon size={18} className="titlebar__toolbar-icon" />
        <span className="titlebar__btn-label">{t("actions.openIn")}</span>
        <ChevDownIcon />
      </div>
      {open && !disabled && (
        <div className="titlebar__open-menu">
          {locations.map(location => (
            <div
              key={location.kind}
              className="titlebar__open-menu-item"
              onClick={() => { setOpen(false); onOpenRepoLocation(location.kind); }}
            >
              {location.iconDataUrl ? (
                <img className="titlebar__open-menu-icon" src={location.iconDataUrl} alt="" />
              ) : location.kind === "terminal" || location.kind === "gitBash" ? (
                <TerminalIcon size={14} />
              ) : (
                <FolderIcon size={14} />
              )}
              <span>{location.label || location.fallbackLabel}</span>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

function OpenDropdown({ repoPath, recentRepos, onOpenExistingClick, onRepoSelect, onRemoveRecentRepo }: {
  repoPath: string | null;
  recentRepos: string[];
  onOpenExistingClick: () => void;
  onRepoSelect: (path: string) => void;
  onRemoveRecentRepo: (path: string) => void;
}) {
  const { t } = useTranslation("titlebar");
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const handler = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    document.addEventListener("mousedown", handler);
    return () => document.removeEventListener("mousedown", handler);
  }, [open]);

  const recent = recentRepos.filter(r => r !== repoPath).slice(0, 5);

  return (
    <div className="titlebar__open-dropdown" ref={ref}>
      <div
        className="titlebar__icon-btn titlebar__icon-btn--labeled"
        onClick={() => setOpen(v => !v)}
        title={t("actions.openRepository")}
      >
        <FolderIcon size={18} className="titlebar__toolbar-icon" />
        <span className="titlebar__btn-label">{t("actions.open")}</span>
        <ChevDownIcon />
      </div>
      {open && (
        <div className="titlebar__open-menu">
          <div
            className="titlebar__open-menu-item"
            onClick={() => { setOpen(false); onOpenExistingClick(); }}
          >
            <FolderIcon size={14} />
            <span>{t("actions.openRepositoryMenu")}</span>
          </div>
          {recent.length > 0 && (
            <>
              <div className="titlebar__open-menu-sep" />
              {recent.map(path => {
                const name = displayNameForRepoPath(path, null);
                return (
                <div
                  key={path}
                  className="titlebar__open-menu-item titlebar__open-menu-item--recent"
                >
                  <button
                    type="button"
                    className="titlebar__open-menu-recent-select"
                    onClick={() => { setOpen(false); onRepoSelect(path); }}
                    title={path}
                  >
                    {name}
                  </button>
                  <button
                    type="button"
                    className="titlebar__open-menu-recent-remove"
                    onClick={event => {
                      event.stopPropagation();
                      onRemoveRecentRepo(path);
                    }}
                    aria-label={t("recentRepositories.remove", {ns: "app", name})}
                    title={t("recentRepositories.remove", {ns: "app", name})}
                  >
                    <CloseIcon size={13} />
                  </button>
                </div>
                );
              })}
            </>
          )}
        </div>
      )}
    </div>
  );
}

function ActionBtn({ icon, label, badge, onClick, disabled, loading, title }: {
  icon: React.ReactNode; label: string; badge?: string; onClick: () => void; disabled?: boolean; loading?: boolean; title?: string;
}) {
  const inactive = disabled || loading;
  return (
    <div
      className={`titlebar__action-btn${disabled ? " titlebar__action-btn--disabled" : ""}${loading ? " titlebar__action-btn--loading" : ""}`}
      onClick={inactive ? undefined : onClick}
      title={title ?? label}
    >
      {loading ? <span className="titlebar__btn-spinner" /> : icon}
      <span className="titlebar__btn-label">{label}</span>
      {!loading && badge && <span className="titlebar__badge">{badge}</span>}
    </div>
  );
}
