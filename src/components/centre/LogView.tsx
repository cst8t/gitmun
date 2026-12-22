import React, { startTransition, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";
import { message } from "@tauri-apps/plugin-dialog";
import { useTranslation } from "react-i18next";
import { Virtuoso } from "react-virtuoso";
import type { ListItem, ListRange, StateSnapshot, VirtuosoHandle } from "react-virtuoso";
import type {
  CommitHistoryItem,
  CommitLogScope,
  CommitMarkers,
  CommitRefDecoration,
  CommitRefKind,
  RowStriping,
  SignatureStatus,
  SshAllowedSignerStatus,
} from "../../types";
import {
  addSshSigningKeyToAllowedSigners,
  getSshAllowedSignerStatus,
  verifyCommits,
} from "../../api/commands";
import { buildCommitGraph, type CommitGraphRow } from "../../utils/commitGraph";
import { ContextMenu } from "../shared/ContextMenu";
import { CloseIcon } from "../icons";
import {
  CommitGraphGutter,
  commitGraphViewportWidth,
  commitGraphWidth,
} from "./CommitGraphGutter";
import { generatedAvatarColourIndex, generatedAvatarInitials } from "../../utils/generatedAvatar";

function relativeTime(dateStr: string, t: (key: string, options?: Record<string, unknown>) => string): string {
  try {
    const date = new Date(dateStr);
    const now = Date.now();
    const diff = Math.floor((now - date.getTime()) / 1000);
    if (diff < 60) return t("log.justNow");
    if (diff < 3600) return t("log.timeMinutesAgo", { count: Math.floor(diff / 60) });
    if (diff < 86400) return t("log.timeHoursAgo", { count: Math.floor(diff / 3600) });
    if (diff < 604800) return t("log.timeDaysAgo", { count: Math.floor(diff / 86400) });
    return date.toLocaleDateString();
  } catch {
    return dateStr;
  }
}

function formatFingerprint(fingerprint: string): string {
  return fingerprint.replace(/^[^:]+:/, "");
}

type SigPopoverData = {
  hash: string;
  rect: DOMRect;
  status: SignatureStatus;
  signer: string | null;
  fingerprint: string | null;
  keyType: string | null;
  date: string;
};

function ShieldIcon({ status }: { status: SignatureStatus }) {
  const warning = warningSignatureStatus(status);
  return (
    <svg className="log-view__sig-icon" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path d="M8 1L2 3.5v4C2 11 4.5 14 8 15c3.5-1 6-4 6-7.5v-4L8 1z" stroke="currentColor" strokeWidth="1.5" strokeLinejoin="round" fill="none" />
      {status === "verified" && <path d="M5.5 8l2 2 3-3" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />}
      {status === "bad" && <path d="M6 6l4 4M10 6l-4 4" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />}
      {warning && <path d="M8 4.75v4.25M8 11.5h.01" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />}
    </svg>
  );
}

function SignatureCopyButton({ value, label }: { value: string; label: string }) {
  const { t } = useTranslation("centre");
  const [copyCount, setCopyCount] = useState(0);

  useEffect(() => {
    if (copyCount === 0) return;
    const timer = setTimeout(() => setCopyCount(0), 1200);
    return () => clearTimeout(timer);
  }, [copyCount]);

  const handleCopy = async () => {
    if (!navigator.clipboard) return;
    try {
      await navigator.clipboard.writeText(value);
      setCopyCount(count => count + 1);
    } catch {}
  };

  return (
    <button type="button" className="sig-popover__copy" onClick={handleCopy} aria-live="polite">
      {copyCount > 0 ? t("log.copied") : label}
    </button>
  );
}

function repairableStatus(status: SshAllowedSignerStatus | null): boolean {
  return !!status?.setupNeeded && status.signingKeyPresent && !status.signingKeyTrusted;
}

const ALLOWED_SIGNERS_ERROR_CODES = [
  "GITMUN_ERROR_SSH_ALLOWED_SIGNERS_HOME_UNAVAILABLE",
  "GITMUN_ERROR_SSH_ALLOWED_SIGNERS_MISSING_EMAIL",
  "GITMUN_ERROR_SSH_ALLOWED_SIGNERS_NO_TARGET",
  "GITMUN_ERROR_SSH_ALLOWED_SIGNERS_SIGNING_KEY_MISSING",
  "GITMUN_ERROR_SSH_ALLOWED_SIGNERS_SIGNING_KEY_UNRESOLVED",
] as const;

function extractAllowedSignersErrorCode(value: unknown): typeof ALLOWED_SIGNERS_ERROR_CODES[number] | null {
  const message = String(value);
  return ALLOWED_SIGNERS_ERROR_CODES.find(code => message.includes(code)) ?? null;
}

function SignaturePopover({ data, repoPath, onClose }: { data: SigPopoverData; repoPath: string | null; onClose: () => void }) {
  const { t } = useTranslation("centre");
  const ref = useRef<HTMLDivElement>(null);
  const { rect, status, signer, fingerprint, keyType, date } = data;
  const [repairStatus, setRepairStatus] = useState<{ scope: "Local" | "Global"; status: SshAllowedSignerStatus } | null>(null);
  const [repairLoading, setRepairLoading] = useState(false);

  // Position the popover above the badge, clamped to viewport
  const popoverWidth = 280;
  const gap = 6;
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const { innerWidth, innerHeight } = window;
    const elH = el.offsetHeight;
    let top = rect.top - elH - gap;
    if (top < 8) top = rect.bottom + gap;
    if (top + elH > innerHeight - 8) top = innerHeight - elH - 8;
    let left = rect.left + rect.width / 2 - popoverWidth / 2;
    if (left < 8) left = 8;
    if (left + popoverWidth > innerWidth - 8) left = innerWidth - popoverWidth - 8;
    el.style.top = `${top}px`;
    el.style.left = `${left}px`;
  });

  useEffect(() => {
    const handler = (e: MouseEvent | KeyboardEvent) => {
      if (e instanceof KeyboardEvent) { if (e.key === "Escape") onClose(); return; }
      if (ref.current && !ref.current.contains(e.target as Node)) onClose();
    };
    document.addEventListener("mousedown", handler);
    document.addEventListener("keydown", handler);
    return () => {
      document.removeEventListener("mousedown", handler);
      document.removeEventListener("keydown", handler);
    };
  }, [onClose]);

  useEffect(() => {
    let cancelled = false;

    async function loadRepairStatus() {
      setRepairStatus(null);
      if (!repoPath || status !== "unknownKey" || keyType !== "ssh") return;

      const local = await getSshAllowedSignerStatus(repoPath, "Local");
      if (cancelled) return;
      if (repairableStatus(local)) {
        setRepairStatus({ scope: "Local", status: local });
        return;
      }

      const global = await getSshAllowedSignerStatus(repoPath, "Global");
      if (cancelled) return;
      if (repairableStatus(global)) {
        setRepairStatus({ scope: "Global", status: global });
      }
    }

    loadRepairStatus().catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [keyType, repoPath, status]);

  const handleAddAllowedSigner = async () => {
    if (!repoPath || status !== "unknownKey" || keyType !== "ssh" || !repairStatus) return;
    setRepairLoading(true);
    try {
      await addSshSigningKeyToAllowedSigners(repoPath, repairStatus.scope);
      await emit("signature-settings-updated");
      onClose();
    } catch (error) {
      const code = extractAllowedSignersErrorCode(error);
      await message(code ? t(`log.allowedSignersErrors.${code}`) : String(error), {
        title: t("log.allowedSignersRepairFailed"),
        kind: "error",
      });
    } finally {
      setRepairLoading(false);
    }
  };

  const heading =
    status === "verified" ? t("log.signedVerified") :
    status === "unknownTrust" ? t("log.signatureValid") :
    status === "expiredSignature" ? t("log.expiredSignature") :
    status === "expiredKey" ? t("log.expiredKey") :
    status === "revokedKey" ? t("log.revokedKey") :
    status === "bad" ? t("log.signedBad") :
    status === "unknownKey" ? t("log.signedUnknownKey") :
    t("log.signedUnverified");
  const explanation =
    status === "unknownTrust" ? t("log.unknownTrustExplanation") :
    status === "expiredSignature" ? t("log.expiredSignatureExplanation") :
    status === "expiredKey" ? t("log.expiredKeyExplanation") :
    status === "revokedKey" ? t("log.revokedKeyExplanation") :
    status === "unknownKey" && keyType === "ssh"
      ? repairStatus?.status.reason === "missingAllowedSignersFile"
        ? t("log.sshAllowedSignersMissing")
        : t("log.sshAllowedSignersUntrusted")
      : null;

  const mod = status === "verified" ? "verified" : status === "bad" ? "bad" : warningSignatureStatus(status) ? "warning" : "unknown";

  return (
    <div ref={ref} className={`sig-popover sig-popover--${mod}`} role="dialog" aria-modal="false">
      <button type="button" className="sig-popover__close" onClick={onClose} aria-label={t("log.close")}>
        <CloseIcon />
      </button>
      <div className="sig-popover__header">
        <ShieldIcon status={status} />
        <span>{heading}</span>
      </div>
      {explanation && <div className="sig-popover__body">{explanation}</div>}
      {signer && (
        <div className="sig-popover__row">
          <span className="sig-popover__label">{t("log.signer")}</span>
          <span className="sig-popover__value sig-popover__value-with-action">
            {signer}
            <SignatureCopyButton value={signer} label={t("log.copySigner")} />
          </span>
        </div>
      )}
      {keyType && (
        <div className="sig-popover__row">
          <span className="sig-popover__label">{t("log.keyType")}</span>
          <span className="sig-popover__value">{keyType.toUpperCase()}</span>
        </div>
      )}
      {fingerprint && (
        <div className="sig-popover__row">
          <span className="sig-popover__label">{t("log.fingerprint")}</span>
          <span className="sig-popover__value sig-popover__value--mono sig-popover__value-with-action">
            {formatFingerprint(fingerprint)}
            <SignatureCopyButton value={fingerprint} label={t("log.copyFingerprint")} />
          </span>
        </div>
      )}
      <div className="sig-popover__row">
        <span className="sig-popover__label">{t("log.date")}</span>
        <span className="sig-popover__value">{new Date(date).toLocaleString()}</span>
      </div>
      {status === "unknownKey" && keyType === "ssh" && repairStatus && (
        <button
          type="button"
          className="sig-popover__repair"
          onClick={handleAddAllowedSigner}
          disabled={repairLoading}
        >
          {repairLoading ? t("log.addingAllowedSigner") : t("log.addMySshSigningKey")}
        </button>
      )}
    </div>
  );
}

