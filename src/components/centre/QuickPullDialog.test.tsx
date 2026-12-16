// @vitest-environment jsdom
import React from "react";
import {fireEvent, render, screen} from "@testing-library/react";
import {describe, expect, it, vi} from "vitest";
import "../../i18n";
import {QuickPullDialog, QuickPullRecoveryDialog} from "./QuickPullDialog";

describe("Quick Pull dialogs", () => {
  it("offers normal and Quick Pull without choosing automatically", () => {
    const onChoose = vi.fn();
    const onCancel = vi.fn();
    render(<QuickPullDialog onChoose={onChoose} onCancel={onCancel} />);
    expect(onChoose).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", {name: "Pull Normally"}));
    expect(onChoose).toHaveBeenCalledWith(false);
    fireEvent.click(screen.getByRole("button", {name: "Quick Pull"}));
    expect(onChoose).toHaveBeenCalledWith(true);
    fireEvent.click(screen.getByRole("button", {name: "Cancel"}));
    expect(onCancel).toHaveBeenCalledOnce();
  });

  it("requires a decision before recovering a saved stash", () => {
    const onChoose = vi.fn();
    render(<QuickPullRecoveryDialog canRestore interrupted={false} onChoose={onChoose} />);
    expect(onChoose).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", {name: "Restore Changes"}));
    expect(onChoose).toHaveBeenCalledWith(true);
  });

  it("does not offer automatic restoration after an interrupted restore", () => {
    const onChoose = vi.fn();
    render(<QuickPullRecoveryDialog canRestore={false} interrupted onChoose={onChoose} />);
    expect(screen.queryByRole("button", {name: "Restore Changes"})).toBeNull();
    fireEvent.click(screen.getByRole("button", {name: "Keep Stashed"}));
    expect(onChoose).toHaveBeenCalledWith(false);
  });
});
