// @vitest-environment jsdom
import type {ComponentProps} from "react";
import {act, cleanup, render, waitFor} from "@testing-library/react";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {ask} from "@tauri-apps/plugin-dialog";
import * as api from "../api/commands";
import type {RepoChange} from "../api/commands";
import type {CentrePanel} from "./centre/CentrePanel";
import type {Titlebar} from "./Titlebar";
import type {StashPushDialog} from "./sidebar/StashPushDialog";
import type {CommitAttemptResult, FileStatusItem} from "../types";
import {ProjectView, type ProjectViewProps} from "./ProjectView";
import "../i18n";

const state = vi.hoisted(() => ({
  centre: null as ComponentProps<typeof CentrePanel> | null,
  titlebar: null as ComponentProps<typeof Titlebar> | null,
  stashDialog: null as ComponentProps<typeof StashPushDialog> | null,
  changedFiles: [] as FileStatusItem[],
  stashError: "",
  switchBranch: null as ((branch: string) => Promise<void>) | null,
  dirty: false,
  listener: null as ((event: {payload: RepoChange}) => void) | null,
  pending: {} as Record<string, Promise<void>>,
  commitResult: {status: "committed", result: {message: "", backendUsed: "git-cli"}, outputTruncated: false} as CommitAttemptResult,
  pushResult: {status: "completed", result: {success:true,message:"Pushed",backendUsed:"git-cli"}},
  rejectRefresh: false,
  bypassHook: false,
  refreshedUpstream: "origin/main",
  generation: 0,
  calls: {} as Record<string, number>,
  record(name: string) {
    this.calls[name] = (this.calls[name] ?? 0) + 1;
    if (name === "status" && this.rejectRefresh) return Promise.reject(new Error("refresh failed"));
    return this.pending[name] ?? Promise.resolve();
  },
}));

