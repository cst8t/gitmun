import React, {useState, useCallback, useEffect, useRef} from "react";
import {useTranslation} from "react-i18next";
import {invoke} from "@tauri-apps/api/core";
import {listen} from "@tauri-apps/api/event";
import {ask, open} from "@tauri-apps/plugin-dialog";
import {platform as operatingSystem} from "@tauri-apps/plugin-os";
import {Toast} from "./Toast";
import {ProjectView} from "./ProjectView";
import {UpdateDialog} from "./update/UpdateDialog";
import {useToast} from "../hooks/useToast";
import {useUpdateFlow} from "../hooks/useUpdateFlow";
import {usePlatform} from "../hooks/usePlatform";
import * as api from "../api/commands";
import type {AppAvailableUpdate, RepoOpenBehaviour, RepoOpenLocationKind, Settings, ShellStartupAction} from "../types";
import {appendResultLog, setResultLogRepoPath} from "../utils/resultLog";
import {buildMainWindowTitle, repoNameFromPath} from "../utils/repoDisplayName";
import {applyThemeMode} from "../utils/theme";
import {applyUiTextScale} from "../utils/uiTextScale";
import {
    RECENT_REPOSITORIES_STORAGE_KEY,
    addRecentRepository,
    loadRecentRepositories,
    removeRecentRepository,
    saveRecentRepositories,
} from "../utils/recentRepositories";
import {
    DEFAULT_LEFT_PANEL_WIDTH,
    DEFAULT_RIGHT_PANEL_WIDTH,
    LEFT_PANEL_RATIO_KEY,
    LEFT_PANEL_TOGGLE_WIDTH,
    RIGHT_PANEL_RATIO_KEY,
    SPLITTER_WIDTH,
    clampPanelLayout,
    panelRatiosFromLayout,
    parsePanelRatio,
    resizePanelLayout,
    resolvePanelLayout,
    type PanelLayout,
    type PanelRatios,
} from "../utils/panelLayout";
import "./App.css";

const BACKEND_MODE_KEY = "gitmun.backendMode";
const SHOW_RESULT_LOG_KEY = "gitmun.showResultLog";
const THEME_MODE_KEY = "gitmun.themeMode";
const LEFT_PANE_COLLAPSED_KEY = "gitmun.leftPaneCollapsed";
const LINUX_RECENT_REPOSITORIES_MIGRATION_KEY = "gitmun.linuxRecentRepositoriesMigrated";
const DEFAULT_ERROR_TOAST_CLEAR_DELAY_MS = 8000;

function savePanelRatios(totalWidth: number, left: number, right: number): void {
    if (!Number.isFinite(totalWidth) || totalWidth <= 0) return;
    const ratios = panelRatiosFromLayout(totalWidth, {left, right});
    if (ratios.left != null) {
        localStorage.setItem(LEFT_PANEL_RATIO_KEY, ratios.left.toFixed(6));
    }
    if (ratios.right != null) {
        localStorage.setItem(RIGHT_PANEL_RATIO_KEY, ratios.right.toFixed(6));
    }
}

function isLikelyNotRepoError(error: unknown): boolean {
    return /not a git repository/i.test(String(error));
}