function SignatureBadge({ status, onOpen }: { status: SignatureStatus; onOpen: (rect: DOMRect) => void }) {
  const { t } = useTranslation("centre");
  if (status === "none") return null;
  const label =
    status === "verified" ? t("log.verified") :
    status === "unknownTrust" ? t("log.signatureValid") :
    status === "expiredSignature" ? t("log.expiredSignature") :
    status === "expiredKey" ? t("log.expiredKey") :
    status === "revokedKey" ? t("log.revokedKey") :
    status === "bad" ? t("log.badSignature") :
    t("log.signed");
  const mod = status === "verified" ? "verified" : status === "bad" ? "bad" : warningSignatureStatus(status) ? "warning" : "unknown";
  return (
    <button
      className={`log-view__sig-badge log-view__sig-badge--${mod}`}
      onClick={e => { e.stopPropagation(); onOpen((e.currentTarget as HTMLElement).getBoundingClientRect()); }}
    >
      <ShieldIcon status={status} />
      {label}
    </button>
  );
}

type CommitRowProps = {
  commit: CommitHistoryItem;
  index: number;
  graphRow: CommitGraphRow | undefined;
  graphLaneCount: number;
  graphScrollLeft: number;
  effectiveSigStatus: SignatureStatus;
  signer: string | null | undefined;
  fingerprint: string | null | undefined;
  isSelected: boolean;
  isHead: boolean;
  isUpstream: boolean;
  upstreamRef: string | null | undefined;
  avatarUrl: string | null | undefined;
  striped?: "Subtle" | "Strong";
  showCommitGraph: boolean;
  highlightedGraphHashes: Set<string> | null;
  onSelectCommit: (hash: string, index: number, event: React.MouseEvent) => void;
  onHoverCommit: (hash: string | null) => void;
  onVisibleSignedCommit: (index: number) => void;
  onContextMenu: (hash: string, index: number, x: number, y: number) => void;
  onBadgeClick: (hash: string, rect: DOMRect, status: SignatureStatus, signer: string | null, fingerprint: string | null, keyType: string | null, date: string) => void;
};

const MAX_VISIBLE_REF_CHIPS = 4;
const MAX_VERIFICATION_BATCH_SIZE = 20;
const BACKGROUND_VERIFICATION_PUMP_DELAY_MS = 25;

function refTitle(
  decoration: CommitRefDecoration,
  t: (key: string, options?: Record<string, unknown>) => string,
): string {
  if (decoration.kind === "localBranch") return t("log.localBranchRef", { name: decoration.name });
  if (decoration.kind === "remoteBranch") return t("log.remoteBranchRef", { name: decoration.name });
  return t("log.tagRef", { name: decoration.name });
}

function refPriority(kind: CommitRefKind): number {
  if (kind === "localBranch") return 0;
  if (kind === "remoteBranch") return 1;
  return 2;
}

function compactRefDecorations(decorations: CommitRefDecoration[]): CommitRefDecoration[] {
  return [...decorations].sort((a, b) => (
    refPriority(a.kind) - refPriority(b.kind) || a.name.localeCompare(b.name)
  ));
}

type CommitRefChip = {
  key: string;
  label: string;
  title: string;
  kind: CommitRefKind | "head" | "upstream";
  marker: string;
};

function chipPriority(kind: CommitRefChip["kind"]): number {
  if (kind === "head") return 0;
  if (kind === "localBranch") return 1;
  if (kind === "upstream") return 2;
  if (kind === "remoteBranch") return 3;
  return 4;
}