vi.mock("@tauri-apps/api/core", () => ({Channel: class {}, invoke: vi.fn(async () => null)}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ask: vi.fn(async () => true)}));
vi.mock("@tauri-apps/api/event", () => ({listen: vi.fn(async (event, callback) => { if (event === "git-fs-changed") state.listener = callback; return () => {}; })}));
vi.mock("../api/commands", () => ({
  getWorktrees: vi.fn(async () => ({commonDir: "/repo/.git", worktrees: []})),
  switchBranch: vi.fn(async () => ({status: "completed", result: {backendUsed: "git-cli", message: "Switched"}})),
  repoChangeGeneration: vi.fn(async () => state.generation),
  inspectQuickPull: vi.fn(async () => null),
  getCommitMarkers: vi.fn(async () => ({localHead: null, upstreamHead: null, upstreamRef: null})),
  getRepoDiffTool: vi.fn(async () => "configured"),
  getSettings: vi.fn(async () => ({})),
  watchRepo: vi.fn(async () => {}),
  unwatchRepo: vi.fn(async () => {}),
  commitChanges: vi.fn(async (_repo, _message, _amend, _progress, skipHooks) => {
    await state.record("commit");
    if (state.bypassHook && skipHooks) return {status: "committed", result: {message: "", backendUsed: "git-cli"}, outputTruncated: false};
    state.generation++;
    return state.commitResult;
  }),
  conflictAcceptOurs: vi.fn(async () => {await state.record("ours"); state.generation++; return {backendUsed: "git-cli"};}),
  stash: vi.fn(async () => {
    if (state.stashError) throw state.stashError;
    return {backendUsed: "git-cli"};
  }),
  stageFiles: vi.fn(async () => {await state.record("stage"); return {backendUsed: "git-cli"};}),
  pushChanges: vi.fn(async () => {await state.record("push"); state.generation++; return state.pushResult;}),
}));
vi.mock("../hooks/useGitStatus", () => ({
  useGitStatus: () => ({
    status: {currentBranch: "main", stagedFiles: [], changedFiles: state.changedFiles, unversionedFiles: state.dirty ? [{path: "notes.txt"}] : [], submodules: [], conflictedFiles: []},
    refresh: () => state.record("status"),
  }),
}));
vi.mock("../hooks/useGitBranches", () => ({
  useGitBranches: () => {
    const branch = {name: "main", isCurrent: true, isRemote: false, upstream: "origin/main", upstreamStatus: "tracked", ahead: 0, behind: 0};
    return {
      branches: [branch],
      refresh: async () => {
        await state.record("branches");
        return [{...branch, upstream: state.refreshedUpstream}];
      },
    };
  },
}));
vi.mock("../hooks/useGitTags", () => ({useGitTags: () => ({tags: [],refresh: () => state.record("tags")})}));
vi.mock("../hooks/useGitRemotes", () => ({useGitRemotes: () => ({remotes: [],refresh: () => state.record("remotes")})}));
vi.mock("../hooks/useGitStashes", () => ({useGitStashes: () => ({stashes: [],refresh: () => state.record("stashes")})}));
vi.mock("../hooks/useGitLog", () => ({useGitLog: () => ({commits: [],refresh: () => state.record("history")})}));
vi.mock("../hooks/useGitDiff", () => ({useGitDiff: () => ({diff: null})}));
vi.mock("../hooks/useCommitFiles", () => ({useCommitFiles: () => ({files: []})}));
vi.mock("../hooks/useGitIdentity", () => ({useGitIdentity: () => ({identity:null})}));
vi.mock("../hooks/useCommitSearch", () => ({useCommitSearch: () => ({active:false,commits:[],refresh: () => {state.calls.search=(state.calls.search ?? 0)+1;}})}));
vi.mock("../hooks/useAutoFetch", () => ({useAutoFetch: () => {}}));
vi.mock("../hooks/useProjectKeyboardShortcuts", () => ({useProjectKeyboardShortcuts: () => {}}));
vi.mock("../hooks/useSubmoduleOperations", () => ({useSubmoduleOperations: () => ({states:{},run:()=>{},busy:false})}));
vi.mock("../features/ai", () => ({useAiConflictResolution: () => ({enabled:false,reviewItems:[]}),AiWritingDialog:()=>null,AiConflictProposalDialog:()=>null}));
vi.mock("./centre/CentrePanel", () => ({CentrePanel: (props: ComponentProps<typeof CentrePanel>) => {state.centre=props;return null;}}));
vi.mock("./Titlebar", () => ({Titlebar: (props: ComponentProps<typeof Titlebar>) => {state.titlebar=props;return null;}}));
vi.mock("./sidebar/Sidebar", () => ({Sidebar: ({onSwitchBranch}: {onSwitchBranch: typeof state.switchBranch}) => {
  state.switchBranch = onSwitchBranch;
  return null;
}}));
vi.mock("./sidebar/StashPushDialog", () => ({StashPushDialog: (props: ComponentProps<typeof StashPushDialog>) => {state.stashDialog=props;return <div role="dialog" />;}}));
vi.mock("./diff/DiffPanel", () => ({DiffPanel: () => null}));
vi.mock("./identity/IdentityPanel", () => ({IdentityPanel: () => null}));

const props = {repoPath:"/repo", repoDisplayName:"repo", settingsRevision:0,platform:"gnome",showToast:vi.fn(),recentRepos:[],recentRepoDisplayNames:{},leftPaneWidth:220,rightPaneWidth:300,appBodyRef:{current:null},isNative:false,onShellActionComplete:vi.fn(),onRepoSelect:vi.fn(), onFetchAttemptComplete:vi.fn(), lastFetchAttemptAt:null,
  onIdentityToggle:vi.fn(), onRemoveRecentRepo:vi.fn(), onOpenRepoLocation:vi.fn(), onOpenExistingClick:vi.fn(), onCloneClick:vi.fn(), onInitRepoClick:vi.fn(), onAboutClick:vi.fn(), onSettingsClick:vi.fn(),
  onSetLeftPaneCollapsed:vi.fn(), onSetDraggingPane:vi.fn(), onSetConfirmRevert:vi.fn(),
  identityOpen:false,leftPaneCollapsed:false,draggingPane:null,confirmRevert:true,winRadius:0} satisfies ProjectViewProps;

const centre = () => {
  if (!state.centre) throw new Error("Centre panel was not rendered");
  return state.centre;
};

