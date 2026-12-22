// @vitest-environment jsdom

import {act, renderHook} from "@testing-library/react";
import {beforeEach, describe, expect, it, vi} from "vitest";
import "../i18n";
import {useStagingOperations} from "./useStagingOperations";
import type {LongRunningOperation} from "../types";

const mocks = vi.hoisted(() => ({
  stageFiles: vi.fn(),
  discardFiles: vi.fn(),
  appendResultLog: vi.fn(),
}));

vi.mock("../api/commands", () => ({
  discardFiles: mocks.discardFiles,
  setConfirmRevert: vi.fn(),
  stageAll: vi.fn(),
  stageFiles: mocks.stageFiles,
  unstageAll: vi.fn(),
  unstageFile: vi.fn(),
  unstageFiles: vi.fn(),
}));
vi.mock("../utils/resultLog", () => ({appendResultLog: mocks.appendResultLog}));

describe("useStagingOperations", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("keeps stage result reporting and status refresh ordering", async () => {
    const operation: LongRunningOperation = {id: 1, kind: "stage", count: 1, startedAt: 1};
    const startOperation = vi.fn(() => operation);
    const finishOperation = vi.fn();
    const showToast = vi.fn();
    const refreshStatus = vi.fn(async () => {});
    mocks.stageFiles.mockResolvedValue({backendUsed: "git-cli"});
    const {result} = renderHook(() => useStagingOperations({
      repoPath: "/repo",
      confirmRevert: true,
      onSetConfirmRevert: vi.fn(),
      refreshStatus,
      showToast,
      startOperation,
      finishOperation,
    }));

    await act(async () => {
      await result.current.stageFile("src/harbour.ts");
    });

    expect(startOperation).toHaveBeenCalledWith("stage", 1);
    expect(mocks.stageFiles).toHaveBeenCalledWith("/repo", ["src/harbour.ts"]);
    expect(showToast).toHaveBeenCalledWith("Staged harbour.ts");
    expect(mocks.appendResultLog).toHaveBeenCalledWith(
      "success",
      "Staged src/harbour.ts",
      "git-cli",
    );
    expect(mocks.stageFiles.mock.invocationCallOrder[0]).toBeLessThan(showToast.mock.invocationCallOrder[0]);
    expect(showToast.mock.invocationCallOrder[0]).toBeLessThan(mocks.appendResultLog.mock.invocationCallOrder[0]);
    expect(mocks.appendResultLog.mock.invocationCallOrder[0]).toBeLessThan(refreshStatus.mock.invocationCallOrder[0]);
    expect(refreshStatus.mock.invocationCallOrder[0]).toBeLessThan(finishOperation.mock.invocationCallOrder[0]);
  });

  it("confirms multiple files and sends one request while holding the operation lock", async () => {
    const operation: LongRunningOperation = {id: 2, kind: "revert", count: 2, startedAt: 1};
    const startOperation = vi.fn(() => operation);
    const finishOperation = vi.fn();
    const refreshStatus = vi.fn(async () => {});
    mocks.discardFiles.mockResolvedValue({backendUsed: "git-cli"});
    const {result} = renderHook(() => useStagingOperations({
      repoPath: "/repo", confirmRevert: false, onSetConfirmRevert: vi.fn(),
      refreshStatus, showToast: vi.fn(), startOperation, finishOperation,
    }));

    act(() => result.current.discardFiles(["one", "two"]));
    expect(result.current.revertPendingPaths).toEqual(["one", "two"]);
    expect(mocks.discardFiles).not.toHaveBeenCalled();
    await act(async () => { await result.current.confirmDiscard(false); });
    expect(startOperation).toHaveBeenCalledWith("revert", 2);
    expect(mocks.discardFiles).toHaveBeenCalledOnce();
    expect(mocks.discardFiles).toHaveBeenCalledWith("/repo", ["one", "two"]);
    expect(refreshStatus).toHaveBeenCalledOnce();
    expect(refreshStatus.mock.invocationCallOrder[0]).toBeLessThan(finishOperation.mock.invocationCallOrder[0]);
  });

  it("cancels revert without issuing a request", () => {
    const {result} = renderHook(() => useStagingOperations({
      repoPath: "/repo", confirmRevert: false, onSetConfirmRevert: vi.fn(),
      refreshStatus: vi.fn(), showToast: vi.fn(), startOperation: vi.fn(), finishOperation: vi.fn(),
    }));
    act(() => result.current.discardAll(["one"]));
    expect(result.current.revertPendingPaths).toEqual(["one"]);
    act(() => result.current.cancelDiscard());
    expect(result.current.revertPendingPaths).toBeNull();
    expect(mocks.discardFiles).not.toHaveBeenCalled();
  });

  it("refreshes status and reports a partial failure without reporting success", async () => {
    const operation: LongRunningOperation = {id: 3, kind: "revert", count: 1, startedAt: 1};
    const refreshStatus = vi.fn(async () => {});
    const showToast = vi.fn();
    const finishOperation = vi.fn();
    mocks.discardFiles.mockRejectedValue("GITMUN_DISCARD_FAILED");
    const {result} = renderHook(() => useStagingOperations({
      repoPath: "/repo", confirmRevert: true, onSetConfirmRevert: vi.fn(),
      refreshStatus, showToast, startOperation: vi.fn(() => operation), finishOperation,
    }));
    act(() => result.current.discardFile("one"));
    await act(async () => { await result.current.confirmDiscard(false); });
    expect(showToast).toHaveBeenCalledWith("Revert failed. Some files may already have been reverted.", "error");
    expect(refreshStatus).toHaveBeenCalledOnce();
    expect(finishOperation).toHaveBeenCalledWith(operation);
    expect(mocks.appendResultLog).not.toHaveBeenCalledWith("info", expect.anything(), expect.anything());
  });

  it("does not revert while another operation holds the lock", async () => {
    const refreshStatus = vi.fn();
    const {result} = renderHook(() => useStagingOperations({
      repoPath: "/repo", confirmRevert: true, onSetConfirmRevert: vi.fn(),
      refreshStatus, showToast: vi.fn(), startOperation: vi.fn(() => null), finishOperation: vi.fn(),
    }));
    act(() => result.current.discardFile("one"));
    await act(async () => { await result.current.confirmDiscard(false); });
    expect(mocks.discardFiles).not.toHaveBeenCalled();
    expect(refreshStatus).not.toHaveBeenCalled();
  });

  it("reports an unsafe selection without claiming files were reverted", async () => {
    const operation: LongRunningOperation = {id: 4, kind: "revert", count: 1, startedAt: 1};
    const showToast = vi.fn();
    mocks.discardFiles.mockRejectedValue("GITMUN_DISCARD_UNSAFE");
    const {result} = renderHook(() => useStagingOperations({
      repoPath: "/repo", confirmRevert: true, onSetConfirmRevert: vi.fn(),
      refreshStatus: vi.fn(async () => {}), showToast, startOperation: vi.fn(() => operation), finishOperation: vi.fn(),
    }));
    act(() => result.current.discardFile("one"));
    await act(async () => { await result.current.confirmDiscard(false); });
    expect(showToast).toHaveBeenCalledWith("Revert stopped because the selection contains an unsafe or ambiguous path.", "error");
  });
});
