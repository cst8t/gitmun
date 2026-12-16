import React, {useEffect} from "react";
import {useTranslation} from "react-i18next";

export function QuickPullDialog({onChoose, onCancel}: {onChoose: (quickPull: boolean) => void; onCancel: () => void}) {
  const {t} = useTranslation("projectView");
  useEffect(() => {
    const handleKey = (event: KeyboardEvent) => { if (event.key === "Escape") onCancel(); };
    window.addEventListener("keydown", handleKey);
    return () => window.removeEventListener("keydown", handleKey);
  }, [onCancel]);
  return <>
    <div className="dialog-backdrop" onClick={onCancel} />
    <div className="dialog" role="dialog" aria-modal="true" aria-labelledby="quick-pull-title">
      <div id="quick-pull-title" className="dialog__title">{t("quickPull.title")}</div>
      <p>{t("quickPull.intro")}</p>
      <p>{t("quickPull.description")}</p>
      <div className="dialog__actions">
        <button className="dialog__btn dialog__btn--cancel" onClick={onCancel}>{t("quickPull.cancel")}</button>
        <button className="dialog__btn dialog__btn--cancel" onClick={() => onChoose(false)}>{t("quickPull.normal")}</button>
        <button className="dialog__btn dialog__btn--confirm" onClick={() => onChoose(true)}>{t("quickPull.confirm")}</button>
      </div>
    </div>
  </>;
}

export function QuickPullRecoveryDialog({canRestore, interrupted, onChoose}: {canRestore: boolean; interrupted: boolean; onChoose: (restore: boolean) => void}) {
  const {t} = useTranslation("projectView");
  return <>
    <div className="dialog-backdrop" />
    <div className="dialog" role="dialog" aria-modal="true" aria-labelledby="quick-pull-recovery-title">
      <div id="quick-pull-recovery-title" className="dialog__title">{t("quickPull.recoveryTitle")}</div>
      <p>{t(interrupted ? "quickPull.interrupted" : "quickPull.recoveryDescription")}</p>
      <div className="dialog__actions">
        <button className="dialog__btn dialog__btn--cancel" onClick={() => onChoose(false)}>{t("quickPull.keepStashed")}</button>
        {canRestore && <button className="dialog__btn dialog__btn--confirm" onClick={() => onChoose(true)}>{t("quickPull.restore")}</button>}
      </div>
    </div>
  </>;
}