export function App() {
    const {t} = useTranslation("app");
    const platform = usePlatform();
    const [persistentErrorToasts, setPersistentErrorToasts] = useState(false);
    const [errorToastClearDelayMs, setErrorToastClearDelayMs] = useState(DEFAULT_ERROR_TOAST_CLEAR_DELAY_MS);
    const {toast, showToast, dismissToast} = useToast(persistentErrorToasts, errorToastClearDelayMs);
    const {
        dialog: updateDialog,
        checkForUpdatesOnLaunch,
        showUpdatePrompt,
        installUpdate,
        closeDialog: closeUpdateDialog,
        remindLater: remindAboutUpdateLater,
        setDontShowAgain: setSuppressUpdatePrompt,
    } = useUpdateFlow();

    const [handover] = useState(() => {
        const query = new URLSearchParams(window.location.search);
        const path = query.get("file");
        return {repo: query.get("changes"), file: path ? {path, staged: query.get("staged") === "true"} : undefined};
    });
    const [repoPath, setRepoPath] = useState<string | null>(null);
    const [shellReady, setShellReady] = useState(false);
    const [shellActions, setShellActions] = useState<ShellStartupAction[]>([]);
    const [repoDisplayName, setRepoDisplayName] = useState<{repoPath: string; name: string | null} | null>(null);
    const [ready, setReady] = useState(false);
    const [recentRepos, setRecentRepos] = useState<string[]>(() => loadRecentRepositories(localStorage));
    const recentSyncQueueRef = useRef<Promise<void>>(Promise.resolve());
    const initialRecentSyncStartedRef = useRef(false);
    const [recentRepoDisplayNames, setRecentRepoDisplayNames] = useState<Record<string, string>>({});
    const [identityOpen, setIdentityOpen] = useState(false);
    const [confirmRevert, setConfirmRevert] = useState(true);
    const [settingsRevision, setSettingsRevision] = useState(0);
    const [lastFetchAttemptAtByRepo, setLastFetchAttemptAtByRepo] = useState(
        () => new Map<string, number>(),
    );
    const recordFetchAttempt = useCallback((path: string) => {
        setLastFetchAttemptAtByRepo(previous => {
            const next = new Map(previous);
            next.set(path, Date.now());
            return next;
        });
    }, []);
    const activeRepoDisplayName = repoPath && repoDisplayName?.repoPath === repoPath
        ? repoDisplayName.name
        : null;

    const [leftPaneWidth, setLeftPaneWidth] = useState<number>(DEFAULT_LEFT_PANEL_WIDTH);
    const [rightPaneWidth, setRightPaneWidth] = useState<number>(DEFAULT_RIGHT_PANEL_WIDTH);
    const [leftPaneCollapsed, setLeftPaneCollapsed] = useState<boolean>(() => {
        return localStorage.getItem(LEFT_PANE_COLLAPSED_KEY) === "true";
    });
    const [draggingPane, setDraggingPane] = useState<"left" | "right" | null>(null);
    const appBodyRef = useRef<HTMLDivElement | null>(null);
    const panelLayoutRef = useRef<PanelLayout>({
        left: DEFAULT_LEFT_PANEL_WIDTH,
        right: DEFAULT_RIGHT_PANEL_WIDTH,
    });
    const panelRatioRef = useRef<PanelRatios>({
        left: parsePanelRatio(localStorage.getItem(LEFT_PANEL_RATIO_KEY)),
        right: parsePanelRatio(localStorage.getItem(RIGHT_PANEL_RATIO_KEY)),
    });

    const storeRecentRepositories = useCallback((paths: readonly string[]) => {
        const next = saveRecentRepositories(localStorage, paths);
        setRecentRepos(next);
        return next;
    }, []);

    const synchroniseRecentRepositories = useCallback((
        accessedPath: string | null = null,
        linuxSeedPaths: string[] = [],
    ): Promise<void> => {
        const synchronisation = recentSyncQueueRef.current
            .catch(() => undefined)
            .then(async () => {
                const removedPaths = await api.syncRecentRepositories({
                    paths: loadRecentRepositories(localStorage),
                    categoryLabel: t("recentRepositories.category"),
                    accessedPath,
                    linuxSeedPaths,
                });
                if (removedPaths.length === 0) return;

                const removedPathSet = new Set(removedPaths);
                const current = loadRecentRepositories(localStorage);
                const next = current.filter(path => !removedPathSet.has(path));
                if (next.length === current.length) return;
                storeRecentRepositories(next);
            });
        recentSyncQueueRef.current = synchronisation.catch(() => undefined);
        return synchronisation;
    }, [storeRecentRepositories, t]);

    const pushRecentRepo = useCallback((path: string) => {
        storeRecentRepositories(addRecentRepository(loadRecentRepositories(localStorage), path));
        void synchroniseRecentRepositories(path);
    }, [storeRecentRepositories, synchroniseRecentRepositories]);

    const removeRecentRepo = useCallback((path: string) => {
        storeRecentRepositories(removeRecentRepository(loadRecentRepositories(localStorage), path));
        void synchroniseRecentRepositories();
    }, [storeRecentRepositories, synchroniseRecentRepositories]);

    useEffect(() => {
        const appearance = window.matchMedia?.("(prefers-color-scheme: dark)");
        const refresh = () => void invoke("refresh_system_theme");
        appearance?.addEventListener("change", refresh);
        return () => appearance?.removeEventListener("change", refresh);
    }, []);

    useEffect(() => {
        const onStorage = (event: StorageEvent) => {
            if (event.storageArea !== localStorage || (event.key !== RECENT_REPOSITORIES_STORAGE_KEY && event.key !== null)) return;
            const current = loadRecentRepositories(localStorage);
            setRecentRepos(current);
        };
        window.addEventListener("storage", onStorage);
        return () => window.removeEventListener("storage", onStorage);
    }, []);

    useEffect(() => {
        if (initialRecentSyncStartedRef.current) return;
        initialRecentSyncStartedRef.current = true;
        const current = loadRecentRepositories(localStorage);
        setRecentRepos(current);

        const isLinux = (() => {
            try {
                return operatingSystem() === "linux";
            } catch {
                return false;
            }
        })();
        const shouldSeedLinuxHistory = isLinux
            && localStorage.getItem(LINUX_RECENT_REPOSITORIES_MIGRATION_KEY) !== "true";
        const linuxSeedPaths = shouldSeedLinuxHistory
            ? [...current].reverse()
            : [];

        synchroniseRecentRepositories(null, linuxSeedPaths).then(() => {
            if (shouldSeedLinuxHistory) {
                localStorage.setItem(LINUX_RECENT_REPOSITORIES_MIGRATION_KEY, "true");
            }
        }).catch(() => undefined);
    }, [synchroniseRecentRepositories]);

    useEffect(() => {
        const paths = recentRepos.slice(0, 5);
        if (paths.length === 0) {
            setRecentRepoDisplayNames({});
            return;
        }

        let cancelled = false;
        Promise.all(paths.map(async path => {
            try {
                return [path, await api.getRepoDisplayName(path)] as const;
            } catch {
                return [path, null] as const;
            }
        })).then(entries => {
            if (cancelled) return;
            const next: Record<string, string> = {};
            for (const [path, name] of entries) {
                if (name) next[path] = name;
            }
            setRecentRepoDisplayNames(next);
        });
        return () => {
            cancelled = true;
        };
    }, [recentRepos]);

    useEffect(() => {
        panelLayoutRef.current = {left: leftPaneWidth, right: rightPaneWidth};
    }, [leftPaneWidth, rightPaneWidth]);

    useEffect(() => {
        localStorage.setItem(LEFT_PANE_COLLAPSED_KEY, String(leftPaneCollapsed));
    }, [leftPaneCollapsed]);

    useEffect(() => {
        const root = appBodyRef.current;
        if (!root) return;

        const applyLayout = () => {
            const totalWidth = root.getBoundingClientRect().width;
            if (totalWidth <= 0) return;
            const next = resizePanelLayout(totalWidth, panelRatioRef.current, panelLayoutRef.current);
            panelRatioRef.current = next.ratios;
            if (next.layout.left !== panelLayoutRef.current.left) setLeftPaneWidth(next.layout.left);
            if (next.layout.right !== panelLayoutRef.current.right) setRightPaneWidth(next.layout.right);
            panelLayoutRef.current = next.layout;
        };

        applyLayout();
        const observer = new ResizeObserver(applyLayout);
        observer.observe(root);
        window.addEventListener("resize", applyLayout);
        return () => {
            observer.disconnect();
            window.removeEventListener("resize", applyLayout);
        };
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [repoPath]); // re-run after ProjectView remounts for a new repo

    useEffect(() => {
        let cancelled = false;
        (async () => {
            try {
                const persistedMode = localStorage.getItem(BACKEND_MODE_KEY);
                if (persistedMode === "Default" || persistedMode === "GitCliOnly") {
                    await api.setBackendMode(persistedMode);
                }
                const persistedLog = localStorage.getItem(SHOW_RESULT_LOG_KEY);
                if (persistedLog === "true" || persistedLog === "false") {
                    await api.setShowResultLog(persistedLog === "true");
                }
                const persistedTheme = localStorage.getItem(THEME_MODE_KEY);
                if (persistedTheme === "System" || persistedTheme === "Light" || persistedTheme === "Dark") {
                    await api.setThemeMode(persistedTheme);
                }
                const settings = await api.getSettings();
                if (cancelled) return;
                await applyThemeMode(settings.themeMode);
                applyUiTextScale(settings.uiTextScale);
                const totalWidth = appBodyRef.current?.getBoundingClientRect().width ?? 0;
                const storedRatios = {
                    left: parsePanelRatio(localStorage.getItem(LEFT_PANEL_RATIO_KEY)),
                    right: parsePanelRatio(localStorage.getItem(RIGHT_PANEL_RATIO_KEY)),
                };
                const next = resolvePanelLayout(totalWidth, storedRatios, {
                    left: settings.leftPaneWidth,
                    right: settings.rightPaneWidth,
                });
                setLeftPaneWidth(next.layout.left);
                setRightPaneWidth(next.layout.right);
                panelLayoutRef.current = next.layout;
                panelRatioRef.current = next.ratios;
                if (totalWidth > 0) savePanelRatios(totalWidth, next.layout.left, next.layout.right);
                setConfirmRevert(settings.confirmRevert ?? true);
                setPersistentErrorToasts(settings.persistentErrorToasts ?? false);
                setErrorToastClearDelayMs(settings.errorToastClearDelayMs ?? DEFAULT_ERROR_TOAST_CLEAR_DELAY_MS);
                if (settings.showResultLog) {
                    api.openResultLogWindow().catch(e => {
                        appendResultLog("error", t("log.resultLogWindowFailed", {message: String(e)}), "unknown");
                    });
                }

                if (settings.autoCheckForUpdatesOnLaunch) {
                    void checkForUpdatesOnLaunch();
                }
            } catch {
                document.documentElement.dataset.theme = "dark";
                applyUiTextScale(1);
            }
        })();
        return () => {
            cancelled = true;
        };
    }, [checkForUpdatesOnLaunch, t]);

    useEffect(() => {
        let cancelled = false;
        let unlisten: (() => void) | null = null;
        (async () => {
            const fn = await listen<{ repoPath?: string }>("repository-selected", (event) => {
                const path = event.payload?.repoPath;
                if (!path) return;
                api.validateRepoPath(path).then(() => {
                    setRepoPath(path);
                    pushRecentRepo(path);
                    showToast(t("toast.opened", {name: repoNameFromPath(path)}));
                    appendResultLog("info", t("log.openedRepository", {path}), "unknown", path);
                }).catch((e: unknown) => showToast(String(e), "error"));
            });
            if (cancelled) fn(); else unlisten = fn;
        })();
        return () => {
            cancelled = true;
            unlisten?.();
        };
    }, [pushRecentRepo, showToast, t]);

    const handleShellAction = useCallback((action: ShellStartupAction) => {
        if (action.action === "log") {
            setShellActions(current => [...current, action]);
        } else if (action.action === "openRepo") {
            api.validateRepoPath(action.path).then((result) => {
                const repoPath = result.repoPath ?? action.path;
                setRepoPath(repoPath);
                pushRecentRepo(repoPath);
                showToast(t("toast.opened", {name: repoNameFromPath(repoPath)}));
                appendResultLog("info", t("log.openedRepositoryFromShell", {path: repoPath}), result.backendUsed, repoPath);
            }).catch(async (e: unknown) => {
                if (isLikelyNotRepoError(e)) {
                    const confirmed = await ask(
                        t("ask.initialiseRepository.message", {name: repoNameFromPath(action.path)}),
                        {title: t("ask.initialiseRepository.title"), kind: "info", okLabel: t("actions.initialise", {ns: "common"}), cancelLabel: t("actions.cancel", {ns: "common"})},
                    );
                    if (confirmed) {
                        const result = await api.initRepo(action.path);
                        const validated = await api.validateRepoPath(action.path);
                        const repoPath = validated.repoPath ?? action.path;
                        setRepoPath(repoPath);
                        pushRecentRepo(repoPath);
                        showToast(t("toast.repositoryInitialised"), "success");
                        appendResultLog("success", result.message, result.backendUsed, repoPath);
                    }
                } else {
                    showToast(String(e), "error");
                }
            });
        } else if (action.action === "cloneRepo") {
            const options = action.windowOptions ?? {
                operationMode: "clone" as const,
                options: {destination: action.path},
            };
            api.openCloneWindowWithOptions(options).catch(e => {
                showToast(String(e), "error");
                appendResultLog("error", t("log.cloneWindowFailed", {message: String(e)}), "unknown");
            });
        } else if (action.action === "localCopyRepo") {
            const options = action.windowOptions ?? {
                operationMode: "copy" as const,
                options: {destinationMode: "dropOnTop" as const},
            };
            api.getSettings().then(settings => {
                if (!settings.enableLocalCopy) {
                    showToast(t("errors.featureDisabled", {ns: "clone"}), "error");
                    return;
                }
                return api.openCloneWindowWithOptions(options);
            }).catch(e => {
                const message = String(e).includes("localCopy.featureDisabled")
                    ? t("errors.featureDisabled", {ns: "clone"})
                    : String(e);
                showToast(message, "error");
                appendResultLog("error", t("log.cloneWindowFailed", {message}), "unknown");
            });
        } else if (action.action === "initialiseRepo") {
            api.initRepo(action.path).then(async (result) => {
                const validated = await api.validateRepoPath(action.path);
                const repoPath = validated.repoPath ?? action.path;
                setRepoPath(repoPath);
                pushRecentRepo(repoPath);
                showToast(t("toast.repositoryInitialised"), "success");
                appendResultLog("success", result.message, result.backendUsed, repoPath);
            }).catch(e => {
                showToast(String(e), "error");
                appendResultLog("error", String(e), "unknown", action.path);
            });
        }
    }, [pushRecentRepo, showToast, t]);

    useEffect(() => {
        const action = shellActions[0];
        if (action && repoPath !== action.path) {
            setRepoPath(action.path);
            pushRecentRepo(action.path);
        }
    }, [shellActions, repoPath, pushRecentRepo]);

    useEffect(() => {
        let unlisten: (() => void) | undefined;
        let cancelled = false;
        listen<ShellStartupAction>("instance-shell-action", event => {
            if (event.payload.action === "log") setShellActions(current => [...current, event.payload]);
        }).then(fn => {
            if (cancelled) return fn();
            unlisten = fn;
            setShellReady(true);
        });
        return () => { cancelled = true; unlisten?.(); };
    }, []);

    useEffect(() => {
        if (shellReady) void invoke("register_shell_target", {repoPath});
    }, [shellReady, repoPath]);

    useEffect(() => {
        api.getStartupAction().then((action) => {
            if (action) handleShellAction(action);
        }).catch(() => {});
    }, [handleShellAction]);

    useEffect(() => {
        let cancelled = false;
        let unlisten: (() => void) | null = null;
        (async () => {
            const fn = await listen<string>("instance-initialise-repo", (event) => {
                const path = event.payload;
                if (!path) return;
                handleShellAction({action: "initialiseRepo", path});
            });
            if (cancelled) fn(); else unlisten = fn;
        })();
        return () => {
            cancelled = true;
            unlisten?.();
        };
    }, [handleShellAction]);

    useEffect(() => {
        let cancelled = false;
        let unlisten: (() => void) | null = null;
        (async () => {
            const fn = await listen<string>("instance-open-repo", (event) => {
                const path = event.payload;
                if (!path) return;
                handleShellAction({action: "openRepo", path});
            });
            if (cancelled) fn(); else unlisten = fn;
        })();
        return () => {
            cancelled = true;
            unlisten?.();
        };
    }, [handleShellAction]);

    useEffect(() => {
        let cancelled = false;
        let unlisten: (() => void) | null = null;
        (async () => {
            const fn = await listen<Settings>("settings-updated", async (event) => {
                const settings = event.payload;
                await applyThemeMode(settings.themeMode);
                applyUiTextScale(settings.uiTextScale);
                localStorage.setItem(BACKEND_MODE_KEY, settings.backendMode);
                localStorage.setItem(SHOW_RESULT_LOG_KEY, String(settings.showResultLog));
                localStorage.setItem(THEME_MODE_KEY, settings.themeMode);
                setPersistentErrorToasts(settings.persistentErrorToasts ?? false);
                setErrorToastClearDelayMs(settings.errorToastClearDelayMs ?? DEFAULT_ERROR_TOAST_CLEAR_DELAY_MS);
                const totalWidth = appBodyRef.current?.getBoundingClientRect().width ?? 0;
                const storedRatios = {
                    left: parsePanelRatio(localStorage.getItem(LEFT_PANEL_RATIO_KEY)),
                    right: parsePanelRatio(localStorage.getItem(RIGHT_PANEL_RATIO_KEY)),
                };
                const next = resolvePanelLayout(totalWidth, storedRatios, {
                    left: settings.leftPaneWidth,
                    right: settings.rightPaneWidth,
                });
                setLeftPaneWidth(next.layout.left);
                setRightPaneWidth(next.layout.right);
                panelLayoutRef.current = next.layout;
                panelRatioRef.current = next.ratios;
                if (totalWidth > 0) savePanelRatios(totalWidth, next.layout.left, next.layout.right);
                setSettingsRevision(r => r + 1);
                showToast(t("toast.settingsUpdated"));
                appendResultLog("info", t("log.settingsUpdated"), "unknown");
            });
            if (cancelled) fn(); else unlisten = fn;
        })();
        return () => {
            cancelled = true;
            unlisten?.();
        };
    }, [showToast, t]);

    useEffect(() => {
        let cancelled = false;
        let unlisten: (() => void) | null = null;
        (async () => {
            const fn = await listen("instance-settings-updated", async () => {
                const settings = await api.getSettings();
                await applyThemeMode(settings.themeMode);
                applyUiTextScale(settings.uiTextScale);
                localStorage.setItem(BACKEND_MODE_KEY, settings.backendMode);
                localStorage.setItem(SHOW_RESULT_LOG_KEY, String(settings.showResultLog));
                localStorage.setItem(THEME_MODE_KEY, settings.themeMode);
                setPersistentErrorToasts(settings.persistentErrorToasts ?? false);
                setErrorToastClearDelayMs(settings.errorToastClearDelayMs ?? DEFAULT_ERROR_TOAST_CLEAR_DELAY_MS);
                const totalWidth = appBodyRef.current?.getBoundingClientRect().width ?? 0;
                const storedRatios = {
                    left: parsePanelRatio(localStorage.getItem(LEFT_PANEL_RATIO_KEY)),
                    right: parsePanelRatio(localStorage.getItem(RIGHT_PANEL_RATIO_KEY)),
                };
                const next = resolvePanelLayout(totalWidth, storedRatios, {
                    left: settings.leftPaneWidth,
                    right: settings.rightPaneWidth,
                });
                setLeftPaneWidth(next.layout.left);
                setRightPaneWidth(next.layout.right);
                panelLayoutRef.current = next.layout;
                panelRatioRef.current = next.ratios;
                if (totalWidth > 0) savePanelRatios(totalWidth, next.layout.left, next.layout.right);
                setSettingsRevision(r => r + 1);
            });
            if (cancelled) fn(); else unlisten = fn;
        })();
        return () => {
            cancelled = true;
            unlisten?.();
        };
    }, []);

    useEffect(() => {
        let cancelled = false;
        let unlisten: (() => void) | null = null;
        (async () => {
            const fn = await listen<AppAvailableUpdate>("update-available", (event) => {
                showUpdatePrompt(event.payload);
            });
            if (cancelled) {
                fn();
            } else {
                unlisten = fn;
            }
        })();
        return () => {
            cancelled = true;
            unlisten?.();
        };
    }, [showUpdatePrompt]);

    useEffect(() => {
        if (!draggingPane) return;

        const onMouseMove = (event: MouseEvent) => {
            const root = appBodyRef.current;
            if (!root) return;
            const rect = root.getBoundingClientRect();
            const totalWidth = rect.width;
            const collapseBonus = leftPaneCollapsed
                ? Math.max(0, panelLayoutRef.current.left + SPLITTER_WIDTH - LEFT_PANEL_TOGGLE_WIDTH)
                : 0;
            const desiredLeft = draggingPane === "left" ? event.clientX - rect.left : panelLayoutRef.current.left;
            const desiredRight = draggingPane === "right"
                ? Math.max(0, (rect.right - event.clientX) - collapseBonus)
                : panelLayoutRef.current.right;
            const next = clampPanelLayout(totalWidth, desiredLeft, desiredRight);
            panelLayoutRef.current = next;
            setLeftPaneWidth(next.left);
            setRightPaneWidth(next.right);
        };

        const onMouseUp = () => {
            setDraggingPane(null);
            document.body.style.cursor = "";
            document.body.style.userSelect = "";
            const {left, right} = panelLayoutRef.current;
            api.setPanelLayout(Math.round(left), Math.round(right)).catch(() => {
            });
            const totalWidth = appBodyRef.current?.getBoundingClientRect().width ?? 0;
            if (totalWidth > 0) {
                panelRatioRef.current = panelRatiosFromLayout(totalWidth, {left, right});
                savePanelRatios(totalWidth, left, right);
            }
        };

        document.body.style.cursor = "col-resize";
        document.body.style.userSelect = "none";
        window.addEventListener("mousemove", onMouseMove);
        window.addEventListener("mouseup", onMouseUp);
        return () => {
            window.removeEventListener("mousemove", onMouseMove);
            window.removeEventListener("mouseup", onMouseUp);
        };
    }, [draggingPane, leftPaneCollapsed]);

    useEffect(() => {
        // Plain launches start empty; shell actions handle explicit opens.
        setReady(true);
    }, []);

    useEffect(() => {
        if (ready) {
            invoke("show_window", {label: "main"}).catch(() => {});
        }
    }, [ready]);

    useEffect(() => {
        setResultLogRepoPath(repoPath);
        if (repoPath) {
            api.setMainWindowTitle(buildMainWindowTitle(repoPath, activeRepoDisplayName)).catch(() => {
            });
        }
    }, [repoPath, activeRepoDisplayName]);

    useEffect(() => {
        setRepoDisplayName(null);
        if (!repoPath) {
            return;
        }

        let cancelled = false;
        api.getRepoDisplayName(repoPath)
            .then(name => {
                if (!cancelled) setRepoDisplayName({repoPath, name});
            })
            .catch(() => {
                if (!cancelled) setRepoDisplayName({repoPath, name: null});
            });
        return () => {
            cancelled = true;
        };
    }, [repoPath]);

    const handleAboutClick = useCallback(() => {
        api.openAboutWindow().catch(e => {
            showToast(String(e), "error");
        });
    }, [showToast]);

    const handleSettingsClick = useCallback(() => {
        api.openSettingsWindow().catch(e => {
            showToast(String(e), "error");
            appendResultLog("error", t("log.settingsWindowFailed", {message: String(e)}), "unknown");
        });
    }, [showToast, t]);

    const handleCloneClick = useCallback(() => {
            api.openCloneWindow().catch(e => {
                showToast(String(e), "error");
                appendResultLog("error", t("log.cloneWindowFailed", {message: String(e)}), "unknown");
            });
    }, [showToast, t]);

    const maybeInitialiseRepo = useCallback(async (path: string, error: unknown): Promise<boolean> => {
        if (!isLikelyNotRepoError(error)) {
            return false;
        }

        const confirmed = await ask(
            t("ask.initialiseRepository.message", {name: repoNameFromPath(path)}),
            {title: t("ask.initialiseRepository.title"), kind: "info", okLabel: t("actions.initialise", {ns: "common"}), cancelLabel: t("actions.cancel", {ns: "common"})},
        );
        if (!confirmed) {
            return true;
        }

        const result = await api.initRepo(path);
        await api.validateRepoPath(path);
        setRepoPath(path);
        pushRecentRepo(path);
        showToast(t("toast.repositoryInitialised"), "success");
        appendResultLog("success", result.message, result.backendUsed, path);
        return true;
    }, [pushRecentRepo, showToast, t]);

    const shouldOpenRepoInNewWindow = useCallback(async (path: string): Promise<boolean> => {
        let behaviour: RepoOpenBehaviour = "Ask";
        try {
            behaviour = (await api.getSettings()).repoOpenBehaviour ?? "Ask";
        } catch {
            behaviour = "Ask";
        }

        if (behaviour === "NewWindow") {
            return true;
        }
        if (behaviour === "ExistingWindow") {
            return false;
        }

        return ask(
            `Open "${path.split(/[\\/]/).filter(Boolean).pop() ?? path}" in a new Gitmun window?`,
            {title: "Open Repository", kind: "info", okLabel: "New Window", cancelLabel: "This Window"},
        );
    }, []);

    const openRepoPath = useCallback(async (path: string, reportFailure = false) => {
        try {
            await api.validateRepoPath(path);
            if (repoPath && await shouldOpenRepoInNewWindow(path)) {
                await api.openRepoInNewWindow(path);
                return;
            }
            setRepoPath(path);
            pushRecentRepo(path);
        } catch (e) {
            if (reportFailure) throw e;
            if (await maybeInitialiseRepo(path, e)) return;
            showToast(String(e), "error");
        }
    }, [maybeInitialiseRepo, pushRecentRepo, repoPath, shouldOpenRepoInNewWindow, showToast]);

    const handleInitRepoClick = useCallback(async () => {
        try {
            const selected = await open({directory: true, multiple: false, title: t("picker.initialiseRepository")});
            if (typeof selected !== "string") {
                return;
            }
            const result = await api.initRepo(selected);
            await api.validateRepoPath(selected);
            if (repoPath && await shouldOpenRepoInNewWindow(selected)) {
                await api.openRepoInNewWindow(selected);
            } else {
                setRepoPath(selected);
                pushRecentRepo(selected);
            }
            showToast(t("toast.repositoryInitialised"), "success");
            appendResultLog("success", result.message, result.backendUsed, selected);
        } catch (e) {
            showToast(String(e), "error");
        }
    }, [pushRecentRepo, repoPath, shouldOpenRepoInNewWindow, showToast, t]);

    const handleOpenExistingClick = useCallback(async () => {
        let selected: string | null = null;
        try {
            const picked = await open({directory: true, multiple: false, title: t("picker.openExistingRepository")});
            if (typeof picked !== "string") {
                return;
            }
            selected = picked;
            await openRepoPath(selected);
        } catch (e) {
            if (selected && await maybeInitialiseRepo(selected, e)) return;
            showToast(String(e), "error");
        }
    }, [maybeInitialiseRepo, openRepoPath, showToast, t]);

    const handleRepoSelect = useCallback(async (path: string, reportFailure = false) => {
        await openRepoPath(path, reportFailure);
    }, [openRepoPath]);

    const handleOpenRepoLocation = useCallback(async (kind: RepoOpenLocationKind) => {
        if (!repoPath) return;
        try {
            const result = await api.openRepoLocation(repoPath, kind);
            showToast(result.message, "success");
            appendResultLog("info", result.message, result.backendUsed, repoPath);
        } catch (e) {
            showToast(String(e), "error");
            appendResultLog("error", t("log.openRepoLocationFailed", {message: String(e)}), "unknown", repoPath);
        }
    }, [repoPath, showToast, t]);

    const isNative = true;
    const winRadius = 0;

    return (
        <div className="app" style={{padding: 0}}>
            <Toast {...toast} onDismiss={dismissToast} />
            <UpdateDialog
                dialog={updateDialog}
                onClose={closeUpdateDialog}
                onRemindLater={remindAboutUpdateLater}
                onUpdateNow={() => void installUpdate()}
                onDontShowAgainChange={setSuppressUpdatePrompt}
            />
            <ProjectView
                key={repoPath ?? "__no_repo__"}
                repoPath={repoPath}
                initialShellFile={repoPath === handover.repo ? handover.file : undefined}
                shellAction={shellActions[0]?.path === repoPath ? shellActions[0] : undefined}
                onShellActionComplete={() => setShellActions(current => current.slice(1))}
                repoDisplayName={activeRepoDisplayName}
                settingsRevision={settingsRevision}
                lastFetchAttemptAt={repoPath ? lastFetchAttemptAtByRepo.get(repoPath) ?? null : null}
                onFetchAttemptComplete={recordFetchAttempt}
                platform={platform}
                showToast={showToast}
                recentRepos={recentRepos}
                recentRepoDisplayNames={recentRepoDisplayNames}
                identityOpen={identityOpen}
                onIdentityToggle={() => setIdentityOpen(v => !v)}
                onWorktreeSelect={path => {
                    setRepoPath(path);
                    pushRecentRepo(path);
                }}
                onRepoSelect={handleRepoSelect}
                onRemoveRecentRepo={removeRecentRepo}
                onOpenRepoLocation={handleOpenRepoLocation}
                onOpenExistingClick={handleOpenExistingClick}
                onCloneClick={handleCloneClick}
                onInitRepoClick={handleInitRepoClick}
                onAboutClick={handleAboutClick}
                onSettingsClick={handleSettingsClick}
                leftPaneWidth={leftPaneWidth}
                rightPaneWidth={rightPaneWidth}
                leftPaneCollapsed={leftPaneCollapsed}
                onSetLeftPaneCollapsed={setLeftPaneCollapsed}
                draggingPane={draggingPane}
                onSetDraggingPane={setDraggingPane}
                appBodyRef={appBodyRef}
                confirmRevert={confirmRevert}
                onSetConfirmRevert={setConfirmRevert}
                isNative={isNative}
                winRadius={winRadius}
            />
        </div>
    );
}
