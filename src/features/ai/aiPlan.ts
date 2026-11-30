import {message} from "@tauri-apps/plugin-dialog";
import type {TFunction} from "i18next";
import {acknowledgeChatGptPlan} from "./commands";
import type {AiConfigurationView, AiProvider} from "./types";

export type AiUsageDestination = {
    provider: AiProvider;
    url: string;
    failureKey: "errors.chatGptUsageOpenFailed";
};

export type AiPlanPresentation = {
    provider: AiProvider;
    accountId: string | null;
    activePlanLabel: string | null;
    usageDestination: AiUsageDestination;
    notice: {title: string; content: string; accountId: string} | null;
};

export function getAiUsageDestination(provider: AiProvider): AiUsageDestination | null {
    return provider === "ChatGpt" ? {
        provider,
        url: "https://chatgpt.com/settings/usage",
        failureKey: "errors.chatGptUsageOpenFailed",
    } : null;
}

export function getAiPlanPresentation(configuration: AiConfigurationView, t: TFunction<"ai">): AiPlanPresentation | null {
    const usageDestination = getAiUsageDestination(configuration.provider);
    if (!usageDestination) return null;
    const account = configuration.provider === "ChatGpt" ? configuration.chatGptAccount : null;
    const usingPlan = configuration.enabled && account?.signedIn && account.planEnabled;
    return {
        provider: configuration.provider,
        accountId: account?.id ?? null,
        activePlanLabel: usingPlan ? t("context.chatGptUsingPlan") : null,
        usageDestination,
        notice: usingPlan && !account.planNoticeAcknowledged ? {
            title: t("context.chatGptPlanTitle"),
            content: t("context.chatGptPlanNotice"),
            accountId: account.id,
        } : null,
    };
}

export async function confirmAiPlan(configuration: AiConfigurationView, t: TFunction<"ai">): Promise<boolean> {
    const presentation = getAiPlanPresentation(configuration, t);
    if (!presentation?.notice) return true;
    await message(presentation.notice.content, {title: presentation.notice.title, kind: "info", okLabel: t("actions.gotIt")});
    if (presentation.provider === "ChatGpt") await acknowledgeChatGptPlan(presentation.notice.accountId);
    return true;
}
