import {useEffect, useRef, useState} from "react";
import {openUrl} from "@tauri-apps/plugin-opener";
import {useTranslation} from "react-i18next";
import type {AiUsageDestination} from "./aiPlan";
import "./ai.css";

type AiManageUsageButtonProps = {
    destination: AiUsageDestination | null;
    accountId?: string | null;
    className?: string;
};

export function AiManageUsageButton({destination, accountId, className}: AiManageUsageButtonProps) {
    const {t} = useTranslation("ai");
    const [usageOpenFailed, setUsageOpenFailed] = useState(false);
    const revision = useRef(0);
    useEffect(() => {
        setUsageOpenFailed(false);
        return () => { revision.current += 1; };
    }, [destination?.provider, destination?.url, accountId]);
    if (!destination) return null;
    const manageUsage = async () => {
        const request = ++revision.current;
        setUsageOpenFailed(false);
        try {
            await openUrl(destination.url);
        } catch {
            if (request === revision.current) setUsageOpenFailed(true);
        }
    };
    return <>
        <button type="button" className={className} onClick={() => void manageUsage()}>{t("actions.manageUsage")}</button>
        {usageOpenFailed && <span className="ai-manage-usage__error" role="alert">{t(destination.failureKey, {url: destination.url})}</span>}
    </>;
}
