import React, {useEffect, useRef, useState} from "react";
import {createRoot} from "react-dom/client";
import {invoke} from "@tauri-apps/api/core";
import {getCurrentWindow} from "@tauri-apps/api/window";
import {ProjectView} from "../components/ProjectView";
import {Toast} from "../components/Toast";
import {useToast} from "../hooks/useToast";
import {usePlatform} from "../hooks/usePlatform";
import {getSettings} from "../api/commands";
import {applyThemeMode} from "../utils/theme";
import {applyUiTextScale} from "../utils/uiTextScale";
import "../styles/tokens.css";
import "../styles/animations.css";
import "../styles/global.css";
import "../styles/dialog.css";
import "../components/App.css";
import "../i18n";
import "./standalone.css";

function StandaloneChanges({repoPath}: {repoPath: string}) {
  const platform = usePlatform();
  const {toast, showToast, dismissToast} = useToast(true, 8000);
  const bodyRef = useRef<HTMLDivElement>(null);
  const [confirmRevert, setRevert] = useState(true);
  useEffect(() => {
    getSettings().then(settings => {
      setRevert(settings.confirmRevert);
      void applyThemeMode(settings.themeMode);
      applyUiTextScale(settings.uiTextScale);
    }).catch(error => showToast(String(error), "error"));
    void invoke("show_window", {label: getCurrentWindow().label});
  }, [showToast]);
  return <div className="app">
    <Toast {...toast} onDismiss={dismissToast} />
    <ProjectView
      standaloneChanges repoPath={repoPath} repoDisplayName={null}
      settingsRevision={0} lastFetchAttemptAt={null} platform={platform} showToast={showToast} appBodyRef={bodyRef}
      confirmRevert={confirmRevert} onSetConfirmRevert={setRevert} isNative winRadius={0}
    />
  </div>;
}

const root = document.getElementById("root");
const repoPath = new URLSearchParams(window.location.search).get("repo");
if (root && repoPath) createRoot(root).render(<StandaloneChanges repoPath={repoPath} />);
