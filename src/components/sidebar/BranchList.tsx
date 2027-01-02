import React, { useState, useEffect } from "react";
import { useTranslation } from "react-i18next";
import { BranchIcon, WorktreeIcon } from "../icons";
import { CreateBranchDialog } from "./CreateBranchDialog";
import { ContextMenu } from "../shared/ContextMenu";
import type { BranchInfo, BranchRemoteOperation, CreateBranchRequest, TagInfo } from "../../types";
import { getUpstreamStatusLabel } from "../../utils/remoteActionState";

export type BranchWorktrees = {
  owners: ReadonlyMap<string, {path: string; isAvailable: boolean}>;
  busy: boolean;
  canCreate: boolean;
  open: (path: string, newWindow?: boolean) => void;
  create: (branch: string) => void;
};

type BranchListProps = {
  worktrees?: BranchWorktrees;
  branches: BranchInfo[];
  tags: TagInfo[];
  repoPath: string | null;
  onSwitchBranch: (branchName: string) => void;
  onCreateBranch: (request: CreateBranchRequest) => void;
  onRenameBranch: (branchName: string) => void;
  onDeleteBranch: (branchName: string) => void;
  onForceDeleteBranch: (branchName: string) => void;
  onMergeBranch: (branchName: string) => void;
  onRebaseBranch: (branchName: string) => void;
  onPushBranch: (branch: BranchInfo) => void;
  onPullBranch: (branch: BranchInfo) => void;
  onPublishBranch: (branch: BranchInfo) => void;
  onRepairUpstream: (branch: BranchInfo) => void;
  onChangeUpstream: (branch: BranchInfo) => void;
  branchRemoteOperation?: BranchRemoteOperation | null;
  remoteBusy?: boolean;
};