function CommitRefChips({
  decorations,
  isHead,
  isUpstream,
  upstreamRef,
  variant = "inline",
}: {
  decorations: CommitRefDecoration[];
  isHead: boolean;
  isUpstream: boolean;
  upstreamRef: string | null | undefined;
  variant?: "inline" | "prominent";
}) {
  const { t } = useTranslation("centre");
  const markerNames = new Set<string>();
  const chips: CommitRefChip[] = [];

  if (isHead) {
    chips.push({
      key: "head",
      label: "HEAD",
      title: t("log.currentCheckout"),
      kind: "head",
      marker: "@",
    });
  }

  if (isUpstream) {
    const label = upstreamRef ?? "UPSTREAM";
    if (upstreamRef) markerNames.add(upstreamRef);
    chips.push({
      key: "upstream",
      label,
      title: refTitle({ name: label, kind: "remoteBranch" }, t),
      kind: "upstream",
      marker: "U",
    });
  }

  for (const decoration of compactRefDecorations(decorations)) {
    if (markerNames.has(decoration.name)) continue;
    chips.push({
      key: `${decoration.kind}-${decoration.name}`,
      label: decoration.name,
      title: refTitle(decoration, t),
      kind: decoration.kind,
      marker: decoration.kind === "localBranch" ? "L" : decoration.kind === "remoteBranch" ? "R" : "T",
    });
  }

  if (chips.length === 0) return null;
  const orderedChips = chips.sort((a, b) => (
    chipPriority(a.kind) - chipPriority(b.kind) || a.label.localeCompare(b.label)
  ));
  const visible = orderedChips.slice(0, MAX_VISIBLE_REF_CHIPS);
  const hidden = orderedChips.slice(MAX_VISIBLE_REF_CHIPS);

  return (
    <div className={`log-view__refs log-view__refs--${variant}`} aria-label={t("log.commitRefs")}>
      {visible.map(chip => (
        <span
          key={chip.key}
          className={`log-view__ref log-view__ref--${chip.kind}`}
          title={chip.title}
        >
          <span className="log-view__ref-marker" aria-hidden="true">{chip.marker}</span>
          <span className="log-view__ref-label">{chip.label}</span>
        </span>
      ))}
      {hidden.length > 0 && (
        <span
          className="log-view__ref log-view__ref--more"
          title={t("log.moreRefs", { count: hidden.length, refs: hidden.map(chip => chip.label).join(", ") })}
        >
          {t("log.moreRefsLabel", { count: hidden.length })}
        </span>
      )}
    </div>
  );
}

const CommitRow = React.memo(function CommitRow({
  commit: c,
  index,
  graphRow,
  graphLaneCount,
  graphScrollLeft,
  effectiveSigStatus,
  signer,
  fingerprint,
  isSelected,
  isHead,
  isUpstream,
  upstreamRef,
  avatarUrl,
  striped,
  showCommitGraph,
  highlightedGraphHashes,
  onSelectCommit,
  onHoverCommit,
  onVisibleSignedCommit,
  onContextMenu,
  onBadgeClick,
}: CommitRowProps) {
  const { t } = useTranslation("centre");
  const avatarColourIndex = generatedAvatarColourIndex(c.author);
  const initials = generatedAvatarInitials(c.author);
  const handleClick = useCallback((e: React.MouseEvent) => onSelectCommit(c.hash, index, e), [onSelectCommit, c.hash, index]);
  const stripingClass = striped ? ` log-view__row--striped-${striped.toLowerCase()}` : "";
  const handleContextMenu = useCallback((e: React.MouseEvent) => {
    e.preventDefault();
    onContextMenu(c.hash, index, e.clientX, e.clientY);
  }, [onContextMenu, c.hash, index]);
  const showProminentRefs = isSelected || isHead;
  useEffect(() => {
    if (c.signatureStatus === "signed") onVisibleSignedCommit(index);
  }, [c.hash, c.signatureStatus, index, onVisibleSignedCommit]);

  return (
    <div
      className={`log-view__row${stripingClass} ${isSelected ? "log-view__row--selected" : ""}`}
      onClick={handleClick}
      onContextMenu={handleContextMenu}
      onMouseEnter={() => { if (showCommitGraph) onHoverCommit(c.hash); }}
      onMouseLeave={() => { if (showCommitGraph) onHoverCommit(null); }}
      role="option"
      aria-selected={isSelected}
    >
      {showCommitGraph && (
        <CommitGraphGutter
          row={graphRow}
          laneCount={graphLaneCount}
          scrollLeft={graphScrollLeft}
          commit={c}
          highlightedHashes={highlightedGraphHashes}
        />
      )}
      {/* Initials are the base layer; the image fades in on top - no layout shift. */}
      <div className={`log-view__avatar generated-avatar--colour-${avatarColourIndex}`}>
        {initials}
        {avatarUrl && (
          <img
            src={avatarUrl}
            alt=""
            className="log-view__avatar-img"
            onLoad={e => e.currentTarget.classList.add("log-view__avatar-img--loaded")}
          />
        )}
      </div>
      <div className="log-view__content">
        <div className="log-view__subject-row">
          <div className="log-view__message">{c.message}</div>
        </div>
        {showProminentRefs && (
          <CommitRefChips
            decorations={c.refDecorations}
            isHead={isHead}
            isUpstream={isUpstream}
            upstreamRef={upstreamRef}
            variant="prominent"
          />
        )}
        <div className="log-view__meta">
          <span className="log-view__hash">{c.shortHash}</span>
          {!showProminentRefs && (
            <CommitRefChips
              decorations={c.refDecorations}
              isHead={isHead}
              isUpstream={isUpstream}
              upstreamRef={upstreamRef}
            />
          )}
          <SignatureBadge
            status={effectiveSigStatus}
            onOpen={rect => onBadgeClick(c.hash, rect, effectiveSigStatus, signer ?? null, fingerprint ?? null, c.keyType, c.date)}
          />
          <span className="log-view__author">{c.author}</span>
          <span className="log-view__time">{relativeTime(c.date, t)}</span>
        </div>
      </div>
    </div>
  );
});

type LogViewProps = {
  active: boolean;
  repoPath: string | null;
  commits: CommitHistoryItem[];
  loadMore: () => void;
  hasMore: boolean;
  loadingMore: boolean;
  loadMoreError: string | null;
  pageSize: number;
  logLoading: boolean;
  logError: string | null;
  searching?: boolean;
  searchState?: "scanning" | "paused" | "complete" | "error";
  searchScanned?: number;
  searchError?: { code: string; details?: string } | null;
  searchSessionKey?: string;
  onRestartSearch?: () => void;
  commitMarkers: CommitMarkers;
  logScope: CommitLogScope;
  rowStriping: RowStriping;
  showCommitGraph: boolean;
  detachedHead: boolean;
  shallow: boolean;
  verificationRevision?: number;
  selectedCommitHash: string | null;
  onSelectCommit: (commitHash: string) => void;
  onCreateTagAtCommit?: (commitHash: string) => void;
  onCherryPickAtCommit?: (commitHash: string) => void;
  onRevertAtCommit?: (commitHash: string) => void;
  onResetToCommit?: (commitHash: string, mode: "soft" | "mixed") => void;
  onExportCommitPatch?: (commitHashes: string[]) => void;
};

// Caps the burst of IPC calls on mount to avoid saturating the Tauri channel.
const MAX_CONCURRENT_FETCHES = 3;

function getCommitRangeHashes(commits: CommitHistoryItem[], fromHash: string, toIndex: number): string[] {
  const fromIndex = commits.findIndex(c => c.hash === fromHash);
  if (fromIndex === -1) {
    const hash = commits[toIndex]?.hash;
    return hash ? [hash] : [];
  }
  const start = Math.min(fromIndex, toIndex);
  const end = Math.max(fromIndex, toIndex);
  return commits.slice(start, end + 1).map(c => c.hash);
}

function getLoadedAncestorHashes(commits: CommitHistoryItem[], hash: string | null): Set<string> | null {
  if (!hash) return null;
  const byHash = new Map(commits.map(commit => [commit.hash, commit]));
  const highlighted = new Set<string>();
  const pending = [hash];

  while (pending.length > 0) {
    const currentHash = pending.pop()!;
    if (highlighted.has(currentHash)) continue;
    const commit = byHash.get(currentHash);
    if (!commit) continue;
    highlighted.add(currentHash);
    pending.push(...commit.parentHashes);
  }

  return highlighted.size > 0 ? highlighted : null;
}

function formatCommitDetails(commits: CommitHistoryItem[]): string {
  return commits.map(c => [
    `commit ${c.hash}`,
    `Author: ${c.author} <${c.authorEmail}>`,
    `Date: ${c.date}`,
    "",
    c.message,
  ].join("\n")).join("\n\n");
}

