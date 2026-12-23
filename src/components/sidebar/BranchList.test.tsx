// @vitest-environment jsdom

import {act, fireEvent, render, screen} from "@testing-library/react";
import {afterEach, describe, expect, it, vi} from "vitest";
import "../../i18n";
import {BranchList} from "./BranchList";
import type {BranchInfo} from "../../types";
import type {ContextMenuItem} from "../shared/ContextMenu";

vi.mock("../shared/ContextMenu", () => ({
  ContextMenu: ({items}: {items: ContextMenuItem[]}) => (
    <div role="menu">
      {items.map((item, index) => "type" in item
        ? <hr key={index} />
        : <button key={item.label} role="menuitem" disabled={item.enabled === false} onClick={item.onClick}>{item.label}</button>)}
    </div>
  ),
}));

const main: BranchInfo = {name: "main", isCurrent: true, isRemote: false, upstream: "origin/main", upstreamStatus: "tracked", ahead: 0, behind: 0};
const feature: BranchInfo = {...main, name: "feature", isCurrent: false};

function props() {
  return {
    branches: [main, feature], tags: [], repoPath: "/repo",
    onSwitchBranch: vi.fn(), onCreateBranch: vi.fn(), onRenameBranch: vi.fn(),
    onDeleteBranch: vi.fn(), onForceDeleteBranch: vi.fn(), onMergeBranch: vi.fn(),
    onRebaseBranch: vi.fn(), onPushBranch: vi.fn(), onPullBranch: vi.fn(),
    onPublishBranch: vi.fn(), onRepairUpstream: vi.fn(), onChangeUpstream: vi.fn(),
  };
}

describe("branch remote context actions", () => {
  afterEach(() => vi.useRealTimers());

  it("sends the selected branch to push, pull and upstream actions", () => {
    const callbacks = props();
    render(<BranchList {...callbacks} />);
    fireEvent.contextMenu(screen.getByText("feature"));
    fireEvent.click(screen.getByRole("menuitem", {name: 'Push "feature"'}));
    fireEvent.click(screen.getByRole("menuitem", {name: 'Pull "feature" (fast-forward only)'}));
    fireEvent.click(screen.getByRole("menuitem", {name: "Change Upstream..."}));
    expect(callbacks.onPushBranch).toHaveBeenCalledWith(feature);
    expect(callbacks.onPullBranch).toHaveBeenCalledWith(feature);
    expect(callbacks.onChangeUpstream).toHaveBeenCalledWith(feature);
    expect(callbacks.onSwitchBranch).not.toHaveBeenCalled();
  });

  it.each(["none", "missing"] as const)("offers tracking setup for an inactive branch with %s upstream", status => {
    const callbacks = props();
    const selected = {...feature, upstreamStatus: status};
    render(<BranchList {...callbacks} branches={[main, selected]} />);
    fireEvent.contextMenu(screen.getByText("feature"));
    fireEvent.click(screen.getByRole("menuitem", {name: status === "none" ? "Publish Branch..." : "Repair Upstream..."}));
    expect(status === "none" ? callbacks.onPublishBranch : callbacks.onRepairUpstream).toHaveBeenCalledWith(selected);
    expect(screen.queryByRole("menuitem", {name: /Pull/})).toBeNull();
  });

  it("opens the current branch menu by keyboard with its normal pull action", () => {
    const callbacks = props();
    render(<BranchList {...callbacks} />);
    fireEvent.keyDown(screen.getByText("main").closest("[tabindex]")!, {key: "F10", shiftKey: true});
    fireEvent.click(screen.getByRole("menuitem", {name: 'Pull "main"'}));
    expect(callbacks.onPullBranch).toHaveBeenCalledWith(main);
  });

  it("disables branch menu actions while another operation is running", () => {
    render(<BranchList {...props()} remoteBusy />);
    fireEvent.contextMenu(screen.getByText("feature"));
    expect(screen.getAllByRole("menuitem").every(item => (item as HTMLButtonElement).disabled)).toBe(true);
  });

  it("shows persistent branch progress with elapsed time", () => {
    vi.useFakeTimers();
    vi.setSystemTime(1000);
    const callbacks = props();
    const view = render(<BranchList {...callbacks} branchRemoteOperation={{repoPath: "/repo", branchName: "feature", kind: "pull", startedAt: 1000}} />);
    expect(screen.getByRole("status").textContent).toBe("Fetching and fast-forwarding feature... 0s");
    act(() => vi.advanceTimersByTime(2000));
    expect(screen.getByRole("status").textContent).toBe("Fetching and fast-forwarding feature... 2s");
    view.rerender(<BranchList {...callbacks} />);
    expect(screen.queryByRole("status")).toBeNull();
  });
});

it("opens an occupied branch and prevents checkout, pull and deletion", () => {
  const callbacks = props();
  const open = vi.fn();
  const owner = {branch: "feature", path: "/feature", isAvailable: true};
  const worktrees = {owners: new Map([["feature", owner]]), open, create: vi.fn(), canCreate: true, busy: false};
  render(<BranchList {...callbacks} worktrees={worktrees}/>);
  const row = screen.getByText("feature");
  fireEvent.doubleClick(row);
  expect(open).toHaveBeenCalledWith("/feature");
  expect(callbacks.onSwitchBranch).not.toHaveBeenCalled();
  fireEvent.contextMenu(row);
  expect(screen.queryByRole("menuitem", {name: /Pull/})).toBeNull();
  expect(screen.getAllByRole("menuitem", {name: /delete/i}).every(item => item.hasAttribute("disabled"))).toBe(true);
  fireEvent.click(screen.getByRole("menuitem", {name: "Open in new window"}));
  expect(open).toHaveBeenCalledWith("/feature", true);
});

it("creates a worktree for an available branch from its menu", () => {
  const create = vi.fn();
  const worktrees = {owners: new Map(), open: vi.fn(), create, canCreate: true, busy: false};
  render(<BranchList {...props()} worktrees={worktrees}/>);
  fireEvent.contextMenu(screen.getByText("feature"));
  fireEvent.click(screen.getByRole("menuitem", {name: "Create worktree…"}));
  expect(create).toHaveBeenCalledWith("feature");
});
