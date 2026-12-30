// @vitest-environment jsdom
import {useLayoutEffect} from "react";
import {act, fireEvent, render, screen, waitFor} from "@testing-library/react";
import {beforeEach, describe, expect, it, vi} from "vitest";
import i18n from "../../i18n";
import {AiPlanStatus} from "./AiPlanStatus";
import {confirmAiPlan, getAiUsageDestination} from "./aiPlan";
import {AiManageUsageButton} from "./AiManageUsageButton";
import {isAiUsageLimitError} from "./errors";
import type {AiConfigurationView} from "./types";

const mocks = vi.hoisted(() => ({configuration: vi.fn(), acknowledge: vi.fn(), message: vi.fn(), openUrl: vi.fn(), listeners: new Map<string, () => void>(), remove: vi.fn()}));
vi.mock("./commands", () => ({getAiConfiguration: mocks.configuration, acknowledgeChatGptPlan: mocks.acknowledge}));
vi.mock("@tauri-apps/api/event", () => ({listen: vi.fn(async (event, listener) => {
    mocks.listeners.set(event, listener);
    return mocks.remove;
})}));
vi.mock("@tauri-apps/plugin-dialog", () => ({message: mocks.message}));
vi.mock("@tauri-apps/plugin-opener", () => ({openUrl: mocks.openUrl}));

const configuration = {enabled: true, provider: "ChatGpt", chatGptAccount: {id: "account", label: "Account one", email: null, signedIn: true, planEnabled: true, planNoticeAcknowledged: false}} as AiConfigurationView;

function deferred<Value>() {
    let resolve!: (value: Value) => void;
    let reject!: (error: unknown) => void;
    const promise = new Promise<Value>((resolvePromise, rejectPromise) => {
        resolve = resolvePromise;
        reject = rejectPromise;
    });
    return {promise, resolve, reject};
}

