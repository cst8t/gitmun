// @vitest-environment jsdom
import {act, fireEvent, render, renderHook, screen, waitFor} from "@testing-library/react";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import "../../i18n";
import * as api from "../../api/commands";
import {getResultLogEntries} from "../../utils/resultLog";
import {useGitWorktrees, useWorktreeActions} from "../../hooks/useGitWorktrees";
import type {BranchInfo, WorktreeInfo, WorktreeList} from "../../types";
import {CreateWorktreeDialog, suggestedLocation} from "./CreateWorktreeDialog";
import {WorktreeSwitcher} from "./WorktreeSwitcher";

vi.mock("@tauri-apps/api/core", () => ({Channel: class {}}));
vi.mock("../../api/commands", () => ({
  getWorktrees: vi.fn(), validateWorktree: vi.fn(), openRepoInNewWindow: vi.fn(), createWorktree: vi.fn(),
}));

const main: WorktreeInfo = {
  path: "/repo", head: "12345678", branch: "main", isMain: true, isActive: true, isDetached: false,
  isBare: false, isLocked: false, lockReason: null, isPrunable: false, pruneReason: null, isAvailable: true,
};
const linked = {...main, path: "/linked", isMain: false, isActive: false, branch: "search"};
const list: WorktreeList = {commonDir: "/repo/.git", worktrees: [main, linked]};
const branches: BranchInfo[] = ["main", "search", "feature/new"].map(name => ({
  name, isRemote: false, isCurrent: name === "main", upstream: null, upstreamStatus: "none", ahead: 0, behind: 0,
}));
const select = vi.fn();
const toast = vi.fn();
const created = vi.fn();
const completed = {
  status: "completed", result: {backendUsed: "git-cli", message: "created"}, hookWarning: null, outputTruncated: false,
} as const;
function Fixture({blocked = false}) {
  const discovery = useGitWorktrees("/repo", true);
  const actions = useWorktreeActions(discovery, "/repo", blocked, select, toast);
  return <>
    <WorktreeSwitcher worktrees={actions}/>
    {actions.creatingFor !== null && <CreateWorktreeDialog repoPath="/repo" branches={branches}
      worktrees={actions} onCreated={created}/>}
  </>;
}

async function showMenu() {
  render(<Fixture/>);
  fireEvent.click(screen.getByRole("button", {name: "Worktrees"}));
  await screen.findByText("search");
}

