import {describe, expect, it, vi} from "vitest";
import {invoke} from "@tauri-apps/api/core";
import {resolveThemeMode} from "../utils/theme";
import {openAttributionsWindow} from "../api/commands";
import about from "../../about.html?raw";
import clone from "../../clone.html?raw";
import settings from "../../settings.html?raw";
import resultLog from "../../result-log.html?raw";
import attributions from "../../scripts/generate-attributions.sh?raw";
import main from "../../index.html?raw";

vi.mock("@tauri-apps/api/core", () => ({invoke: vi.fn()}));

it("shows the static attributions page on the first request", async () => {
    await openAttributionsWindow();
    expect(invoke).toHaveBeenCalledWith("open_sub_window", expect.objectContaining({
        label: "attributions", showImmediately: true,
    }));
});

it("uses the native System theme even when the webview prefers dark", async () => {
    vi.stubGlobal("window", {matchMedia: () => ({matches: true})});
    try {
        vi.mocked(invoke).mockResolvedValueOnce("light");
        expect(await resolveThemeMode("System")).toBe("light");
    } finally {
        vi.unstubAllGlobals();
    }
});

it("keeps the injected light theme when the system hint fails", async () => {
    vi.stubGlobal("document", {documentElement: {dataset: {theme: "light"}}});
    try {
        vi.mocked(invoke).mockRejectedValueOnce(new Error());
        expect(await resolveThemeMode("System")).toBe("light");
    } finally {
        vi.unstubAllGlobals();
    }
});

describe.each(Object.entries({about, clone, settings, resultLog, attributions, main}))("%s theme", (_, html) => {
    const script = html.match(/<script>([\s\S]*?)<\/script>/)![1];
    const bootstrap = new Function("document", "localStorage", "window", script);

    it.each([
        ["System", "dark", false, "dark"],
        [null, "dark", false, "dark"],
        ["System", undefined, true, "dark"],
        ["Light", undefined, true, "light"],
        ["Dark", undefined, false, "dark"],
    ] as const)("resolves %s with injected %s and dark preference %s", (mode, theme, matches, expected) => {
        const dataset = {theme};
        bootstrap({documentElement: {dataset}}, {getItem: () => mode}, {matchMedia: () => ({matches})});
        expect(dataset.theme).toBe(expected);
    });

    it("preserves the injected theme when storage is unavailable", () => {
        const dataset = {theme: "dark"};
        bootstrap({documentElement: {dataset}}, {getItem() { throw new Error(); }}, {});
        expect(dataset.theme).toBe("dark");
    });
});
