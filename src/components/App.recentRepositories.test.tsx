// @vitest-environment jsdom
import React from "react";
import {ask} from "@tauri-apps/plugin-dialog";
import {listen} from "@tauri-apps/api/event";
import {act, fireEvent, render, screen, waitFor} from "@testing-library/react";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {RECENT_REPOSITORIES_STORAGE_KEY} from "../utils/recentRepositories";

const mocks = vi.hoisted(() => ({
    sync: vi.fn(),
    validate: vi.fn(async () => {}),
    startup: vi.fn(async () => null as import("../types").ShellStartupAction | null),
    appendResultLog: vi.fn(),
}));

vi.mock("react-i18next", () => ({useTranslation: () => ({t: (key: string) => key})}));
vi.mock("@tauri-apps/api/core", () => ({invoke: vi.fn(async () => {})}));
vi.mock("@tauri-apps/api/event", () => ({listen: vi.fn(async () => () => {})}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ask: vi.fn(), open: vi.fn()}));
vi.mock("@tauri-apps/plugin-os", () => ({platform: () => "linux"}));
vi.mock("../hooks/usePlatform", () => ({usePlatform: () => "linux"}));
vi.mock("../hooks/useToast", () => ({
    useToast: () => ({toast: {}, showToast: vi.fn(), dismissToast: vi.fn(), setPersistentErrorToasts: vi.fn(), setErrorToastClearDelayMs: vi.fn()}),
}));
vi.mock("../hooks/useUpdateFlow", () => ({
    useUpdateFlow: () => ({
        dialog: null, checkForUpdatesOnLaunch: vi.fn(), showUpdatePrompt: vi.fn(),
        installUpdate: vi.fn(), closeDialog: vi.fn(), remindLater: vi.fn(), setDontShowAgain: vi.fn(),
    }),
}));
vi.mock("../utils/resultLog", () => ({appendResultLog: mocks.appendResultLog, setResultLogRepoPath: vi.fn()}));
vi.mock("../utils/theme", () => ({applyThemeMode: vi.fn(async () => {})}));
vi.mock("../utils/uiTextScale", () => ({applyUiTextScale: vi.fn()}));
vi.mock("./Toast", () => ({Toast: () => null}));
vi.mock("./update/UpdateDialog", () => ({UpdateDialog: () => null}));
vi.mock("./ProjectView", () => ({
    ProjectView: ({repoPath, onWorktreeSelect, recentRepos, onRepoSelect, onRemoveRecentRepo, shellAction, onShellActionComplete}: {
        repoPath: string;
        onWorktreeSelect: (path: string) => void;
        shellAction?: import("../types").ShellStartupAction;
        onShellActionComplete: () => void;
        recentRepos: string[];
        onRepoSelect: (path: string) => void;
        onRemoveRecentRepo: (path: string) => void;
    }) => <div>
        <div data-testid="path">{repoPath}</div>
        <button onClick={() => onWorktreeSelect("/linked")}>Switch worktree</button>
        <div data-testid="shell-action">{shellAction?.action ?? "none"}</div>
        <button onClick={onShellActionComplete}>Complete shell action</button>
        <div data-testid="recent">{recentRepos.join(",")}</div>
        <button onClick={() => onRepoSelect("/new")}>Open</button>
        <button onClick={() => onRemoveRecentRepo("/old")}>Remove</button>
    </div>,
}));
vi.mock("../api/commands", () => ({
    syncRecentRepositories: mocks.sync,
    validateRepoPath: mocks.validate,
    getRepoDisplayName: vi.fn(async () => null),
    getStartupAction: mocks.startup,
    getSettings: vi.fn(async () => ({themeMode: "System", uiTextScale: 1, leftPaneWidth: 300, rightPaneWidth: 420})),
    setMainWindowTitle: vi.fn(async () => {}),
}));

import {App} from "./App";

function setHistory(paths: string[]) {
    localStorage.setItem(RECENT_REPOSITORIES_STORAGE_KEY, JSON.stringify(paths));
}