type VerificationStage = "idle" | "verifying" | "verified" | "unknownTrust" | "expiredSignature" | "expiredKey" | "revokedKey" | "bad" | "unknownKey" | "failed";

type VerificationEntry = {
  stage: VerificationStage;
  visibleStatus?: Exclude<SignatureStatus, "none" | "signed">;
  signer: string | null;
  fingerprint: string | null;
  requestId: number;
  concreteRequestId: number;
  attempted: boolean;
  retryCount: number;
};

function verificationKey(repoPath: string, hash: string): string {
  return `${repoPath}\u0000${hash}`;
}

function isInteractiveTarget(target: EventTarget | null): boolean {
  return target instanceof HTMLElement
    && Boolean(target.closest("a, button, input, select, textarea, [contenteditable='true'], [role='menu'], [role='dialog']"));
}

function concreteSignatureStatus(status: SignatureStatus): Exclude<SignatureStatus, "none" | "signed"> | null {
  if (
    status === "verified"
    || status === "unknownTrust"
    || status === "expiredSignature"
    || status === "expiredKey"
    || status === "revokedKey"
    || status === "bad"
    || status === "unknownKey"
  ) return status;
  return null;
}

function warningSignatureStatus(status: SignatureStatus): boolean {
  return status === "unknownTrust"
    || status === "expiredSignature"
    || status === "expiredKey"
    || status === "revokedKey";
}

function signatureVerificationPriority(commit: CommitHistoryItem | undefined): number {
  if (commit?.keyType === "ssh") return 0;
  if (commit?.keyType === "gpg") return 2;
  return 1;
}

