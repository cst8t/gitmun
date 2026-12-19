// @vitest-environment jsdom
import {act, renderHook} from "@testing-library/react";
import {beforeEach, describe, expect, it, vi} from "vitest";
import "../i18n";
import {useConflictQueue} from "./useConflictQueue";

const git = vi.hoisted(() => ({
  conflictAcceptOurs: vi.fn(),
  conflictAcceptTheirs: vi.fn(),
  conflictMarkResolved: vi.fn(),
  repoChangeGeneration: vi.fn(async () => 42),
}));
vi.mock("../api/commands", () => git);
vi.mock("../utils/resultLog", () => ({appendResultLog: vi.fn()}));

function setup() {
  const coveredIndex = {current: Promise.resolve<number | null>(null)};
  const refreshStatus = vi.fn(async () => {});
  const finishOperation = vi.fn();
  const showToast = vi.fn();
  const hook = renderHook((repoPath: string) => useConflictQueue({
    repoPath, blocked: false, refreshStatus, finishOperation, showToast, coveredIndex,
    startOperation: () => ({id: 1, kind: "conflict", startedAt: Date.now()}),
  }), {initialProps: "/repo"});
  return {...hook, coveredIndex, refreshStatus, finishOperation, showToast};
}

describe("manual conflict queue", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    for (const action of [git.conflictAcceptOurs, git.conflictAcceptTheirs, git.conflictMarkResolved]) {
      action.mockResolvedValue({backendUsed: "git-cli"});
    }
  });

  it("starts immediately, ignores duplicates and orders mixed writes before one refresh", async () => {
    const {result, coveredIndex, refreshStatus, finishOperation} = setup();
    act(() => {
      result.current.enqueue("a", "ours");
      result.current.enqueue("a", "theirs");
      result.current.enqueue("b", "theirs");
      result.current.enqueue("c", "mark");
    });
    expect(result.current.queue).toEqual(["a", "b", "c"]);
    expect(git.conflictAcceptOurs).toHaveBeenCalledOnce();
    expect(git.conflictAcceptTheirs).not.toHaveBeenCalled();
    await act(async () => {expect(await coveredIndex.current).toBe(42);});
    expect(git.conflictAcceptTheirs).toHaveBeenCalledExactlyOnceWith("/repo", "b");
    expect(git.conflictAcceptTheirs).toHaveBeenCalledBefore(git.conflictMarkResolved);
    expect(git.conflictMarkResolved).toHaveBeenCalledBefore(refreshStatus);
    expect(refreshStatus).toHaveBeenCalledOnce();
    expect(finishOperation).toHaveBeenCalledOnce();
    expect(result.current.queue).toEqual([]);
  });

  it("refreshes during sustained activity and again after the last write", async () => {
    const {result, coveredIndex, refreshStatus} = setup();
    const clock = vi.spyOn(performance, "now").mockReturnValue(0);
    try {
      git.conflictAcceptOurs.mockImplementationOnce(async () => {
        clock.mockReturnValue(501);
        return {backendUsed: "git-cli"};
      });
      await act(async () => {
        result.current.enqueue("a", "ours");
        result.current.enqueue("b", "mark");
        await coveredIndex.current;
      });
      expect(refreshStatus).toHaveBeenCalledTimes(2);
      expect(refreshStatus).toHaveBeenCalledBefore(git.conflictMarkResolved);
    } finally {
      clock.mockRestore();
    }
  });

  it("clears unstarted writes and refreshes partial results after failure", async () => {
    const {result, coveredIndex, refreshStatus, showToast} = setup();
    git.conflictAcceptTheirs.mockRejectedValueOnce("stale");
    await act(async () => {
      result.current.enqueue("a", "ours");
      result.current.enqueue("b.txt", "theirs");
      result.current.enqueue("c", "mark");
      await coveredIndex.current;
    });
    expect(showToast).toHaveBeenCalledWith(expect.stringContaining("b.txt"), "error");
    expect(git.conflictMarkResolved).not.toHaveBeenCalled();
    expect(refreshStatus).toHaveBeenCalledOnce();
  });

  it("stops unstarted writes on a repository switch", async () => {
    const {result, rerender, coveredIndex, refreshStatus} = setup();
    act(() => {
      result.current.enqueue("a", "ours");
      result.current.enqueue("b", "theirs");
    });
    const previous = coveredIndex.current;
    rerender("/other");
    await act(async () => {await previous;});
    expect(git.conflictAcceptTheirs).not.toHaveBeenCalled();
    expect(refreshStatus).not.toHaveBeenCalled();
    expect(result.current.queue).toEqual([]);
  });

  it("leaves watcher recovery enabled after refresh failure", async () => {
    const {result, coveredIndex, refreshStatus, finishOperation} = setup();
    refreshStatus.mockRejectedValueOnce("unavailable");
    await act(async () => {
      result.current.enqueue("a", "mark");
      expect(await coveredIndex.current).toBeNull();
    });
    expect(finishOperation).toHaveBeenCalledOnce();
  });
});