describe("recent repositories across windows", () => {
    beforeEach(() => {
        localStorage.clear();
        mocks.sync.mockReset().mockResolvedValue([]);
        mocks.validate.mockClear();
        mocks.startup.mockReset().mockResolvedValue(null);
        mocks.appendResultLog.mockClear();
    });

    afterEach(() => {
        vi.restoreAllMocks();
    });

    it("switches worktrees in place and keeps Ask for ordinary repository navigation", async () => {
        render(<App/>);
        fireEvent.click(screen.getByText("Open"));
        await waitFor(() => expect(screen.getByTestId("path").textContent).toBe("/new"));
        vi.mocked(ask).mockClear();
        fireEvent.click(screen.getByText("Switch worktree"));
        await waitFor(() => expect(screen.getByTestId("path").textContent).toBe("/linked"));
        expect(ask).not.toHaveBeenCalled();
        fireEvent.click(screen.getByText("Open"));
        await waitFor(() => expect(ask).toHaveBeenCalledOnce());
    });

    it("does not overwrite history changed while a window starts", async () => {
        setHistory(["/old"]);
        const getItem = Storage.prototype.getItem;
        let firstRead = true;
        vi.spyOn(Storage.prototype, "getItem").mockImplementation(function (this: Storage, key) {
            const value = getItem.call(this, key);
            if (key === RECENT_REPOSITORIES_STORAGE_KEY && firstRead) {
                firstRead = false;
                setHistory(["/other", "/old"]);
            }
            return value;
        });
        render(<App/>);
        await waitFor(() => expect(screen.getByTestId("recent").textContent).toBe("/other,/old"));
        expect(JSON.parse(localStorage.getItem(RECENT_REPOSITORIES_STORAGE_KEY)!))
            .toEqual(["/other", "/old"]);
    });

    it("ignores standalone actions forwarded to the project window", async () => {
        mocks.startup.mockResolvedValueOnce({action: "log", path: "/repo"});
        render(<App/>);
        await waitFor(() => expect(screen.getByTestId("shell-action").textContent).toBe("log"));
        const listener = vi.mocked(listen).mock.calls.slice().reverse().find(([name]) => name === "instance-shell-action")![1];
        act(() => {
            listener({event: "instance-shell-action", id: 1, payload: {action: "commit", path: "/repo"}});
            listener({event: "instance-shell-action", id: 2, payload: {action: "push", path: "/repo"}});
        });
        fireEvent.click(screen.getByText("Complete shell action"));
        expect(screen.getByTestId("shell-action").textContent).toBe("none");
    });

    it("routes the log shell action to the repository view", async () => {
        const action = "log";
        mocks.startup.mockResolvedValueOnce({action, path: "/repo"});
        render(<App/>);
        await waitFor(() => expect(screen.getByTestId("shell-action").textContent).toBe(action));
        fireEvent.click(screen.getByText("Complete shell action"));
        expect(screen.getByTestId("shell-action").textContent).toBe("none");
        expect(JSON.parse(localStorage.getItem(RECENT_REPOSITORIES_STORAGE_KEY)!)).toContain("/repo");
    });

    it("opens and records the resolved repository root for a shell action", async () => {
        mocks.startup.mockResolvedValueOnce({action: "openRepo", path: "/repo/src"});
        mocks.validate.mockResolvedValueOnce({repoPath: "/repo", backendUsed: "git-cli"} as never);
        render(<App/>);
        await waitFor(() => expect(mocks.appendResultLog).toHaveBeenCalledWith(
            "info", "log.openedRepositoryFromShell", "git-cli", "/repo",
        ));
        expect(JSON.parse(localStorage.getItem(RECENT_REPOSITORIES_STORAGE_KEY)!)).toEqual(["/repo"]);
    });

    it("adds and removes paths using the latest stored history", async () => {
        setHistory(["/old"]);
        render(<App/>);
        await waitFor(() => expect(mocks.sync).toHaveBeenCalled());

        setHistory(["/other", "/old"]);
        fireEvent.click(screen.getByText("Open"));
        await waitFor(() => expect(JSON.parse(localStorage.getItem(RECENT_REPOSITORIES_STORAGE_KEY)!))
            .toEqual(["/new", "/other", "/old"]));

        setHistory(["/newer", "/new", "/other", "/old"]);
        fireEvent.click(screen.getByText("Remove"));
        expect(JSON.parse(localStorage.getItem(RECENT_REPOSITORIES_STORAGE_KEY)!))
            .toEqual(["/newer", "/new", "/other"]);
    });

    it("refreshes the displayed history when another window changes it", async () => {
        setHistory(["/old"]);
        render(<App/>);
        await waitFor(() => expect(mocks.sync).toHaveBeenCalled());
        setHistory(["/other", "/old"]);
        act(() => window.dispatchEvent(new StorageEvent("storage", {
            key: RECENT_REPOSITORIES_STORAGE_KEY,
            storageArea: localStorage,
        })));
        expect(screen.getByTestId("recent").textContent).toBe("/other,/old");
    });

    it("keeps newer entries when the system reports a removed path", async () => {
        let finishSync: ((paths: string[]) => void) | undefined;
        mocks.sync.mockImplementationOnce(() => new Promise<string[]>(resolve => { finishSync = resolve; }));
        setHistory(["/old"]);
        render(<App/>);
        await waitFor(() => expect(finishSync).toBeDefined());
        setHistory(["/other", "/old"]);
        await act(async () => { finishSync?.(["/old"]); });
        expect(JSON.parse(localStorage.getItem(RECENT_REPOSITORIES_STORAGE_KEY)!)).toEqual(["/other"]);
    });
});
