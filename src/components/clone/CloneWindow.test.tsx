// @vitest-environment jsdom
import React from "react";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { CloneWindowStartupOptions, LocalCopyResult } from "../../types";
import "../../i18n";

const mocks = vi.hoisted(() => ({
  ask: vi.fn(async () => true),
  close: vi.fn(async () => {}),
  emit: vi.fn(async () => {}),
  invoke: vi.fn(async (command: string) => {
    if (command === "get_settings") {
      return { themeMode: "Dark", uiTextScale: 1, defaultCloneDir: "/default", enableLocalCopy: mocks.localCopyEnabled };
    }
    if (command === "get_default_clone_dir") return "/default";
    return null;
  }),
  listeners: new Map<string, Array<(event: {payload: unknown}) => void>>(),
  localCopyEnabled: true,
  localCopyRepo: vi.fn<() => Promise<LocalCopyResult>>(async () => ({
    destinationPath: "/destination",
    backend: "git-cli",
    warning: null,
  })),
  open: vi.fn(async () => null),
  storage: new Map<string, string>(),
  takePending: vi.fn<() => Promise<CloneWindowStartupOptions | null>>(async () => null),
}));

vi.mock("@tauri-apps/api/core", () => ({
  Channel: class<T> {
    onmessage?: (message: T) => void;
  },
  invoke: mocks.invoke,
}));

vi.mock("@tauri-apps/api/event", () => ({
  emit: mocks.emit,
  listen: vi.fn(async (event: string, callback: (event: {payload: unknown}) => void) => {
    const listeners = mocks.listeners.get(event) ?? [];
    listeners.push(callback);
    mocks.listeners.set(event, listeners);
    return vi.fn(() => {
      const current = mocks.listeners.get(event) ?? [];
      mocks.listeners.set(event, current.filter(listener => listener !== callback));
    });
  }),
}));

vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({close: mocks.close}),
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({
  ask: mocks.ask,
  open: mocks.open,
}));

vi.mock("@tauri-apps/plugin-os", () => ({platform: () => "linux"}));

vi.mock("../../api/commands", () => ({
  localCopyRepo: mocks.localCopyRepo,
  takePendingCloneWindowOptions: mocks.takePending,
}));

import { CloneWindow } from "./CloneWindow";

function emitWindowOptionsUpdate() {
  for (const listener of mocks.listeners.get("clone-window-options-updated") ?? []) {
    listener({payload: undefined});
  }
}

