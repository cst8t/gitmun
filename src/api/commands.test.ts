import {expect, test, vi} from "vitest";
import {invoke} from "@tauri-apps/api/core";
import {stageFiles} from "./commands";
import shell from "../i18n/locales/en/shell.json";

vi.mock("@tauri-apps/api/core", () => ({invoke: vi.fn(), Channel: vi.fn()}));

test.each(["shell.repositoryBusy", "Invalid input: shell.repositoryBusy"])(
    "localises %s for shared staging actions",
    async error => {
        vi.mocked(invoke).mockRejectedValueOnce(error);
        await expect(stageFiles("/repo", ["notes.txt"])).rejects.toBe(shell.repositoryBusy);
    },
);

test("preserves unrelated Git diagnostics", async () => {
    const error = "fatal: unable to write index";
    vi.mocked(invoke).mockRejectedValueOnce(error);
    await expect(stageFiles("/repo", ["notes.txt"])).rejects.toBe(error);
});