describe("worktree navigation", () => {
  beforeEach(() => {
    vi.mocked(api.getWorktrees).mockResolvedValue(list);
    vi.mocked(api.validateWorktree).mockResolvedValue("/linked");
    HTMLDialogElement.prototype.showModal = function () {this.open = true;};
    HTMLDialogElement.prototype.close = function () {this.open = false;};
  });
  afterEach(() => vi.resetAllMocks());

  it("validates and opens in place without invoking a new window", async () => {
    await showMenu();
    fireEvent.click(screen.getByText("search"));
    await waitFor(() => expect(select).toHaveBeenCalledWith("/linked"));
    expect(api.validateWorktree).toHaveBeenCalledWith("/repo", "/linked");
    expect(api.openRepoInNewWindow).not.toHaveBeenCalled();
  });

  it("opens a separate window only on explicit request", async () => {
    await showMenu();
    fireEvent.click(screen.getByRole("button", {name: /Open in new window/}));
    await waitFor(() => expect(api.openRepoInNewWindow).toHaveBeenCalledWith("/linked"));
    expect(select).not.toHaveBeenCalled();
  });

  it("keeps the current checkout on failure and reports the target", async () => {
    vi.mocked(api.validateWorktree).mockRejectedValueOnce("unavailable");
    await showMenu();
    fireEvent.click(screen.getByText("search"));
    await waitFor(() => expect(toast).toHaveBeenCalledWith(expect.stringContaining("/linked"), "error"));
    expect(select).not.toHaveBeenCalled();
  });

  it("navigates by keyboard and restores focus on Escape", async () => {
    await showMenu();
    const panel = screen.getByRole("group");
    fireEvent.keyDown(panel, {key: "ArrowDown"});
    expect(document.activeElement?.getAttribute("aria-current")).toBe("true");
    fireEvent.keyDown(panel, {key: "Escape"});
    expect(document.activeElement).toBe(screen.getByRole("button", {name: "Worktrees"}));
  });

  it("shows creation errors inline and preserves a custom path across mode changes", async () => {
    vi.mocked(api.createWorktree).mockRejectedValueOnce("Invalid input: GITMUN_WORKTREE_NONEMPTY")
      .mockResolvedValueOnce(completed);
    await showMenu();
    fireEvent.click(screen.getByText("New worktree…"));
    expect(screen.getByLabelText("Location")).toHaveProperty("value", "/repo-feature-new");
    expect(screen.queryByRole("option", {name: "search"})).toBeNull();
    fireEvent.change(screen.getByLabelText("Location"), {target: {value: "/custom"}});
    fireEvent.click(screen.getByText("Create worktree", {selector: "button"}));
    expect((await screen.findByRole("alert")).textContent).toContain("empty directory");
    expect(api.createWorktree).toHaveBeenCalledWith({repoPath: "/repo", mode: "existing", branch: "feature/new", destination: "/custom"}, expect.anything());
    fireEvent.click(screen.getByText("New branch"));
    fireEvent.change(screen.getByLabelText("Branch name"), {target: {value: "next"}});
    fireEvent.click(screen.getByLabelText("Open worktree after creation"));
    fireEvent.click(screen.getByText("Create worktree", {selector: "button"}));
    await waitFor(() => expect(created).toHaveBeenCalledWith("/custom", false, null));
    expect(api.createWorktree).toHaveBeenLastCalledWith({repoPath: "/repo", mode: "new", branch: "next", startPoint: "HEAD", destination: "/custom"}, expect.anything());
    expect(suggestedLocation("C:\\repo", "fix/new")).toBe("C:\\repo-fix-new");
  });

  it("reports a hook warning once and keeps the chosen destination and open preference", async () => {
    const warning = {hookName: "post-checkout", output: "setup failed", exitStatus: 1, outputTruncated: false, bypassSupported: false};
    let finish!: () => void;
    vi.mocked(api.createWorktree).mockImplementationOnce(async (_, progress) => {
      progress.onmessage({event: "hookStarted", hookName: warning.hookName});
      await new Promise<void>(resolve => {finish = resolve;});
      return {...completed, result: {...completed.result, repoPath: "/new"}, hookWarning: warning};
    });
    await showMenu();
    fireEvent.click(screen.getByText("New worktree…"));
    fireEvent.click(screen.getByRole("button", {name: "Create worktree"}));
    expect(await screen.findByRole("status")).toHaveTextContent("Running post-checkout");
    await act(async () => finish());
    expect(created).toHaveBeenCalledWith("/new", true, warning);
    expect(api.createWorktree).toHaveBeenCalledOnce();
    expect(getResultLogEntries()[0]).toMatchObject({message: expect.stringContaining("post-checkout"), details: warning.output});
  });

  it("explains why a checkout with surrounding whitespace cannot be opened", async () => {
    vi.mocked(api.validateWorktree).mockRejectedValueOnce("Invalid input: GITMUN_WORKTREE_WHITESPACE");
    await showMenu();
    fireEvent.click(screen.getByText("search"));
    await waitFor(() => expect(toast).toHaveBeenCalledWith(expect.stringContaining("whitespace"), "error"));
    expect(select).not.toHaveBeenCalled();
  });

  it("recovers discovery without closing the current checkout", async () => {
    vi.mocked(api.getWorktrees).mockRejectedValueOnce("unavailable");
    render(<Fixture/>);
    fireEvent.click(screen.getByRole("button", {name: "Worktrees"}));
    fireEvent.click(await screen.findByText("Retry"));
    await screen.findByText("search");
    expect(select).not.toHaveBeenCalled();
  });

  it("retains missing registrations and labels detached, locked checkouts", async () => {
    vi.mocked(api.getWorktrees).mockResolvedValueOnce({...list, worktrees: [
      main, {...linked, isAvailable: false},
      {...linked, path: "/review", branch: null, isDetached: true, isLocked: true},
    ]});
    await showMenu();
    expect(screen.getByText("Unavailable")).toBeInTheDocument();
    expect(screen.getByText("Detached HEAD · 12345678")).toBeInTheDocument();
    expect(screen.getByText("Locked")).toBeInTheDocument();
    fireEvent.click(screen.getByText("search"));
    expect(api.validateWorktree).not.toHaveBeenCalled();
  });

  it("prevents switching when an operation starts during validation", async () => {
    let finish!: (path: string) => void;
    vi.mocked(api.validateWorktree).mockReturnValueOnce(new Promise(resolve => {finish = resolve;}));
    const view = render(<Fixture/>);
    fireEvent.click(screen.getByRole("button", {name: "Worktrees"}));
    fireEvent.click(await screen.findByText("search"));
    view.rerender(<Fixture blocked/>);
    await act(async () => finish("/linked"));
    expect(select).not.toHaveBeenCalled();
    expect(toast).toHaveBeenCalledWith(expect.stringContaining("Another operation"), "error");
  });

  it("discards an older response and refreshes after refocus", async () => {
    let finish!: (data: WorktreeList) => void;
    vi.mocked(api.getWorktrees).mockReturnValueOnce(new Promise(resolve => {finish = resolve;}));
    const {result, rerender} = renderHook(focused => useGitWorktrees("/repo", focused), {initialProps: false});
    rerender(true);
    await waitFor(() => expect(result.current.owners.get("search")).toEqual(linked));
    await act(async () => finish({...list, worktrees: [main]}));
    expect(result.current.owners.get("search")).toEqual(linked);
  });
});