describe("CloneWindow Local Copy startup", () => {
  beforeEach(() => {
    mocks.ask.mockClear();
    mocks.close.mockClear();
    mocks.emit.mockClear();
    mocks.invoke.mockClear();
    mocks.listeners.clear();
    mocks.localCopyEnabled = true;
    mocks.localCopyRepo.mockClear();
    mocks.open.mockClear();
    mocks.storage.clear();
    mocks.takePending.mockReset();
    mocks.takePending.mockResolvedValue(null);
    vi.stubGlobal("localStorage", {
      clear: vi.fn(() => mocks.storage.clear()),
      getItem: vi.fn((key: string) => mocks.storage.get(key) ?? null),
      removeItem: vi.fn((key: string) => mocks.storage.delete(key)),
      setItem: vi.fn((key: string, value: string) => mocks.storage.set(key, value)),
    });
  });

  it("uses the requested parent for a suggested destination and permits manual edits", async () => {
    mocks.takePending.mockResolvedValueOnce({
      operationMode: "clone",
      options: {parentDirectory: "/projects with spaces"},
    });
    render(<CloneWindow />);

    const destination = await screen.findByDisplayValue("/projects with spaces");
    const url = screen.getByPlaceholderText("https://example.com/user/repo.git or git@example.com:user/repo.git");
    fireEvent.change(url, {target: {value: "https://example.test/team/example.git"}});
    await waitFor(() => expect(destination).toHaveValue("/projects with spaces/example"));
    fireEvent.change(destination, {target: {value: "/another/location"}});
    fireEvent.change(url, {target: {value: "https://example.test/team/other.git"}});
    expect(destination).toHaveValue("/another/location");
    expect(mocks.invoke).not.toHaveBeenCalledWith("clone_repo", expect.anything());
  });

  it("replaces an existing clone window's parent and clears the previous URL", async () => {
    render(<CloneWindow />);
    await screen.findByDisplayValue("/default");
    await waitFor(() => expect(mocks.listeners.get("clone-window-options-updated")?.length).toBe(1));
    const url = screen.getByPlaceholderText("https://example.com/user/repo.git or git@example.com:user/repo.git");
    fireEvent.change(url, {target: {value: "https://example.test/old.git"}});
    mocks.takePending.mockResolvedValueOnce({
      operationMode: "clone",
      options: {parentDirectory: "/new/parent"},
    });
    await act(async () => { emitWindowOptionsUpdate(); });
    expect(url).toHaveValue("");
    expect(screen.getByDisplayValue("/new/parent")).toBeInTheDocument();
    fireEvent.change(url, {target: {value: "https://example.test/new.git"}});
    expect(await screen.findByDisplayValue("/new/parent/new")).toBeInTheDocument();
    expect(mocks.invoke).not.toHaveBeenCalledWith("clone_repo", expect.anything());
  });

  it("derives a destination from a supplied URL at a filesystem root", async () => {
    mocks.takePending.mockResolvedValueOnce({
      operationMode: "clone",
      options: {parentDirectory: "/", repoUrl: "https://example.test/example.git"},
    });
    render(<CloneWindow />);
    expect(await screen.findByDisplayValue("/example")).toBeInTheDocument();
    expect(mocks.invoke).not.toHaveBeenCalledWith("clone_repo", expect.anything());
  });

  it("applies pending Local Copy options without starting", async () => {
    mocks.takePending.mockResolvedValue({
      operationMode: "copy",
      options: {
        source: "/source",
        destination: "/destination",
        copyMode: "completeRepository",
        destinationMode: "dropOnTop",
      },
    });

    render(<CloneWindow />);

    expect(await screen.findByDisplayValue("/source")).toBeInTheDocument();
    expect(screen.getByDisplayValue("/destination")).toBeInTheDocument();
    expect(screen.getByRole("button", {name: "Complete repository"}))
      .toHaveClass("clone-window__option--active");
    expect(screen.queryByPlaceholderText("https://example.com/user/repo.git or git@example.com:user/repo.git"))
      .not.toBeInTheDocument();
    expect(mocks.localCopyRepo).not.toHaveBeenCalled();
  });

  it("hides Local Copy when the experiment is disabled", async () => {
    mocks.localCopyEnabled = false;

    render(<CloneWindow />);

    expect(await screen.findByDisplayValue("/default")).toBeInTheDocument();
    expect(screen.queryByRole("tablist", {name: "Operation"})).not.toBeInTheDocument();
    expect(screen.queryByRole("button", {name: "Local Copy"})).not.toBeInTheDocument();
  });

  it("returns to Clone when Local Copy is disabled while idle", async () => {
    render(<CloneWindow />);
    fireEvent.click(await screen.findByRole("button", {name: "Local Copy"}));
    expect(screen.getByPlaceholderText("Repository URL, SSH path, or local folder")).toBeInTheDocument();

    mocks.localCopyEnabled = false;
    await act(async () => {
      for (const listener of mocks.listeners.get("settings-updated") ?? []) {
        listener({payload: {
          themeMode: "Dark",
          uiTextScale: 1,
          defaultCloneDir: "/default",
          enableLocalCopy: false,
        }});
      }
    });

    await waitFor(() => {
      expect(screen.queryByRole("button", {name: "Local Copy"})).not.toBeInTheDocument();
      expect(screen.getByPlaceholderText("https://example.com/user/repo.git or git@example.com:user/repo.git")).toBeInTheDocument();
    });
  });

  it("starts a Local Copy received from another instance", async () => {
    const view = render(<CloneWindow />);
    await waitFor(() => {
      expect(mocks.listeners.get("clone-window-options-updated")?.length).toBe(1);
    });

    mocks.takePending.mockResolvedValueOnce({
      operationMode: "copy",
      options: {
        source: "https://example.test/repo.git",
        destination: "/destination",
        copyMode: "filesOnly",
        destinationMode: "dropOnTop",
        startCopy: true,
      },
    });
    await act(async () => {
      emitWindowOptionsUpdate();
    });

    await waitFor(() => {
      expect(mocks.localCopyRepo).toHaveBeenCalledWith({
        source: "https://example.test/repo.git",
        destination: "/destination",
        copyMode: "filesOnly",
        destinationMode: "dropOnTop",
      }, expect.anything());
    });

    view.unmount();
    render(<CloneWindow />);
    await waitFor(() => expect(mocks.takePending).toHaveBeenCalledTimes(3));
    expect(mocks.localCopyRepo).toHaveBeenCalledOnce();
  });

  it("confirms before an automatic delete-existing copy", async () => {
    mocks.takePending.mockResolvedValue({
      operationMode: "copy",
      options: {
        source: "/source",
        destination: "/destination",
        copyMode: "filesOnly",
        destinationMode: "deleteExisting",
        startCopy: true,
      },
    });

    render(<CloneWindow />);

    await waitFor(() => expect(mocks.ask).toHaveBeenCalledOnce());
    expect(mocks.localCopyRepo).toHaveBeenCalledWith({
      source: "/source",
      destination: "/destination",
      copyMode: "filesOnly",
      destinationMode: "deleteExisting",
    }, expect.anything());
  });

  it("localises structured failures and keeps diagnostics out of the status", async () => {
    mocks.localCopyRepo.mockRejectedValueOnce({
      code: "unsupportedFileType",
      path: "/source/events.fifo",
      detail: "unsupported mode 010000",
    });
    render(<CloneWindow />);
    fireEvent.click(await screen.findByRole("button", {name: "Local Copy"}));
    fireEvent.change(screen.getByPlaceholderText("Repository URL, SSH path, or local folder"), {
      target: {value: "/source"},
    });
    fireEvent.click(screen.getByRole("button", {name: "Copy"}));

    expect(await screen.findByText(/socket, device, FIFO/)).toBeInTheDocument();
    expect(screen.queryByText(/unsupported mode/)).not.toBeInTheDocument();
  });

  it.each([
    ["backupCleanupFailed", /recovery data could not be removed/],
    ["backupKept", /replaced files were kept in \/destination-backup/],
  ])("shows the %s warning without closing the window", async (code, text) => {
    mocks.localCopyRepo.mockResolvedValueOnce({
      destinationPath: "/destination",
      backend: "git-cli",
      warning: {
        code,
        path: "/destination-backup",
        detail: "permission denied",
      },
    });
    render(<CloneWindow />);
    fireEvent.click(await screen.findByRole("button", {name: "Local Copy"}));
    fireEvent.change(screen.getByPlaceholderText("Repository URL, SSH path, or local folder"), {
      target: {value: "/source"},
    });
    fireEvent.click(screen.getByRole("button", {name: "Copy"}));

    expect(await screen.findByText(text)).toBeInTheDocument();
    expect(mocks.close).not.toHaveBeenCalled();
  });
});

