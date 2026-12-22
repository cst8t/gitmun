// @vitest-environment jsdom
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import React from "react";
import type { FileStatusItem } from "../../types";
import "../../i18n";
import { getNumstat } from "../../api/commands";
import { StagingView } from "./StagingView";

const aiProgressListeners = vi.hoisted(() => new Set<(
  event: {payload: {operationId: string; stage: string}},
) => void>());

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (_event: string, listener: (event: {payload: {operationId: string; stage: string}}) => void) => {
    aiProgressListeners.add(listener);
    return () => aiProgressListeners.delete(listener);
  }),
}));

vi.mock("../../api/commands", () => ({
  getCommitMessageRecovery: vi.fn(() => new Promise(() => {})),
  getNumstat: vi.fn(),
}));

const virtuosoSetVisibleRange = vi.hoisted(() => ({
  current: null as ((range: { startIndex: number; endIndex: number }) => void) | null,
}));

vi.mock("react-virtuoso", () => ({
  Virtuoso: ({ data, itemContent, computeItemKey }: {
    data: Array<{ key: string }>;
    itemContent: (index: number, item: { key: string }) => React.ReactNode;
    computeItemKey?: (index: number, item: { key: string }) => React.Key;
  }) => {
    const [visibleRange, setVisibleRange] = React.useState({ startIndex: 0, endIndex: Math.min(data.length - 1, 19) });
    const visibleStart = Math.min(visibleRange.startIndex, Math.max(data.length - 1, 0));
    const visibleEnd = Math.min(visibleRange.endIndex, Math.max(data.length - 1, 0));
    const visibleItems = data.slice(visibleStart, visibleEnd + 1);
    virtuosoSetVisibleRange.current = setVisibleRange;

    React.useEffect(() => {
      setVisibleRange(current => ({
        startIndex: Math.min(current.startIndex, Math.max(data.length - 1, 0)),
        endIndex: Math.min(Math.max(current.endIndex, 19), Math.max(data.length - 1, 0)),
      }));
    }, [data.length]);

    return (
      <div data-testid="staging-virtuoso">
        {visibleItems.map((item, offset) => {
          const index = visibleStart + offset;
          return (
            <div key={computeItemKey?.(index, item) ?? item.key} data-testid={`staging-row-${index}`}>
              {itemContent(index, item)}
            </div>
          );
        })}
      </div>
    );
  },
}));

function file(path: string, additions = 0, deletions = 0): FileStatusItem {
  return {
    path,
    status: "modified",
    additions,
    deletions,
  };
}

function files(prefix: string, count: number): FileStatusItem[] {
  return Array.from({ length: count }, (_, index) => file(`${prefix}/file-${String(index + 1).padStart(3, "0")}.ts`));
}

const untrackedDirectory = { path: "instrument-readings", kind: "directory" as const };

function submodule(overrides: Partial<React.ComponentProps<typeof StagingView>["submodules"][number]> = {}) {
  return {
    path: "vendor/library",
    name: "library",
    configuredUrl: "https://example.test/library.git",
    localUrl: "https://example.test/library.git",
    branch: "main",
    currentBranch: "main",
    parentHeadCommit: "1111111111111111111111111111111111111111",
    stagedGitlink: false,
    unstagedGitlink: true,
    upstreamBranch: "origin/main",
    expectedCommit: "1111111111111111111111111111111111111111",
    checkedOutCommit: "2222222222222222222222222222222222222222",
    initialised: true,
    missing: false,
    dirty: false,
    outOfSync: true,
    syncRequired: false,
    state: "outOfSync" as const,
    ...overrides,
  };
}

function baseProps(overrides: Partial<React.ComponentProps<typeof StagingView>> = {}): React.ComponentProps<typeof StagingView> {
  return {
    repoPath: "/repo",
    stagedFiles: [],
    unstagedFiles: [],
    unversionedFiles: [],
    submodules: [],
    conflictedFiles: [],
    mergeInProgress: false,
    mergeMessage: null,
    rebaseInProgress: false,
    cherryPickInProgress: false,
    revertInProgress: false,
    selectedFile: null,
    selectedSubmodulePath: null,
    selectedUnstaged: {},
    selectedStaged: {},
    onSelectedUnstagedChange: vi.fn(),
    onSelectedStagedChange: vi.fn(),
    onFileSelect: vi.fn(),
    onSubmoduleSelect: vi.fn(),
    onSubmoduleInit: vi.fn(),
    onSubmoduleUpdate: vi.fn(),
    onSubmoduleSync: vi.fn(),
    onSubmoduleFetch: vi.fn(),
    onSubmodulePull: vi.fn(),
    onSubmoduleOpen: vi.fn(),
    onStageFile: vi.fn(),
    onStageFiles: vi.fn(),
    onUnstageFile: vi.fn(),
    onUnstageFiles: vi.fn(),
    onDiscardFile: vi.fn(),
    onDiscardFiles: vi.fn(),
    onDiscardAll: vi.fn(),
    onExternalDiff: vi.fn(),
    onStageAll: vi.fn(),
    onUnstageAll: vi.fn(),
    selectedCommitAction: "commit",
    commitMessageRecommendedLength: 72,
    allowCommitAndPush: true,
    onSelectCommitAction: vi.fn(),
    onCommit: vi.fn(),
    onConflictAcceptTheirs: vi.fn(),
    onConflictAcceptOurs: vi.fn(),
    onConflictResolveWithAi: vi.fn(),
    getAiConflictEligibility: async paths => paths.map(filePath => ({filePath, eligible: true, reason: null})),
    onConflictResolveAllWithAi: vi.fn(),
    onCancelAiConflict: vi.fn(),
    onOpenMergeTool: vi.fn(),
    stagingOperation: null,
    inlineOperation: null,
    isCommitting: false,
    lastCommitMessage: "",
    rowStriping: "Off",
    aiEnabled: false,
    aiConfigured: false,
    aiResolvingPath: null,
     aiConflictOperationId: null,
     aiConflictBatchProgress: null,
     aiConflictBatchFailure: null,
     onSkipAiConflictBatchFailure: vi.fn(),
     onStopAiConflictBatchFailure: vi.fn(),
     ...overrides,
  };
}