export function LogView({
  active,
  repoPath,
  commits,
  loadMore,
  hasMore,
  loadingMore,
  loadMoreError,
  pageSize,
  logLoading,
  logError,
  searching = false,
  searchState,
  searchScanned = 0,
  searchError = null,
  searchSessionKey,
  onRestartSearch,
  commitMarkers,
  logScope,
  rowStriping,
  showCommitGraph,
  detachedHead,
  shallow,
  verificationRevision = 0,
  selectedCommitHash,
  onSelectCommit,
  onCreateTagAtCommit,
  onCherryPickAtCommit,
  onRevertAtCommit,
  onResetToCommit,
  onExportCommitPatch,
}: LogViewProps) {
  const { t } = useTranslation("centre");
  const [avatars, setAvatars] = useState<Record<string, string | null>>({});
  const [commitMenu, setCommitMenu] = useState<{ x: number; y: number; hash: string } | null>(null);
  const [selectedCommitHashes, setSelectedCommitHashes] = useState<Set<string>>(() => {
    const initialHash = selectedCommitHash ?? commits[0]?.hash;
    return initialHash ? new Set([initialHash]) : new Set();
  });
  const [selectionAnchorHash, setSelectionAnchorHash] = useState<string | null>(selectedCommitHash ?? commits[0]?.hash ?? null);
  const [hoveredCommitHash, setHoveredCommitHash] = useState<string | null>(null);
  const [verificationEntries, setVerificationEntries] = useState<Record<string, VerificationEntry>>({});
  const [sigPopover, setSigPopover] = useState<SigPopoverData | null>(null);
  const [graphScrollLeft, setGraphScrollLeft] = useState(0);

  const logViewRef = useRef<HTMLDivElement>(null);
  const graphScrollRef = useRef<HTMLDivElement>(null);
  const virtuosoRef = useRef<VirtuosoHandle>(null);
  const normalHistoryStateRef = useRef<StateSnapshot | null>(null);
  useEffect(() => {
    normalHistoryStateRef.current = null;
  }, [repoPath, logScope]);
  const normalScrollerCleanup = useRef<(() => void) | null>(null);
  const attachScroller = useCallback((scroller: HTMLElement | Window | null) => {
    normalScrollerCleanup.current?.();
    normalScrollerCleanup.current = null;
    if (searching || !(scroller instanceof HTMLElement)) return;
    const saveScroll = () => {
      virtuosoRef.current?.getState(state => {
        normalHistoryStateRef.current = { ...state, scrollTop: scroller.scrollTop };
      });
    };
    scroller.addEventListener("scroll", saveScroll);
    normalScrollerCleanup.current = () => scroller.removeEventListener("scroll", saveScroll);
  }, [searching]);
  const prevRepoRef = useRef<string | null>(repoPath);
  const prevLogScopeRef = useRef<CommitLogScope>(logScope);
  const currentRepoRef = useRef(repoPath);
  currentRepoRef.current = repoPath;
  const verifyGenerationRef = useRef(0);
  const verificationEntriesRef = useRef<Record<string, VerificationEntry>>({});
  const verificationQueueRef = useRef<string[]>([]);
  const queuedVerificationKeysRef = useRef<Set<string>>(new Set());
  const inFlightVerificationKeysRef = useRef<Set<string>>(new Set());
  const activeVerificationBatchRef = useRef(false);
  const verificationPumpQueuedRef = useRef(false);
  const verificationRequestIdRef = useRef(0);
  const trustGenerationRef = useRef(0);
  const previousRevisionRef = useRef(verificationRevision);
  const visibleRangeRef = useRef<ListRange>({ startIndex: 0, endIndex: 19 });
  const pendingRevealIndexRef = useRef<number | null>(null);
  const commitHashes = useMemo(() => new Set(commits.map(c => c.hash)), [commits]);
  const commitByHash = useMemo(() => new Map(commits.map(commit => [commit.hash, commit])), [commits]);
  const indexByHash = useMemo(() => new Map(commits.map((commit, index) => [commit.hash, index])), [commits]);
  const effectiveShowCommitGraph = showCommitGraph && !searching;
  const commitGraph = useMemo(() => effectiveShowCommitGraph ? buildCommitGraph(commits) : null, [effectiveShowCommitGraph, commits]);
  const graphLaneCount = commitGraph?.laneCount ?? 0;
  const graphContentWidth = commitGraphWidth(graphLaneCount);
  const graphViewportWidth = commitGraphViewportWidth(graphLaneCount);
  const graphMaxScrollLeft = Math.max(0, graphContentWidth - graphViewportWidth);
  const graphOverflows = graphMaxScrollLeft > 0;
  const graphFocusHash = effectiveShowCommitGraph
    ? hoveredCommitHash ?? (selectedCommitHashes.size === 1 ? Array.from(selectedCommitHashes)[0] : null)
    : null;
  const highlightedGraphHashes = useMemo(
    () => effectiveShowCommitGraph ? getLoadedAncestorHashes(commits, graphFocusHash) : null,
    [commits, effectiveShowCommitGraph, graphFocusHash],
  );
  useEffect(() => {
    setGraphScrollLeft(0);
  }, [effectiveShowCommitGraph, logScope, repoPath]);
  useEffect(() => {
    setGraphScrollLeft(current => Math.min(current, graphMaxScrollLeft));
  }, [graphMaxScrollLeft]);
  useEffect(() => {
    if (graphScrollRef.current && graphScrollRef.current.scrollLeft !== graphScrollLeft) {
      graphScrollRef.current.scrollLeft = graphScrollLeft;
    }
  }, [graphOverflows, graphScrollLeft]);
  const handleGraphScroll = useCallback((event: React.UIEvent<HTMLDivElement>) => {
    setGraphScrollLeft(event.currentTarget.scrollLeft);
  }, []);
  const selectedCommits = useMemo(
    () => commits.filter(c => selectedCommitHashes.has(c.hash)),
    [commits, selectedCommitHashes],
  );
  const commitMenuCommits = useMemo(() => {
    if (!commitMenu) return [];
    if (selectedCommits.some(c => c.hash === commitMenu.hash)) return selectedCommits;
    const target = commits.find(c => c.hash === commitMenu.hash);
    return target ? [target] : [];
  }, [commitMenu, selectedCommits, commits]);

  // A generation counter lets us abandon in-flight fetches on repo change
  // without needing to cancel the underlying Promises.
  const generationRef = useRef(0);
  const fetchingRef = useRef<Set<string>>(new Set());
  const fetchedRef = useRef<Set<string>>(new Set());
  const queueRef = useRef<string[]>([]);
  const queuedEmailsRef = useRef<Set<string>>(new Set());
  const activeRef = useRef(0);

  const replaceVerificationEntries = useCallback((updater: (prev: Record<string, VerificationEntry>) => Record<string, VerificationEntry>) => {
    const next = updater(verificationEntriesRef.current);
    if (next === verificationEntriesRef.current) return;
    verificationEntriesRef.current = next;
    setVerificationEntries(next);
  }, []);

  const pumpVerificationRef = useRef<() => void>(() => {});
  pumpVerificationRef.current = () => {
    if (!active || activeVerificationBatchRef.current || !currentRepoRef.current) return;
    if (prevRepoRef.current !== repoPath || prevLogScopeRef.current !== logScope) return;
    const repo = currentRepoRef.current;
    const batchKeys: string[] = [];
    const remainingKeys: string[] = [];
    let batchPriority: number | null = null;
    const {startIndex, endIndex} = visibleRangeRef.current;
    const priorityFor = (hash: string) => {
      const index = indexByHash.get(hash);
      const foreground = hash === selectedCommitHash || (index !== undefined && index >= startIndex && index <= endIndex);
      return (foreground ? 0 : 3) + signatureVerificationPriority(commitByHash.get(hash));
    };
    verificationQueueRef.current.sort((a, b) => {
      const aHash = a.slice(a.indexOf("\u0000") + 1);
      const bHash = b.slice(b.indexOf("\u0000") + 1);
      return priorityFor(aHash) - priorityFor(bHash)
        || Number(bHash === selectedCommitHash) - Number(aHash === selectedCommitHash);
    });
    for (const key of verificationQueueRef.current) {
      const hash = key.slice(key.indexOf("\u0000") + 1);
      const commit = commitByHash.get(hash);
      if (commit?.signatureStatus !== "signed") {
        queuedVerificationKeysRef.current.delete(key);
        continue;
      }
      const priority = priorityFor(hash);
      if (batchPriority === null) batchPriority = priority;
      if (priority === batchPriority && batchKeys.length < MAX_VERIFICATION_BATCH_SIZE) {
        batchKeys.push(key);
        queuedVerificationKeysRef.current.delete(key);
      } else {
        remainingKeys.push(key);
      }
    }
    verificationQueueRef.current = remainingKeys;
    if (batchKeys.length === 0) return;

    const hashes = batchKeys
      .map(key => key.slice(key.indexOf("\u0000") + 1))
      .filter(hash => commitHashes.has(hash));
    if (hashes.length === 0) {
      pumpVerificationRef.current();
      return;
    }

    const requestId = ++verificationRequestIdRef.current;
    const generation = verifyGenerationRef.current;
    const trustGeneration = trustGenerationRef.current;
    const isCurrentBatch = () => verifyGenerationRef.current === generation
      && trustGenerationRef.current === trustGeneration && currentRepoRef.current === repo;
    activeVerificationBatchRef.current = true;
    for (const hash of hashes) {
      inFlightVerificationKeysRef.current.add(verificationKey(repo, hash));
    }
    replaceVerificationEntries(prev => {
      const next = { ...prev };
      for (const hash of hashes) {
        const key = verificationKey(repo, hash);
        const existing = next[key];
        next[key] = {
          stage: "verifying",
          visibleStatus: existing?.visibleStatus,
          signer: existing?.signer ?? null,
          fingerprint: existing?.fingerprint ?? null,
          requestId,
          concreteRequestId: existing?.concreteRequestId ?? 0,
          attempted: true,
          retryCount: existing?.stage === "failed" ? existing.retryCount + 1 : 0,
        };
      }
      return next;
    });

    verifyCommits(repo, hashes).then(results => {
      if (!isCurrentBatch()) return;
      const byHash = new Map(results.map(result => [result.hash, result]));
      replaceVerificationEntries(prev => {
        const next = { ...prev };
        for (const hash of hashes) {
          const key = verificationKey(repo, hash);
          const existing = next[key];
          if (!existing) continue;
          const result = byHash.get(hash);
          if (!result) {
            next[key] = {
              ...existing,
              stage: existing.visibleStatus ?? "idle",
              requestId: Math.max(existing.requestId, requestId),
              attempted: true,
            };
            continue;
          }
          const concreteStatus = concreteSignatureStatus(result.status);
          if (concreteStatus) {
            if (existing.concreteRequestId > requestId) continue;
            next[key] = {
              ...existing,
              stage: concreteStatus,
              visibleStatus: concreteStatus,
              signer: result.signer,
              fingerprint: result.fingerprint,
              requestId: Math.max(existing.requestId, requestId),
              concreteRequestId: requestId,
              attempted: true,
            };
          } else {
            next[key] = {
              ...existing,
              stage: existing.visibleStatus ?? "idle",
              requestId: Math.max(existing.requestId, requestId),
              attempted: true,
            };
          }
        }
        return next;
      });
    }).catch(() => {
      if (!isCurrentBatch()) return;
      replaceVerificationEntries(prev => {
        const next = { ...prev };
        for (const hash of hashes) {
          const key = verificationKey(repo, hash);
          const existing = next[key];
          if (!existing) continue;
          next[key] = {
            ...existing,
            stage: "failed",
            requestId: Math.max(existing.requestId, requestId),
            attempted: true,
          };
        }
        return next;
      });
    }).finally(() => {
      if (verifyGenerationRef.current === generation && currentRepoRef.current === repo) {
        for (const hash of hashes) {
          inFlightVerificationKeysRef.current.delete(verificationKey(repo, hash));
        }
        activeVerificationBatchRef.current = false;
        pumpVerificationRef.current();
      }
    });
  };

  const requestVerificationPump = useCallback(() => {
    if (verificationPumpQueuedRef.current) return;
    verificationPumpQueuedRef.current = true;
    Promise.resolve().then(() => {
      verificationPumpQueuedRef.current = false;
      pumpVerificationRef.current();
    });
  }, []);

  const requestDelayedVerificationPump = useCallback(() => {
    if (verificationPumpQueuedRef.current) return;
    verificationPumpQueuedRef.current = true;
    window.setTimeout(() => {
      verificationPumpQueuedRef.current = false;
      pumpVerificationRef.current();
    }, BACKGROUND_VERIFICATION_PUMP_DELAY_MS);
  }, []);

  const scheduleVerificationKey = useCallback((repo: string, hash: string) => {
    if (prevRepoRef.current !== repo || prevLogScopeRef.current !== logScope) return;
    const key = verificationKey(repo, hash);
    const existing = verificationEntriesRef.current[key];
    if (existing?.attempted && !(existing.stage === "failed" && existing.retryCount < 1)) return;
    if (queuedVerificationKeysRef.current.has(key) || inFlightVerificationKeysRef.current.has(key)) return;
    queuedVerificationKeysRef.current.add(key);
    verificationQueueRef.current.push(key);
  }, [logScope]);

  const handleVisibleSignedCommit = useCallback((index: number) => {
    if (!active || !repoPath) return;
    const commit = commits[index];
    if (!commit || commit.signatureStatus !== "signed") return;
    scheduleVerificationKey(repoPath, commit.hash);
    requestVerificationPump();
  }, [active, commits, repoPath, requestVerificationPump, scheduleVerificationKey]);

  const verifyVisibleSignedCommits = useCallback((startIndex: number, endIndex: number) => {
    if (!active || !repoPath) return;
    for (const commit of commits.slice(startIndex, endIndex + 1)) {
      if (commit.signatureStatus === "signed") scheduleVerificationKey(repoPath, commit.hash);
    }
    if (selectedCommitHash && commitByHash.get(selectedCommitHash)?.signatureStatus === "signed") {
      scheduleVerificationKey(repoPath, selectedCommitHash);
    }
    pumpVerificationRef.current();
  }, [active, repoPath, commits, selectedCommitHash, commitByHash, scheduleVerificationKey]);

  const verifyLoadedSignedCommits = useCallback(() => {
    if (!active || !repoPath || commits.length === 0) return;
    let scheduled = false;
    for (const commit of commits) {
      if (commit.signatureStatus !== "signed") continue;
      // Previously checked rows invalidated by a trust change wait until visible.
      if (verificationEntriesRef.current[verificationKey(repoPath, commit.hash)]) continue;
      const beforeLength = verificationQueueRef.current.length;
      scheduleVerificationKey(repoPath, commit.hash);
      if (verificationQueueRef.current.length !== beforeLength) scheduled = true;
    }
    if (scheduled) requestDelayedVerificationPump();
  }, [active, commits, repoPath, requestDelayedVerificationPump, scheduleVerificationKey]);

  const handleVisibleRange = useCallback((range: ListRange) => {
    if (!active) return;
    visibleRangeRef.current = range;
    if (!searching) {
      virtuosoRef.current?.getState(state => {
        normalHistoryStateRef.current = state;
      });
    }
    verifyVisibleSignedCommits(range.startIndex, range.endIndex);
    for (let i = range.startIndex; i <= Math.min(range.endIndex + 5, commits.length - 1); i++) {
      const email = commits[i]?.authorEmail;
      if (email) scheduleRef.current(email);
    }
  }, [active, commits, searching, verifyVisibleSignedCommits]);

  const handleItemsRendered = useCallback((items: ListItem<CommitHistoryItem>[]) => {
    if (items.length === 0) return;
    const indexes = items.map(item => item.index);
    handleVisibleRange({
      startIndex: Math.min(...indexes),
      endIndex: Math.max(...indexes),
    });
  }, [handleVisibleRange]);

  // Stored in a ref so .finally() callbacks always see the current version.
  const pumpRef = useRef<() => void>(() => {});
  pumpRef.current = () => {
    const gen = generationRef.current;
    const repo = currentRepoRef.current;
    while (activeRef.current < MAX_CONCURRENT_FETCHES && queueRef.current.length > 0) {
      const email = queueRef.current.shift()!;
      queuedEmailsRef.current.delete(email);
      if (!repo || fetchingRef.current.has(email)) continue;
      activeRef.current++;
      fetchingRef.current.add(email);
      invoke<string | null>("fetch_avatar", { email, repoPath: repo })
        .then(dataUrl => {
          if (generationRef.current === gen) {
            fetchedRef.current.add(email);
            startTransition(() => {
              setAvatars(prev => ({ ...prev, [email]: dataUrl }));
            });
          }
        })
        .catch(() => {
          if (generationRef.current === gen) {
            fetchedRef.current.add(email);
            startTransition(() => {
              setAvatars(prev => ({ ...prev, [email]: null }));
            });
          }
        })
        .finally(() => {
          fetchingRef.current.delete(email);
          if (generationRef.current === gen) {
            activeRef.current--;
            pumpRef.current();
          }
        });
    }
  };

  // Checks fetchedRef rather than avatars state so it's safe to call immediately after reset.
  const scheduleRef = useRef<(email: string) => void>(() => {});
  scheduleRef.current = (email: string) => {
    if (!currentRepoRef.current) return;
    if (fetchedRef.current.has(email) || fetchingRef.current.has(email)) return;
    if (queuedEmailsRef.current.has(email)) return;
    queuedEmailsRef.current.add(email);
    queueRef.current.push(email);
    pumpRef.current();
  };

  useEffect(() => {
    if (repoPath !== prevRepoRef.current || logScope !== prevLogScopeRef.current) {
      prevRepoRef.current = repoPath;
      prevLogScopeRef.current = logScope;
      generationRef.current++;
      queueRef.current = [];
      queuedEmailsRef.current.clear();
      activeRef.current = 0;
      fetchingRef.current.clear();
      fetchedRef.current.clear();
      setAvatars({});
      verificationEntriesRef.current = {};
      verificationQueueRef.current = [];
      queuedVerificationKeysRef.current.clear();
      inFlightVerificationKeysRef.current.clear();
      activeVerificationBatchRef.current = false;
      verificationPumpQueuedRef.current = false;
      setVerificationEntries({});
      setSigPopover(null);
      setHoveredCommitHash(null);
      setSelectedCommitHashes(() => {
        const nextHash = selectedCommitHash && commits.some(c => c.hash === selectedCommitHash)
          ? selectedCommitHash
          : commits[0]?.hash;
        return nextHash ? new Set([nextHash]) : new Set();
      });
      setSelectionAnchorHash(selectedCommitHash ?? commits[0]?.hash ?? null);
      verifyGenerationRef.current++;
    }
  }, [repoPath, logScope]);

  useEffect(() => {
    setSelectedCommitHashes(prev => {
      const next = new Set(Array.from(prev).filter(hash => commitHashes.has(hash)));
      if (next.size > 0 && (!selectedCommitHash || next.has(selectedCommitHash))) return next;
      if (selectedCommitHash && commitHashes.has(selectedCommitHash)) return new Set([selectedCommitHash]);
      if (next.size > 0) return next;
      const firstHash = commits[0]?.hash;
      return firstHash ? new Set([firstHash]) : new Set();
    });
    setSelectionAnchorHash(prev => {
      if (prev && commitHashes.has(prev)) return prev;
      if (selectedCommitHash && commitHashes.has(selectedCommitHash)) return selectedCommitHash;
      return commits[0]?.hash ?? null;
    });
  }, [commits, commitHashes, selectedCommitHash]);

  useEffect(() => {
    verificationQueueRef.current = verificationQueueRef.current.filter(key => {
      const hash = key.slice(key.indexOf("\u0000") + 1);
      if (commitByHash.get(hash)?.signatureStatus === "signed") return true;
      queuedVerificationKeysRef.current.delete(key);
      return false;
    });
    replaceVerificationEntries(prev => {
      const next: Record<string, VerificationEntry> = {};
      for (const [key, value] of Object.entries(prev)) {
        const hash = key.slice(key.indexOf("\u0000") + 1);
        if (commitByHash.get(hash)?.signatureStatus === "signed") next[key] = value;
      }
      return Object.keys(next).length === Object.keys(prev).length ? prev : next;
    });
  }, [commitByHash, replaceVerificationEntries]);

  // Virtuoso's rangeChanged only fires when the container has dimensions. If the
  // Log tab is hidden on load it never fires, so the first visible page is eager.
  useEffect(() => {
    verifyVisibleSignedCommits(visibleRangeRef.current.startIndex, visibleRangeRef.current.endIndex);
  }, [verifyVisibleSignedCommits]);

  useEffect(() => {
    verifyLoadedSignedCommits();
  }, [verifyLoadedSignedCommits]);

  useEffect(() => {
    if (!active) return;
    const eager = Math.min(commits.length, 20);
    for (let i = 0; i < eager; i++) {
      const email = commits[i]?.authorEmail;
      if (email) scheduleRef.current(email);
    }
  }, [active, commits]);

  const revalidateRef = useRef<() => void>(() => {});
  revalidateRef.current = () => {
    // Let the old process finish, but never publish its result under new trust settings.
    trustGenerationRef.current++;
    verificationQueueRef.current = [];
    queuedVerificationKeysRef.current.clear();
    inFlightVerificationKeysRef.current.clear();
    replaceVerificationEntries(previous => {
      const pending: Record<string, VerificationEntry> = {};
      for (const [key, entry] of Object.entries(previous)) {
        const warning = entry.visibleStatus && entry.visibleStatus !== "verified";
        pending[key] = {
          ...entry,
          stage: "idle",
          attempted: false,
          retryCount: 0,
          visibleStatus: warning ? entry.visibleStatus : undefined,
          signer: warning ? entry.signer : null,
          fingerprint: warning ? entry.fingerprint : null,
        };
      }
      return pending;
    });
    const {startIndex, endIndex} = visibleRangeRef.current;
    verifyVisibleSignedCommits(startIndex, endIndex);
  };

  useEffect(() => {
    if (previousRevisionRef.current === verificationRevision) return;
    previousRevisionRef.current = verificationRevision;
    revalidateRef.current();
  }, [verificationRevision]);

  useEffect(() => {
    const settings = listen("settings-updated", () => {
      generationRef.current++;
      queueRef.current = [];
      queuedEmailsRef.current.clear();
      activeRef.current = 0;
      fetchingRef.current.clear();
      fetchedRef.current.clear();
      setAvatars({});
    });
    const signatures = listen("signature-settings-updated", () => revalidateRef.current());
    return () => {
      verificationQueueRef.current = [];
      queuedVerificationKeysRef.current.clear();
      void settings.then(unlisten => unlisten());
      void signatures.then(unlisten => unlisten());
    };
  }, []);

  const handleSelectCommit = useCallback((hash: string, index: number, event: React.MouseEvent) => {
    if (event.shiftKey && selectionAnchorHash) {
      setSelectedCommitHashes(new Set(getCommitRangeHashes(commits, selectionAnchorHash, index)));
    } else if (event.ctrlKey || event.metaKey) {
      setSelectedCommitHashes(prev => {
        const next = new Set(prev);
        if (next.has(hash) && next.size > 1) {
          next.delete(hash);
        } else {
          next.add(hash);
        }
        return next;
      });
      setSelectionAnchorHash(hash);
    } else {
      setSelectedCommitHashes(new Set([hash]));
      setSelectionAnchorHash(hash);
    }
    onSelectCommit(hash);
  }, [commits, selectionAnchorHash, onSelectCommit]);

  const handleCommitContextMenu = useCallback((hash: string, index: number, x: number, y: number) => {
    if (!selectedCommitHashes.has(hash)) {
      setSelectedCommitHashes(new Set([hash]));
      setSelectionAnchorHash(hash);
      onSelectCommit(hash);
    }
    setCommitMenu({ hash, x, y });
  }, [selectedCommitHashes, onSelectCommit]);

  const moveSelectedCommit = useCallback((offset: number) => {
    if (commits.length === 0) return;

    const selectedIndex = commits.findIndex(commit => selectedCommitHashes.has(commit.hash));
    const currentIndex = selectedIndex === -1
      ? (offset > 0 ? -1 : commits.length)
      : selectedIndex;
    const nextIndex = Math.max(0, Math.min(commits.length - 1, currentIndex + offset));
    const nextHash = commits[nextIndex]?.hash;
    if (!nextHash) return;
    if (selectedIndex === nextIndex && selectedCommitHashes.size === 1 && selectedCommitHashes.has(nextHash)) return;

    setSelectedCommitHashes(new Set([nextHash]));
    setSelectionAnchorHash(nextHash);
    onSelectCommit(nextHash);

    if (nextIndex < visibleRangeRef.current.startIndex) {
      virtuosoRef.current?.scrollToIndex({ index: nextIndex, align: "start" });
    } else if (nextIndex > visibleRangeRef.current.endIndex) {
      virtuosoRef.current?.scrollToIndex({ index: nextIndex, align: "end" });
    }
  }, [commits, onSelectCommit, selectedCommitHashes]);

  const handleLogKeyDown = useCallback((event: React.KeyboardEvent<HTMLDivElement>) => {
    if (
      commitMenu
      || sigPopover
      || isInteractiveTarget(event.target)
      || event.altKey
      || event.ctrlKey
      || event.metaKey
      || event.shiftKey
    ) return;

    if (event.key === "ArrowDown") {
      event.preventDefault();
      moveSelectedCommit(1);
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      moveSelectedCommit(-1);
    }
  }, [commitMenu, moveSelectedCommit, sigPopover]);

  const handleLogMouseDown = useCallback((event: React.MouseEvent<HTMLDivElement>) => {
    if (isInteractiveTarget(event.target)) return;
    if (!(event.target instanceof Element) || !event.target.closest(".log-view__row")) return;
    logViewRef.current?.focus({ preventScroll: true });
  }, []);

  const copyText = useCallback((text: string) => {
    navigator.clipboard?.writeText(text).catch(() => {});
  }, []);

  const upstreamInList = commitMarkers.upstreamHead
    ? commits.some(c => c.hash === commitMarkers.upstreamHead)
    : true;
  const showUpstreamNotice = Boolean(
    !searching && commitMarkers.upstreamRef && commitMarkers.upstreamHead && !upstreamInList,
  );
  const historyNotice = logScope === "allRefs"
    ? t("log.historyAllRefs")
    : detachedHead && shallow
      ? t("log.historyDetachedShallow")
      : detachedHead
        ? t("log.historyDetached")
        : shallow
          ? t("log.historyShallow")
          : null;

  const handleCloseSigPopover = useCallback(() => setSigPopover(null), []);
  const handleHoverCommit = useCallback((hash: string | null) => setHoveredCommitHash(hash), []);
  const handleLoadMore = useCallback(() => {
    if (loadingMore) return;
    if (!searching) pendingRevealIndexRef.current = commits.length;
    loadMore();
  }, [loadMore, loadingMore, searching]);
  useEffect(() => {
    const revealIndex = pendingRevealIndexRef.current;
    if (revealIndex === null) return;
    if (commits.length > revealIndex) {
      pendingRevealIndexRef.current = null;
      virtuosoRef.current?.scrollToIndex({ index: revealIndex, align: "start" });
      return;
    }
    if (!loadingMore && (loadMoreError || !hasMore)) {
      pendingRevealIndexRef.current = null;
    }
  }, [commits.length, hasMore, loadingMore, loadMoreError]);
  const Footer = useCallback(() => {
    if (searching && searchState !== "paused") return null;
    if (!hasMore || commits.length === 0) return null;
    return (
      <div className="log-view__load-more">
        {!searching && loadMoreError && (
          <div className="log-view__load-more-error">
            {t("log.loadMoreFailed", { message: loadMoreError })}
          </div>
        )}
        <button
          type="button"
          className="log-view__load-more-btn"
          onClick={handleLoadMore}
          disabled={loadingMore}
        >
          {loadingMore
            ? (searching ? t("log.searchingMore") : t("log.loadingMore"))
            : (searching ? t("log.loadMoreSearchResults") : t("log.viewNextCommits", { count: pageSize }))}
        </button>
      </div>
    );
  }, [commits.length, handleLoadMore, hasMore, loadMoreError, loadingMore, pageSize, searchState, searching, t]);
  const striped = (index: number): "Subtle" | "Strong" | undefined => {
    if (rowStriping === "Off" || index % 2 === 0) return undefined;
    return rowStriping;
  };
  const popoverVerification = sigPopover && repoPath
    ? verificationEntries[verificationKey(repoPath, sigPopover.hash)]
    : undefined;
  const visibleSigPopover = sigPopover && popoverVerification?.visibleStatus
    ? {
      ...sigPopover,
      status: popoverVerification.visibleStatus,
      signer: popoverVerification.signer,
      fingerprint: popoverVerification.fingerprint,
    }
    : sigPopover?.status === "verified"
      ? {...sigPopover, status: "signed" as const, signer: null, fingerprint: null}
      : sigPopover;

  return (
    <div
      ref={logViewRef}
      className="log-view"
      role="listbox"
      aria-label={t("tabs.log")}
      tabIndex={0}
      onKeyDown={handleLogKeyDown}
      onMouseDown={handleLogMouseDown}
    >
      {historyNotice && <div className="log-view__notice">{historyNotice}</div>}
      {showUpstreamNotice && (
        <div className="log-view__notice">
          {t("log.upstreamOutside", { ref: commitMarkers.upstreamRef })}
        </div>
      )}
      {searching && (
        <div className="log-view__search-status" role="status" aria-live="polite">
          {searchState === "scanning" && t("log.searching", { count: searchScanned })}
          {searchState === "paused" && t("log.searchPaused", { count: commits.length, scanned: searchScanned })}
          {searchState === "complete" && t("log.searchComplete", { count: commits.length, scanned: searchScanned })}
          {searchState === "error" && t("log.searchFailed", { message: searchError?.details || t("log.unknownSearchError") })}
        </div>
      )}
      {searching && searchState === "error" && onRestartSearch && (
        <div className="log-view__search-error">
          <button type="button" className="log-view__load-more-btn" onClick={onRestartSearch}>
            {t("log.restartSearch")}
          </button>
        </div>
      )}
      <Virtuoso
        key={searching ? `search-${searchSessionKey ?? "current"}` : "history"}
        ref={virtuosoRef}
        scrollerRef={attachScroller}
        style={{ flex: 1 }}
        data={commits}
        restoreStateFrom={searching ? undefined : normalHistoryStateRef.current ?? undefined}
        itemContent={(index, c) => {
          const resolved = repoPath ? verificationEntries[verificationKey(repoPath, c.hash)] : undefined;
          const stageStatus = resolved ? concreteSignatureStatus(resolved.stage as SignatureStatus) : null;
          const effectiveSigStatus = resolved?.visibleStatus ?? stageStatus ?? c.signatureStatus;
          return (
            <CommitRow
              commit={c}
              index={index}
              graphRow={commitGraph?.rows[c.hash]}
              graphLaneCount={graphLaneCount}
              graphScrollLeft={graphScrollLeft}
              effectiveSigStatus={effectiveSigStatus}
              signer={resolved?.signer}
              fingerprint={resolved?.fingerprint}
              isSelected={selectedCommitHashes.has(c.hash)}
              isHead={commitMarkers.localHead === c.hash}
              isUpstream={commitMarkers.upstreamHead === c.hash}
              upstreamRef={commitMarkers.upstreamRef}
              avatarUrl={c.authorEmail ? avatars[c.authorEmail] : undefined}
              striped={striped(index)}
              showCommitGraph={effectiveShowCommitGraph}
              highlightedGraphHashes={highlightedGraphHashes}
              onSelectCommit={handleSelectCommit}
              onHoverCommit={handleHoverCommit}
              onVisibleSignedCommit={handleVisibleSignedCommit}
              onContextMenu={handleCommitContextMenu}
              onBadgeClick={(hash, rect, status, signer, fp, keyType, date) =>
                setSigPopover({ hash, rect, status, signer, fingerprint: fp, keyType, date })
              }
            />
          );
        }}
        rangeChanged={handleVisibleRange}
        itemsRendered={handleItemsRendered}
        components={{
          EmptyPlaceholder: () => {
            if (searching && searchState === "error") {
              return null;
            }
            if (logError) {
              return <div className="log-view__empty">{t("log.loadFailed", { message: logError })}</div>;
            }
            if (searching) {
              if (searchState === "scanning" || searchState === "paused") {
                return null;
              }
              if (searchState !== "complete") return null;
              return <div className="log-view__empty">{t("log.noCommitsFound")}</div>;
            }
            if (logLoading) {
              return <div className="log-view__empty">{t("log.loading")}</div>;
            }
            return (
              <div className="log-view__empty">
                {logScope === "allRefs" ? t("log.noCommitsAllRefs") : t("log.noCommits")}
              </div>
            );
          },
          Footer,
        }}
      />
      {graphOverflows && (
        <div className="log-view__graph-scroll-row">
          <div
            ref={graphScrollRef}
            className="log-view__graph-scroll"
            style={{ width: graphViewportWidth }}
            tabIndex={0}
            role="region"
            aria-label={t("log.graphScroll")}
            onScroll={handleGraphScroll}
            onKeyDown={event => event.stopPropagation()}
          >
            <div className="log-view__graph-scroll-content" style={{ width: graphContentWidth }} />
          </div>
        </div>
      )}
      {visibleSigPopover && <SignaturePopover data={visibleSigPopover} repoPath={repoPath} onClose={handleCloseSigPopover} />}
      {commitMenu && commitMenuCommits.length > 0 && (
        <ContextMenu
          x={commitMenu.x}
          y={commitMenu.y}
          onClose={() => setCommitMenu(null)}
          items={[
            {
              label: t("log.copyCommitHash"),
              onClick: () => copyText(commitMenuCommits.map(c => c.hash).join("\n")),
            },
            {
              label: t("log.copyShortHash"),
              onClick: () => copyText(commitMenuCommits.map(c => c.shortHash).join("\n")),
            },
            {
              label: t("log.copySubject"),
              onClick: () => copyText(commitMenuCommits.map(c => c.message).join("\n")),
            },
            {
              label: t("log.copyDetails"),
              onClick: () => copyText(formatCommitDetails(commitMenuCommits)),
            },
            ...(onExportCommitPatch ? [
              { type: "separator" as const },
              {
                label: t(commitMenuCommits.length === 1 ? "log.exportCommitPatch" : "log.exportCommitPatches"),
                onClick: () => onExportCommitPatch(commitMenuCommits.map(c => c.hash)),
              },
            ] : []),
            ...(commitMenuCommits.length === 1 && (onCherryPickAtCommit || onRevertAtCommit || onResetToCommit || onCreateTagAtCommit) ? [
              { type: "separator" as const },
            ] : []),
            ...(commitMenuCommits.length === 1 && onCherryPickAtCommit ? [{
              label: t("log.cherryPickCommit"),
              onClick: () => onCherryPickAtCommit(commitMenuCommits[0].hash),
            }] : []),
            ...(commitMenuCommits.length === 1 && onRevertAtCommit ? [{
              label: t("log.revertCommit"),
              onClick: () => onRevertAtCommit(commitMenuCommits[0].hash),
            }] : []),
            ...(commitMenuCommits.length === 1 && onResetToCommit ? [
              { label: t("log.softReset"), onClick: () => onResetToCommit(commitMenuCommits[0].hash, "soft") },
              { label: t("log.mixedReset"), onClick: () => onResetToCommit(commitMenuCommits[0].hash, "mixed") },
            ] : []),
            ...(commitMenuCommits.length === 1 && onCreateTagAtCommit && (onCherryPickAtCommit || onRevertAtCommit || onResetToCommit) ? [
              { type: "separator" as const },
            ] : []),
            ...(commitMenuCommits.length === 1 && onCreateTagAtCommit ? [{
              label: t("log.createTagHere"),
              onClick: () => onCreateTagAtCommit(commitMenuCommits[0].hash),
            }] : []),
          ]}
        />
      )}
    </div>
  );
}
