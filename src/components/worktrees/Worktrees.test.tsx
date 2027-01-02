// @vitest-environment jsdom
import {act, fireEvent, render, renderHook, screen, waitFor} from "@testing-library/react";
import {beforeEach, describe, expect, it, vi} from "vitest";
import "../../i18n";
import * as api from "../../api/commands";
import {getResultLogEntries} from "../../utils/resultLog";
import {useGitWorktrees, useWorktreeActions} from "../../hooks/useGitWorktrees";
import type {BranchInfo, WorktreeInfo, WorktreeList} from "../../types";
import {CreateWorktreeDialog, suggestedLocation} from "./CreateWorktreeDialog";
import {ManageWorktreesDialog} from "./ManageWorktreesDialog";
import type {ContextMenuItem} from "../shared/ContextMenu";
import {WorktreeSwitcher} from "./WorktreeSwitcher";

vi.mock("../shared/ContextMenu", () => ({
  ContextMenu: ({items, onClose}: {items: ContextMenuItem[]; onClose: () => void}) => <>
    {items.map(item => "label" in item && <button key={item.label} disabled={item.enabled === false}
      onClick={() => {item.onClick(); onClose();}}>{item.label}</button>)}
  </>,
}));
vi.mock("@tauri-apps/api/core", () => ({Channel: class {}}));
vi.mock("../../api/commands", () => ({
  getOpenWorktrees: vi.fn(), getWorktreeStatus: vi.fn(), previewRemoveWorktree: vi.fn(), removeWorktree: vi.fn(),
  previewArchiveWorktrees: vi.fn(), archiveWorktrees: vi.fn(), lockWorktree: vi.fn(), unlockWorktree: vi.fn(),
  listArchivedWorktrees: vi.fn(), restoreWorktreeRegistration: vi.fn(), deleteWorktreeArchive: vi.fn(),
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
const removed = vi.fn();
const clean = {changedFiles: 0, staged: 0, unstaged: 0, untracked: 0, conflicts: 0,
  operationInProgress: false, removalBlockers: []};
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
    {actions.managing && <ManageWorktreesDialog repoPath="/repo" worktrees={actions}
      onRemoved={removed} onChanged={() => void actions.refresh()}/>}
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
    vi.resetAllMocks();
    vi.mocked(api.getOpenWorktrees).mockResolvedValue([]);
    vi.mocked(api.getWorktreeStatus).mockResolvedValue(clean);
    vi.mocked(api.getWorktrees).mockImplementation(async () => ({...list}));
    vi.mocked(api.validateWorktree).mockResolvedValue("/linked");
    HTMLDialogElement.prototype.showModal = function () {this.open = true;};
    HTMLDialogElement.prototype.close = function () {this.open = false;};
  });

  async function manage() {
    await showMenu();
    expect(api.getWorktreeStatus).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText("Manage worktrees"));
    await screen.findAllByText("Clean");
  }

  it("returns to the manager after cancelling creation", async () => {
    await manage();
    fireEvent.click(screen.getByText("New worktree…"));
    fireEvent.click(screen.getByText("Cancel"));
    expect(await screen.findByText("Current")).toBeTruthy();
  });

  it("blocks removal for local changes and other windows", async () => {
    vi.mocked(api.getWorktreeStatus).mockResolvedValueOnce(clean)
      .mockResolvedValueOnce({...clean, changedFiles: 1, untracked: 1, removalBlockers: ["dirty"]});
    await manage();
    await screen.findByText("1 change");
    fireEvent.click(screen.getByLabelText("Actions for /linked"));
    expect(screen.getByText("Remove worktree")).toHaveProperty("disabled", true);
    fireEvent.click(screen.getByText("Lock worktree"));
    fireEvent.click(screen.getByText("Cancel"));
    vi.mocked(api.getOpenWorktrees).mockResolvedValue(["/linked"]);
    fireEvent.click(screen.getByText("Refresh"));
    await screen.findByText("Open elsewhere");
    fireEvent.click(screen.getByLabelText("Actions for /linked"));
    expect(screen.getByText("Remove worktree")).toHaveProperty("disabled", true);
  });

  it("requires explicit acknowledgement for ignored files and forgets a successful removal", async () => {
    const preview = {...linked, registration: "/repo/.git/worktrees/linked", ignoredDigest: "digest", linkDigest: "links", privateCommits: [], ignored: [".env"]};
    vi.mocked(api.previewRemoveWorktree).mockResolvedValue(preview);
    await manage();
    fireEvent.click(screen.getByLabelText("Actions for /linked"));
    fireEvent.click(screen.getByText("Remove worktree"));
    await screen.findByText(".env");
    const confirm = screen.getByRole("button", {name: "Remove worktree"});
    expect(confirm).toHaveProperty("disabled", true);
    fireEvent.click(screen.getByRole("checkbox"));
    vi.mocked(api.getWorktrees).mockResolvedValueOnce({...list, worktrees: [main]});
    fireEvent.click(confirm);
    await screen.findByText("Removed the worktree at /linked.");
    await waitFor(() => expect(screen.queryByLabelText("Actions for /linked")).toBeNull());
    await screen.findByText("Clean");
    expect(removed).toHaveBeenCalledWith("/linked");
    expect(api.removeWorktree).toHaveBeenCalledWith("/repo", preview, true);
  });

  it("requires separate acknowledgements for ignored files and commits that would be lost", async () => {
    const preview = {...linked, registration: "/repo/.git/worktrees/linked", ignoredDigest: "digest", linkDigest: "links",
      ignored: [".env"], privateCommits: [{id: "b".repeat(40), subject: "fixup! Update notes"}]};
    vi.mocked(api.previewRemoveWorktree).mockResolvedValue(preview);
    await manage();
    const review = async () => {
      fireEvent.click(screen.getByLabelText("Actions for /linked"));
      fireEvent.click(screen.getByText("Remove worktree"));
      await screen.findByText("bbbbbbbb fixup! Update notes");
      return screen.getByRole("button", {name: "Remove worktree"});
    };
    await review();
    fireEvent.click(screen.getByLabelText(/commits may be permanently lost/));
    fireEvent.click(screen.getByText("Cancel"));
    const confirm = await review();
    fireEvent.click(screen.getByLabelText(/ignored files will be permanently deleted/));
    expect(confirm).toHaveProperty("disabled", true);
    fireEvent.click(screen.getByLabelText(/commits may be permanently lost/));
    fireEvent.click(confirm);
    await screen.findByText("Removed the worktree at /linked.");
    expect(api.removeWorktree).toHaveBeenCalledExactlyOnceWith("/repo", preview, true);
    await screen.findAllByText("Clean");
  });

  it("shows the recoverable commit if removal becomes unsafe after preview", async () => {
    const commit = "a".repeat(40);
    vi.mocked(api.previewRemoveWorktree).mockResolvedValue({...linked, registration: "/repo/.git/worktrees/linked", ignoredDigest: "digest", linkDigest: "links", privateCommits: [], ignored: []});
    vi.mocked(api.removeWorktree).mockRejectedValue(`Invalid input: GITMUN_WORKTREE_REFLOG ${commit} /linked`);
    await manage();
    fireEvent.click(screen.getByLabelText("Actions for /linked"));
    fireEvent.click(screen.getByText("Remove worktree"));
    fireEvent.click(await screen.findByRole("button", {name: "Remove worktree"}));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("reflog for /linked");
    expect(alert.textContent).toContain("Create a branch");
    expect(alert.querySelector("code")?.textContent).toBe(commit);
    expect(screen.queryByRole("button", {name: "Remove worktree"})).toBeNull();
    expect(removed).not.toHaveBeenCalled();
    await screen.findAllByText("Clean");
  });

  it("identifies the affected missing checkout and full SHA-256 commit before archiving", async () => {
    const commit = "b".repeat(64);
    vi.mocked(api.previewArchiveWorktrees).mockRejectedValue(`GITMUN_WORKTREE_REFLOG ${commit} /missing ü/notes`);
    await manage();
    fireEvent.click(screen.getByText("Archive missing worktrees…"));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("/missing ü/notes");
    expect(alert.querySelector("code")?.textContent).toBe(commit);
    expect(api.archiveWorktrees).not.toHaveBeenCalled();
    await screen.findAllByText("Clean");
  });

  it.each([
    ["REFLOGCHECK", "could not verify the worktree reflogs"],
    ["RECOVERABLE", "staged changes or an unsaved detached commit"],
    ["OPERATION", "unfinished operation"],
    ["INDEXLOCK", "index lock"],
    ["DAMAGED", "registration is incomplete"],
  ])("explains why an archive preview was blocked (%s)", async (code, message) => {
    vi.mocked(api.previewArchiveWorktrees).mockRejectedValue(`GITMUN_WORKTREE_${code}`);
    await manage();
    fireEvent.click(screen.getByText("Archive missing worktrees…"));
    expect((await screen.findByRole("alert")).textContent).toContain(message);
    expect(api.archiveWorktrees).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", {name: "Archive selected"})).toBeNull();
  });

  it.each([
    ["CHANGED", "details have changed"],
    ["OPERATION", "unfinished operation"],
    ["ARCHIVE", "Could not complete the archive"],
  ])("requires a fresh preview after a failed archive (%s)", async (code, message) => {
    const candidates = [{...linked, id: "linked1", path: "/missing", digest: "review"}];
    vi.mocked(api.previewArchiveWorktrees).mockResolvedValue(candidates);
    vi.mocked(api.archiveWorktrees).mockRejectedValue(`GITMUN_WORKTREE_${code}`);
    await manage();
    fireEvent.click(screen.getByText("Archive missing worktrees…"));
    await screen.findByText("/missing");
    expect(api.archiveWorktrees).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("checkbox"));
    fireEvent.click(screen.getByRole("button", {name: "Archive selected"}));
    expect((await screen.findByRole("alert")).textContent).toContain(message);
    expect(screen.queryByText(/Archived the registration/)).toBeNull();
    expect(api.archiveWorktrees).toHaveBeenCalledWith("/repo", candidates);
    expect(screen.queryByText("/missing")).toBeNull();
    await screen.findAllByText("Clean");
  });

  const saved = {...linked, id: "linked", archiveId: "archive-1", version: 1, createdAt: 100, checksum: "verified", digest: "review"};

  it("archives only checked registrations and reports each partial result", async () => {
    const other = {...saved, id: "other", path: "/other"};
    vi.mocked(api.previewArchiveWorktrees).mockResolvedValue([
      saved, other, {...saved, id: "skip", path: "/skip"}, {...saved, id: "unsafe", path: "/unsafe", blocker: "MODULES"},
    ]);
    vi.mocked(api.archiveWorktrees).mockResolvedValue([{path: saved.path, error: null}, {path: other.path, error: "ARCHIVE"}]);
    await manage();
    fireEvent.click(screen.getByText("Archive missing worktrees…"));
    const confirm = await screen.findByRole("button", {name: "Archive selected"});
    expect(confirm).toHaveProperty("disabled", true);
    const boxes = screen.getAllByRole("checkbox");
    expect(boxes.every(box => !(box as HTMLInputElement).checked)).toBe(true);
    expect(boxes[3]).toHaveProperty("disabled", true);
    expect(screen.getByText(/local submodule repositories/)).toBeTruthy();
    fireEvent.click(boxes[0]);
    fireEvent.click(boxes[1]);
    fireEvent.click(confirm);
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("Archived the registration for /linked");
    expect(alert.textContent).toContain("Could not complete the archive");
    expect(alert.textContent).toContain("/other");
    expect(api.archiveWorktrees).toHaveBeenCalledWith("/repo", [saved, other]);
    expect(api.getWorktrees).toHaveBeenCalledTimes(2);
    await screen.findAllByText("Clean");
  });

  it("confirms restoration separately and keeps a conflicting archive visible", async () => {
    vi.mocked(api.listArchivedWorktrees).mockResolvedValue([saved]);
    vi.mocked(api.restoreWorktreeRegistration).mockRejectedValue("GITMUN_WORKTREE_MOVED");
    await manage();
    fireEvent.click(screen.getByText("Archived worktrees"));
    fireEvent.click(await screen.findByText("Restore registration"));
    expect(screen.getByText(/Missing files will not be recreated/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", {name: "Restore registration"}));
    expect((await screen.findByRole("alert")).textContent).toContain("branch has moved");
    expect(screen.getByText("/linked")).toBeTruthy();
    expect(api.restoreWorktreeRegistration).toHaveBeenCalledWith("/repo", saved);
    fireEvent.click(screen.getByText("Back to worktrees"));
    await screen.findAllByText("Clean");
  });

  it("requires a new acknowledgement after cancelling permanent deletion", async () => {
    vi.mocked(api.listArchivedWorktrees).mockResolvedValue([saved]);
    await manage();
    fireEvent.click(screen.getByText("Archived worktrees"));
    const name = "Delete archive permanently";
    fireEvent.click(await screen.findByText(name));
    expect(screen.getByText(/garbage collection/)).toBeTruthy();
    expect(screen.getByText("Archive archive-1")).toBeTruthy();
    fireEvent.click(screen.getByRole("checkbox"));
    fireEvent.click(screen.getByText("Cancel"));
    expect(api.deleteWorktreeArchive).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText(name));
    const confirm = screen.getByRole("button", {name});
    expect(confirm).toHaveProperty("disabled", true);
    fireEvent.click(screen.getByRole("checkbox"));
    fireEvent.click(confirm);
    await screen.findByText("Permanently deleted the archive for /linked.");
    expect(api.deleteWorktreeArchive).toHaveBeenCalledWith("/repo", saved, true);
    await screen.findAllByText("Clean");
  });

  it("submits the reviewed registration and lock reason", async () => {
    const tree = {...linked, isLocked: true, lockReason: "Drive", registrationId: "linked2"};
    vi.mocked(api.getWorktrees).mockResolvedValue({...list, worktrees: [main, tree]});
    vi.mocked(api.unlockWorktree).mockRejectedValue("GITMUN_WORKTREE_STALELOCK");
    await manage();
    fireEvent.click(screen.getByLabelText("Actions for /linked"));
    fireEvent.click(screen.getByText("Unlock worktree"));
    fireEvent.click(screen.getByRole("button", {name: "Unlock worktree"}));
    expect((await screen.findByRole("alert")).textContent).toContain("lock or registration has changed");
    expect(api.unlockWorktree).toHaveBeenCalledWith("/repo", {path: "/linked", registrationId: "linked2", lockReason: "Drive"});
    await screen.findAllByText("Clean");
  });

  it("passes a trimmed optional lock reason", async () => {
    await manage();
    fireEvent.click(screen.getByLabelText("Actions for /linked"));
    fireEvent.click(screen.getByText("Lock worktree"));
    fireEvent.change(screen.getByLabelText("Reason (optional)"), {target: {value: "  USB drive  "}});
    fireEvent.click(screen.getByRole("button", {name: "Lock worktree"}));
    await screen.findByText("Locked /linked.");
    expect(api.lockWorktree).toHaveBeenCalledWith("/repo", "/linked", "USB drive");
  });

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

  it("suggests a location outside the superproject for a submodule", async () => {
    vi.mocked(api.getWorktrees).mockResolvedValue({...list, locationBase: "/super-module"});
    await showMenu();
    fireEvent.click(screen.getByText("New worktree…"));
    expect(screen.getByLabelText("Location")).toHaveProperty("value", "/super-module-feature-new");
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