function renderStagingView(overrides: Partial<React.ComponentProps<typeof StagingView>> = {}) {
  return render(<StagingView {...baseProps(overrides)} />);
}

function StatefulStagingView(props: Partial<React.ComponentProps<typeof StagingView>>) {
  const [selectedUnstaged, setSelectedUnstaged] = React.useState(props.selectedUnstaged ?? {});
  const [selectedStaged, setSelectedStaged] = React.useState(props.selectedStaged ?? {});

  return (
    <StagingView
      {...baseProps(props)}
      selectedUnstaged={selectedUnstaged}
      selectedStaged={selectedStaged}
      onSelectedUnstagedChange={setSelectedUnstaged}
      onSelectedStagedChange={setSelectedStaged}
    />
  );
}

describe("StagingView file tree", () => {
  afterEach(() => {
    vi.mocked(getNumstat).mockReset();
    vi.useRealTimers();
  });

  it("fetches missing numstat entries in successive batches", async () => {
    const numstat = vi.mocked(getNumstat);
    numstat.mockResolvedValue({ filePath: "", additions: 2, deletions: 1 });
    const missingStats = Array.from({ length: 7 }, (_, index) => ({
      path: `src/file-${index}.ts`,
      status: "modified",
      additions: null,
      deletions: null,
    }));

    renderStagingView({ unstagedFiles: missingStats });

    await waitFor(() => expect(numstat).toHaveBeenCalledTimes(7));
  });

  it("does not immediately retry a failed numstat request", async () => {
    const numstat = vi.mocked(getNumstat);
    numstat.mockRejectedValue(new Error("numstat failed"));
    const missingStats = [{
      path: "src/file.ts",
      status: "modified",
      additions: null,
      deletions: null,
    }];
    const view = renderStagingView({ unstagedFiles: missingStats });

    await waitFor(() => expect(numstat).toHaveBeenCalledTimes(1));
    view.rerender(<StagingView {...baseProps({ unstagedFiles: [...missingStats] })} />);

    await waitFor(() => expect(numstat).toHaveBeenCalledTimes(1));
  });

  it("shows queued conflicts and permits resolving other files", () => {
    const conflicts = ["one", "two", "three", "four"].map(path => ({path, conflictType: "both_modified"}));
    const onConflictAcceptOurs = vi.fn();
    renderStagingView({conflictedFiles: conflicts, mergeInProgress: true, submoduleBusy: true,
      conflictQueue: ["one", "two"], resolvedConflicts: new Set(["four"]), onConflictAcceptOurs});
    const row = (path: string) => within(screen.getByText(path).closest(".staging__conflict-row")!);
    expect(row("one").getByText("Resolving")).toBeInTheDocument();
    expect(row("four").getByText("Resolved")).toBeInTheDocument();
    expect(row("four").getByTitle("Accept ours (keep current branch version)")).toBeDisabled();
    expect(row("two").getByText("Queued")).toBeInTheDocument();
    expect(row("one").getByTitle("Accept ours (keep current branch version)")).toBeDisabled();
    expect(row("two").getByTitle("Accept ours (keep current branch version)")).toBeDisabled();
    fireEvent.click(row("three").getByTitle("Accept ours (keep current branch version)"));
    expect(onConflictAcceptOurs).toHaveBeenCalledWith("three");
    expect(row("three").getByTitle("Open in merge tool")).toBeDisabled();
  });

  it("hides conflict AI actions when the AI extension is disabled", () => {
    const conflict = {path: "src/report.ts", conflictType: "both_modified"};

    renderStagingView({conflictedFiles: [conflict], mergeInProgress: true});

    expect(screen.queryByText("AI Resolve")).not.toBeInTheDocument();
    expect(screen.queryByText("Configure AI")).not.toBeInTheDocument();
  });

  it("shows the appropriate conflict AI action when the extension is enabled", async () => {
    const conflict = {path: "src/report.ts", conflictType: "both_modified"};
    const unconfigured = renderStagingView({conflictedFiles: [conflict], mergeInProgress: true, aiEnabled: true});
    expect(within(screen.getByText(conflict.path).closest(".staging__conflict-row")!).getByText("Configure AI")).toBeInTheDocument();
    unconfigured.unmount();

    renderStagingView({conflictedFiles: [conflict], mergeInProgress: true, aiEnabled: true, aiConfigured: true});
    await waitFor(() => expect(screen.getByText("AI Resolve")).toBeEnabled());
  });

  it("requests only remaining conflicts when the list shrinks", async () => {
    const files = Array.from({length: 100}, (_, index) => ({path: `note${index}.txt`, conflictType: "both_modified"}));
    const inspect = vi.fn(async (paths: string[]) => paths.map(filePath => ({
      filePath, eligible: true, reason: null, token: filePath,
    })));
    const props = baseProps({conflictedFiles: files, mergeInProgress: true, aiEnabled: true, aiConfigured: true, getAiConflictEligibility: inspect});
    const view = render(<StagingView {...props} />);
    await waitFor(() => expect(inspect).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(screen.getByRole("button", {name: "AI Resolve All"})).toBeEnabled());
    view.rerender(<StagingView {...props} conflictedFiles={files.slice(1)} />);
    await waitFor(() => expect(inspect).toHaveBeenCalledTimes(2));
    expect(inspect.mock.calls[1][0]).toHaveLength(99);
    expect(inspect.mock.calls[1][0]).not.toContain(files[0].path);
  });

  it("ignores obsolete eligibility responses after the conflict list changes", async () => {
    let finish!: (value: Array<{filePath: string; eligible: boolean; reason: string | null; token: string | null}>) => void;
    const inspect = vi.fn()
      .mockImplementationOnce(() => new Promise(resolve => {finish = resolve;}))
      .mockResolvedValueOnce([{filePath: "second", eligible: true, reason: null, token: "new"}]);
    const props = baseProps({conflictedFiles: [{path: "first", conflictType: "both_modified"}], mergeInProgress: true, aiEnabled: true, aiConfigured: true, getAiConflictEligibility: inspect});
    const view = render(<StagingView {...props} />);
    await waitFor(() => expect(inspect).toHaveBeenCalledTimes(1));
    view.rerender(<StagingView {...props} conflictedFiles={[{path: "second", conflictType: "both_modified"}]} />);
    await waitFor(() => expect(screen.getByText("second").closest(".staging__conflict-row")!.querySelector(".staging__conflict-btn--ai")!).toBeEnabled());
    await act(async () => {finish([{filePath: "first", eligible: false, reason: "unknown", token: null}]);});
    expect(screen.getByText("second").closest(".staging__conflict-row")!.querySelector(".staging__conflict-btn--ai")!).toBeEnabled();
  });

  it("keeps an ineligible first conflict in the bulk review request", async () => {
    const onConflictResolveAllWithAi = vi.fn();
    const conflicts = [
      {path: "src/report.ts", conflictType: "both_modified"},
      {path: "src/summary.ts", conflictType: "both_modified"},
    ];
    renderStagingView({
      getAiConflictEligibility: async paths => paths.map((filePath, index) => ({
        filePath, eligible: index !== 0, reason: index === 0 ? "unsupportedFile" : null,
      })),
      conflictedFiles: conflicts,
      mergeInProgress: true,
      aiEnabled: true,
      aiConfigured: true,
      onConflictResolveAllWithAi,
    });

    const generateAll = await screen.findByRole("button", {name: "AI Resolve All"});
    await waitFor(() => expect(generateAll).toBeEnabled());
    fireEvent.click(generateAll);

    expect(onConflictResolveAllWithAi).toHaveBeenCalledWith([
      "src/report.ts",
      "src/summary.ts",
    ]);
  });

  it("identifies progress and cancellation for a multi-file AI batch", async () => {
    const onCancelAiConflict = vi.fn();
    const onOpenMergeTool = vi.fn();
    const conflicts = [
      {path: "src/report.ts", conflictType: "both_modified"},
      {path: "src/summary.ts", conflictType: "both_modified"},
    ];
    renderStagingView({
      conflictedFiles: conflicts,
      mergeInProgress: true,
      aiEnabled: true,
      aiConfigured: true,
      aiResolvingPath: conflicts[1].path,
      aiConflictOperationId: "conflict-batch-2",
      aiConflictBatchProgress: {current: 2, total: 2, preparing: false},
      onCancelAiConflict,
      onOpenMergeTool,
    });
    await act(async () => {
      await Promise.resolve();
    });

    expect(screen.getByRole("status")).toHaveTextContent("Generating AI conflict proposals (2 of 2)");
    const cancelButton = screen.getByRole("button", {name: "Cancel AI Resolve All"});
    expect(cancelButton).toBeEnabled();

    const activeRow = screen.getByText(conflicts[1].path).closest<HTMLElement>(".staging__conflict-row")!;
    expect(within(activeRow).getByRole("button", {name: "Resolving..."})).toBeDisabled();
    expect(within(activeRow).getByRole("button", {name: "Open"})).toBeDisabled();
    expect(within(activeRow).getByRole("button", {name: "Ours"})).toBeDisabled();
    expect(within(activeRow).getByRole("button", {name: "Theirs"})).toBeDisabled();
    expect(within(activeRow).getByRole("button", {name: "Resolve"})).toBeDisabled();
    fireEvent.doubleClick(activeRow);
    expect(onOpenMergeTool).not.toHaveBeenCalled();
    expect(screen.getByRole("button", {name: "AI Resolve All"})).toBeDisabled();
    fireEvent.click(cancelButton);
    expect(onCancelAiConflict).toHaveBeenCalledOnce();
  });

  it("offers skip and stop choices after a batch file fails", async () => {
    const onSkipAiConflictBatchFailure = vi.fn();
    const onStopAiConflictBatchFailure = vi.fn();
    renderStagingView({
      conflictedFiles: [{path: "src/report.ts", conflictType: "both_modified"}],
      mergeInProgress: true,
      aiEnabled: true,
      aiConfigured: true,
      aiResolvingPath: "src/report.ts",
      aiConflictOperationId: "conflict-batch-1",
      aiConflictBatchProgress: {current: 1, total: 2, preparing: false},
      aiConflictBatchFailure: {filePath: "src/report.ts", message: "Provider unavailable"},
      onSkipAiConflictBatchFailure,
      onStopAiConflictBatchFailure,
    });

    const status = await screen.findByRole("status");
    expect(status).toHaveTextContent("AI proposal generation failed");
    expect(status).toHaveTextContent("src/report.ts failed: Provider unavailable");
    fireEvent.click(screen.getByRole("button", {name: "Skip failed and continue"}));
    fireEvent.click(screen.getByRole("button", {name: "Stop"}));
    expect(onSkipAiConflictBatchFailure).toHaveBeenCalledOnce();
    expect(onStopAiConflictBatchFailure).toHaveBeenCalledOnce();
  });

  it("shows conflicts from stash restoration without an integration operation", () => {
    renderStagingView({conflictedFiles: [{path: "src/notes.ts", conflictType: "both_modified"}]});
    expect(screen.getByText("src/notes.ts").closest(".staging__conflict-row")).not.toBeNull();
  });

  it("shows clear progress while waiting for an AI conflict proposal", async () => {
    const conflict = {path: "src/report.ts", conflictType: "both_modified"};
    const onCancelAiConflict = vi.fn();
    renderStagingView({
      conflictedFiles: [conflict],
      mergeInProgress: true,
      aiEnabled: true,
      aiConfigured: true,
      aiResolvingPath: conflict.path,
      aiConflictOperationId: "conflict-operation",
      onCancelAiConflict,
    });

    const status = screen.getByRole("status");
    expect(status).toHaveTextContent("Generating AI conflict proposal");
    expect(status).toHaveTextContent("Collecting bounded context · 0 seconds");
    expect(screen.getByText(conflict.path).closest(".staging__conflict-row")).toHaveAttribute("aria-busy", "true");
    await waitFor(() => expect(aiProgressListeners.size).toBeGreaterThan(0));

    act(() => {
      for (const listener of aiProgressListeners) {
        listener({payload: {operationId: "conflict-operation", stage: "contactingProvider"}});
      }
    });

    await waitFor(() => expect(status).toHaveTextContent("Waiting for AI provider · 0 seconds"));
    const cancelButton = screen.getByRole("button", {name: "Cancel AI Resolve"});
    expect(cancelButton).toBeEnabled();
    fireEvent.click(cancelButton);
    expect(onCancelAiConflict).toHaveBeenCalledOnce();
  });
  it("renders common folders as expanded collapsible rows", () => {
    renderStagingView({
      unstagedFiles: [
        file("src/App.tsx", 3, 1),
        file("src/index.ts", 2, 0),
      ],
    });

    expect(screen.getByText("src")).toBeInTheDocument();
    expect(screen.getByLabelText("Collapse src")).toBeInTheDocument();
    expect(screen.getByText("2 files")).toBeInTheDocument();
    expect(screen.getByText("+5")).toBeInTheDocument();
    expect(screen.getAllByText("-1").length).toBeGreaterThan(0);
    expect(screen.getByText("App.tsx")).toBeInTheDocument();
    expect(screen.getByText("index.ts")).toBeInTheDocument();
  });

  it("collapsing a folder hides descendant file rows", () => {
    renderStagingView({
      unstagedFiles: [
        file("src/App.tsx"),
        file("README.md"),
      ],
    });

    fireEvent.click(screen.getByLabelText("Collapse src"));

    expect(screen.queryByText("App.tsx")).not.toBeInTheDocument();
    expect(screen.getByText("README.md")).toBeInTheDocument();
    expect(screen.getByLabelText("Expand src")).toBeInTheDocument();
  });

  it("renders and collapses compact folder chains using their full path", () => {
    renderStagingView({
      unstagedFiles: [
        file("marine-lab/reports/sonar/2026/atlantic/beam_profile.csv"),
      ],
    });

    expect(screen.getByText("marine-lab/reports/sonar/2026/atlantic")).toBeInTheDocument();

    fireEvent.click(screen.getByLabelText("Collapse marine-lab/reports/sonar/2026/atlantic"));

    expect(screen.queryByText("beam_profile.csv")).not.toBeInTheDocument();
    expect(screen.getByLabelText("Expand marine-lab/reports/sonar/2026/atlantic")).toBeInTheDocument();
  });

  it("folder checkbox selects descendants for bulk actions", () => {
    const onStageFiles = vi.fn();
    render(<StatefulStagingView
      unstagedFiles={[
        file("src/App.tsx"),
        file("src/components/Button.tsx"),
      ]}
      onStageFiles={onStageFiles}
    />);

    fireEvent.click(screen.getByLabelText("Select files in src"));
    fireEvent.click(screen.getByText("Stage Selected"));

    expect(onStageFiles).toHaveBeenCalledWith(["src/App.tsx", "src/components/Button.tsx"]);
  });

  it("disables bulk staging actions while staging is running", () => {
    renderStagingView({
      unstagedFiles: [file("src/App.tsx")],
      selectedUnstaged: { "src/App.tsx": true },
      stagingOperation: { kind: "stage", count: 1 },
    });

    expect(screen.getByText("Stage Selected")).toBeDisabled();
    expect(screen.getByText("Stage All")).toBeDisabled();
    expect(screen.getByLabelText("Deselect files in src")).toBeDisabled();
  });

  it("renders an untracked directory row with directory copy", () => {
    renderStagingView({
      unversionedFiles: ["instrument-readings"],
      unversionedItems: [untrackedDirectory],
    });

    expect(screen.getByText("instrument-readings")).toBeInTheDocument();
    expect(screen.getByText("Untracked directory")).toBeInTheDocument();
    expect(screen.queryByLabelText("Expand instrument-readings")).not.toBeInTheDocument();
  });

  it("stages a selected untracked directory path", () => {
    const onStageFiles = vi.fn();
    render(<StatefulStagingView
      unversionedFiles={["instrument-readings"]}
      unversionedItems={[untrackedDirectory]}
      onStageFiles={onStageFiles}
    />);

    fireEvent.click(screen.getByLabelText("Select files in instrument-readings"));
    fireEvent.click(screen.getByText("Stage Selected"));

    expect(onStageFiles).toHaveBeenCalledWith(["instrument-readings"]);
  });

  it("disables untracked directory selection while staging is running", () => {
    renderStagingView({
      unversionedFiles: ["instrument-readings"],
      unversionedItems: [untrackedDirectory],
      stagingOperation: { kind: "stage", count: 1 },
    });

    expect(screen.getByLabelText("Select files in instrument-readings")).toBeDisabled();
    expect(screen.getByText("Stage All")).toBeDisabled();
  });

  it("selects every descendant from a compact folder row", () => {
    const onStageFiles = vi.fn();
    render(<StatefulStagingView
      unstagedFiles={[
        file("marine-lab/reports/sonar/2026/atlantic/beam_profile.csv"),
        file("marine-lab/reports/sonar/2026/atlantic/beam_summary.csv"),
      ]}
      onStageFiles={onStageFiles}
    />);

    fireEvent.click(screen.getByLabelText("Select files in marine-lab/reports/sonar/2026/atlantic"));
    fireEvent.click(screen.getByText("Stage Selected"));

    expect(onStageFiles).toHaveBeenCalledWith([
      "marine-lab/reports/sonar/2026/atlantic/beam_profile.csv",
      "marine-lab/reports/sonar/2026/atlantic/beam_summary.csv",
    ]);
  });

  it("shows an indeterminate folder checkbox when some descendants are selected", () => {
    render(<StatefulStagingView
      unstagedFiles={[
        file("src/App.tsx"),
        file("src/components/Button.tsx"),
      ]}
      selectedUnstaged={{ "src/App.tsx": true }}
    />);

    const folderCheck = screen.getByLabelText("Select files in src") as HTMLInputElement;

    expect(folderCheck.checked).toBe(false);
    expect(folderCheck.indeterminate).toBe(true);
  });

  it("keeps file click and double-click handlers on the full path", () => {
    const onFileSelect = vi.fn();
    const onExternalDiff = vi.fn();
    renderStagingView({
      unstagedFiles: [file("src/App.tsx")],
      onFileSelect,
      onExternalDiff,
    });

    fireEvent.click(screen.getByText("App.tsx"));
    fireEvent.doubleClick(screen.getByText("App.tsx"));

    expect(onFileSelect).toHaveBeenCalledWith("src/App.tsx", false);
    expect(onExternalDiff).toHaveBeenCalledWith("src/App.tsx", false);
  });

  it("does not open an external diff for a file with no previous version on double-click", () => {
    const onFileSelect = vi.fn();
    const onExternalDiff = vi.fn();
    renderStagingView({
      stagedFiles: [{ ...file("src/Staged.tsx"), status: "A " }],
      unstagedFiles: [{ ...file("src/Unstaged.tsx"), status: "AM" }],
      unversionedFiles: ["src/Untracked.tsx"],
      onFileSelect,
      onExternalDiff,
    });

    fireEvent.doubleClick(screen.getByText("Staged.tsx"));
    fireEvent.doubleClick(screen.getByText("Untracked.tsx"));
    fireEvent.doubleClick(screen.getByText("Unstaged.tsx"));

    expect(onExternalDiff).toHaveBeenCalledTimes(1);
    expect(onExternalDiff).toHaveBeenCalledWith("src/Unstaged.tsx", false);
  });

  it("keeps staged and unstaged folder expansion independent", () => {
    renderStagingView({
      stagedFiles: [file("src/Staged.tsx")],
      unstagedFiles: [file("src/Unstaged.tsx")],
    });

    fireEvent.click(screen.getAllByLabelText("Collapse src")[0]);

    expect(screen.queryByText("Staged.tsx")).not.toBeInTheDocument();
    expect(screen.getByText("Unstaged.tsx")).toBeInTheDocument();
  });

  it("stripes visible files across directory boundaries without striping directories", () => {
    renderStagingView({
      unstagedFiles: [
        file("src/App.tsx"),
        file("src/index.ts"),
        file("utils/fileTree.ts"),
        file("README.md"),
      ],
      rowStriping: "Subtle",
    });

    expect(screen.getByText("src").closest(".staging__folder-row")).not.toHaveClass("staging__folder-row--striped-subtle");
    expect(screen.getByText("utils").closest(".staging__folder-row")).not.toHaveClass("staging__folder-row--striped-subtle");
    expect(screen.getByText("App.tsx").closest(".file-row")).not.toHaveClass("file-row--striped-subtle");
    expect(screen.getByText("index.ts").closest(".file-row")).toHaveClass("file-row--striped-subtle");
    expect(screen.getByText("fileTree.ts").closest(".file-row")).not.toHaveClass("file-row--striped-subtle");
    expect(screen.getByText("README.md").closest(".file-row")).toHaveClass("file-row--striped-subtle");
  });

  it("recalculates file striping when a folder is collapsed", () => {
    renderStagingView({
      unstagedFiles: [
        file("alpha/A.ts"),
        file("beta/B.ts"),
        file("README.md"),
      ],
      rowStriping: "Subtle",
    });

    expect(screen.getByText("B.ts").closest(".file-row")).toHaveClass("file-row--striped-subtle");
    expect(screen.getByText("README.md").closest(".file-row")).not.toHaveClass("file-row--striped-subtle");

    fireEvent.click(screen.getByLabelText("Collapse alpha"));

    expect(screen.getByText("B.ts").closest(".file-row")).not.toHaveClass("file-row--striped-subtle");
    expect(screen.getByText("README.md").closest(".file-row")).toHaveClass("file-row--striped-subtle");
  });

  it("restarts file striping for staged and unstaged sections", () => {
    renderStagingView({
      stagedFiles: [file("staged/A.ts"), file("staged/B.ts")],
      unstagedFiles: [file("unstaged/A.ts"), file("unstaged/B.ts")],
      rowStriping: "Strong",
    });

    const aRows = screen.getAllByText("A.ts").map(row => row.closest(".file-row"));
    const bRows = screen.getAllByText("B.ts").map(row => row.closest(".file-row"));

    expect(aRows[0]).not.toHaveClass("file-row--striped-strong");
    expect(bRows[0]).toHaveClass("file-row--striped-strong");
    expect(aRows[1]).not.toHaveClass("file-row--striped-strong");
    expect(bRows[1]).toHaveClass("file-row--striped-strong");
  });

  it("does not stripe files when row striping is off", () => {
    renderStagingView({
      unstagedFiles: [file("A.ts"), file("B.ts")],
      rowStriping: "Off",
    });

    expect(screen.getByText("A.ts").closest(".file-row")).not.toHaveClass("file-row--striped-subtle", "file-row--striped-strong");
    expect(screen.getByText("B.ts").closest(".file-row")).not.toHaveClass("file-row--striped-subtle", "file-row--striped-strong");
  });

  it("keeps folder rows expanded below the large-section threshold", () => {
    renderStagingView({
      unstagedFiles: files("src", 20),
    });

    expect(screen.getByLabelText("Collapse src")).toBeInTheDocument();
    expect(screen.getByText("file-001.ts")).toBeInTheDocument();
  });

  it("collapses top-level folders by default above the large-section threshold", () => {
    renderStagingView({
      unstagedFiles: files("bulk", 501),
    });

    expect(screen.getByLabelText("Expand bulk")).toBeInTheDocument();
    expect(screen.queryByText("file-001.ts")).not.toBeInTheDocument();
  });

  it("allows manual expansion to override large-list folder defaults", () => {
    renderStagingView({
      unstagedFiles: files("bulk", 501),
    });

    fireEvent.click(screen.getByLabelText("Expand bulk"));

    expect(screen.getByLabelText("Collapse bulk")).toBeInTheDocument();
    expect(screen.getByText("file-001.ts")).toBeInTheDocument();
  });

  it("selects every descendant from a collapsed large folder row", () => {
    const onStageFiles = vi.fn();
    render(<StatefulStagingView
      unstagedFiles={files("bulk", 501)}
      onStageFiles={onStageFiles}
    />);

    fireEvent.click(screen.getByLabelText("Select files in bulk"));
    fireEvent.click(screen.getByText("Stage Selected"));

    expect(onStageFiles).toHaveBeenCalledWith(files("bulk", 501).map(f => f.path));
  });

  it("virtualises large root-level file lists without hiding later rows", () => {
    renderStagingView({
      unstagedFiles: Array.from({ length: 600 }, (_, index) => file(`root-${String(index + 1).padStart(3, "0")}.ts`)),
    });

    expect(screen.getByTestId("staging-virtuoso")).toBeInTheDocument();
    expect(screen.getByText("root-001.ts")).toBeInTheDocument();
    expect(screen.queryByText("root-600.ts")).not.toBeInTheDocument();

    act(() => {
      virtuosoSetVisibleRange.current?.({ startIndex: 580, endIndex: 603 });
    });

    expect(screen.getByText("root-600.ts")).toBeInTheDocument();
  });

  it("shows live commit hook output when expanded", () => {
    renderStagingView({
      commitProgress: {
        startedAt: Date.now() - 2_000,
        phase: "running",
        hookName: "pre-commit",
        output: "Checking formatting\n",
        outputTruncated: false,
        expanded: false,
      },
    });

    expect(screen.getByText("Running pre-commit hook")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", {name: "View output"}));
    expect(screen.getByText("Checking formatting")).toBeInTheDocument();
  });

  it("shows a hook rejection dialog with a supported bypass action", () => {
    const onClose = vi.fn();
    const onBypass = vi.fn();
    renderStagingView({
      hookRejection: {
        hookName: "commit-msg",
        exitStatus: 1,
        output: "Subject is required",
        outputTruncated: false,
        bypassSupported: true,
      },
      onHookRejectionClose: onClose,
      onHookRejectionBypass: onBypass,
    });

    expect(screen.getByRole("alertdialog")).toHaveTextContent("The commit-msg hook exited with status 1.");
    fireEvent.click(screen.getByRole("button", {name: "Commit without hooks"}));
    expect(onBypass).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole("button", {name: "Close"}));
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("does not offer bypass for a non-bypassable hook", () => {
    renderStagingView({
      commitProgress: {
        startedAt: Date.now() - 2_000,
        phase: "awaitingDecision",
        hookName: "prepare-commit-msg",
        output: "Commit message preparation failed",
        outputTruncated: false,
        expanded: true,
      },
      hookRejection: {
        hookName: "prepare-commit-msg",
        exitStatus: 1,
        output: "Commit message preparation failed",
        outputTruncated: false,
        bypassSupported: false,
      },
    });

    expect(screen.getByText("Choose how to continue.")).toBeInTheDocument();
    expect(screen.getByRole("alertdialog")).toBeInTheDocument();
    expect(screen.queryByRole("button", {name: "Commit without hooks"})).not.toBeInTheDocument();
  });

  it("keeps submodule actions visible and shows operation feedback", () => {
    renderStagingView({
      submodules: [submodule()],
      submoduleOperations: {
        "vendor/library": {
          action: "fetch",
          phase: "running",
          startedAt: Date.now(),
          message: "Contacting origin",
        },
      },
    });

    expect(screen.getByRole("button", {name: "Check out recorded commit"})).toBeInTheDocument();
    expect(screen.getByRole("button", {name: "Update from remote"})).toBeInTheDocument();
    expect(screen.getByText("Contacting origin")).toBeInTheDocument();
    expect(screen.getByLabelText("Include nested submodules")).toBeChecked();
  });

  it.each([
    ["initialise", "Initialising...", submodule({initialised: false, state: "uninitialised" as const})],
    ["checkout", "Checking out recorded commit...", submodule()],
    ["prepareRemote", "Preparing remote update...", submodule()],
    ["sync", "Synchronising URL...", submodule({syncRequired: true})],
    ["fetch", "Fetching...", submodule()],
    ["pull", "Pulling...", submodule()],
    ["open", "Opening...", submodule()],
  ] as const)("shows a spinner and running label for the %s submodule action", (action, label, module) => {
    renderStagingView({
      submodules: [module],
      submoduleBusy: true,
      submoduleOperations: {
        "vendor/library": {action, phase: "running", startedAt: Date.now() - 1_000, message: "Working"},
      },
    });

    const actionButton = screen.getByRole("button", {name: label});
    expect(actionButton).toBeDisabled();
    expect(actionButton.querySelector(".staging__operation-spinner")).toBeInTheDocument();
    expect(screen.getByRole("status")).toHaveTextContent("Working");
  });

  it("updates the elapsed time for a running submodule action", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-10-16T10:00:00Z"));
    renderStagingView({
      submodules: [submodule()],
      submoduleBusy: true,
      submoduleOperations: {
        "vendor/library": {
          action: "fetch",
          phase: "running",
          startedAt: Date.now() - 1_000,
          message: "Fetching origin",
        },
      },
    });

    expect(screen.getByRole("status")).toHaveTextContent("Running for 1s");
    act(() => { vi.advanceTimersByTime(2_000); });
    expect(screen.getByRole("status")).toHaveTextContent("Running for 3s");
  });

  it("routes each available submodule control and identifies unavailable actions", () => {
    const handlers = {
      onSubmoduleInit: vi.fn(), onSubmoduleUpdate: vi.fn(), onSubmodulePrepareRemote: vi.fn(),
      onSubmoduleSync: vi.fn(), onSubmoduleFetch: vi.fn(), onSubmodulePull: vi.fn(), onSubmoduleOpen: vi.fn(),
    };
    renderStagingView({submodules: [submodule({syncRequired: true})], ...handlers});

    fireEvent.click(screen.getByRole("button", {name: "Check out recorded commit"}));
    fireEvent.click(screen.getByRole("button", {name: "Update from remote"}));
    fireEvent.click(screen.getByRole("button", {name: "Sync URL"}));
    fireEvent.click(screen.getByRole("button", {name: "Fetch"}));
    fireEvent.click(screen.getByRole("button", {name: "Pull"}));
    fireEvent.click(screen.getByRole("button", {name: "Open"}));
    expect(handlers.onSubmoduleUpdate).toHaveBeenCalledOnce();
    expect(handlers.onSubmodulePrepareRemote).toHaveBeenCalledOnce();
    expect(handlers.onSubmoduleSync).toHaveBeenCalledOnce();
    expect(handlers.onSubmoduleFetch).toHaveBeenCalledOnce();
    expect(handlers.onSubmodulePull).toHaveBeenCalledOnce();
    expect(handlers.onSubmoduleOpen).toHaveBeenCalledOnce();
    expect(screen.getByRole("button", {name: "Initialise"})).toBeDisabled();
    expect(screen.getByRole("button", {name: "Initialise"})).toHaveAttribute("title", "This submodule is already initialised.");
  });

  it("shows a running gitlink stage action after its virtual row is recycled", () => {
    const gitlink = {path: "zz-submodule", status: "modified", additions: null, deletions: null, kind: "submodule" as const};
    renderStagingView({
      unstagedFiles: [...Array.from({length: 600}, (_, index) => file(`root-${String(index + 1).padStart(3, "0")}.ts`)), gitlink],
      submoduleOperations: {"zz-submodule": {action: "stage", phase: "running", startedAt: Date.now() - 2_000, message: "Staging submodule reference..."}},
      submoduleBusy: true,
    });

    act(() => { virtuosoSetVisibleRange.current?.({startIndex: 580, endIndex: 603}); });
    expect(screen.getByText("zz-submodule")).toBeInTheDocument();
    expect(screen.getByRole("status")).toHaveTextContent("Staging...");
    act(() => { virtuosoSetVisibleRange.current?.({startIndex: 0, endIndex: 19}); });
    act(() => { virtuosoSetVisibleRange.current?.({startIndex: 580, endIndex: 603}); });
    expect(screen.getByRole("status")).toHaveTextContent("Staging...");
  });

  it.each([
    ["stage", false, "Stage file", "Staging..."],
    ["unstage", true, "Unstage file", "Unstaging..."],
  ] as const)("shows feedback for a running gitlink %s action", (action, staged, title, label) => {
    const gitlink = {path: "deps/library", status: "modified", additions: null, deletions: null, kind: "submodule" as const};
    renderStagingView({
      stagedFiles: staged ? [gitlink] : [],
      unstagedFiles: staged ? [] : [gitlink],
      submoduleBusy: true,
      submoduleOperations: {
        "deps/library": {action, phase: "running", startedAt: Date.now(), message: label},
      },
    });

    const row = screen.getByTitle("deps/library");
    expect(within(row).getByRole("status")).toHaveTextContent(label);
    const actionButton = within(row).getByTitle(title);
    expect(actionButton).toBeDisabled();
    expect(actionButton.querySelector(".staging__operation-spinner")).toBeInTheDocument();
  });

  it.each([false, true])("applies an already checked-out remote commit with nested submodules set to %s", recursive => {
    const onApply = vi.fn();
    renderStagingView({
      remoteUpdatePreview: {
        path: "vendor/library", remote: "origin", branch: "main", currentCommit: "1111111111111111111111111111111111111111",
        targetCommit: "1111111111111111111111111111111111111111", indexCommit: "1111111111111111111111111111111111111111",
        parentHeadCommit: "1111111111111111111111111111111111111111", alreadyCheckedOut: true, willDetachHead: true, recursive, configurationToken: "token",
      },
      recursiveSubmodules: recursive,
      onSubmoduleApplyRemote: onApply,
    });

    const dialog = screen.getByRole("dialog");
    expect(dialog).toHaveTextContent("This submodule already has the selected remote commit checked out.");
    expect(dialog).not.toHaveTextContent("Checking out this commit will leave the submodule detached.");
    const applyButton = within(dialog).getByRole("button", {name: "Apply update"});
    expect(applyButton).toBeEnabled();
    fireEvent.click(applyButton);
    expect(onApply).toHaveBeenCalledWith("vendor/library", recursive);
  });

  it("keeps remote-apply feedback in the preview dialog and prevents dismissal while applying", () => {
    const onClose = vi.fn();
    renderStagingView({
      submodules: [submodule()],
      remoteUpdatePreview: {
        path: "vendor/library", remote: "origin", branch: "main", currentCommit: "1111111111111111111111111111111111111111",
        targetCommit: "2222222222222222222222222222222222222222", indexCommit: "1111111111111111111111111111111111111111",
        parentHeadCommit: "1111111111111111111111111111111111111111", alreadyCheckedOut: false, willDetachHead: true, recursive: true, configurationToken: "token",
      },
      submoduleBusy: true,
      onRemoteUpdatePreviewClose: onClose,
      onSubmoduleApplyRemote: vi.fn(),
      submoduleOperations: {"vendor/library": {action: "applyRemote", phase: "running", startedAt: Date.now() - 1_000, message: "Applying previewed update..."}},
    });

    const dialog = screen.getByRole("dialog");
    expect(dialog).toHaveTextContent("Applying previewed update...");
    expect(screen.getByRole("button", {name: "Applying remote update..."})).toBeDisabled();
    expect(screen.getByRole("button", {name: /^Commit/})).toBeDisabled();
    expect(screen.queryByRole("button", {name: "Committing..."})).not.toBeInTheDocument();
    fireEvent.keyDown(dialog, {key: "Escape"});
    expect(onClose).not.toHaveBeenCalled();
  });

  it("never offers bulk reversion for a gitlink, but retains normal files in a mixed selection", () => {
    const onDiscardFiles = vi.fn();
    const onDiscardAll = vi.fn();
    render(<StatefulStagingView
      unstagedFiles={[
        {path: "deps/library", status: "modified", additions: null, deletions: null, kind: "submodule"},
        file("src/changed.ts"),
      ]}
      onDiscardFiles={onDiscardFiles}
      onDiscardAll={onDiscardAll}
      selectedUnstaged={{"deps/library": true, "src/changed.ts": true}}
    />);

    fireEvent.click(screen.getByText("Revert Selected"));
    fireEvent.click(screen.getByText("Revert All"));
    expect(onDiscardFiles).toHaveBeenCalledWith(["src/changed.ts"]);
    expect(onDiscardAll).toHaveBeenCalledWith(["src/changed.ts"]);
  });

  it("disables bulk reversion when gitlinks are the only unstaged entries", () => {
    renderStagingView({
      unstagedFiles: [{path: "deps/library", status: "modified", additions: null, deletions: null, kind: "submodule"}],
    });

    expect(screen.getByText("Revert All")).toBeDisabled();
  });

  it("shows gitlinks in the changes list without file discard", async () => {
    const onDiscardFile = vi.fn();
    renderStagingView({
      unstagedFiles: [{
        path: "deps/lib",
        status: "modified",
        additions: null,
        deletions: null,
        kind: "submodule",
      }],
      onDiscardFile,
    });

    const row = await screen.findByTitle("deps/lib");
    expect(row).toHaveTextContent("S");
    fireEvent.mouseEnter(row);
    expect(screen.getByTitle("Stage file")).toBeInTheDocument();
    expect(screen.queryByTitle("Revert changes?")).not.toBeInTheDocument();
    expect(onDiscardFile).not.toHaveBeenCalled();
  });

  it("keeps submodule failure feedback available for dismissal", () => {
    const onDismissSubmoduleFeedback = vi.fn();
    renderStagingView({
      submodules: [{
        path: "vendor/library",
        name: "library",
        configuredUrl: "https://example.test/library.git",
        localUrl: "https://example.test/library.git",
        branch: null,
        currentBranch: null,
        parentHeadCommit: "1111111111111111111111111111111111111111",
        stagedGitlink: false,
        unstagedGitlink: false,
        upstreamBranch: null,
        expectedCommit: "1111111111111111111111111111111111111111",
        checkedOutCommit: "1111111111111111111111111111111111111111",
        initialised: true,
        missing: false,
        dirty: false,
        outOfSync: false,
        syncRequired: false,
        state: "clean",
      }],
      submoduleOperations: {
        "vendor/library": {
          action: "pull",
          phase: "error",
          startedAt: Date.now() - 5_000,
          message: "Check out a branch inside the submodule before pulling.",
          error: "SUBMODULE_DETACHED: detached HEAD",
        },
      },
      onDismissSubmoduleFeedback,
    });

    expect(screen.getByRole("button", {name: "Pull"})).toHaveAttribute("title", "Check out a branch inside the submodule before pulling.");
    expect(screen.getByRole("status")).toHaveTextContent("Check out a branch inside the submodule before pulling.");
    fireEvent.click(screen.getByRole("button", {name: "Show diagnostic"}));
    expect(screen.getByText("SUBMODULE_DETACHED: detached HEAD")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", {name: "Dismiss"}));
    expect(onDismissSubmoduleFeedback).toHaveBeenCalledWith("vendor/library");
  });
});