export function BranchList({
  worktrees,
  branches,
  tags,
  repoPath,
  onSwitchBranch,
  onCreateBranch,
  onRenameBranch,
  onDeleteBranch,
  onForceDeleteBranch,
  onMergeBranch,
  onRebaseBranch,
  onPushBranch,
  onPullBranch,
  branchRemoteOperation,
  remoteBusy = false,
  onPublishBranch,
  onRepairUpstream,
  onChangeUpstream,
}: BranchListProps) {
  const { t } = useTranslation("sidebar");
  const {t: tw} = useTranslation("worktrees");
  const [hoveredBranch, setHoveredBranch] = useState<string | null>(null);
  const [showCreateDialog, setShowCreateDialog] = useState(false);
  const [contextMenu, setContextMenu] = useState<{ x: number; y: number; branch: string } | null>(null);

  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (!branchRemoteOperation) return;
    setNow(Date.now());
    const interval = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(interval);
  }, [branchRemoteOperation]);

  const currentBranch = branches.find(b => b.isCurrent && !b.isRemote);
  const currentBranchStatus = getUpstreamStatusLabel(currentBranch?.name ?? null, currentBranch);

  const handleCreateBranch = (request: CreateBranchRequest) => {
    onCreateBranch(request);
    setShowCreateDialog(false);
  };

  const handleContextMenu = (e: React.MouseEvent, branchName: string) => {
    e.preventDefault();
    setContextMenu({ x: e.clientX, y: e.clientY, branch: branchName });
  };

  return (
    <>
      <div className="sidebar__list">
        <button
          className="sidebar__create-branch-btn"
          onClick={() => setShowCreateDialog(true)}
          title={t("branchList.createBranch")}
        >
          <BranchIcon size={14} />
          {t("branchList.create")}
        </button>

        {branches.filter(b => !b.isRemote).map(b => {
          const owner = !b.isCurrent ? worktrees?.owners.get(b.name) : undefined;
          const openOwner = () => {
            if (owner?.isAvailable && !remoteBusy && !worktrees?.busy) void worktrees?.open(owner.path);
          };
          return <div
            key={b.name}
            onDoubleClick={owner ? openOwner : undefined}
            className={`sidebar__branch ${owner ? "sidebar__branch--linked" : ""} ${b.isCurrent ? "sidebar__branch--current" : ""}`}
            onMouseEnter={() => setHoveredBranch(b.name)}
            onMouseLeave={() => setHoveredBranch(null)}
            tabIndex={0}
            onKeyDown={e => {
              if (e.key === "Enter" && e.target === e.currentTarget && owner) openOwner();
              if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) {
                e.preventDefault();
                const bounds = e.currentTarget.getBoundingClientRect();
                setContextMenu({x: bounds.left, y: bounds.bottom, branch: b.name});
              }
            }}
            onContextMenu={(e) => handleContextMenu(e, b.name)}
          >
            <BranchIcon size={14} />
            <div className="sidebar__branch-text">
              <span className="sidebar__branch-name">{b.name}</span>
              {branchRemoteOperation?.repoPath === repoPath && branchRemoteOperation.branchName === b.name && (
                <span className="sidebar__branch-status" role="status" title={t(`branchList.running.${branchRemoteOperation.kind}`, {branch: b.name, seconds: Math.max(0, Math.floor((now - branchRemoteOperation.startedAt) / 1000))})}>
                  {t(`branchList.running.${branchRemoteOperation.kind}`, {branch: b.name, seconds: Math.max(0, Math.floor((now - branchRemoteOperation.startedAt) / 1000))})}
                </span>
              )}
              {b.isCurrent && currentBranchStatus && (
                <span className="sidebar__branch-status">{t(currentBranchStatus, {ns: "git", upstream: currentBranch?.upstream})}</span>
              )}
            </div>
            {(b.behind > 0 || b.ahead > 0) && (
              <div className="sidebar__branch-counts">
                {b.behind > 0 && <span className="sidebar__branch-behind">{"\u2193"}{b.behind}</span>}
                {b.ahead > 0 && <span className="sidebar__branch-ahead">{"\u2191"}{b.ahead}</span>}
              </div>
            )}
            {owner && <button className="worktree-indicator" disabled={!owner.isAvailable || remoteBusy || worktrees?.busy}
              title={owner.path} aria-label={tw("openPath", {path: owner.path})} onClick={openOwner}>
              <WorktreeIcon size={14}/>
            </button>}
            {!owner && !b.isCurrent && hoveredBranch === b.name && (
              <button
                className="sidebar__branch-checkout"
                title={t("branchList.switchTo", {branch: b.name})}
                disabled={remoteBusy}
                onClick={e => { e.stopPropagation(); onSwitchBranch(b.name); }}
              >
                {t("branchList.switch")}
              </button>
            )}
          </div>;
        })}
      </div>

      {contextMenu && (() => {
        const selectedBranch = branches.find(b => b.name === contextMenu.branch && !b.isRemote);
        if (!selectedBranch) return null;
        const isCurrentBranch = selectedBranch.isCurrent;
        const owner = !isCurrentBranch ? worktrees?.owners.get(selectedBranch.name) : undefined;
        const canOpen = owner?.isAvailable && !worktrees?.busy;
        return (
          <ContextMenu
            x={contextMenu.x}
            y={contextMenu.y}
            onClose={() => setContextMenu(null)}
            items={[
              ...(worktrees && !isCurrentBranch ? [
                ...(owner ? [
                  {label: tw("open"), enabled: canOpen, onClick: () => void worktrees.open(owner.path)},
                  {label: tw("newWindow"), enabled: canOpen, onClick: () => void worktrees.open(owner.path, true)},
                ] : [{label: t("branchList.switchTo", {branch: selectedBranch.name}), enabled: !worktrees.busy,
                  onClick: () => onSwitchBranch(selectedBranch.name)}]),
                {label: tw("createMenu"), enabled: worktrees.canCreate && !owner,
                  onClick: () => worktrees.create(selectedBranch.name)},
              ] : []),
              ...(selectedBranch.upstreamStatus === "tracked" ? [{
                label: t("branchList.push", {branch: selectedBranch.name}),
                onClick: () => onPushBranch(selectedBranch),
              }] : []),
              ...(selectedBranch.upstreamStatus === "tracked" && !owner ? [{
                label: t(isCurrentBranch ? "branchList.pull" : "branchList.pullInactive", {branch: selectedBranch.name}),
                onClick: () => onPullBranch(selectedBranch),
              }] : []),
              ...(selectedBranch.upstreamStatus === "none" ? [{
                label: t("branchList.publish"),
                onClick: () => onPublishBranch(selectedBranch),
              }] : []),
              ...(selectedBranch.upstreamStatus === "missing" ? [{
                label: t("branchList.repairUpstream"),
                onClick: () => onRepairUpstream(selectedBranch),
              }] : []),
              ...(selectedBranch.upstreamStatus === "tracked" ? [{
                label: t("branchList.changeUpstream"),
                onClick: () => onChangeUpstream(selectedBranch),
              }] : []),
              {
                label: t("branchList.rename", {branch: contextMenu.branch}),
                onClick: () => onRenameBranch(contextMenu.branch),
              },
              ...(!isCurrentBranch ? [{
                label: t("branchList.mergeInto", {branch: contextMenu.branch, target: currentBranch?.name ?? t("branches.current", {ns: "git"})}),
                onClick: () => onMergeBranch(contextMenu.branch),
              }] : []),
              ...(!isCurrentBranch ? [{
                label: t("branchList.rebaseOnto", {branch: currentBranch?.name ?? t("branches.current", {ns: "git"}), onto: contextMenu.branch}),
                onClick: () => onRebaseBranch(contextMenu.branch),
              }] : []),
              ...(!isCurrentBranch ? [{
                label: t("branchList.delete", {branch: contextMenu.branch}),
                danger: true,
                enabled: !owner,
                onClick: () => onDeleteBranch(contextMenu.branch),
              }] : []),
              ...(!isCurrentBranch ? [{
                label: t("branchList.forceDelete", {branch: contextMenu.branch}),
                danger: true,
                enabled: !owner,
                onClick: () => onForceDeleteBranch(contextMenu.branch),
              }] : []),
            ].map(item => ({...item, enabled: !remoteBusy && (item.enabled ?? true)}))}
          />
        );
      })()}

      {showCreateDialog && repoPath && (
        <CreateBranchDialog
          repoPath={repoPath}
          branches={branches}
          tags={tags}
          currentBranch={currentBranch}
          onConfirm={handleCreateBranch}
          onCancel={() => setShowCreateDialog(false)}
        />
      )}
    </>
  );
}
