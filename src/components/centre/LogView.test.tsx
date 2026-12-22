// @vitest-environment jsdom
import React from "react";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { StateSnapshot } from "react-virtuoso";
import type { CommitHistoryItem, CommitMarkers, Settings } from "../../types";
import "../../i18n";
import { LogView } from "./LogView";
import {
  addSshSigningKeyToAllowedSigners,
  getSettings,
  getSshAllowedSignerStatus,
  verifyCommits,
} from "../../api/commands";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async () => null),
}));

const eventListeners = vi.hoisted(() => new Map<string, Array<(event: { payload: unknown }) => void>>());
const virtuosoRange = vi.hoisted(() => ({
  current: null as ((range: { startIndex: number; endIndex: number }) => void) | null,
}));
const virtuosoItemsRendered = vi.hoisted(() => ({
  current: null as ((items: Array<{ index: number }>) => void) | null,
}));
const virtuosoSetVisibleRange = vi.hoisted(() => ({
  current: null as ((range: { startIndex: number; endIndex: number }) => void) | null,
}));
const virtuosoEndReached = vi.hoisted(() => ({
  current: null as (() => void) | null,
}));
const virtuosoScrollToIndex = vi.hoisted(() => vi.fn());
const virtuosoRestoreState = vi.hoisted(() => ({ current: undefined as StateSnapshot | undefined }));
const virtuosoCallbacksEnabled = vi.hoisted(() => ({
  current: true,
}));