describe("ProjectView commit refresh", () => {
  beforeEach(() => {
    state.calls = {};
    state.pending = {};
    state.dirty = false;
    state.generation = 0;
    state.rejectRefresh = false;
    state.bypassHook = false;
    state.refreshedUpstream = "origin/main";
    state.listener = null;
    state.changedFiles = [];
    state.stashError = "";
    vi.clearAllMocks();
    state.commitResult = {status: "committed", result: {message: "", backendUsed: "git-cli"}, outputTruncated: false};
    state.pushResult = {status: "completed", result: {success: true, message: "Pushed", backendUsed: "git-cli"}};
    Object.defineProperty(document, "hasFocus", {value: () => true, configurable: true});
  });
  afterEach(() => cleanup());

  async function mount() {
    const view = render(<ProjectView {...props} />);
    await waitFor(() => expect(state.listener).not.toBeNull());
    await act(async () => {await Promise.resolve();});
    state.calls = {};
    return view;
  }

  it("switches branches when worktree discovery is unavailable", async () => {
    await mount();
    vi.mocked(api.getWorktrees).mockRejectedValueOnce(new Error("unavailable"));
    await act(async () => state.switchBranch!("feature"));
    expect(api.switchBranch).toHaveBeenCalledOnce();
  });

  it("completes a branch switch when a background refresh overlaps discovery", async () => {
    await mount();
    let finish!: () => void;
    vi.mocked(api.getWorktrees).mockImplementationOnce(() => new Promise(resolve => {
      finish = () => resolve({commonDir: "/repo/.git", worktrees: []});
    }));
    const pending = state.switchBranch!("feature");
    await act(async () => state.listener!({payload: {repoPath: "/repo", generation: 9, requiresFullRefresh: true, indexOnly: false}}));
    expect(vi.mocked(api.getWorktrees).mock.calls.length).toBeGreaterThan(2);
    expect(api.switchBranch).not.toHaveBeenCalled();
    await act(async () => {finish(); await pending;});
    expect(api.switchBranch).toHaveBeenCalledOnce();
  });

  it.each(["unmount", "supersede"])("ignores invalidated branch discovery on %s", async reason => {
    state.dirty = true;
    const view = await mount();
    let finish!: () => void;
    vi.mocked(api.getWorktrees).mockImplementationOnce(() => new Promise(resolve => {
      finish = () => resolve({commonDir: "/repo/.git", worktrees: []});
    }));
    const pending = state.switchBranch!("feature");
    if (reason === "unmount") view.unmount();
    else await act(async () => state.switchBranch!("main"));
    await act(async () => {finish(); await pending;});
    expect(ask).not.toHaveBeenCalled();
    expect(api.stash).not.toHaveBeenCalled();
    expect(api.switchBranch).not.toHaveBeenCalled();
  });

  it("covers resolved index events but retains branch changes during resolution", async () => {
    await mount();
    await act(async () => {
      centre().onConflictAcceptOurs("notes.txt");
      centre().onStageFiles(["unrelated.txt"]);
    });
    expect(state.calls.ours).toBe(1);
    expect(state.calls.stage).toBeUndefined();
    expect(state.calls.status).toBe(1);
    const change = {repoPath: "/repo", generation: state.generation, requiresFullRefresh: false};
    await act(async () => {await state.listener?.({payload: {...change, indexOnly: true}});});
    expect(state.calls.status).toBe(1);
    await act(async () => {await state.listener?.({payload: {...change, indexOnly: false}});});
    await waitFor(() => expect(state.calls.history).toBe(1));
    expect(state.calls.status).toBe(2);
  });

  it.each([false, true])("refreshes changed repository data after commit, amend=%s", async amend => {
    await mount();
    let result: boolean | undefined;
    await act(async () => {result = await centre().onCommit("measure", amend, "commit");});
    expect(result).toBe(true);
    expect(state.calls.commit).toBe(1);
    expect(state.calls.status).toBe(1);
    expect(state.calls.branches).toBe(1);
    expect(state.calls.history).toBe(1);
    expect(state.calls.tags ?? 0).toBe(0);
    expect(state.calls.remotes ?? 0).toBe(0);
    expect(state.calls.stashes ?? 0).toBe(0);
  });

  it("runs Commit and Push while owning the operation lock", async () => {
    await mount();
    await act(async () => {await centre().onCommit("measure", false, "commitAndPush");});
    expect(state.calls.commit).toBe(1);
    expect(state.calls.push).toBe(1);
    expect(state.calls.status).toBe(2);
    expect(state.calls.branches).toBe(2);
    expect(state.calls.tags ?? 0).toBe(0);
  });

  it("does not push when the commit hook is rejected and cancelled", async () => {
    state.commitResult = {status: "hookRejected", hookName: "pre-commit", exitStatus: 1, output: "", outputTruncated: false, bypassSupported: true};
    await mount();
    let result: Promise<boolean> | undefined;
    act(() => {result = Promise.resolve(centre().onCommit("measure", false, "commitAndPush"));});
    await waitFor(() => expect(centre().hookRejection).not.toBeNull());
    await act(async () => {centre().onHookRejectionClose?.(); await result;});
    expect(state.calls.push ?? 0).toBe(0);
  });

  it("retries the rejected hook only when the user chooses bypass", async () => {
    state.bypassHook = true;
    state.commitResult = {status: "hookRejected", hookName: "pre-commit", exitStatus: 1, output: "", outputTruncated: false, bypassSupported: true};
    await mount();
    let result: Promise<boolean> | undefined;
    act(() => {result = Promise.resolve(centre().onCommit("measure", false, "commitAndPush"));});
    await waitFor(() => expect(centre().hookRejection).not.toBeNull());
    await act(async () => {centre().onHookRejectionBypass?.(); await result;});
    expect(state.calls.commit).toBe(2);
    expect(state.calls.push).toBe(1);
  });

  it("does not push when the upstream changes during commit", async () => {
    state.refreshedUpstream = "origin/other";
    await mount();
    await act(async () => {await centre().onCommit("measure", false, "commitAndPush");});
    expect(state.calls.commit).toBe(1);
    expect(state.calls.push ?? 0).toBe(0);
    expect(props.showToast).toHaveBeenCalledWith(expect.any(String), "error");
  });

  it("keeps the local commit visible if push fails", async () => {
    state.pushResult = {status: "completed", result: {success: false, message: "Rejected", backendUsed: "git-cli"}};
    await mount();
    await act(async () => {await centre().onCommit("measure", false, "commitAndPush");});
    expect(state.calls.commit).toBe(1);
    expect(state.calls.push).toBe(1);
    expect(state.calls.status).toBeGreaterThanOrEqual(1);
    expect(props.showToast).toHaveBeenCalledWith(expect.any(String), "error");
  });

  it("keeps other staging actions blocked while Commit and Push is running", async () => {
    let finishPush!: () => void;
    state.pending.push = new Promise(resolve => {finishPush = resolve;});
    await mount();
    let result: Promise<boolean> | undefined;
    act(() => {result = Promise.resolve(centre().onCommit("measure", false, "commitAndPush"));});
    await waitFor(() => expect(state.calls.push).toBe(1));
    act(() => {centre().onStageFiles(["notes.txt"]);});
    finishPush();
    await act(async () => {await result;});
    expect(state.calls.stage ?? 0).toBe(0);
  });

  it("refreshes changes reported while commit data is being read", async () => {
    let finishRefresh!: () => void;
    state.pending.status = new Promise(resolve => {finishRefresh = resolve;});
    await mount();
    let result: Promise<boolean> | undefined;
    act(() => {result = Promise.resolve(centre().onCommit("measure", false, "commit"));});
    await waitFor(() => expect(state.calls.status).toBe(1));
    act(() => {state.listener?.({payload:{repoPath:"/repo",generation:++state.generation,indexOnly:false,requiresFullRefresh:false}});});
    finishRefresh();
    await act(async () => {await result;});
    await waitFor(() => expect(state.calls.status).toBe(2));
    expect(state.calls.tags).toBe(1);
    expect(state.calls.remotes).toBe(1);
    expect(state.calls.stashes).toBe(1);
  });

  it("does not push after a failed refresh and leaves the watcher available to retry", async () => {
    await mount();
    state.rejectRefresh = true;
    await act(async () => {await centre().onCommit("measure", false, "commitAndPush");});
    expect(state.calls.push ?? 0).toBe(0);
    state.rejectRefresh = false;
    await act(async () => {
      state.listener?.({payload: {repoPath: "/repo", generation: state.generation, indexOnly:false,requiresFullRefresh: false}});
    });
    expect(state.calls.status).toBe(2);
  });

  it("keeps a successful commit after a refresh error", async () => {
    await mount();
    state.rejectRefresh = true;
    let result: boolean | undefined;
    await act(async () => {result = await centre().onCommit("measure", false, "commit");});
    expect(result).toBe(true);
    expect(state.calls.commit).toBe(1);
    expect(props.showToast).toHaveBeenCalledWith(expect.any(String), "error");
  });

  it("avoids repeating refreshes for a watcher event already covered by the commit", async () => {
    await mount();
    await act(async () => {await centre().onCommit("measure", false, "commit");});
    await act(async () => {state.listener?.({payload:{repoPath:"/repo",generation:state.generation,indexOnly:false,requiresFullRefresh:false}}); await Promise.resolve();});
    expect(state.calls.status).toBe(1);
    expect(state.calls.tags ?? 0).toBe(0);
  });

  it("ignores notifications from the previous repository after switching", async () => {
    const view = await mount();
    const previousListener = state.listener;
    view.rerender(<ProjectView {...props} repoPath="/another-repo" />);
    await waitFor(() => expect(state.listener).not.toBe(previousListener));
    state.calls = {};
    await act(async () => {
      previousListener?.({payload:{repoPath:"/repo",generation:1,indexOnly:false,requiresFullRefresh:true}});
      await Promise.resolve();
    });
    expect(state.calls.status ?? 0).toBe(0);
  });

  it("refreshes external changes after the window regains focus", async () => {
    await mount();
    act(() => {window.dispatchEvent(new Event("blur"));});
    await act(async () => {
      state.listener?.({payload:{repoPath:"/repo",generation:1,indexOnly:false,requiresFullRefresh:true}});
      await Promise.resolve();
    });
    expect(state.calls.status ?? 0).toBe(0);
    act(() => {window.dispatchEvent(new Event("focus"));});
    await waitFor(() => expect(state.calls.status).toBe(1));
    expect(state.calls.tags).toBe(1);
  });

  it("refreshes metadata even when the generation was covered by the commit", async () => {
    await mount();
    await act(async () => {await centre().onCommit("measure", false, "commit");});
    await act(async () => {state.listener?.({payload:{repoPath:"/repo",generation:state.generation,indexOnly:false,requiresFullRefresh:true}}); await Promise.resolve();});
    await waitFor(() => expect(state.calls.status).toBe(2));
    expect(state.calls.tags).toBe(1);
    expect(state.calls.remotes).toBe(1);
    expect(state.calls.stashes).toBe(1);
  });

  async function stash(error: string) {
    state.stashError = error;
    state.changedFiles = [{path: "a.txt", status: "M", additions: null, deletions: null}];
    const view = await mount();
    act(() => state.titlebar?.onStash());
    let rejection: unknown;
    await act(async () => {
      try {
        await state.stashDialog?.onConfirm({message: null, includeUntracked: false, paths: ["a.txt"]});
      } catch (reason) {
        rejection = reason;
      }
    });
    return {view, rejection};
  }

  it.each([
    ["stash_saved_cleanup_failed: denied", "could not be cleared"],
    ["GITMUN_STASH_NOT_CLEARED", "left as they are"],
    ["GITMUN_STASH_SAVED_NEWER", "newer version was left in place"],
    ["GITMUN_STASH_RECOVERY:/repo/.git/gitmun-recovery/1", "/repo/.git/gitmun-recovery/1"],
  ])("closes the stash dialog and refreshes when the stash was saved despite %s", async (code, text) => {
    const {view, rejection} = await stash(`Invalid input: ${code}`);
    expect(rejection).toBeUndefined();
    expect(view.queryByRole("dialog")).toBeNull();
    expect(props.showToast).toHaveBeenCalledWith(expect.stringContaining(text), "error");
    expect(state.calls.stashes).toBe(1);
  });

  it("keeps the stash dialog open when an unselected path blocks the stash", async () => {
    const {view, rejection} = await stash("Invalid input: GITMUN_STASH_PATH_BLOCKED:folder/private.env");
    expect(rejection).toContain("folder/private.env");
    expect(view.queryByRole("dialog")).not.toBeNull();
    expect(state.calls.stashes).toBeUndefined();
  });
});