describe("CloneWindow branch field", () => {
  beforeEach(() => {
    mocks.ask.mockClear();
    mocks.close.mockClear();
    mocks.emit.mockClear();
    mocks.invoke.mockClear();
    mocks.listeners.clear();
    mocks.localCopyEnabled = false;
    mocks.localCopyRepo.mockClear();
    mocks.open.mockClear();
    mocks.storage.clear();
    mocks.takePending.mockReset();
    mocks.takePending.mockResolvedValue(null);
    vi.stubGlobal("localStorage", {
      clear: vi.fn(() => mocks.storage.clear()),
      getItem: vi.fn((key: string) => mocks.storage.get(key) ?? null),
      removeItem: vi.fn((key: string) => mocks.storage.delete(key)),
      setItem: vi.fn((key: string, value: string) => mocks.storage.set(key, value)),
    });
  });

  it("shows the branch field with the clone hint in Clone mode", async () => {
    render(<CloneWindow />);

    const branchInput = await screen.findByLabelText("Branch");
    expect(branchInput).toBeInTheDocument();
    expect(branchInput).toHaveAttribute("placeholder", "Default branch");
    expect(screen.getByText(/Leave blank to use the repository's default branch/))
      .toBeInTheDocument();
  });

  it("omits the branch from the clone request when the field is blank", async () => {
    render(<CloneWindow />);

    fireEvent.change(await screen.findByPlaceholderText("https://example.com/user/repo.git or git@example.com:user/repo.git"), {
      target: {value: "https://example.test/repo.git"},
    });
    fireEvent.click(screen.getByRole("button", {name: "Clone"}));

    await waitFor(() => {
      expect(mocks.invoke).toHaveBeenCalledWith("clone_repo", {
        request: {
          repoUrl: "https://example.test/repo.git",
          destination: "/default/repo",
          branch: undefined,
        },
        onProgress: expect.anything(),
      });
    });
  });

  it("sends the trimmed branch with the clone request", async () => {
    render(<CloneWindow />);

    fireEvent.change(await screen.findByPlaceholderText("https://example.com/user/repo.git or git@example.com:user/repo.git"), {
      target: {value: "https://example.test/repo.git"},
    });
    fireEvent.change(screen.getByLabelText("Branch"), {
      target: {value: "  feature/name  "},
    });
    fireEvent.click(screen.getByRole("button", {name: "Clone"}));

    await waitFor(() => {
      expect(mocks.invoke).toHaveBeenCalledWith("clone_repo", {
        request: {
          repoUrl: "https://example.test/repo.git",
          destination: "/default/repo",
          branch: "feature/name",
        },
        onProgress: expect.anything(),
      });
    });
  });

  it("explains that the destination changed while cloning", async () => {
    const previous = mocks.invoke.getMockImplementation()!;
    mocks.invoke.mockImplementation((command: string) => command === "clone_repo"
      ? Promise.reject<never>("GITMUN_CLONE_DESTINATION")
      : previous(command));
    render(<CloneWindow />);
    fireEvent.change(await screen.findByPlaceholderText("https://example.com/user/repo.git or git@example.com:user/repo.git"), {
      target: {value: "https://example.test/repo.git"},
    });
    fireEvent.click(screen.getByRole("button", {name: "Clone"}));
    expect(await screen.findByText(/Its contents were left unchanged/)).toBeInTheDocument();
  });

  it("shows where an unfinished clone was kept", async () => {
    const kept = "C:/cancelled & old/.gitmun-clone-a1/repository";
    const previous = mocks.invoke.getMockImplementation()!;
    mocks.invoke.mockImplementation((command: string) => command === "clone_repo"
      ? Promise.reject<never>(`GITMUN_CLONE_KEPT:${kept}`)
      : previous(command));
    render(<CloneWindow />);
    fireEvent.change(await screen.findByPlaceholderText("https://example.com/user/repo.git or git@example.com:user/repo.git"), {
      target: {value: "https://example.test/repo.git"},
    });
    fireEvent.click(screen.getByRole("button", {name: "Clone"}));
    expect(await screen.findByText(text => text.includes(`kept in ${kept},`))).toBeInTheDocument();
  });

  it("disables Clone and shows the branch error for an invalid branch name", async () => {
    render(<CloneWindow />);

    fireEvent.change(await screen.findByPlaceholderText("https://example.com/user/repo.git or git@example.com:user/repo.git"), {
      target: {value: "https://example.test/repo.git"},
    });
    fireEvent.change(screen.getByLabelText("Branch"), {
      target: {value: "HEAD"},
    });

    expect(await screen.findByText("Branch name cannot be HEAD")).toBeInTheDocument();
    expect(screen.getByRole("button", {name: "Clone"})).toBeDisabled();
    expect(mocks.invoke).not.toHaveBeenCalledWith("clone_repo", expect.anything());
  });

  it("sends the branch with a Local Copy request", async () => {
    mocks.localCopyEnabled = true;

    render(<CloneWindow />);
    fireEvent.click(await screen.findByRole("button", {name: "Local Copy"}));
    fireEvent.change(screen.getByPlaceholderText("Repository URL, SSH path, or local folder"), {
      target: {value: "/source"},
    });
    fireEvent.change(screen.getByLabelText("Branch"), {
      target: {value: "release/1.0"},
    });
    fireEvent.click(screen.getByRole("button", {name: "Copy"}));

    await waitFor(() => {
      expect(mocks.localCopyRepo).toHaveBeenCalledWith({
        source: "/source",
        destination: "/default",
        copyMode: "filesOnly",
        destinationMode: "dropOnTop",
        branch: "release/1.0",
      }, expect.anything());
    });
  });

  it("shows the files-only hint in Local Copy mode and the clone hint for a complete repository", async () => {
    mocks.localCopyEnabled = true;

    render(<CloneWindow />);
    fireEvent.click(await screen.findByRole("button", {name: "Local Copy"}));

    expect(screen.getByText(/Enter a branch to copy that branch's checkout/)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", {name: "Complete repository"}));

    expect(screen.getByText(/Leave blank to use the repository's default branch/)).toBeInTheDocument();
    expect(screen.queryByText(/Enter a branch to copy that branch's checkout/)).not.toBeInTheDocument();
  });

  it("keeps the entered branch when switching between modes", async () => {
    mocks.localCopyEnabled = true;

    render(<CloneWindow />);
    fireEvent.change(await screen.findByLabelText("Branch"), {
      target: {value: "feature/name"},
    });
    fireEvent.click(screen.getByRole("button", {name: "Local Copy"}));
    fireEvent.click(screen.getByRole("button", {name: "Clone"}));

    expect(screen.getByLabelText("Branch")).toHaveValue("feature/name");
  });

  it("applies a branch received in pending clone options", async () => {
    mocks.takePending.mockResolvedValue({
      operationMode: "clone",
      options: {
        repoUrl: "https://example.test/repo.git",
        destination: "/destination",
        branch: "release/1.0",
      },
    });

    render(<CloneWindow />);

    expect(await screen.findByDisplayValue("release/1.0")).toBeInTheDocument();
    expect(mocks.invoke).not.toHaveBeenCalledWith("clone_repo", expect.anything());
  });

  it("includes a startup branch in an automatic clone request", async () => {
    mocks.takePending.mockResolvedValue({
      operationMode: "clone",
      options: {
        repoUrl: "https://example.test/repo.git",
        destination: "/destination",
        branch: "  release/1.0  ",
        startClone: true,
      },
    });

    render(<CloneWindow />);

    await waitFor(() => {
      expect(mocks.invoke).toHaveBeenCalledWith("clone_repo", {
        request: {
          repoUrl: "https://example.test/repo.git",
          destination: "/destination",
          branch: "release/1.0",
        },
        onProgress: expect.anything(),
      });
    });
  });
});
