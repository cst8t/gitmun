// @vitest-environment jsdom

import {act, renderHook} from "@testing-library/react";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import "../i18n";
import {useRemoteOperations} from "./useRemoteOperations";

const mocks = vi.hoisted(() => ({
  ask: vi.fn(),
  reviewRemote: vi.fn(),
  fetchRemote: vi.fn(),
  analyzePull: vi.fn(),
  pullWithStrategy: vi.fn(),
  pushChanges: vi.fn(),
  pullBranch: vi.fn(),
  setBranchUpstream: vi.fn(),
  appendResultLog: vi.fn(),
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({ask: mocks.ask}));
vi.mock("../api/commands", () => ({
  reviewRemote: mocks.reviewRemote,
  analyzePull: mocks.analyzePull,
  fetchRemote: mocks.fetchRemote,
  pullWithStrategy: mocks.pullWithStrategy,
  pushChanges: mocks.pushChanges,
  setBranchUpstream: mocks.setBranchUpstream,
  pullBranch: mocks.pullBranch,
}));
vi.mock("../utils/resultLog", () => ({appendResultLog: mocks.appendResultLog}));

describe("useRemoteOperations", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  afterEach(() => vi.useRealTimers());

  it("reports a fetch result before refreshing repository data", async () => {
    mocks.fetchRemote.mockResolvedValue({backendUsed: "git-cli"});
    const showToast = vi.fn();
    const refreshAll = vi.fn(async () => {});
    const onFetchAttemptComplete = vi.fn();
    const {result} = renderHook(() => useRemoteOperations({
      repoPath: "/repo",
      currentBranchInfo: null,
      remoteActionKind: "push",
      forceWithLeaseAfterRebase: false,
      pushFollowTags: false,
      refreshAll,
      showToast,
      onForcePushComplete: vi.fn(),
      onFetchAttemptComplete,
      pushChanges: mocks.pushChanges,
      pullWithStrategy: mocks.pullWithStrategy,
    }));

    await act(async () => {
      await result.current.fetch();
    });

    expect(mocks.fetchRemote).toHaveBeenCalledWith("/repo");
    expect(showToast).toHaveBeenCalledWith("Fetch complete");
    expect(mocks.appendResultLog).toHaveBeenCalledWith("success", "Fetch complete", "git-cli");
    expect(mocks.fetchRemote.mock.invocationCallOrder[0]).toBeLessThan(showToast.mock.invocationCallOrder[0]);
    expect(showToast.mock.invocationCallOrder[0]).toBeLessThan(mocks.appendResultLog.mock.invocationCallOrder[0]);
    expect(mocks.appendResultLog.mock.invocationCallOrder[0]).toBeLessThan(refreshAll.mock.invocationCallOrder[0]);
    expect(onFetchAttemptComplete).toHaveBeenCalledWith("/repo");
  });

  it("reports failed fetches to callers so a dependent pull can stop", async () => {
    mocks.fetchRemote.mockRejectedValue(new Error("offline"));
    const {result} = renderHook(() => useRemoteOperations({
      repoPath: "/repo", currentBranchInfo: null, remoteActionKind: "push",
      forceWithLeaseAfterRebase: false, pushFollowTags: false,
      refreshAll: vi.fn(async () => {}), showToast: vi.fn(),
      onForcePushComplete: vi.fn(), onFetchAttemptComplete: vi.fn(),
      pushChanges: mocks.pushChanges, pullWithStrategy: mocks.pullWithStrategy,
    }));
    let succeeded: boolean | undefined;
    await act(async () => { succeeded = await result.current.fetch(); });
    expect(succeeded).toBe(false);
    expect(mocks.analyzePull).not.toHaveBeenCalled();
  });

  it("throttles failed automatic fetch attempts without showing a toast", async () => {
    mocks.fetchRemote.mockRejectedValue(new Error("offline"));
    const showToast = vi.fn();
    const onFetchAttemptComplete = vi.fn();
    const {result} = renderHook(() => useRemoteOperations({
      repoPath: "/offline-repo",
      currentBranchInfo: null,
      remoteActionKind: "push",
      forceWithLeaseAfterRebase: false,
      pushFollowTags: false,
      refreshAll: vi.fn(async () => {}),
      showToast,
      onForcePushComplete: vi.fn(),
      onFetchAttemptComplete,
      pushChanges: mocks.pushChanges,
      pullWithStrategy: mocks.pullWithStrategy,
    }));

    await act(async () => {
      await result.current.autoFetch();
    });

    expect(showToast).not.toHaveBeenCalled();
    expect(onFetchAttemptComplete).toHaveBeenCalledWith("/offline-repo");
  });

  it("keeps remote operations locked after an automatic fetch timeout", async () => {
    vi.useFakeTimers();
    let finishFetch!: (value: {backendUsed: string}) => void;
    mocks.fetchRemote.mockReturnValue(new Promise(resolve => { finishFetch = resolve; }));
    const onFetchAttemptComplete = vi.fn();
    const {result} = renderHook(() => useRemoteOperations({
      repoPath: "/slow-repo",
      currentBranchInfo: null,
      remoteActionKind: "push",
      forceWithLeaseAfterRebase: false,
      pushFollowTags: false,
      refreshAll: vi.fn(async () => {}),
      showToast: vi.fn(),
      onForcePushComplete: vi.fn(),
      onFetchAttemptComplete,
      pushChanges: mocks.pushChanges,
      pullWithStrategy: mocks.pullWithStrategy,
    }));

    let autoFetchPromise!: Promise<void>;
    act(() => {
      autoFetchPromise = result.current.autoFetch();
    });
    await act(() => vi.advanceTimersByTimeAsync(90_000));

    expect(result.current.remoteOp).toBe("fetch");
    expect(mocks.appendResultLog).toHaveBeenCalledWith(
      "error",
      expect.stringContaining("Automatic fetch timed out"),
      "unknown",
    );
    expect(onFetchAttemptComplete).not.toHaveBeenCalled();
    await act(async () => {
      await result.current.fetch();
    });
    expect(mocks.fetchRemote).toHaveBeenCalledTimes(1);

    await act(async () => {
      finishFetch({backendUsed: "git-cli"});
      await autoFetchPromise;
    });
    expect(result.current.remoteOp).toBeNull();
    expect(onFetchAttemptComplete).toHaveBeenCalledWith("/slow-repo");
  });

  it("throttles failed manual and successful single-remote fetches", async () => {
    mocks.fetchRemote.mockRejectedValueOnce(new Error("offline"));
    const onFetchAttemptComplete = vi.fn();
    const {result} = renderHook(() => useRemoteOperations({
      repoPath: "/manual-repo",
      currentBranchInfo: null,
      remoteActionKind: "push",
      forceWithLeaseAfterRebase: false,
      pushFollowTags: false,
      refreshAll: vi.fn(async () => {}),
      showToast: vi.fn(),
      onForcePushComplete: vi.fn(),
      onFetchAttemptComplete,
      pushChanges: mocks.pushChanges,
      pullWithStrategy: mocks.pullWithStrategy,
    }));

    await act(async () => {
      await result.current.fetch();
    });
    expect(onFetchAttemptComplete).toHaveBeenLastCalledWith("/manual-repo");

    mocks.fetchRemote.mockResolvedValueOnce({message: "Fetched upstream", backendUsed: "git-cli"});
    await act(async () => {
      await result.current.fetchSingleRemote("upstream");
    });
    expect(onFetchAttemptComplete).toHaveBeenCalledTimes(2);
  });

  it("names the ignored file that stops a pull", async () => {
    mocks.analyzePull.mockResolvedValue({state: "behind_only"});
    mocks.pullWithStrategy.mockRejectedValue("Invalid input: GITMUN_INTEGRATION_COLLISION:.env");
    const showToast = vi.fn();
    const {result} = renderHook(() => useRemoteOperations({
      repoPath: "/repo", currentBranchInfo: null, remoteActionKind: "push",
      forceWithLeaseAfterRebase: false, pushFollowTags: false,
      refreshAll: vi.fn(async () => {}), showToast,
      onForcePushComplete: vi.fn(), onFetchAttemptComplete: vi.fn(),
      pushChanges: mocks.pushChanges, pullWithStrategy: mocks.pullWithStrategy,
    }));

    await act(async () => { await result.current.pull(); });

    const message = "This operation would overwrite the ignored file .env. Move it aside and try again.";
    expect(showToast).toHaveBeenCalledWith(message, "error");
    expect(mocks.appendResultLog).toHaveBeenCalledWith("error", `Pull failed: ${message}`, "unknown");
  });

  it("throttles pull attempts but not push attempts", async () => {
    mocks.analyzePull.mockResolvedValue({state: "behind_only"});
    mocks.pullWithStrategy.mockResolvedValue({message: "Pulled", backendUsed: "git-cli"});
    mocks.pushChanges.mockResolvedValue({success: true, message: "Pushed", backendUsed: "git-cli"});
    const onFetchAttemptComplete = vi.fn();
    const {result} = renderHook(() => useRemoteOperations({
      repoPath: "/repo",
      currentBranchInfo: null,
      remoteActionKind: "push",
      forceWithLeaseAfterRebase: false,
      pushFollowTags: false,
      refreshAll: vi.fn(async () => {}),
      showToast: vi.fn(),
      onForcePushComplete: vi.fn(),
      onFetchAttemptComplete,
      pushChanges: mocks.pushChanges,
      pullWithStrategy: mocks.pullWithStrategy,
    }));

    await act(async () => {
      await result.current.pull();
    });
    expect(mocks.pullWithStrategy).toHaveBeenCalledWith("ff-only", false, {state: "behind_only"}, expect.any(Function));
    expect(onFetchAttemptComplete).toHaveBeenCalledWith("/repo");

    onFetchAttemptComplete.mockClear();
    await act(async () => {
      await result.current.push();
    });
    expect(onFetchAttemptComplete).not.toHaveBeenCalled();
  });
});


const mainBranch = {name: "main", isCurrent: true, isRemote: false, upstream: "origin/main", upstreamStatus: "tracked" as const, ahead: 0, behind: 0};
const featureBranch = {...mainBranch, name: "feature", isCurrent: false, upstream: "upstream/review"};

function branchOptions() {
  return {
    repoPath: "/repo",
    currentBranchInfo: mainBranch,
    remoteActionKind: "push" as const,
    forceWithLeaseAfterRebase: true,
    pushFollowTags: true,
    refreshAll: vi.fn(async () => {}),
    showToast: vi.fn(),
    onForcePushComplete: vi.fn(),
    onFetchAttemptComplete: vi.fn(),
    pushChanges: mocks.pushChanges,
    pullWithStrategy: mocks.pullWithStrategy,
  };
}

describe("branch remote operations", () => {
  beforeEach(() => vi.clearAllMocks());

  it("keeps default push non-forcing after rebase", async () => {
    mocks.pushChanges.mockResolvedValue({success: true, backendUsed: "git-cli"});
    const {result} = renderHook(() => useRemoteOperations(branchOptions()));
    await act(async () => { await result.current.push(); });
    expect(mocks.pushChanges).toHaveBeenCalledWith(expect.objectContaining({forceWithLease: false}));
  });

  it("cancels a rewrite after showing the remote destination and lost commits", async () => {
    mocks.reviewRemote.mockResolvedValue({branch: "refs/heads/main", remote: "origin", destination: "refs/heads/main", commits: "peer change"});
    mocks.ask.mockResolvedValue(false);
    const {result} = renderHook(() => useRemoteOperations(branchOptions()));
    await act(async () => { await result.current.push("force-with-lease"); });
    expect(mocks.ask).toHaveBeenCalledWith(expect.stringContaining("origin refs/heads/main"), expect.anything());
    expect(mocks.ask).toHaveBeenCalledWith(expect.stringContaining("peer change"), expect.anything());
    expect(mocks.pushChanges).not.toHaveBeenCalled();
  });

  it("labels the native confirmation and explains an empty commit list", async () => {
    mocks.reviewRemote.mockResolvedValue({branch: "refs/heads/main", remote: "origin",
      destination: "refs/heads/main", oid: "old", source: "new", commits: ""});
    mocks.ask.mockResolvedValue(false);
    const {result} = renderHook(() => useRemoteOperations(branchOptions()));
    await act(async () => { await result.current.push("force-with-lease"); });
    expect(mocks.ask).toHaveBeenCalledWith(
      "origin refs/heads/main at old\nReplace with refs/heads/main at new?\n\nCommits leaving this branch\nNone",
      {title: "Force push with lease", kind: "warning", okLabel: "Force push", cancelLabel: "Cancel"},
    );
    expect(mocks.pushChanges).not.toHaveBeenCalled();
  });

  it("keeps the confirmation buttons reachable when many commits leave the branch", async () => {
    const commits = Array.from({length: 40}, (_, index) => `${index} change`).join("\n");
    mocks.reviewRemote.mockResolvedValue({branch: "refs/heads/main", remote: "origin",
      destination: "refs/heads/main", oid: "old", source: "new", commits});
    mocks.ask.mockResolvedValue(false);
    const {result} = renderHook(() => useRemoteOperations(branchOptions()));
    await act(async () => { await result.current.push("force-with-lease"); });
    const message = mocks.ask.mock.calls[0][0] as string;
    expect(message.split("\n").length).toBeLessThan(25);
    expect(message).toContain("0 change");
    expect(message).toContain("and 25 more commits");
  });

  it("localises review errors before confirmation and when checking the lease", async () => {
    const options = branchOptions();
    mocks.reviewRemote.mockRejectedValueOnce("Invalid input: GITMUN_REVIEW_FETCH")
      .mockResolvedValueOnce({branch: "refs/heads/main", commits: ""});
    mocks.ask.mockResolvedValue(true);
    mocks.pushChanges.mockRejectedValueOnce("Invalid input: GITMUN_REVIEW_CHANGED");
    const {result} = renderHook(() => useRemoteOperations(options));
    await act(async () => { await result.current.push("force-with-lease"); });
    expect(mocks.ask).not.toHaveBeenCalled();
    expect(options.showToast).toHaveBeenCalledWith("Fetch the remote branch before reviewing a force push.", "error");
    await act(async () => { await result.current.push("force-with-lease"); });
    expect(options.showToast).toHaveBeenCalledWith("The branch or remote changed. Review the operation again.", "error");
  });

  it("uses a manual lease only for the selected push to the tracked upstream", async () => {
    mocks.pushChanges.mockResolvedValue({success: true, backendUsed: "git-cli"});
    const review = {branch: "refs/heads/main", destination: "refs/heads/review", commits: "peer change"};
    mocks.reviewRemote.mockResolvedValue(review);
    mocks.ask.mockResolvedValue(true);
    const options = {...branchOptions(), forceWithLeaseAfterRebase: false,
      currentBranchInfo: {...mainBranch, upstream: "upstream/review"}};
    const {result} = renderHook(() => useRemoteOperations(options));
    await act(async () => { await result.current.push("force-with-lease"); });
    await act(async () => { await result.current.push(); });
    const target = {repoPath: "/repo", remote: "upstream", remoteBranch: "review", pushFollowTags: true};
    expect(mocks.pushChanges).toHaveBeenNthCalledWith(1, {...target, forceWithLease: true, review});
    expect(mocks.pushChanges).toHaveBeenNthCalledWith(2, {...target, forceWithLease: false});
    expect(options.onForcePushComplete).not.toHaveBeenCalled();
  });

  it("pushes the selected inactive source without inheriting force-with-lease", async () => {
    mocks.pushChanges.mockResolvedValue({success: true, backendUsed: "git-cli"});
    const options = branchOptions();
    const {result} = renderHook(() => useRemoteOperations(options));
    await act(async () => { await result.current.pushBranch(featureBranch); });
    expect(mocks.pushChanges).toHaveBeenCalledWith({repoPath: "/repo", branchName: "feature", pushFollowTags: true});
    expect(options.showToast).toHaveBeenCalledWith('Pushed "feature"');
    expect(options.onForcePushComplete).not.toHaveBeenCalled();
    expect(options.refreshAll).toHaveBeenCalledOnce();
  });

  it("keeps an inactive push rejection out of the current-branch integration flow", async () => {
    mocks.pushChanges.mockResolvedValue({success: false, message: "Rejected", backendUsed: "git-cli", rejection: {kind: "non-fast-forward"}});
    const options = branchOptions();
    const {result} = renderHook(() => useRemoteOperations(options));
    await act(async () => { await result.current.pushBranch(featureBranch); });
    expect(result.current.pushRejectionAnalysis).toBeNull();
    expect(options.showToast).toHaveBeenCalledWith(expect.stringContaining('Push of "feature" was rejected'), "error");
    expect(mocks.analyzePull).not.toHaveBeenCalled();
    expect(options.refreshAll).toHaveBeenCalledOnce();
  });

  it("localises named-push validation failures after the branch disappears", async () => {
    mocks.pushChanges.mockRejectedValue("Invalid input: GITMUN_BRANCH_INVALID");
    const options = branchOptions();
    const {result} = renderHook(() => useRemoteOperations(options));
    await act(async () => { await result.current.pushBranch(featureBranch); });
    expect(options.showToast).toHaveBeenCalledWith('"feature" is no longer an available local branch. Refresh and try again.', "error");
    expect(options.refreshAll).toHaveBeenCalledOnce();
  });

  it.each(["updated", "up-to-date", "ahead-only"])("reports a branch-specific %s pull result", async state => {
    mocks.pullBranch.mockResolvedValue({state, backendUsed: "git-cli"});
    const options = branchOptions();
    const {result} = renderHook(() => useRemoteOperations(options));
    await act(async () => { await result.current.pullBranch(featureBranch); });
    expect(mocks.pullBranch).toHaveBeenCalledWith({repoPath: "/repo", branchName: "feature"});
    expect(options.showToast).toHaveBeenCalledWith(expect.stringContaining('"feature"'), state === "updated" ? "success" : "info");
    expect(options.refreshAll).toHaveBeenCalledOnce();
    expect(options.onFetchAttemptComplete).toHaveBeenCalledWith("/repo");
  });

  it("localises divergence and refreshes after fetching without starting integration", async () => {
    mocks.pullBranch.mockRejectedValue("Invalid input: GITMUN_BRANCH_DIVERGENT");
    const options = branchOptions();
    const {result} = renderHook(() => useRemoteOperations(options));
    await act(async () => { await result.current.pullBranch(featureBranch); });
    expect(options.showToast).toHaveBeenCalledWith('"feature" has diverged from its upstream. Switch to that branch to merge or rebase.', "error");
    expect(options.refreshAll).toHaveBeenCalledOnce();
    expect(result.current.divergentPullAnalysis).toBeNull();
  });

  it("retains the captured branch when confirming publication after the current branch changes", async () => {
    mocks.pushChanges.mockResolvedValue({success: true, backendUsed: "git-cli"});
    const options = branchOptions();
    const {result, rerender} = renderHook(({currentBranchInfo}) => useRemoteOperations({...options, currentBranchInfo}), {initialProps: {currentBranchInfo: mainBranch}});
    act(() => result.current.openBranchUpstream("publish", {...featureBranch, upstreamStatus: "none", upstream: null}));
    rerender({currentBranchInfo: {...mainBranch, name: "another"}});
    expect(result.current.upstreamDialog?.branch.name).toBe("feature");
    await act(async () => { await result.current.confirmUpstream({remote: "origin", remoteBranch: "published-feature"}); });
    expect(mocks.pushChanges).toHaveBeenCalledWith({repoPath: "/repo", branchName: "feature", remote: "origin", remoteBranch: "published-feature", setUpstream: true, pushFollowTags: true});
  });

  it.each(["repair", "change"] as const)("targets the selected branch when confirming upstream %s", async mode => {
    mocks.setBranchUpstream.mockResolvedValue({backendUsed: "git-cli"});
    const options = branchOptions();
    const {result} = renderHook(() => useRemoteOperations(options));
    act(() => result.current.openBranchUpstream(mode, featureBranch));
    await act(async () => { await result.current.confirmUpstream({remote: "upstream", remoteBranch: "review"}); });
    expect(mocks.setBranchUpstream).toHaveBeenCalledWith({repoPath: "/repo", branchName: "feature", remote: "upstream", remoteBranch: "review"});
  });

  it("does not submit a captured upstream dialogue in a different repository", async () => {
    const options = branchOptions();
    const {result, rerender} = renderHook(({repoPath}) => useRemoteOperations({...options, repoPath}), {initialProps: {repoPath: "/repo"}});
    act(() => result.current.openBranchUpstream("publish", featureBranch));
    rerender({repoPath: "/another-repo"});
    await act(async () => { await result.current.confirmUpstream({remote: "origin", remoteBranch: "feature"}); });
    expect(mocks.pushChanges).not.toHaveBeenCalled();
  });

  it("keeps progress visible and blocks overlapping actions before a render", async () => {
    let finishPull!: (value: {state: "updated"; backendUsed: "git-cli"}) => void;
    mocks.pullBranch.mockReturnValue(new Promise(resolve => { finishPull = resolve; }));
    const options = branchOptions();
    const {result} = renderHook(() => useRemoteOperations(options));
    let pending!: Promise<void>;
    act(() => {
      pending = result.current.pullBranch(featureBranch);
      void result.current.pushBranch(featureBranch);
      void result.current.fetch();
    });
    expect(result.current.branchRemoteOperation).toMatchObject({branchName: "feature", kind: "pull"});
    expect(result.current.isBranchRemoteOperationRunning()).toBe(true);
    expect(mocks.pushChanges).not.toHaveBeenCalled();
    expect(mocks.fetchRemote).not.toHaveBeenCalled();
    await act(async () => { finishPull({state: "updated", backendUsed: "git-cli"}); await pending; });
    expect(result.current.branchRemoteOperation).toBeNull();
    expect(result.current.isBranchRemoteOperationRunning()).toBe(false);
  });

  it("blocks branch operations while another mutation is running", async () => {
    const {result} = renderHook(() => useRemoteOperations({...branchOptions(), isBranchMutationBlocked: () => true}));
    await act(async () => {
      await result.current.pullBranch(featureBranch);
      await result.current.pushBranch(featureBranch);
    });
    expect(mocks.pullBranch).not.toHaveBeenCalled();
    expect(mocks.pushChanges).not.toHaveBeenCalled();
  });

  it("uses the existing integration flow for a current-branch pull", async () => {
    mocks.analyzePull.mockResolvedValue({state: "divergent"});
    const {result} = renderHook(() => useRemoteOperations(branchOptions()));
    await act(async () => { await result.current.pullBranch(mainBranch); });
    expect(result.current.divergentPullAnalysis).toMatchObject({state: "divergent"});
    expect(mocks.pullBranch).not.toHaveBeenCalled();
  });
  it("asks before stashing dirty changes and waits for strategy selection", async () => {
    const analysis = {state: "divergent", hasWorkingTreeChanges: true, currentBranch: "main", upstreamBranch: "origin/main"};
    mocks.analyzePull.mockResolvedValue(analysis);
    mocks.pullWithStrategy.mockResolvedValue({outcome: "integrated", restore: "restored", message: "Pulled", backendUsed: "git-cli"});
    const {result} = renderHook(() => useRemoteOperations(branchOptions()));
    await act(async () => { await result.current.pull(); });
    expect(mocks.analyzePull).toHaveBeenCalledWith("/repo", true);
    expect(result.current.quickPullAnalysis).toEqual(analysis);
    expect(mocks.pullWithStrategy).not.toHaveBeenCalled();
    await act(async () => { await result.current.chooseQuickPull(true); });
    expect(result.current.divergentPullAnalysis).toEqual(analysis);
    expect(mocks.pullWithStrategy).not.toHaveBeenCalled();
    await act(async () => { await result.current.confirmDivergentPull("rebase"); });
    expect(mocks.pullWithStrategy).toHaveBeenCalledWith("rebase", true, analysis, expect.any(Function));
  });

  it("allows a normal pull with local changes", async () => {
    const analysis = {state: "behind_only", hasWorkingTreeChanges: true, currentBranch: "main", upstreamBranch: "origin/main"};
    mocks.analyzePull.mockResolvedValue(analysis);
    mocks.pullWithStrategy.mockResolvedValue({outcome: "integrated", restore: null, message: "Pulled", backendUsed: "git-cli"});
    const {result} = renderHook(() => useRemoteOperations(branchOptions()));
    await act(async () => { await result.current.pull(); });
    await act(async () => { await result.current.chooseQuickPull(false); });
    expect(mocks.pullWithStrategy).toHaveBeenCalledWith("ff-only", false, analysis, expect.any(Function));
  });

  it.each(["up_to_date", "ahead_only", "no_upstream", "operation_in_progress", "detached_head"])(
    "does not offer Quick Pull for a dirty %s branch", async state => {
      mocks.analyzePull.mockResolvedValue({state, hasWorkingTreeChanges: true});
      const {result} = renderHook(() => useRemoteOperations(branchOptions()));
      await act(async () => { await result.current.pull(); });
      expect(result.current.quickPullAnalysis).toBeNull();
      expect(mocks.pullWithStrategy).not.toHaveBeenCalled();
    },
  );

  it("cancels either prompt without starting a pull", async () => {
    mocks.analyzePull.mockResolvedValue({state: "divergent", hasWorkingTreeChanges: true});
    const {result} = renderHook(() => useRemoteOperations(branchOptions()));
    await act(async () => { await result.current.pull(); });
    act(() => result.current.cancelQuickPull());
    expect(result.current.quickPullAnalysis).toBeNull();
    await act(async () => { await result.current.pull(); });
    await act(async () => { await result.current.chooseQuickPull(true); });
    act(() => result.current.cancelDivergentPull());
    expect(result.current.divergentPullAnalysis).toBeNull();
    expect(mocks.pullWithStrategy).not.toHaveBeenCalled();
  });

  it("reuses the successful upstream fetch after a rejected push", async () => {
    mocks.fetchRemote.mockResolvedValue({backendUsed: "git-cli"});
    mocks.analyzePull.mockResolvedValue({state: "behind_only", hasWorkingTreeChanges: true});
    const {result} = renderHook(() => useRemoteOperations(branchOptions()));
    await act(async () => { await result.current.pushRejectedIntegrate(); });
    expect(mocks.fetchRemote).toHaveBeenCalledWith("/repo", "origin");
    expect(mocks.analyzePull).toHaveBeenCalledWith("/repo", false);
    expect(result.current.quickPullAnalysis).not.toBeNull();
  });

  it("locks the pull while restoring and distinguishes restoration failure from integration failure", async () => {
    const options = branchOptions();
    let complete!: (result: unknown) => void;
    const pending = new Promise(resolve => { complete = resolve; });
    mocks.analyzePull.mockResolvedValue({state: "behind_only", hasWorkingTreeChanges: true});
    mocks.pullWithStrategy.mockImplementationOnce((strategy, quick, analysis, onStage) => {
      onStage("restoring");
      return pending;
    });
    const {result} = renderHook(() => useRemoteOperations(options));
    await act(async () => { await result.current.pull(); });
    let pull: Promise<void>;
    act(() => { pull = result.current.chooseQuickPull(true); });
    expect(result.current.pullStage).toBe("restoring");
    await act(async () => { await result.current.pull(); });
    expect(mocks.analyzePull).toHaveBeenCalledOnce();
    await act(async () => {
      complete({outcome: "integrated", restore: "restore_failed", stashOid: "abc", backendUsed: "git-cli"});
      await pull;
    });
    expect(result.current.pullStage).toBeNull();
    expect(options.showToast).toHaveBeenCalledWith(expect.stringContaining("Pull complete"), "error");
    expect(mocks.appendResultLog).toHaveBeenCalledWith("error", expect.stringContaining("could not be restored"), "git-cli", undefined, "abc");
  });
});