vi.mock("@tauri-apps/api/event", () => ({
  emit: vi.fn(async (event: string) => {
    for (const listener of eventListeners.get(event) ?? []) {
      listener({ payload: undefined });
    }
  }),
  listen: vi.fn(async (event: string, callback: (event: { payload: unknown }) => void) => {
    const listeners = eventListeners.get(event) ?? [];
    listeners.push(callback);
    eventListeners.set(event, listeners);
    return vi.fn(() => {
      const current = eventListeners.get(event) ?? [];
      eventListeners.set(event, current.filter(listener => listener !== callback));
    });
  }),
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({
  message: vi.fn(async () => "Ok"),
}));

vi.mock("../../api/commands", () => ({
  addSshSigningKeyToAllowedSigners: vi.fn(async () => ({ message: "Added", backendUsed: "git-cli" })),
  getSettings: vi.fn(async () => settingsPayload),
  getSshAllowedSignerStatus: vi.fn(async () => ({
    setupNeeded: false,
    targetPath: null,
    blockingReason: null,
    allowedSignersConfigured: false,
    allowedSignersExists: false,
    signingKeyPresent: false,
    signingKeyTrusted: false,
    resolvedPublicKeyFingerprint: null,
    reason: "notSsh",
  })),
  verifyCommits: vi.fn(async () => []),
}));

const mockAddSshSigningKeyToAllowedSigners = vi.mocked(addSshSigningKeyToAllowedSigners);
const mockGetSettings = vi.mocked(getSettings);
const mockGetSshAllowedSignerStatus = vi.mocked(getSshAllowedSignerStatus);
const mockVerifyCommits = vi.mocked(verifyCommits);

function emitEvent(event: string, payload: unknown = undefined) {
  for (const listener of eventListeners.get(event) ?? []) {
    listener({ payload });
  }
}

async function waitForSignatureSettingsListener() {
  await waitFor(() => expect(eventListeners.get("signature-settings-updated")?.length).toBe(1));
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((r, j) => {
    resolve = r;
    reject = j;
  });
  return { promise, resolve, reject };
}

vi.mock("react-virtuoso", () => ({
  Virtuoso: React.forwardRef(({ data, itemContent, components: Components, rangeChanged, itemsRendered, endReached, restoreStateFrom }: {
    data: CommitHistoryItem[];
    itemContent: (index: number, item: CommitHistoryItem) => React.ReactNode;
    components?: { EmptyPlaceholder?: React.ComponentType; Footer?: React.ComponentType };
    rangeChanged?: (range: { startIndex: number; endIndex: number }) => void;
    itemsRendered?: (items: Array<{ index: number }>) => void;
    endReached?: () => void;
    restoreStateFrom?: StateSnapshot;
  }, ref: React.Ref<{ scrollToIndex: (location: { index: number; align?: string } | number) => void }>) => {
    virtuosoRestoreState.current = restoreStateFrom;
    const [visibleRange, setVisibleRange] = React.useState({ startIndex: Math.floor((restoreStateFrom?.scrollTop ?? 0) / 40), endIndex: Math.min(data.length - 1, Math.floor((restoreStateFrom?.scrollTop ?? 0) / 40) + 19) });
    const visibleStart = Math.min(visibleRange.startIndex, Math.max(data.length - 1, 0));
    const visibleEnd = Math.min(visibleRange.endIndex, Math.max(data.length - 1, 0));
    const visibleItems = React.useMemo(
      () => data.slice(visibleStart, visibleEnd + 1),
      [data, visibleEnd, visibleStart],
    );
    virtuosoRange.current = rangeChanged ?? null;
    virtuosoItemsRendered.current = itemsRendered ?? null;
    virtuosoSetVisibleRange.current = setVisibleRange;
    virtuosoEndReached.current = endReached ?? null;
    React.useImperativeHandle(ref, () => ({
      scrollToIndex: virtuosoScrollToIndex,
      getState: (callback: (state: { ranges: []; scrollTop: number }) => void) => callback({ ranges: [], scrollTop: visibleStart * 40 }),
    }));
    React.useEffect(() => {
      setVisibleRange(current => ({
        startIndex: Math.min(current.startIndex, Math.max(data.length - 1, 0)),
        endIndex: Math.min(current.endIndex, Math.max(data.length - 1, 0)),
      }));
    }, [data.length]);
    React.useEffect(() => {
      if (!virtuosoCallbacksEnabled.current || data.length === 0) return;
      const range = { startIndex: visibleStart, endIndex: visibleEnd };
      rangeChanged?.(range);
      itemsRendered?.(visibleItems.map((_, offset) => ({
        index: visibleStart + offset,
        originalIndex: visibleStart + offset,
      })));
      return () => {
        if (virtuosoSetVisibleRange.current === setVisibleRange) virtuosoSetVisibleRange.current = null;
      };
    }, [data.length, itemsRendered, rangeChanged, visibleEnd, visibleItems, visibleStart]);
    return (
      <div>
        {data.length === 0 && Components?.EmptyPlaceholder ? <Components.EmptyPlaceholder /> : null}
        {visibleItems.map((item, offset) => {
          const index = visibleStart + offset;
          return (
            <div
              key={item.hash}
              data-index={index}
              data-testid={`virtuoso-item-${index}`}
            >
              {itemContent(index, item)}
            </div>
          );
        })}
        {Components?.Footer ? <Components.Footer /> : null}
      </div>
    );
  }),
}));

vi.mock("../shared/ContextMenu", () => ({
  ContextMenu: ({ items }: {
    items: Array<{ label: string; onClick: () => void } | { type: "separator" }>;
  }) => (
    <div role="menu">
      {items.map((item, index) => {
        if ("type" in item) return <div key={`separator-${index}`} role="separator" />;
        return (
          <button key={item.label} type="button" onClick={item.onClick}>
            {item.label}
          </button>
        );
      })}
    </div>
  ),
}));

const writeText = vi.fn(async () => {});

const settingsPayload: Settings = {
  backendMode: "Default",
  showResultLog: false,
  themeMode: "System",
  uiTextScale: 1,
  wrapDiffLines: false,
  rowStriping: "Off",
  enableLocalCopy: false,
  persistentErrorToasts: false,
  errorToastClearDelayMs: 5000,
  leftPaneWidth: 300,
  rightPaneWidth: 380,
  confirmRevert: true,
  avatarProvider: "Libravatar",
  tryPlatformFirst: true,
  defaultCloneDir: "",
  commitDateMode: "AuthorDate",
  commitPrimaryAction: "commit",
  commitMessageRecommendedLength: 72,
  pushFollowTags: false,
  autoCheckForUpdatesOnLaunch: true,
  autoInstallUpdates: false,
  updateEndpoint: "",
  linuxGraphicsMode: "Auto",
  linuxTerminalEmulator: "auto",
  linuxTerminalCustomCommand: "",
  repoOpenBehaviour: "Ask",
  gitExecutablePath: "",
  gpgKeyserverVerificationEnabled: false,
  extensions: {ai: {
    enabled: false,
    selectedProfileId: "",
    profiles: [],
    commitContextLimitKib: 24,
    conflictContextLimitKib: 48,
    commitMessageMaxTokens: 512,
    conflictResolutionMaxTokens: 4096,
    commitMessagePrompt: "Write a concise commit message.",
    conflictResolutionPrompt: "Resolve the conflict.",
    includeCommitHistory: true,
    globalExclusions: [],
    consentedDestinations: [],
    repositoryPolicies: {},
    usageHistory: [],
  }},
};

function commit(index: number, overrides: Partial<CommitHistoryItem> = {}): CommitHistoryItem {
  return {
    hash: `hash-${index}`.padStart(40, "0"),
    shortHash: `hash-${index}`,
    author: `Author ${index}`,
    authorEmail: `author${index}@example.com`,
    date: `2026-05-2${index}T10:00:00Z`,
    message: `Subject ${index}`,
    parentHashes: [],
    refDecorations: [],
    signatureStatus: "none",
    keyType: null,
    ...overrides,
  };
}

function graphHash(label: string): string {
  return label.padEnd(40, "0");
}

function wideCommitGraphHistory(): CommitHistoryItem[] {
  const trunkCommits = Array.from({ length: 12 }, (_, index) => {
    const trunkNumber = index + 1;
    const trunkLabel = `trunk-${String(trunkNumber).padStart(2, "0")}`;
    const parentLabel = trunkNumber === 1
      ? "root"
      : `trunk-${String(trunkNumber - 1).padStart(2, "0")}`;
    return commit(1, {
      hash: graphHash(trunkLabel),
      shortHash: trunkLabel,
      message: `Trunk commit ${trunkNumber}`,
      parentHashes: [graphHash(parentLabel)],
    });
  });
  const mergeCommits: CommitHistoryItem[] = [];
  let firstParentLabel = "trunk-12";
  for (let mergeNumber = 1; mergeNumber <= 12; mergeNumber += 1) {
    const mergeLabel = `merge-${String(mergeNumber).padStart(2, "0")}`;
    mergeCommits.push(commit(1, {
      hash: graphHash(mergeLabel),
      shortHash: mergeLabel,
      message: `Consecutive merge ${mergeNumber}`,
      parentHashes: [
        graphHash(firstParentLabel),
        graphHash(`trunk-${String(mergeNumber).padStart(2, "0")}`),
      ],
    }));
    firstParentLabel = mergeLabel;
  }

  return [
    ...mergeCommits.reverse(),
    ...trunkCommits.reverse(),
    commit(1, {
      hash: graphHash("root"),
      shortHash: "root",
      message: "Root commit",
    }),
  ];
}

function rowFor(subject: string): HTMLElement {
  const row = screen.getByText(subject).closest(".log-view__row");
  if (!row) throw new Error(`Missing row for ${subject}`);
  return row as HTMLElement;
}

function prominentRefLabelsFor(subject: string): string[] {
  return Array.from(rowFor(subject).querySelectorAll(".log-view__refs--prominent .log-view__ref-label"))
    .map(label => label.textContent ?? "");
}

function inlineRefLabelsFor(subject: string): string[] {
  return Array.from(rowFor(subject).querySelectorAll(".log-view__meta .log-view__refs--inline .log-view__ref-label"))
    .map(label => label.textContent ?? "");
}

function renderLog(overrides: Partial<React.ComponentProps<typeof LogView>> = {}) {
  const commits = overrides.commits ?? [commit(1), commit(2), commit(3)];
  const commitMarkers: CommitMarkers = {
    localHead: null,
    upstreamHead: null,
    upstreamRef: null,
  };

  const view = (props: Partial<React.ComponentProps<typeof LogView>>) => (
    <LogView
      active
      repoPath={null}
      commits={commits}
      loadMore={vi.fn()}
      hasMore={false}
      loadingMore={false}
      loadMoreError={null}
      pageSize={100}
      logLoading={false}
      logError={null}
      commitMarkers={commitMarkers}
      logScope="currentCheckout"
      rowStriping="Off"
      showCommitGraph
      detachedHead={false}
      shallow={false}
      selectedCommitHash={commits[0]?.hash ?? null}
      onSelectCommit={vi.fn()}
      {...props}
    />
  );
  const rendered = render(view(overrides));
  return { ...rendered, rerenderLog: (props: Partial<React.ComponentProps<typeof LogView>>) => rendered.rerender(view(props)) };
}

describe("LogView commit selection", () => {
  beforeEach(() => {
    writeText.mockClear();
    eventListeners.clear();
    virtuosoRange.current = null;
    virtuosoItemsRendered.current = null;
    virtuosoSetVisibleRange.current = null;
    virtuosoEndReached.current = null;
    virtuosoScrollToIndex.mockClear();
    virtuosoCallbacksEnabled.current = true;
    mockAddSshSigningKeyToAllowedSigners.mockReset();
    mockAddSshSigningKeyToAllowedSigners.mockResolvedValue({ message: "Added", backendUsed: "git-cli" });
    mockGetSettings.mockReset();
    mockGetSettings.mockResolvedValue(settingsPayload);
    mockGetSshAllowedSignerStatus.mockReset();
    mockGetSshAllowedSignerStatus.mockResolvedValue({
      setupNeeded: false,
      targetPath: null,
      blockingReason: null,
      allowedSignersConfigured: false,
      allowedSignersExists: false,
      signingKeyPresent: false,
      signingKeyTrusted: false,
      resolvedPublicKeyFingerprint: null,
      reason: "notSsh",
    });
    mockVerifyCommits.mockReset();
    mockVerifyCommits.mockResolvedValue([]);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
  });


  it("restores normal history scroll after searching and resets each search list", () => {
    const commits = Array.from({ length: 80 }, (_, index) => commit(index + 1));
    expect(new Set(commits.map(item => item.hash)).size).toBe(commits.length);
    const { rerenderLog } = renderLog({ commits });
    act(() => { virtuosoSetVisibleRange.current?.({ startIndex: 40, endIndex: 59 }); });
    rerenderLog({ commits: [commit(100)], searching: true, searchState: "complete", searchSessionKey: "first" });
    expect(virtuosoRestoreState.current).toBeUndefined();
    expect(screen.getByText("Subject 100")).toBeInTheDocument();
    rerenderLog({ commits: [commit(101)], searching: true, searchState: "complete", searchSessionKey: "second" });
    expect(virtuosoRestoreState.current).toBeUndefined();
    rerenderLog({ commits });
    expect(virtuosoRestoreState.current?.scrollTop).toBe(1600);
  });

  it("selects one commit on plain click", () => {
    const onSelectCommit = vi.fn();
    renderLog({ onSelectCommit });

    fireEvent.click(rowFor("Subject 2"));

    expect(rowFor("Subject 1")).toHaveAttribute("aria-selected", "false");
    expect(rowFor("Subject 2")).toHaveAttribute("aria-selected", "true");
    expect(onSelectCommit).toHaveBeenCalledWith(commit(2).hash);
  });

  it("moves commit selection with arrow keys", () => {
    const onSelectCommit = vi.fn();
    renderLog({ onSelectCommit });

    fireEvent.keyDown(screen.getByRole("listbox", { name: "Log" }), { key: "ArrowDown" });

    expect(rowFor("Subject 1")).toHaveAttribute("aria-selected", "false");
    expect(rowFor("Subject 2")).toHaveAttribute("aria-selected", "true");
    expect(onSelectCommit).toHaveBeenLastCalledWith(commit(2).hash);

    fireEvent.keyDown(screen.getByRole("listbox", { name: "Log" }), { key: "ArrowUp" });

    expect(rowFor("Subject 1")).toHaveAttribute("aria-selected", "true");
    expect(rowFor("Subject 2")).toHaveAttribute("aria-selected", "false");
    expect(onSelectCommit).toHaveBeenLastCalledWith(commit(1).hash);
  });

  it("reveals a keyboard-selected commit outside the visible range", () => {
    const onSelectCommit = vi.fn();
    const commits = Array.from({ length: 25 }, (_, index) => {
      const shortHash = `hash-${String(index + 1).padStart(2, "0")}`;
      return commit(index + 1, {
        hash: shortHash.padEnd(40, "0"),
        shortHash,
      });
    });
    renderLog({
      commits,
      selectedCommitHash: commits[19].hash,
      onSelectCommit,
    });

    fireEvent.keyDown(screen.getByRole("listbox", { name: "Log" }), { key: "ArrowDown" });

    expect(onSelectCommit).toHaveBeenCalledWith(commits[20].hash);
    expect(virtuosoScrollToIndex).toHaveBeenCalledWith({ index: 20, align: "end" });
  });

  it("renders the commit graph beside log rows", () => {
    renderLog({
      commits: [
        commit(1, { parentHashes: [commit(2).hash] }),
        commit(2),
      ],
    });

    expect(rowFor("Subject 1").querySelector(".log-view__graph-node")).not.toBeNull();
    expect(screen.queryByRole("region", { name: "Scroll commit graph horizontally" })).toBeNull();
  });

  it("assigns stable theme-aware colours to generated avatars", () => {
    renderLog({
      commits: [
        commit(1, { author: "Same Author" }),
        commit(2, { author: "Same Author" }),
        commit(3, { author: "Different Author" }),
      ],
    });

    const firstAvatar = rowFor("Subject 1").querySelector(".log-view__avatar");
    const secondAvatar = rowFor("Subject 2").querySelector(".log-view__avatar");
    const thirdAvatar = rowFor("Subject 3").querySelector(".log-view__avatar");

    expect(firstAvatar).toHaveClass("generated-avatar--colour-1");
    expect(secondAvatar).toHaveClass("generated-avatar--colour-1");
    expect(thirdAvatar).toHaveClass("generated-avatar--colour-2");
    expect(firstAvatar).not.toHaveAttribute("style");
  });

  it("keeps over-limit graph lanes distinct inside a fixed viewport", () => {
    renderLog({ commits: wideCommitGraphHistory() });

    const mergeRow = rowFor("Consecutive merge 3");
    const shiftedLane = mergeRow.querySelector(
      ".log-view__graph-connectors path[d='M 113 50 C 113 72 125 78 125 100']",
    );
    const graphViewport = mergeRow.querySelector<HTMLElement>(".log-view__graph");
    const graphScroll = screen.getByRole("region", { name: "Scroll commit graph horizontally" });
    const graphScrollContent = graphScroll.querySelector<HTMLElement>(".log-view__graph-scroll-content");

    expect(shiftedLane).not.toBeNull();
    expect(graphViewport).toHaveStyle({ width: "120px" });
    expect(graphScroll).toHaveStyle({ width: "120px" });
    expect(graphScrollContent).toHaveStyle({ width: "144px" });
  });

  it("scrolls every graph row through one shared viewport", () => {
    const onSelectCommit = vi.fn();
    renderLog({ commits: wideCommitGraphHistory(), onSelectCommit });

    const graphScroll = screen.getByRole("region", { name: "Scroll commit graph horizontally" });
    fireEvent.scroll(graphScroll, { target: { scrollLeft: 24 } });
    fireEvent.keyDown(graphScroll, { key: "ArrowDown" });

    const visibleGraphs = Array.from(document.querySelectorAll(".log-view__graph-connectors"));
    expect(visibleGraphs.length).toBeGreaterThan(1);
    for (const graph of visibleGraphs) {
      expect(graph).toHaveAttribute("viewBox", "24 0 120 100");
    }
    expect(onSelectCommit).not.toHaveBeenCalled();
  });

  it("does not draw a premature bottom vertical for a merge side parent", () => {
    const main = commit(3);
    const feature = commit(2, { parentHashes: [main.hash] });
    const merge = commit(1, { parentHashes: [main.hash, feature.hash] });
    renderLog({ commits: [merge, feature, main] });

    const mergeRow = rowFor("Subject 1");
    const sideConnector = mergeRow.querySelector(".log-view__graph-connectors path[d='M 5 50 C 5 72 17 78 17 100']");
    const firstParentContinuation = mergeRow.querySelector(".log-view__graph-connectors path[d='M 5 50 L 5 100']");
    const prematureSideContinuation = mergeRow.querySelector(".log-view__graph-connectors path[d='M 17 50 L 17 100']");

    expect(sideConnector).not.toBeNull();
    expect(firstParentContinuation).not.toBeNull();
    expect(prematureSideContinuation).toBeNull();
  });

  it("blends colours across lane-changing graph curves", () => {
    const main = commit(3);
    const feature = commit(2, { parentHashes: [main.hash] });
    const merge = commit(1, { parentHashes: [main.hash, feature.hash] });
    renderLog({ commits: [merge, feature, main] });

    const mergeRow = rowFor("Subject 1");
    const sideConnector = mergeRow.querySelector(".log-view__graph-connectors path[d='M 5 50 C 5 72 17 78 17 100']");
    const stroke = sideConnector?.getAttribute("stroke") ?? "";
    const gradientId = stroke.match(/^url\(#(.+)\)$/)?.[1];
    const gradient = gradientId
      ? mergeRow.querySelector(`linearGradient[id="${gradientId}"]`)
      : null;
    const stops = Array.from(gradient?.querySelectorAll("stop") ?? []);

    expect(gradient).not.toBeNull();
    expect(stops.map(stop => stop.getAttribute("stop-color"))).toEqual([
      "var(--commit-graph-lane-0)",
      "var(--commit-graph-lane-1)",
    ]);
  });

  it("keeps an active parent lane continuous through a branch join", () => {
    const main = commit(3);
    const feature = commit(2, { parentHashes: [main.hash] });
    const merge = commit(1, { parentHashes: [main.hash, feature.hash] });
    renderLog({ commits: [merge, feature, main] });

    const joinRow = rowFor("Subject 2");
    const collapsedLane = joinRow.querySelector(".log-view__graph-connectors path[d='M 17 50 C 17 72 5 78 5 100']");
    const duplicateCollapsedContinuation = joinRow.querySelector(".log-view__graph-connectors path[d='M 5 50 L 5 100']");

    expect(collapsedLane).not.toBeNull();
    expect(duplicateCollapsedContinuation).toBeNull();
  });

  it("draws a transition when a new merge parent shifts an active lane", () => {
    const base = commit(7);
    const unrelatedBase = commit(6);
    const feature = commit(5, { parentHashes: [base.hash] });
    const main = commit(4, { parentHashes: [base.hash] });
    const merge = commit(3, { parentHashes: [main.hash, feature.hash] });
    const unrelatedTip = commit(2, { parentHashes: [unrelatedBase.hash] });
    const afterMerge = commit(1, { parentHashes: [merge.hash] });
    renderLog({ commits: [afterMerge, unrelatedTip, merge, main, feature, unrelatedBase, base] });

    const mergeRow = rowFor("Subject 3");
    const shiftedLane = mergeRow.querySelector(".log-view__graph-connectors path[d='M 17 50 C 17 72 29 78 29 100']");
    const shiftedTopContinuation = mergeRow.querySelector(".log-view__graph-connectors path[d='M 17 0 L 17 50']");
    const shiftedBottomContinuation = mergeRow.querySelector(".log-view__graph-connectors path[d='M 29 50 L 29 100']");

    expect(shiftedLane).not.toBeNull();
    expect(shiftedTopContinuation).not.toBeNull();
    expect(shiftedBottomContinuation).toBeNull();
  });

  it("renders rows without the commit graph when hidden", () => {
    renderLog({
      showCommitGraph: false,
      commits: [
        commit(1, { parentHashes: [commit(2).hash] }),
        commit(2),
      ],
    });

    expect(rowFor("Subject 1").querySelector(".log-view__graph")).toBeNull();
  });

  it("renders commit ref decorations beside the subject", () => {
    renderLog({
      commits: [
        commit(1, {
          refDecorations: [
            { name: "main", kind: "localBranch" },
            { name: "v1.0.0", kind: "tag" },
          ],
        }),
      ],
    });

    expect(rowFor("Subject 1")).toHaveTextContent("main");
    expect(rowFor("Subject 1")).toHaveTextContent("v1.0.0");
  });

  it("renders commit ref decorations when the graph is hidden", () => {
    renderLog({
      showCommitGraph: false,
      commits: [
        commit(1, {
          refDecorations: [
            { name: "main", kind: "localBranch" },
          ],
        }),
      ],
    });

    expect(rowFor("Subject 1")).toHaveTextContent("main");
  });

  it("shows up to four commit ref decorations before overflow", () => {
    renderLog({
      commits: [
        commit(1, {
          refDecorations: [
            { name: "origin/main", kind: "remoteBranch" },
            { name: "v1.0.0", kind: "tag" },
            { name: "main", kind: "localBranch" },
          ],
        }),
      ],
    });

    expect(prominentRefLabelsFor("Subject 1")).toEqual(["main", "origin/main", "v1.0.0"]);
    expect(rowFor("Subject 1")).not.toHaveTextContent("+1");
  });

  it("renders selected checkout refs on a prominent ref line", () => {
    const targetCommit = commit(1, {
      refDecorations: [
        { name: "main", kind: "localBranch" },
        { name: "origin/main", kind: "remoteBranch" },
        { name: "v1.0.0", kind: "tag" },
      ],
    });
    renderLog({
      commits: [targetCommit],
      commitMarkers: {
        localHead: targetCommit.hash,
        upstreamHead: targetCommit.hash,
        upstreamRef: "origin/main",
      },
    });

    const row = rowFor("Subject 1");
    const refs = Array.from(row.querySelectorAll(".log-view__refs--prominent > span"));

    expect(prominentRefLabelsFor("Subject 1")).toEqual(["HEAD", "main", "origin/main", "v1.0.0"]);
    expect(inlineRefLabelsFor("Subject 1")).toEqual([]);
    expect(refs.map(ref => Array.from(ref.classList))).toEqual([
      expect.arrayContaining(["log-view__ref--head"]),
      expect.arrayContaining(["log-view__ref--localBranch"]),
      expect.arrayContaining(["log-view__ref--upstream"]),
      expect.arrayContaining(["log-view__ref--tag"]),
    ]);
    expect(screen.getByTitle("Current checkout")).toBeInTheDocument();
    expect(screen.getByTitle("Remote branch origin/main")).toBeInTheDocument();
    expect(row).not.toHaveTextContent("+1");
  });

  it("keeps unselected non-checkout refs inline in the meta row", () => {
    const targetCommit = commit(1, {
      refDecorations: [
        { name: "main", kind: "localBranch" },
        { name: "origin/main", kind: "remoteBranch" },
      ],
    });
    const selectedCommit = commit(2);

    renderLog({
      commits: [targetCommit, selectedCommit],
      selectedCommitHash: selectedCommit.hash,
    });

    expect(inlineRefLabelsFor("Subject 1")).toEqual(["main", "origin/main"]);
    expect(prominentRefLabelsFor("Subject 1")).toEqual([]);
  });

  it("keeps current checkout refs prominent when another row is selected", () => {
    const targetCommit = commit(1, {
      refDecorations: [
        { name: "main", kind: "localBranch" },
        { name: "origin/main", kind: "remoteBranch" },
      ],
    });
    const selectedCommit = commit(2);

    renderLog({
      commits: [targetCommit, selectedCommit],
      selectedCommitHash: selectedCommit.hash,
      commitMarkers: {
        localHead: targetCommit.hash,
        upstreamHead: targetCommit.hash,
        upstreamRef: "origin/main",
      },
    });

    expect(prominentRefLabelsFor("Subject 1")).toEqual(["HEAD", "main", "origin/main"]);
    expect(inlineRefLabelsFor("Subject 1")).toEqual([]);
  });

  it("keeps long remote ref labels visible and exposes the full label in the title", () => {
    const remoteName = "origin/feature/long-branch-label";

    renderLog({
      commits: [
        commit(1, {
          refDecorations: [
            { name: remoteName, kind: "remoteBranch" },
          ],
        }),
      ],
    });

    expect(prominentRefLabelsFor("Subject 1")).toEqual([remoteName]);
    expect(screen.getByTitle(`Remote branch ${remoteName}`)).toBeInTheDocument();
  });

  it("lists overflow refs in priority order", () => {
    const targetCommit = commit(1, {
      refDecorations: [
        { name: "main", kind: "localBranch" },
        { name: "release", kind: "localBranch" },
        { name: "origin/main", kind: "remoteBranch" },
        { name: "origin/feature-a", kind: "remoteBranch" },
        { name: "v1.0.0", kind: "tag" },
        { name: "v2.0.0", kind: "tag" },
      ],
    });

    renderLog({
      commits: [targetCommit],
      commitMarkers: {
        localHead: targetCommit.hash,
        upstreamHead: null,
        upstreamRef: null,
      },
    });

    expect(prominentRefLabelsFor("Subject 1")).toEqual(["HEAD", "main", "release", "origin/feature-a"]);
    expect(screen.getByTitle("3 more refs: origin/main, v1.0.0, v2.0.0")).toBeInTheDocument();
  });

  it("suppresses the duplicate upstream remote decoration on prominent ref rows", () => {
    const targetCommit = commit(1, {
      refDecorations: [
        { name: "main", kind: "localBranch" },
        { name: "origin/main", kind: "remoteBranch" },
      ],
    });

    renderLog({
      commits: [targetCommit],
      commitMarkers: {
        localHead: targetCommit.hash,
        upstreamHead: targetCommit.hash,
        upstreamRef: "origin/main",
      },
    });

    expect(prominentRefLabelsFor("Subject 1")).toEqual(["HEAD", "main", "origin/main"]);
    expect(rowFor("Subject 1")).not.toHaveTextContent("+1");
  });

  it("suppresses the duplicate upstream remote decoration on inline ref rows", () => {
    const targetCommit = commit(1, {
      refDecorations: [
        { name: "main", kind: "localBranch" },
        { name: "origin/main", kind: "remoteBranch" },
      ],
    });
    const selectedCommit = commit(2);

    renderLog({
      commits: [targetCommit, selectedCommit],
      selectedCommitHash: selectedCommit.hash,
      commitMarkers: {
        localHead: null,
        upstreamHead: targetCommit.hash,
        upstreamRef: "origin/main",
      },
    });

    expect(inlineRefLabelsFor("Subject 1")).toEqual(["main", "origin/main"]);
    expect(prominentRefLabelsFor("Subject 1")).toEqual([]);
  });

  it("renders an explicit load more footer instead of wiring automatic end reached loading", () => {
    const loadMore = vi.fn();
    renderLog({ hasMore: true, loadMore, pageSize: 100 });

    expect(virtuosoEndReached.current).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "View next 100 commits" }));

    expect(loadMore).toHaveBeenCalledTimes(1);
  });

  it("reveals the first newly loaded commit after the next page is appended", async () => {
    const loadMore = vi.fn();
    const firstPage = [commit(1), commit(2), commit(3)];
    const { rerender } = renderLog({ commits: firstPage, hasMore: true, loadMore });

    fireEvent.click(screen.getByRole("button", { name: "View next 100 commits" }));

    rerender(
      <LogView
        active
        repoPath={null}
        commits={[...firstPage, commit(4), commit(5)]}
        loadMore={loadMore}
        hasMore
        loadingMore={false}
        loadMoreError={null}
        pageSize={100}
        logLoading={false}
        logError={null}
        commitMarkers={{ localHead: null, upstreamHead: null, upstreamRef: null }}
        logScope="currentCheckout"
        rowStriping="Off"
        showCommitGraph
        detachedHead={false}
        shallow={false}
        selectedCommitHash={firstPage[0].hash}
        onSelectCommit={vi.fn()}
      />,
    );

    await waitFor(() => expect(virtuosoScrollToIndex).toHaveBeenCalledWith({ index: 3, align: "start" }));
  });

  it("hides the load more footer when there are no more commits", () => {
    renderLog({ hasMore: false });

    expect(screen.queryByRole("button", { name: "View next 100 commits" })).not.toBeInTheDocument();
  });

  it("shows no commits yet when the history is empty", () => {
    renderLog({ commits: [] });

    expect(screen.getByText("No commits yet")).toBeInTheDocument();
  });

  it("shows no commits found when a search matches nothing", () => {
    renderLog({ commits: [], searching: true, searchState: "complete" });

    expect(screen.getByText("No matching commits")).toBeInTheDocument();
    expect(screen.queryByText("No commits yet")).not.toBeInTheDocument();
  });

  it("shows no commits found for an empty all-refs search", () => {
    renderLog({ commits: [], searching: true, searchState: "complete", logScope: "allRefs" });

    expect(screen.getByText("No matching commits")).toBeInTheDocument();
    expect(screen.queryByText("No commits were returned for any refs.")).not.toBeInTheDocument();
  });

  it("shows search progress until an empty search completes", () => {
    renderLog({ commits: [], searching: true, searchState: "scanning", searchScanned: 50 });

    expect(screen.getByText("Searching commits: 50 scanned.")).toBeInTheDocument();
    expect(screen.queryByText("No matching commits")).not.toBeInTheDocument();
  });

  it("loads another search result page only after the search pauses", () => {
    const loadMore = vi.fn();
    renderLog({
      commits: [commit(1)],
      searching: true,
      searchState: "paused",
      searchScanned: 180,
      hasMore: true,
      loadMore,
    });

    expect(screen.getByText("1 matches found after scanning 180 commits.")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Load more results" }));
    expect(loadMore).toHaveBeenCalledOnce();
  });

  it("keeps partial results visible when searching fails and can restart", () => {
    const onRestartSearch = vi.fn();
    renderLog({
      commits: [commit(1)],
      searching: true,
      searchState: "error",
      searchError: { code: "SEARCH_FAILED", details: "git log failed" },
      onRestartSearch,
    });

    expect(screen.getByText("Subject 1")).toBeInTheDocument();
    expect(screen.getByText("Could not search commits: git log failed")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Restart search" }));
    expect(onRestartSearch).toHaveBeenCalledOnce();
  });

  it("hides graph rows while showing search results", () => {
    const { container } = renderLog({ searching: true, searchState: "paused", showCommitGraph: true });

    expect(container.querySelector(".log-view__graph")).toBeNull();
  });

  it("hides the load more footer while the first page is loading", () => {
    renderLog({ commits: [], hasMore: true, logLoading: true });

    expect(screen.getByText("Loading commit history...")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "View next 100 commits" })).not.toBeInTheDocument();
  });

  it("keeps the load more footer mounted while refreshing existing commits", () => {
    renderLog({ hasMore: true, logLoading: true });

    expect(screen.getByRole("button", { name: "View next 100 commits" })).toBeInTheDocument();
  });

  it("shows load more loading and error states", () => {
    const loadMore = vi.fn();
    renderLog({
      hasMore: true,
      loadingMore: true,
      loadMoreError: "next page failed",
      loadMore,
    });

    expect(screen.getByText("Could not load more commits: next page failed")).toBeInTheDocument();
    const button = screen.getByRole("button", { name: "Loading more commits..." });
    expect(button).toBeDisabled();

    fireEvent.click(button);

    expect(loadMore).not.toHaveBeenCalled();
  });

  it("deduplicates recreated history during and after verification until explicit refresh", async () => {
    const item = commit(1, {signatureStatus: "signed"});
    const first = deferred<Awaited<ReturnType<typeof verifyCommits>>>();
    mockVerifyCommits.mockReturnValueOnce(first.promise).mockResolvedValue([]);
    const props = {repoPath: "/repo", commits: [item]};
    const {rerenderLog} = renderLog(props);
    rerenderLog({...props, commits: [{...item}]});
    await act(async () => first.resolve([{hash: item.hash, status: "verified", signer: "Test", fingerprint: null}]));
    rerenderLog({...props, commits: [{...item}]});
    expect(mockVerifyCommits).toHaveBeenCalledOnce();
    expect(screen.getByText("Verified")).toBeInTheDocument();
    await act(async () => rerenderLog({...props, verificationRevision: 1}));
    rerenderLog({...props, verificationRevision: 1, commits: [{...item}]});
    expect(mockVerifyCommits).toHaveBeenCalledTimes(2);
    expect(screen.queryByText("Verified")).not.toBeInTheDocument();
  });

  it("prioritises newly visible and selected commits ahead of the background queue", async () => {
    const commits = Array.from({length: 80}, (_, i) => commit(i + 1, {signatureStatus: "signed"}));
    const first = deferred<Awaited<ReturnType<typeof verifyCommits>>>();
    mockVerifyCommits.mockReturnValueOnce(first.promise).mockResolvedValue([]);
    const props = {repoPath: "/repo", commits};
    const {rerenderLog} = renderLog(props);
    rerenderLog({...props, selectedCommitHash: commits[72].hash});
    act(() => virtuosoRange.current?.({startIndex: 50, endIndex: 59}));
    await act(async () => first.resolve([]));
    expect(mockVerifyCommits.mock.calls[1][1]).toEqual([commits[72].hash, ...commits.slice(50, 60).map(c => c.hash)]);
    act(() => virtuosoRange.current?.({startIndex: 0, endIndex: 19}));
    expect(mockVerifyCommits.mock.calls.flatMap(call => call[1])).toHaveLength(80);
  });

  it("rechecks off-screen signatures only when visible after a trust change", async () => {
    const commits = Array.from({length: 40}, (_, i) => commit(i + 1, {signatureStatus: "signed"}));
    const props = {repoPath: "/repo", commits};
    const {rerenderLog} = renderLog(props);
    await waitFor(() => expect(mockVerifyCommits).toHaveBeenCalledTimes(2));
    await act(async () => rerenderLog({...props, verificationRevision: 1}));
    await act(async () => rerenderLog({...props, commits: [...commits], verificationRevision: 1}));
    expect(mockVerifyCommits).toHaveBeenCalledTimes(3);
    await act(async () => {virtuosoRange.current?.({startIndex: 20, endIndex: 39});});
    expect(mockVerifyCommits).toHaveBeenCalledTimes(4);
    expect(mockVerifyCommits.mock.calls[3][1]).toEqual(commits.slice(20).map(item => item.hash));
  });

  it("drops background checks when a history view closes", async () => {
    const commits = Array.from({length: 40}, (_, i) => commit(i + 1, {signatureStatus: "signed"}));
    const first = deferred<Awaited<ReturnType<typeof verifyCommits>>>();
    mockVerifyCommits.mockReturnValueOnce(first.promise);
    const {unmount} = renderLog({repoPath: "/repo", commits});
    expect(mockVerifyCommits).toHaveBeenCalledOnce();
    unmount();
    await act(async () => first.resolve([]));
    expect(mockVerifyCommits).toHaveBeenCalledOnce();
  });

  it("does not launch verification for unsigned history on refresh", () => {
    const props = {repoPath: "/repo", commits: [commit(1, {signatureStatus: "none"})]};
    const {rerenderLog} = renderLog(props);
    rerenderLog({...props, verificationRevision: 1});
    expect(mockVerifyCommits).not.toHaveBeenCalled();
  });

  it("upgrades signed commits after verification", async () => {
    const signedCommit = commit(1, { signatureStatus: "signed" });
    mockVerifyCommits.mockResolvedValue([
      {
        hash: signedCommit.hash,
        status: "verified",
        signer: "Test Signer",
        fingerprint: "SHA256:test",
      },
    ]);

    renderLog({ repoPath: "/repo", commits: [signedCommit] });

    await waitFor(() => expect(mockVerifyCommits).toHaveBeenCalledWith("/repo", [signedCommit.hash]));
    expect(await screen.findByText("Verified")).toBeInTheDocument();
  });

  it.each([
    ["unknownTrust", "Signature valid", "The cryptographic signature is valid, but the signer's identity trust is unknown."],
    ["expiredSignature", "Expired signature", "The cryptographic signature is valid, but the signature has expired."],
    ["expiredKey", "Expired key", "The cryptographic signature is valid, but the signing key has expired."],
    ["revokedKey", "Revoked key", "The cryptographic signature is valid, but the signing key has been revoked."],
  ] as const)("displays %s as an amber warning and retains its signature details", async (status, label, explanation) => {
    const signedCommit = commit(1, { signatureStatus: "signed", keyType: "gpg" });
    mockVerifyCommits.mockResolvedValue([{
      hash: signedCommit.hash,
      status,
      signer: "Test Signer",
      fingerprint: "SHA256:test",
    }]);

    renderLog({ repoPath: "/repo", commits: [signedCommit] });

    const badge = await screen.findByRole("button", { name: label });
    expect(badge).toHaveClass("log-view__sig-badge--warning");
    expect(badge.querySelector('path[d="M8 4.75v4.25M8 11.5h.01"]')).toBeInTheDocument();

    fireEvent.click(badge);
    expect(screen.getByText(explanation)).toBeInTheDocument();
    expect(screen.getByRole("dialog")).toHaveClass("sig-popover--warning");
    fireEvent.click(screen.getByRole("button", { name: "Copy signer" }));
    fireEvent.click(screen.getByRole("button", { name: "Copy fingerprint" }));
    await waitFor(() => expect(screen.getAllByRole("button", { name: "Copied" })).toHaveLength(2));

    expect(writeText).toHaveBeenCalledWith("Test Signer");
    expect(writeText).toHaveBeenCalledWith("SHA256:test");
  });

  it("upgrades signed commits when the graph is hidden", async () => {
    const signedCommit = commit(1, { signatureStatus: "signed" });
    mockVerifyCommits.mockResolvedValue([
      {
        hash: signedCommit.hash,
        status: "verified",
        signer: "Test Signer",
        fingerprint: "SHA256:test",
      },
    ]);

    renderLog({ repoPath: "/repo", commits: [signedCommit], showCommitGraph: false });

    await waitFor(() => expect(mockVerifyCommits).toHaveBeenCalledWith("/repo", [signedCommit.hash]));
    expect(await screen.findByText("Verified")).toBeInTheDocument();
    expect(rowFor("Subject 1").querySelector(".log-view__graph")).toBeNull();
  });

  it("does not reverify signed commits after unrelated settings change", async () => {
    const signedCommit = commit(1, { signatureStatus: "signed" });
    mockVerifyCommits.mockResolvedValue([
      {
        hash: signedCommit.hash,
        status: "verified",
        signer: "Test Signer",
        fingerprint: "SHA256:test",
      },
    ]);

    renderLog({ repoPath: "/repo", commits: [signedCommit] });

    expect(await screen.findByText("Verified")).toBeInTheDocument();
    expect(mockVerifyCommits).toHaveBeenCalledTimes(1);

    act(() => {
      emitEvent("settings-updated", settingsPayload);
    });

    expect(screen.getByText("Verified")).toBeInTheDocument();
    expect(mockVerifyCommits).toHaveBeenCalledTimes(1);
  });

  it("revalidates once for the paired settings save events", async () => {
    const signedCommit = commit(1, { signatureStatus: "signed", keyType: "gpg" });
    const secondVerification = deferred<Awaited<ReturnType<typeof verifyCommits>>>();
    const result = [{ hash: signedCommit.hash, status: "verified" as const, signer: "Test Signer", fingerprint: "ABC123" }];
    mockVerifyCommits.mockResolvedValueOnce(result)
      .mockReturnValueOnce(secondVerification.promise)
      .mockResolvedValue(result);

    renderLog({ repoPath: "/repo", commits: [signedCommit] });

    await screen.findByText("Verified");
    await waitForSignatureSettingsListener();
    await waitFor(() => expect(eventListeners.get("settings-updated")?.length).toBe(1));

    await act(async () => {
      emitEvent("settings-updated", { ...settingsPayload, gpgKeyserverVerificationEnabled: true });
      await Promise.resolve();
      emitEvent("signature-settings-updated");
    });
    expect(mockVerifyCommits).toHaveBeenCalledTimes(2);

    await act(async () => {
      secondVerification.resolve(result);
      await secondVerification.promise;
    });
    expect(mockVerifyCommits).toHaveBeenCalledTimes(2);
    expect(screen.getByText("Verified")).toBeInTheDocument();
  });

  it("queues one settings refresh behind an active verification", async () => {
    const signedCommit = commit(1, { signatureStatus: "signed", keyType: "gpg" });
    const firstVerification = deferred<Awaited<ReturnType<typeof verifyCommits>>>();
    const secondVerification = deferred<Awaited<ReturnType<typeof verifyCommits>>>();
    const result = [{ hash: signedCommit.hash, status: "verified" as const, signer: "Test Signer", fingerprint: "ABC123" }];
    mockVerifyCommits.mockReturnValueOnce(firstVerification.promise)
      .mockReturnValueOnce(secondVerification.promise)
      .mockResolvedValue(result);

    renderLog({ repoPath: "/repo", commits: [signedCommit] });

    await waitFor(() => expect(mockVerifyCommits).toHaveBeenCalledTimes(1));
    await waitForSignatureSettingsListener();
    await waitFor(() => expect(eventListeners.get("settings-updated")?.length).toBe(1));

    await act(async () => {
      emitEvent("settings-updated", { ...settingsPayload, gpgKeyserverVerificationEnabled: true });
      await Promise.resolve();
      emitEvent("signature-settings-updated");
    });
    expect(mockVerifyCommits).toHaveBeenCalledTimes(1);

    await act(async () => {
      firstVerification.resolve(result);
      await firstVerification.promise;
    });
    expect(mockVerifyCommits).toHaveBeenCalledTimes(2);
    expect(mockVerifyCommits).toHaveBeenLastCalledWith("/repo", [signedCommit.hash]);

    await act(async () => {
      secondVerification.resolve(result);
      await secondVerification.promise;
    });
    expect(mockVerifyCommits).toHaveBeenCalledTimes(2);
  });

  it("verifies signed commits again after signature settings change", async () => {
    const signedCommit = commit(1, { signatureStatus: "signed" });
    const secondVerification = deferred<Awaited<ReturnType<typeof verifyCommits>>>();
    mockVerifyCommits.mockResolvedValueOnce([
      {
        hash: signedCommit.hash,
        status: "verified",
        signer: "Test Signer",
        fingerprint: "SHA256:test",
      },
    ]).mockReturnValueOnce(secondVerification.promise);

    renderLog({ repoPath: "/repo", commits: [signedCommit] });

    await screen.findByText("Verified");
    expect(mockVerifyCommits).toHaveBeenCalledTimes(1);
    await waitForSignatureSettingsListener();

    act(() => {
      emitEvent("signature-settings-updated");
    });

    await waitFor(() => expect(mockVerifyCommits).toHaveBeenCalledTimes(2));
    expect(mockVerifyCommits).toHaveBeenLastCalledWith("/repo", [signedCommit.hash]);
    expect(screen.queryByText("Verified")).not.toBeInTheDocument();
    expect(screen.getByText("Signed")).toBeInTheDocument();

    await act(async () => {
      secondVerification.resolve([
        {
          hash: signedCommit.hash,
          status: "bad",
          signer: null,
          fingerprint: null,
        },
      ]);
      await secondVerification.promise;
    });

    expect(await screen.findByText("Bad signature")).toBeInTheDocument();
  });

  it("keeps an in-flight verification result if settings change while log is inactive", async () => {
    const signedCommit = commit(1, { signatureStatus: "signed" });
    const firstVerification = deferred<Awaited<ReturnType<typeof verifyCommits>>>();
    mockVerifyCommits.mockReturnValueOnce(firstVerification.promise);

    const { rerender } = renderLog({ repoPath: "/repo", commits: [signedCommit] });

    await waitFor(() => expect(mockVerifyCommits).toHaveBeenCalledTimes(1));

    rerender(
      <LogView
        active={false}
        repoPath="/repo"
        commits={[signedCommit]}
        loadMore={vi.fn()}
        hasMore={false}
        loadingMore={false}
        loadMoreError={null}
        pageSize={100}
        logLoading={false}
        logError={null}
        commitMarkers={{ localHead: null, upstreamHead: null, upstreamRef: null }}
        logScope="currentCheckout"
        rowStriping="Off"
        showCommitGraph
        detachedHead={false}
        shallow={false}
        selectedCommitHash={signedCommit.hash}
        onSelectCommit={vi.fn()}
      />,
    );

    act(() => {
      emitEvent("settings-updated", settingsPayload);
    });
    expect(mockVerifyCommits).toHaveBeenCalledTimes(1);

    await act(async () => {
      firstVerification.resolve([
        {
          hash: signedCommit.hash,
          status: "verified",
          signer: "Test Signer",
          fingerprint: "SHA256:test",
        },
      ]);
      await firstVerification.promise;
    });

    expect(await screen.findByText("Verified")).toBeInTheDocument();
  });

  it("retries a rejected verification once on a later visible range event", async () => {
    const signedCommit = commit(1, { signatureStatus: "signed" });
    mockVerifyCommits
      .mockRejectedValueOnce(new Error("verification failed"))
      .mockResolvedValueOnce([
        {
          hash: signedCommit.hash,
          status: "verified",
          signer: "Test Signer",
          fingerprint: "SHA256:test",
        },
      ]);

    renderLog({ repoPath: "/repo", commits: [signedCommit] });

    await waitFor(() => expect(mockVerifyCommits).toHaveBeenCalledTimes(1));
    expect(screen.getByText("Signed")).toBeInTheDocument();

    await act(async () => {
      virtuosoRange.current?.({ startIndex: 0, endIndex: 0 });
    });

    await waitFor(() => expect(mockVerifyCommits).toHaveBeenCalledTimes(2));
    expect(await screen.findByText("Verified")).toBeInTheDocument();

    await act(async () => {
      virtuosoRange.current?.({ startIndex: 0, endIndex: 0 });
    });

    expect(mockVerifyCommits).toHaveBeenCalledTimes(2);
  });

  it("verifies signed commits from rendered items when range changes are not emitted", async () => {
    const commits = Array.from({ length: 26 }, (_, index) => (
      commit(index + 1, {
        hash: String(index + 1).padStart(40, "0"),
        shortHash: String(index + 1).padStart(7, "0"),
        signatureStatus: index === 25 ? "signed" : "none",
      })
    ));
    mockVerifyCommits.mockResolvedValue([
      {
        hash: commits[25].hash,
        status: "verified",
        signer: "Test Signer",
        fingerprint: "SHA256:test",
      },
    ]);

    renderLog({ repoPath: "/repo", commits });

    expect(mockVerifyCommits).not.toHaveBeenCalled();

    await act(async () => {
      virtuosoItemsRendered.current?.([{ index: 25 }]);
    });

    await waitFor(() => expect(mockVerifyCommits).toHaveBeenCalledWith("/repo", [commits[25].hash]));
    await act(async () => {
      virtuosoSetVisibleRange.current?.({ startIndex: 25, endIndex: 25 });
    });
    expect(await screen.findByText("Verified")).toBeInTheDocument();
  });

  it("verifies loaded signed commits beyond the visible window", async () => {
    const commits = Array.from({ length: 26 }, (_, index) => (
      commit(index + 1, {
        hash: String(index + 1).padStart(40, "0"),
        shortHash: String(index + 1).padStart(7, "0"),
        signatureStatus: index === 25 ? "signed" : "none",
      })
    ));
    mockVerifyCommits.mockResolvedValue([
      {
        hash: commits[25].hash,
        status: "verified",
        signer: "Test Signer",
        fingerprint: "SHA256:test",
      },
    ]);

    virtuosoCallbacksEnabled.current = false;
    renderLog({ repoPath: "/repo", commits });

    expect(mockVerifyCommits).not.toHaveBeenCalled();

    await waitFor(() => expect(mockVerifyCommits).toHaveBeenCalledWith("/repo", [commits[25].hash]));
    await act(async () => {
      virtuosoSetVisibleRange.current?.({ startIndex: 25, endIndex: 25 });
    });
    expect(await screen.findByText("Verified")).toBeInTheDocument();
  });

  it("withdraws verified status when trust revalidation fails", async () => {
    const signedCommit = commit(1, { signatureStatus: "signed" });
    mockVerifyCommits
      .mockResolvedValueOnce([
        {
          hash: signedCommit.hash,
          status: "verified",
          signer: "Test Signer",
          fingerprint: "SHA256:test",
        },
      ])
      .mockRejectedValueOnce(new Error("verification failed"));

    renderLog({ repoPath: "/repo", commits: [signedCommit] });

    expect(await screen.findByText("Verified")).toBeInTheDocument();
    await waitForSignatureSettingsListener();

    act(() => {
      emitEvent("signature-settings-updated");
    });

    await waitFor(() => expect(mockVerifyCommits).toHaveBeenCalledTimes(2));
    expect(screen.queryByText("Verified")).not.toBeInTheDocument();
    expect(screen.getByText("Signed")).toBeInTheDocument();
  });

  it("replaces a verified signature with a newer warning result", async () => {
    const signedCommit = commit(1, { signatureStatus: "signed" });
    mockVerifyCommits
      .mockResolvedValueOnce([{
        hash: signedCommit.hash,
        status: "verified",
        signer: "Test Signer",
        fingerprint: "SHA256:test",
      }])
      .mockResolvedValueOnce([{
        hash: signedCommit.hash,
        status: "revokedKey",
        signer: "Test Signer",
        fingerprint: "SHA256:test",
      }]);

    renderLog({ repoPath: "/repo", commits: [signedCommit] });

    expect(await screen.findByText("Verified")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Verified" }));
    expect(screen.getByRole("dialog")).toHaveTextContent("This commit was signed with a verified signature.");
    await waitForSignatureSettingsListener();
    act(() => {
      emitEvent("signature-settings-updated");
    });

    await waitFor(() => expect(screen.getByRole("dialog")).toHaveTextContent("Revoked key"));
    expect(screen.getByRole("dialog")).toHaveTextContent("The cryptographic signature is valid, but the signing key has been revoked.");
    expect(screen.queryByText("Verified")).not.toBeInTheDocument();
  });

  it.each(["rejection", "missing result"] as const)("keeps a warning visible when a revalidation returns %s", async outcome => {
    const signedCommit = commit(1, { signatureStatus: "signed" });
    mockVerifyCommits.mockResolvedValueOnce([{
      hash: signedCommit.hash,
      status: "unknownTrust",
      signer: "Test Signer",
      fingerprint: "SHA256:test",
    }]);
    const revalidation = deferred<Awaited<ReturnType<typeof verifyCommits>>>();
    mockVerifyCommits.mockReturnValueOnce(revalidation.promise);

    renderLog({ repoPath: "/repo", commits: [signedCommit] });

    expect(await screen.findByText("Signature valid")).toBeInTheDocument();
    await waitForSignatureSettingsListener();
    act(() => {
      emitEvent("signature-settings-updated");
    });

    await waitFor(() => expect(mockVerifyCommits).toHaveBeenCalledTimes(2));
    await act(async () => {
      if (outcome === "rejection") {
        revalidation.reject(new Error("verification failed"));
      } else {
        revalidation.resolve([]);
      }
      await revalidation.promise.catch(() => {});
    });
    expect(screen.getByRole("button", { name: "Signature valid" })).toHaveClass("log-view__sig-badge--warning");
    expect(screen.queryByText("Signed")).not.toBeInTheDocument();
  });

  it("caps visible verification batches at twenty commits", async () => {
    const signedCommits = Array.from({ length: 25 }, (_, index) => (
      commit(index + 1, {
        hash: String(index + 1).padStart(40, "0"),
        shortHash: String(index + 1).padStart(7, "0"),
        signatureStatus: "signed",
      })
    ));
    const firstBatch = deferred<Awaited<ReturnType<typeof verifyCommits>>>();
    mockVerifyCommits.mockReturnValue(firstBatch.promise);

    renderLog({ repoPath: "/repo", commits: signedCommits });

    await waitFor(() => expect(mockVerifyCommits).toHaveBeenCalledTimes(1));
    expect(mockVerifyCommits.mock.calls[0][1]).toHaveLength(20);
  });

  it("verifies SSH signatures before GPG signatures that may need keyserver lookup", async () => {
    const sshCommit = commit(1, { signatureStatus: "signed", keyType: "ssh" });
    const gpgCommit = commit(2, { signatureStatus: "signed", keyType: "gpg" });
    const sshVerification = deferred<Awaited<ReturnType<typeof verifyCommits>>>();
    mockVerifyCommits
      .mockReturnValueOnce(sshVerification.promise)
      .mockResolvedValueOnce([
        {
          hash: gpgCommit.hash,
          status: "unknownKey",
          signer: null,
          fingerprint: "B5690EEEBB952194",
        },
      ]);

    renderLog({ repoPath: "/repo", commits: [sshCommit, gpgCommit] });

    await waitFor(() => expect(mockVerifyCommits).toHaveBeenCalledTimes(1));
    expect(mockVerifyCommits).toHaveBeenCalledWith("/repo", [sshCommit.hash]);

    await act(async () => {
      sshVerification.resolve([
        {
          hash: sshCommit.hash,
          status: "verified",
          signer: "Test Signer",
          fingerprint: "SHA256:test",
        },
      ]);
      await sshVerification.promise;
    });

    expect(await screen.findByText("Verified")).toBeInTheDocument();
    await waitFor(() => expect(mockVerifyCommits).toHaveBeenCalledTimes(2));
    expect(mockVerifyCommits).toHaveBeenLastCalledWith("/repo", [gpgCommit.hash]);
  });

  it("repairs SSH unknown-key signatures with the configured signing key", async () => {
    const signedCommit = commit(1, { signatureStatus: "signed", keyType: "ssh" });
    mockVerifyCommits
      .mockResolvedValueOnce([{
        hash: signedCommit.hash,
        status: "unknownKey",
        signer: "test@gitmun.test",
        fingerprint: "SHA256:test",
      }])
      .mockResolvedValueOnce([{
        hash: signedCommit.hash,
        status: "verified",
        signer: "test@gitmun.test",
        fingerprint: "SHA256:test",
      }]);
    mockGetSshAllowedSignerStatus.mockResolvedValue({
      setupNeeded: true,
      targetPath: "/repo/.git/gitmun_allowed_signers",
      blockingReason: null,
      allowedSignersConfigured: false,
      allowedSignersExists: false,
      signingKeyPresent: true,
      signingKeyTrusted: false,
      resolvedPublicKeyFingerprint: null,
      reason: "untrustedSigningKey",
    });

    renderLog({ repoPath: "/repo", commits: [signedCommit] });

    await screen.findByText("Signed");
    fireEvent.click(screen.getByRole("button", { name: "Signed" }));
    const repairButton = await screen.findByRole("button", { name: "Add my SSH signing key" });
    fireEvent.click(repairButton);

    await waitFor(() => {
      expect(mockGetSshAllowedSignerStatus).toHaveBeenCalledWith("/repo", "Local");
      expect(mockAddSshSigningKeyToAllowedSigners).toHaveBeenCalledWith("/repo", "Local");
      expect(mockVerifyCommits).toHaveBeenCalledTimes(2);
    });
  });

  it("removes SSH repair when an open popover receives a warning result", async () => {
    const signedCommit = commit(1, { signatureStatus: "signed", keyType: "ssh" });
    const metadata = { hash: signedCommit.hash, signer: "test@gitmun.test", fingerprint: "SHA256:test" };
    mockVerifyCommits.mockResolvedValueOnce([{ ...metadata, status: "unknownKey" }])
      .mockResolvedValueOnce([{ ...metadata, status: "revokedKey" }]);
    mockGetSshAllowedSignerStatus.mockResolvedValue({
      setupNeeded: true,
      targetPath: "/repo/.git/gitmun_allowed_signers",
      blockingReason: null,
      allowedSignersConfigured: false,
      allowedSignersExists: false,
      signingKeyPresent: true,
      signingKeyTrusted: false,
      resolvedPublicKeyFingerprint: null,
      reason: "untrustedSigningKey",
    });

    renderLog({ repoPath: "/repo", commits: [signedCommit] });

    fireEvent.click(await screen.findByRole("button", { name: "Signed" }));
    await screen.findByRole("button", { name: "Add my SSH signing key" });
    await waitForSignatureSettingsListener();
    act(() => emitEvent("signature-settings-updated"));

    await waitFor(() => expect(screen.getByRole("dialog")).toHaveTextContent("Revoked key"));
    expect(screen.queryByRole("button", { name: "Add my SSH signing key" })).not.toBeInTheDocument();
    expect(mockAddSshSigningKeyToAllowedSigners).not.toHaveBeenCalled();
  });

  it("does not offer arbitrary SSH commit trust without configured key material", async () => {
    const signedCommit = commit(1, { signatureStatus: "signed", keyType: "ssh" });
    mockVerifyCommits.mockResolvedValue([{
      hash: signedCommit.hash,
      status: "unknownKey",
      signer: "test@gitmun.test",
      fingerprint: "SHA256:test",
    }]);

    renderLog({ repoPath: "/repo", commits: [signedCommit] });

    await screen.findByText("Signed");
    fireEvent.click(screen.getByRole("button", { name: "Signed" }));

    await waitFor(() => expect(mockGetSshAllowedSignerStatus).toHaveBeenCalledWith("/repo", "Global"));
    expect(screen.queryByRole("button", { name: "Add my SSH signing key" })).not.toBeInTheDocument();
  });

  it("copies signature signer and fingerprint from the popover", async () => {
    const signedCommit = commit(1, { signatureStatus: "signed", keyType: "ssh" });
    mockVerifyCommits.mockResolvedValue([{
      hash: signedCommit.hash,
      status: "unknownKey",
      signer: "test@gitmun.test",
      fingerprint: "SHA256:test",
    }]);

    renderLog({ repoPath: "/repo", commits: [signedCommit] });

    await screen.findByText("Signed");
    fireEvent.click(screen.getByRole("button", { name: "Signed" }));
    expect((await screen.findByRole("button", { name: "Close" })).querySelector("svg")).toBeInTheDocument();
    fireEvent.click(await screen.findByRole("button", { name: "Copy signer" }));
    fireEvent.click(screen.getByRole("button", { name: "Copy fingerprint" }));
    await waitFor(() => expect(screen.getAllByRole("button", { name: "Copied" })).toHaveLength(2));

    expect(writeText).toHaveBeenCalledWith("test@gitmun.test");
    expect(writeText).toHaveBeenCalledWith("SHA256:test");
    expect(mockAddSshSigningKeyToAllowedSigners).not.toHaveBeenCalled();
  });

  it("shows independent copy feedback briefly and restarts it on another copy", async () => {
    const signedCommit = commit(1, { signatureStatus: "signed", keyType: "gpg" });
    mockVerifyCommits.mockResolvedValue([{
      hash: signedCommit.hash,
      status: "verified",
      signer: "test@gitmun.test",
      fingerprint: "ABC123",
    }]);
    renderLog({ repoPath: "/repo", commits: [signedCommit] });
    fireEvent.click(await screen.findByRole("button", { name: "Verified" }));
    const signerButton = screen.getByRole("button", { name: "Copy signer" });
    const fingerprintButton = screen.getByRole("button", { name: "Copy fingerprint" });

    vi.useFakeTimers();
    try {
      fireEvent.click(signerButton);
      await act(async () => { await Promise.resolve(); });
      expect(signerButton).toHaveTextContent("Copied");
      expect(fingerprintButton).toHaveTextContent("Copy fingerprint");

      act(() => vi.advanceTimersByTime(600));
      fireEvent.click(fingerprintButton);
      await act(async () => { await Promise.resolve(); });
      expect(fingerprintButton).toHaveTextContent("Copied");

      act(() => vi.advanceTimersByTime(600));
      expect(signerButton).toHaveTextContent("Copy signer");
      expect(fingerprintButton).toHaveTextContent("Copied");
      fireEvent.click(fingerprintButton);
      await act(async () => { await Promise.resolve(); });
      act(() => vi.advanceTimersByTime(1199));
      expect(fingerprintButton).toHaveTextContent("Copied");
      act(() => vi.advanceTimersByTime(1));
      expect(fingerprintButton).toHaveTextContent("Copy fingerprint");
    } finally {
      vi.useRealTimers();
    }
  });

  it("does not show copied feedback before a copy succeeds or when it fails", async () => {
    const signedCommit = commit(1, { signatureStatus: "signed", keyType: "gpg" });
    mockVerifyCommits.mockResolvedValue([{
      hash: signedCommit.hash,
      status: "verified",
      signer: "test@gitmun.test",
      fingerprint: "ABC123",
    }]);
    const clipboardWrite = deferred<void>();
    writeText.mockReturnValueOnce(clipboardWrite.promise);
    renderLog({ repoPath: "/repo", commits: [signedCommit] });
    fireEvent.click(await screen.findByRole("button", { name: "Verified" }));
    fireEvent.click(screen.getByRole("button", { name: "Copy signer" }));
    expect(screen.queryByRole("button", { name: "Copied" })).not.toBeInTheDocument();

    await act(async () => {
      clipboardWrite.reject(new Error("clipboard unavailable"));
      await clipboardWrite.promise.catch(() => {});
    });
    expect(screen.getByRole("button", { name: "Copy signer" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Copied" })).not.toBeInTheDocument();
  });

  it("ignores verification results from an older repo generation", async () => {
    const signedCommit = commit(1, { signatureStatus: "signed" });
    const firstVerification = deferred<Awaited<ReturnType<typeof verifyCommits>>>();
    const secondVerification = deferred<Awaited<ReturnType<typeof verifyCommits>>>();
    mockVerifyCommits
      .mockReturnValueOnce(firstVerification.promise)
      .mockReturnValueOnce(secondVerification.promise);

    const { rerender } = renderLog({ repoPath: "/repo", commits: [signedCommit] });

    await waitFor(() => expect(mockVerifyCommits).toHaveBeenCalledTimes(1));

    rerender(
      <LogView
        active
        repoPath="/other-repo"
        commits={[signedCommit]}
        loadMore={vi.fn()}
        hasMore={false}
        loadingMore={false}
        loadMoreError={null}
        pageSize={100}
        logLoading={false}
        logError={null}
        commitMarkers={{ localHead: null, upstreamHead: null, upstreamRef: null }}
        logScope="currentCheckout"
        rowStriping="Off"
        showCommitGraph
        detachedHead={false}
        shallow={false}
        selectedCommitHash={signedCommit.hash}
        onSelectCommit={vi.fn()}
      />,
    );
    await waitFor(() => expect(mockVerifyCommits).toHaveBeenCalledTimes(2));

    await act(async () => {
      secondVerification.resolve([
        {
          hash: signedCommit.hash,
          status: "verified",
          signer: "Test Signer",
          fingerprint: "SHA256:test",
        },
      ]);
      await secondVerification.promise;
    });
    expect(await screen.findByText("Verified")).toBeInTheDocument();

    await act(async () => {
      firstVerification.resolve([
        {
          hash: signedCommit.hash,
          status: "bad",
          signer: null,
          fingerprint: null,
        },
      ]);
      await firstVerification.promise;
    });

    expect(screen.getByText("Verified")).toBeInTheDocument();
    expect(screen.queryByText("Bad signature")).not.toBeInTheDocument();
  });

  it("ignores a superseded success when the current check returns nothing", async () => {
    const signedCommit = commit(1, { signatureStatus: "signed" });
    const firstVerification = deferred<Awaited<ReturnType<typeof verifyCommits>>>();
    mockVerifyCommits
      .mockReturnValueOnce(firstVerification.promise)
      .mockResolvedValueOnce([]);

    renderLog({ repoPath: "/repo", commits: [signedCommit] });

    await waitFor(() => expect(mockVerifyCommits).toHaveBeenCalledTimes(1));
    await waitForSignatureSettingsListener();

    act(() => {
      emitEvent("signature-settings-updated");
    });

    await act(async () => {
      firstVerification.resolve([
        {
          hash: signedCommit.hash,
          status: "verified",
          signer: "Test Signer",
          fingerprint: "SHA256:test",
        },
      ]);
      await firstVerification.promise;
    });

    await waitFor(() => expect(mockVerifyCommits).toHaveBeenCalledTimes(2));
    expect(screen.queryByText("Verified")).not.toBeInTheDocument();
    expect(screen.getByText("Signed")).toBeInTheDocument();
  });

  it("toggles multiple commits with Ctrl-click", () => {
    renderLog();

    fireEvent.click(rowFor("Subject 2"), { ctrlKey: true });

    expect(rowFor("Subject 1")).toHaveAttribute("aria-selected", "true");
    expect(rowFor("Subject 2")).toHaveAttribute("aria-selected", "true");
  });

  it("selects a contiguous range with Shift-click", () => {
    renderLog();

    fireEvent.click(rowFor("Subject 3"), { shiftKey: true });

    expect(rowFor("Subject 1")).toHaveAttribute("aria-selected", "true");
    expect(rowFor("Subject 2")).toHaveAttribute("aria-selected", "true");
    expect(rowFor("Subject 3")).toHaveAttribute("aria-selected", "true");
  });

  it("copies selected full hashes in log order", () => {
    renderLog();

    fireEvent.click(rowFor("Subject 2"), { ctrlKey: true });
    fireEvent.contextMenu(rowFor("Subject 1"));
    fireEvent.click(screen.getByText("Copy Commit Hash"));

    expect(writeText).toHaveBeenCalledWith(`${commit(1).hash}\n${commit(2).hash}`);
  });

  it("copies details for every selected commit", () => {
    renderLog();

    fireEvent.click(rowFor("Subject 2"), { ctrlKey: true });
    fireEvent.contextMenu(rowFor("Subject 1"));
    fireEvent.click(screen.getByText("Copy Details"));

    expect(writeText).toHaveBeenCalledWith([
      `commit ${commit(1).hash}`,
      "Author: Author 1 <author1@example.com>",
      "Date: 2026-05-21T10:00:00Z",
      "",
      "Subject 1",
      "",
      `commit ${commit(2).hash}`,
      "Author: Author 2 <author2@example.com>",
      "Date: 2026-05-22T10:00:00Z",
      "",
      "Subject 2",
    ].join("\n"));
  });

  it("exports the selected commit patch", () => {
    const onExportCommitPatch = vi.fn();
    renderLog({ onExportCommitPatch });

    fireEvent.contextMenu(rowFor("Subject 1"));
    fireEvent.click(screen.getByText("Export Commit Patch..."));

    expect(onExportCommitPatch).toHaveBeenCalledWith([commit(1).hash]);
  });

  it("exports selected commit patches in log order", () => {
    const onExportCommitPatch = vi.fn();
    renderLog({ onExportCommitPatch });

    fireEvent.click(rowFor("Subject 2"), { ctrlKey: true });
    fireEvent.contextMenu(rowFor("Subject 1"));
    fireEvent.click(screen.getByText("Export Commit Patches..."));

    expect(onExportCommitPatch).toHaveBeenCalledWith([commit(1).hash, commit(2).hash]);
  });

  it("right-clicking outside the selection selects only that commit", () => {
    renderLog();

    fireEvent.click(rowFor("Subject 2"), { ctrlKey: true });
    fireEvent.contextMenu(rowFor("Subject 3"));
    fireEvent.click(screen.getByText("Copy Commit Hash"));

    expect(rowFor("Subject 1")).toHaveAttribute("aria-selected", "false");
    expect(rowFor("Subject 2")).toHaveAttribute("aria-selected", "false");
    expect(rowFor("Subject 3")).toHaveAttribute("aria-selected", "true");
    expect(writeText).toHaveBeenCalledWith(commit(3).hash);
  });

  it("keeps single-commit actions out of the multi-select menu", () => {
    renderLog({ onCherryPickAtCommit: vi.fn() });

    fireEvent.click(rowFor("Subject 2"), { ctrlKey: true });
    fireEvent.contextMenu(rowFor("Subject 1"));

    expect(screen.queryByText("Cherry-pick Commit")).not.toBeInTheDocument();
  });

  it("separates copy items from single-commit actions", () => {
    renderLog({ onCherryPickAtCommit: vi.fn(), onCreateTagAtCommit: vi.fn() });

    fireEvent.contextMenu(rowFor("Subject 1"));

    const labelsAndSeparators = Array.from(screen.getByRole("menu").children).map(child => {
      if (child.getAttribute("role") === "separator") return "separator";
      return child.textContent;
    });
    expect(labelsAndSeparators).toEqual([
      "Copy Commit Hash",
      "Copy Short Hash",
      "Copy Subject",
      "Copy Details",
      "separator",
      "Cherry-pick Commit",
      "separator",
      "Create Tag Here...",
    ]);
  });
});
