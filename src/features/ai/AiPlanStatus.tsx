import {useEffect, useState} from "react";
import {listen} from "@tauri-apps/api/event";
import {useTranslation} from "react-i18next";
import {getAiConfiguration} from "./commands";
import {getAiPlanPresentation} from "./aiPlan";
import {AiManageUsageButton} from "./AiManageUsageButton";
import type {AiConfigurationView} from "./types";
import "./ai.css";

export function AiPlanStatus({className = ""}: {className?: string}) {
    const {t} = useTranslation("ai");
    const [configuration, setConfiguration] = useState<AiConfigurationView | null>(null);
    useEffect(() => {
        let active = true;
        let revision = 0;
        const refresh = () => {
            const request = ++revision;
            setConfiguration(null);
            void Promise.resolve().then(() => getAiConfiguration()).then(configuration => {
                if (active && request === revision) setConfiguration(configuration);
            }).catch(() => { if (active && request === revision) setConfiguration(null); });
        };
        refresh();
        const subscriptions = ["ai-configuration-updated", "instance-settings-updated"].map(event => listen(event, refresh).catch(() => () => {}));
        return () => {
            active = false;
            for (const subscription of subscriptions) void subscription.then(remove => remove()).catch(() => {});
        };
    }, []);
    const presentation = configuration ? getAiPlanPresentation(configuration, t) : null;
    if (!presentation?.activePlanLabel) return null;
    return <div className={`ai-plan-status ${className}`}>
        <span>{presentation.activePlanLabel}</span>
        <AiManageUsageButton destination={presentation.usageDestination} accountId={presentation.accountId}/>
    </div>;
}