describe("AI plan feedback", () => {
    beforeEach(() => {
        vi.resetAllMocks();
        mocks.listeners.clear();
        mocks.configuration.mockResolvedValue(configuration);
        mocks.openUrl.mockResolvedValue(undefined);
    });

    it("shows the active billing path and opens ChatGPT usage settings", async () => {
        render(<AiPlanStatus/>);
        await screen.findByText("Using ChatGPT plan");
        fireEvent.click(screen.getByRole("button", {name: "Manage usage"}));
        expect(mocks.openUrl).toHaveBeenCalledWith("https://chatgpt.com/settings/usage");
    });

    it.each([
        ["signed-out account", {...configuration, chatGptAccount: {...configuration.chatGptAccount!, signedIn: false}}],
        ["disabled plan", {...configuration, chatGptAccount: {...configuration.chatGptAccount!, planEnabled: false}}],
        ["disabled extension", {...configuration, enabled: false}],
        ["missing account", {...configuration, chatGptAccount: null}],
        ["API-key provider", {...configuration, provider: "OpenAi" as const}],
    ])("does not claim plan usage for a %s", async (_description, inactiveConfiguration) => {
        mocks.configuration.mockResolvedValue(inactiveConfiguration);
        render(<AiPlanStatus/>);
        await waitFor(() => expect(mocks.configuration).toHaveBeenCalledOnce());
        expect(screen.queryByText("Using ChatGPT plan")).not.toBeInTheDocument();
        expect(screen.queryByRole("button", {name: "Manage usage"})).not.toBeInTheDocument();
    });

    it("discards stale configuration responses after a provider switch", async () => {
        const staleConfiguration = deferred<AiConfigurationView>();
        mocks.configuration.mockReturnValueOnce(staleConfiguration.promise);
        const view = render(<AiPlanStatus/>);
        await waitFor(() => expect(mocks.configuration).toHaveBeenCalledOnce());
        mocks.configuration.mockResolvedValue({...configuration, provider: "OpenAi"});
        await act(async () => { mocks.listeners.get("ai-configuration-updated")!(); });
        await act(async () => { staleConfiguration.resolve(configuration); });
        expect(screen.queryByText("Using ChatGPT plan")).not.toBeInTheDocument();
        expect(mocks.configuration).toHaveBeenCalledTimes(2);
        view.unmount();
        await waitFor(() => expect(mocks.remove).toHaveBeenCalledTimes(2));
    });

    it("keeps the current status while configuration refreshes and clears it after a failure", async () => {
        render(<AiPlanStatus/>);
        await screen.findByText("Using ChatGPT plan");
        const nextConfiguration = deferred<AiConfigurationView>();
        mocks.configuration.mockReturnValueOnce(nextConfiguration.promise);
        await act(async () => { mocks.listeners.get("instance-settings-updated")!(); });
        expect(screen.getByText("Using ChatGPT plan")).toBeInTheDocument();
        await act(async () => { nextConfiguration.reject(new Error("extension unavailable")); });
        expect(screen.queryByRole("button", {name: "Manage usage"})).not.toBeInTheDocument();
        await act(async () => { mocks.listeners.get("ai-configuration-updated")!(); });
        await screen.findByText("Using ChatGPT plan");
    });

    it("reports a browser launch failure and lets the user retry", async () => {
        mocks.openUrl.mockRejectedValueOnce(new Error("opener denied"));
        render(<AiPlanStatus/>);
        fireEvent.click(await screen.findByRole("button", {name: "Manage usage"}));
        expect(await screen.findByRole("alert")).toHaveTextContent("Could not open ChatGPT usage settings");
        fireEvent.click(screen.getByRole("button", {name: "Manage usage"}));
        await waitFor(() => expect(screen.queryByRole("alert")).not.toBeInTheDocument());
        expect(mocks.openUrl).toHaveBeenCalledTimes(2);
    });

    it("keeps a browser launch failure reported before mount effects run", () => {
        mocks.openUrl.mockImplementationOnce(() => { throw new Error("opener denied"); });
        function ClickBeforeMountEffects() {
            useLayoutEffect(() => { screen.getByRole("button", {name: "Manage usage"}).click(); }, []);
            return <AiManageUsageButton destination={getAiUsageDestination("ChatGpt")}/>;
        }
        render(<ClickBeforeMountEffects/>);
        expect(mocks.openUrl).toHaveBeenCalledOnce();
        expect(screen.getByRole("alert")).toHaveTextContent("Could not open ChatGPT usage settings");
    });

    it("acknowledges the first-use notice and skips it on subsequent sign-ins", async () => {
        const translate = i18n.getFixedT(null, "ai");
        await confirmAiPlan(configuration, translate);
        expect(mocks.message).toHaveBeenCalledOnce();
        expect(mocks.acknowledge).toHaveBeenCalledWith("account");
        await confirmAiPlan({...configuration, chatGptAccount: {...configuration.chatGptAccount!, planNoticeAcknowledged: true}}, translate);
        await confirmAiPlan({...configuration, chatGptAccount: {...configuration.chatGptAccount!, planEnabled: false}}, translate);
        expect(mocks.message).toHaveBeenCalledOnce();
    });

    it("keeps notice acknowledgement tied to the account that opened it", async () => {
        const notice = deferred<void>();
        mocks.message.mockReturnValueOnce(notice.promise);
        const translate = i18n.getFixedT(null, "ai");
        const confirmation = confirmAiPlan(configuration, translate);
        expect(mocks.acknowledge).not.toHaveBeenCalled();
        await confirmAiPlan({...configuration, provider: "OpenAi"}, translate);
        expect(mocks.message).toHaveBeenCalledOnce();
        notice.resolve();
        await confirmation;
        expect(mocks.acknowledge).toHaveBeenCalledWith("account");
        await confirmAiPlan({...configuration, chatGptAccount: {...configuration.chatGptAccount!, id: "other-account"}}, translate);
        expect(mocks.acknowledge).toHaveBeenLastCalledWith("other-account");
    });

    it("propagates acknowledgement failure before generation can proceed", async () => {
        mocks.acknowledge.mockRejectedValueOnce(new Error("storage unavailable"));
        await expect(confirmAiPlan(configuration, i18n.getFixedT(null, "ai"))).rejects.toThrow("storage unavailable");
    });

    it("clears a pending browser error when the account changes", async () => {
        const launch = deferred<void>();
        mocks.openUrl.mockReturnValueOnce(launch.promise);
        const destination = getAiUsageDestination("ChatGpt");
        const view = render(<AiManageUsageButton destination={destination} accountId="first"/>);
        fireEvent.click(screen.getByRole("button", {name: "Manage usage"}));
        view.rerender(<AiManageUsageButton destination={destination} accountId="second"/>);
        await act(async () => { launch.reject(new Error("opener denied")); });
        expect(screen.queryByRole("alert")).not.toBeInTheDocument();
        mocks.openUrl.mockRejectedValueOnce(new Error("opener denied"));
        fireEvent.click(screen.getByRole("button", {name: "Manage usage"}));
        await screen.findByRole("alert");
        view.rerender(<AiManageUsageButton destination={destination} accountId="third"/>);
        expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    });

    it("ignores a pending browser failure after switching to an unsupported provider", async () => {
        const launch = deferred<void>();
        mocks.openUrl.mockReturnValueOnce(launch.promise);
        const view = render(<AiManageUsageButton destination={getAiUsageDestination("ChatGpt")}/>);
        fireEvent.click(screen.getByRole("button", {name: "Manage usage"}));
        view.rerender(<AiManageUsageButton destination={getAiUsageDestination("OpenAi")}/>);
        await act(async () => { launch.reject(new Error("opener denied")); });
        view.rerender(<AiManageUsageButton destination={getAiUsageDestination("ChatGpt")}/>);
        expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    });

    it("recognises usage limits without treating unrelated errors as limits", () => {
        expect(isAiUsageLimitError({code: "chatGptUsageLimit"})).toBe(true);
        for (const error of [null, undefined, "chatGptUsageLimit", {code: "chatGptUnavailable"}, {code: "contextTooLarge"}]) {
            expect(isAiUsageLimitError(error)).toBe(false);
        }
    });
});
