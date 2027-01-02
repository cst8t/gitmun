pub mod ai;
mod avatar;
pub mod commands;
mod config_file;
mod file_move;
pub mod git;
mod instance_coordinator;
pub mod shell;
mod standalone;
mod theme;
mod window_manager;

use git::handler::GitService;
use git::types::AvatarProviderMode;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use shell::cli::{CliOutcome, CloneWindowStartupOptions, ShellStartupAction};
use shell::{ContextAction, WindowRouting};
use std::path::{Component, Path, PathBuf};
#[cfg(windows)]
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use tauri::{Emitter, Manager};

pub struct AppState {
    pub git_service: GitService,
    pub avatar_service: Arc<avatar::AvatarService>,
    pub(crate) ai_extension: ai::AiExtensionState,
}

pub struct LocalCopyOperation(pub Mutex<Option<Arc<AtomicBool>>>);

pub struct CloneCancelFlag(pub Arc<AtomicBool>);

struct RepoWatch {
    watcher: RecommendedWatcher,
    repo_path: String,
    generation: Arc<AtomicU64>,
}

struct FsWatcherState(Mutex<std::collections::HashMap<String, RepoWatch>>);

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct RepoChange {
    repo_path: String,
    generation: u64,
    requires_full_refresh: bool,
    index_only: bool,
}

struct StartupState(Mutex<Option<ShellStartupAction>>);

pub(crate) struct PendingCloneWindowOptions(Mutex<Option<CloneWindowStartupOptions>>);

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(target_os = "windows")]
use windows::{
    ApplicationModel::Package,
    Win32::System::Recovery::{REGISTER_APPLICATION_RESTART_FLAGS, RegisterApplicationRestart},
    core::w,
};

pub(crate) fn configure_command(_command: &mut std::process::Command) {
    #[cfg(windows)]
    {
        _command.creation_flags(CREATE_NO_WINDOW);
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Clone, Copy)]
enum GitBackend {
    System,
    FlatpakHost,
    FlatpakBundled,
}

static GIT_BACKEND: OnceLock<GitBackend> = OnceLock::new();

#[cfg(windows)]
static BUNDLED_GIT_EXE: OnceLock<Option<PathBuf>> = OnceLock::new();

static CONFIGURED_GIT_EXE: OnceLock<RwLock<Option<PathBuf>>> = OnceLock::new();

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) const MSIX_PACKAGE_FAMILY_NAME: &str = "cst8t.Gitmun_yqm0gq6me4wme";

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn is_msix_build() -> bool {
    #[cfg(target_os = "windows")]
    {
        option_env!("GITMUN_MSIX").is_some()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn has_package_identity() -> bool {
    Package::Current().is_ok()
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[cfg(not(target_os = "windows"))]
pub(crate) fn has_package_identity() -> bool {
    false
}

#[cfg(target_os = "windows")]
fn register_msix_application_restart() {
    if is_msix_build() && has_package_identity() {
        let _ =
            unsafe { RegisterApplicationRestart(w!(""), REGISTER_APPLICATION_RESTART_FLAGS(0)) };
    }
}

#[cfg(not(target_os = "windows"))]
fn register_msix_application_restart() {}

fn git_backend() -> GitBackend {
    *GIT_BACKEND.get_or_init(detect_git_backend)
}

fn git_watch_path_is_relevant(path: &Path) -> bool {
    if path
        .file_name()
        .and_then(|file_name| file_name.to_str())
        .is_some_and(|file_name| file_name.ends_with(".lock"))
    {
        return false;
    }

    let mut saw_git_dir = false;
    for component in path.components() {
        let Component::Normal(value) = component else {
            continue;
        };
        if value == ".git" {
            saw_git_dir = true;
            continue;
        }
        if saw_git_dir && value == "objects" {
            return false;
        }
        saw_git_dir = false;
    }

    true
}

fn forward_reuse_window_action(action: &ShellStartupAction) -> bool {
    if action.routing != Some(WindowRouting::ReuseWindow) {
        return false;
    }

    let command = match action.action {
        ContextAction::Update
        | ContextAction::Commit
        | ContextAction::Push
        | ContextAction::Add => return false,
        ContextAction::Log => instance_coordinator::CoordinatorCommand::ShellAction {
            action: action.clone(),
        },
        ContextAction::OpenRepo => instance_coordinator::CoordinatorCommand::OpenRepo {
            path: action.path.clone(),
        },
        ContextAction::CloneRepo | ContextAction::LocalCopyRepo => {
            let Some(options) = action.window_options.clone() else {
                return false;
            };
            match options {
                CloneWindowStartupOptions::Clone(options) if options.parent_directory.is_some() => {
                    instance_coordinator::CoordinatorCommand::CloneHere { options }
                }
                options => instance_coordinator::CoordinatorCommand::OpenCloneWindow { options },
            }
        }
        ContextAction::InitialiseRepo => instance_coordinator::CoordinatorCommand::InitialiseRepo {
            path: action.path.clone(),
        },
    };

    let repository = matches!(
        &command,
        instance_coordinator::CoordinatorCommand::ShellAction { .. }
    )
    .then(|| std::path::Path::new(&action.path));
    let Some(target) = instance_coordinator::find_recent_instance(repository) else {
        return false;
    };
    instance_coordinator::send_command(target.port, &command).is_ok()
}

fn detect_git_backend() -> GitBackend {
    #[cfg(target_os = "linux")]
    if std::env::var_os("FLATPAK_ID").is_some() {
        let mut probe = std::process::Command::new("flatpak-spawn");
        probe.args(["--host", "git", "--version"]);
        configure_command(&mut probe);
        if probe.output().is_ok_and(|output| output.status.success()) {
            return GitBackend::FlatpakHost;
        }
        return GitBackend::FlatpakBundled;
    }

    GitBackend::System
}

pub(crate) fn git_command() -> std::process::Command {
    git_command_with_environment(&[])
}

pub(crate) fn git_command_with_environment(
    environment: &[(&str, &std::ffi::OsStr)],
) -> std::process::Command {
    let mut command = if let Some(git_exe) = configured_git_executable_path() {
        #[cfg(windows)]
        {
            let mut command = std::process::Command::new(&git_exe);
            configure_bundled_git_environment(&mut command, &git_exe);
            command
        }

        #[cfg(not(windows))]
        {
            std::process::Command::new(git_exe)
        }
    } else {
        match git_backend() {
            GitBackend::FlatpakHost => {
                let mut cmd = std::process::Command::new("flatpak-spawn");
                cmd.args(["--host", "--env=LC_ALL=C", "--env=LANG=C"]);
                for (key, value) in environment {
                    let mut argument = std::ffi::OsString::from("--env=");
                    argument.push(key);
                    argument.push("=");
                    argument.push(value);
                    cmd.arg(argument);
                }
                cmd.arg("git");
                cmd
            }
            GitBackend::FlatpakBundled => std::process::Command::new("/app/bin/git"),
            GitBackend::System => {
                #[cfg(windows)]
                {
                    let git_exe = resolve_git_exe();
                    let mut command = std::process::Command::new(&git_exe);
                    configure_bundled_git_environment(&mut command, Path::new(&git_exe));
                    command
                }
                #[cfg(not(windows))]
                {
                    std::process::Command::new(resolve_git_exe())
                }
            }
        }
    };

    command.env("LC_ALL", "C");
    command.env("LANG", "C");
    command.env("GIT_TERMINAL_PROMPT", "0");
    for (key, value) in environment {
        command.env(key, value);
    }
    configure_command(&mut command);
    command
}

#[cfg(test)]
mod git_command_tests {
    fn command_env_is(command: &std::process::Command, key: &str, value: &str) -> bool {
        command.get_envs().any(|(env_key, env_value)| {
            env_key == key && env_value == Some(std::ffi::OsStr::new(value))
        })
    }

    #[test]
    fn git_command_uses_stable_machine_locale() {
        let command = crate::git_command();

        assert!(command_env_is(&command, "LC_ALL", "C"));
        assert!(command_env_is(&command, "LANG", "C"));
    }

    #[test]
    fn git_command_disables_terminal_prompt() {
        let command = crate::git_command();
        assert!(command_env_is(&command, "GIT_TERMINAL_PROMPT", "0"));
    }

    #[test]
    fn git_command_applies_additional_environment() {
        let command = crate::git_command_with_environment(&[(
            "GIT_TRACE2_EVENT",
            std::ffi::OsStr::new("/tmp/gitmun-trace"),
        )]);
        assert!(command_env_is(
            &command,
            "GIT_TRACE2_EVENT",
            "/tmp/gitmun-trace"
        ));
    }
}

pub(crate) fn normalise_display_path(path: &str) -> String {
    #[cfg(windows)]
    {
        if let Some(stripped) = path.strip_prefix(r"\\?\") {
            if let Some(unc) = stripped.strip_prefix(r"UNC\") {
                return format!("\\\\{}", unc);
            }
            return stripped.to_string();
        }
    }
    path.to_string()
}

pub(crate) fn set_configured_git_executable_path(path: String) {
    let trimmed = path.trim();
    let next = if trimmed.is_empty() {
        None
    } else {
        let normalised = normalise_display_path(trimmed.trim_matches('"'));
        Some(PathBuf::from(normalised))
    };

    if let Ok(mut configured) = CONFIGURED_GIT_EXE.get_or_init(|| RwLock::new(None)).write() {
        *configured = next;
    }
}

fn configured_git_executable_path() -> Option<PathBuf> {
    CONFIGURED_GIT_EXE
        .get_or_init(|| RwLock::new(None))
        .read()
        .ok()
        .and_then(|configured| configured.clone())
        .filter(|candidate| candidate.exists())
}

fn resolve_on_path(names: &[&str]) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        for name in names {
            let candidate = dir.join(name);
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }
    None
}

pub(crate) fn resolve_active_git_executable_path() -> String {
    let raw = if let Some(path) = configured_git_executable_path() {
        path.to_string_lossy().into_owned()
    } else {
        match git_backend() {
            GitBackend::FlatpakHost => return "flatpak-spawn --host git".to_string(),
            GitBackend::FlatpakBundled => return "/app/bin/git".to_string(),
            GitBackend::System => {
                #[cfg(windows)]
                {
                    let git_exe = PathBuf::from(resolve_git_exe());
                    if git_exe.is_absolute() {
                        git_exe.to_string_lossy().into_owned()
                    } else {
                        resolve_on_path(&["git.exe", "git"])
                            .map(|path| path.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "git".to_string())
                    }
                }

                #[cfg(not(windows))]
                {
                    resolve_on_path(&["git"])
                        .map(|path| path.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "git".to_string())
                }
            }
        }
    };
    normalise_display_path(&raw)
}

pub(crate) fn git_version_string() -> Result<String, String> {
    let mut command = git_command();
    configure_command(&mut command);
    let output = command
        .arg("--version")
        .output()
        .map_err(|error| error.to_string())?;

    if output.status.success() {
        let version = String::from_utf8_lossy(&output.stdout)
            .trim()
            .strip_prefix("git version ")
            .unwrap_or("")
            .trim()
            .to_string();
        if !version.is_empty() {
            return Ok(version);
        }
    }

    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Err(if stderr.is_empty() {
        "Failed to detect Git version".to_string()
    } else {
        stderr
    })
}

pub(crate) fn display_config_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        if is_msix_build() && has_package_identity() {
            if let Some(active_path) = active_windows_config_path(path) {
                return active_path;
            }
            if let Some(redirected_path) = redirected_msix_config_path(path) {
                return redirected_path;
            }
        }
    }

    path.to_path_buf()
}

#[cfg(windows)]
fn active_windows_config_path(path: &Path) -> Option<PathBuf> {
    if let Ok(canonical) = std::fs::canonicalize(path) {
        return Some(display_windows_path(canonical));
    }

    let parent = path.parent()?;
    let canonical_parent = std::fs::canonicalize(parent).ok()?;
    Some(
        display_windows_path(canonical_parent).join(
            path.file_name()
                .unwrap_or_else(|| std::ffi::OsStr::new("config.toml")),
        ),
    )
}

#[cfg(windows)]
fn redirected_msix_config_path(path: &Path) -> Option<PathBuf> {
    let local_appdata = std::env::var_os("LOCALAPPDATA")?;
    Some(
        PathBuf::from(local_appdata)
            .join("Packages")
            .join(MSIX_PACKAGE_FAMILY_NAME)
            .join("LocalCache")
            .join("Roaming")
            .join("com.cst8t.gitmun")
            .join(
                path.file_name()
                    .unwrap_or_else(|| std::ffi::OsStr::new("config.toml")),
            ),
    )
}

#[cfg(windows)]
fn display_windows_path(path: PathBuf) -> PathBuf {
    let value = path.to_string_lossy();
    if let Some(stripped) = value.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{stripped}"));
    }
    if let Some(stripped) = value.strip_prefix(r"\\?\") {
        return PathBuf::from(stripped);
    }
    path
}

#[cfg(windows)]
fn active_windows_git_exe_path() -> PathBuf {
    configured_git_executable_path().unwrap_or_else(|| PathBuf::from(resolve_git_exe()))
}

#[cfg(windows)]
fn resolve_git_bash_exe() -> Option<std::path::PathBuf> {
    let git_path = active_windows_git_exe_path();
    if git_path.is_absolute() {
        if let Some(parent) = git_path.parent() {
            let direct = parent.join("bash.exe");
            if direct.exists() {
                return Some(direct);
            }
            if let Some(root) = parent.parent() {
                let sibling = root.join("bin").join("bash.exe");
                if sibling.exists() {
                    return Some(sibling);
                }
            }
        }
    }

    [
        r"C:\Program Files\Git\bin\bash.exe",
        r"C:\Program Files (x86)\Git\bin\bash.exe",
    ]
    .iter()
    .map(std::path::PathBuf::from)
    .find(|candidate| candidate.exists())
}

#[cfg(windows)]
pub(crate) fn resolve_system_git_bash_exe() -> Option<PathBuf> {
    fn git_bash_exe_from_git_exe(git_exe: &Path) -> Option<PathBuf> {
        let parent = git_exe.parent()?;
        let root = if parent
            .file_name()
            .is_some_and(|name| name == "cmd" || name == "bin")
        {
            parent.parent()?
        } else {
            parent
        };
        let candidate = root.join("git-bash.exe");
        if candidate.exists() {
            Some(candidate)
        } else {
            None
        }
    }

    fn is_bundled_path(candidate: &Path) -> bool {
        let Some(bundled) = bundled_git_exe() else {
            return false;
        };
        let Some(root) = bundled.parent().and_then(|path| path.parent()) else {
            return false;
        };
        candidate.starts_with(root)
    }

    fn is_git_for_windows_bash(candidate: &Path) -> bool {
        candidate.exists()
            && !is_bundled_path(candidate)
            && candidate
                .parent()
                .is_some_and(|root| root.join("cmd").join("git.exe").exists())
    }

    let active_git = active_windows_git_exe_path();
    if active_git.is_absolute() && !is_bundled_path(&active_git) {
        if let Some(candidate) = git_bash_exe_from_git_exe(&active_git) {
            if is_git_for_windows_bash(&candidate) {
                return Some(candidate);
            }
        }
    }

    for candidate in [
        r"C:\Program Files\Git\git-bash.exe",
        r"C:\Program Files (x86)\Git\git-bash.exe",
    ] {
        let candidate = PathBuf::from(candidate);
        if is_git_for_windows_bash(&candidate) {
            return Some(candidate);
        }
    }

    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            if let Some(candidate) = git_bash_exe_from_git_exe(&dir.join("git.exe")) {
                if is_git_for_windows_bash(&candidate) {
                    return Some(candidate);
                }
            }
        }
    }

    None
}

#[cfg(windows)]
pub(crate) fn git_bash_command() -> Option<std::process::Command> {
    resolve_git_bash_exe().map(|exe| {
        let mut command = std::process::Command::new(exe);
        configure_command(&mut command);
        command
    })
}

#[cfg(windows)]
fn normalise_configured_program_path(value: &str) -> String {
    value.trim().trim_matches('"').to_string()
}

#[cfg(windows)]
fn configured_program_available(value: &str, names: &[&str]) -> bool {
    let value = normalise_configured_program_path(value);
    if value.is_empty() {
        return false;
    }

    let path = PathBuf::from(&value);
    if path.is_absolute() || value.contains('\\') || value.contains('/') {
        return path.exists();
    }

    let mut command_names = vec![value.as_str()];
    command_names.extend(names.iter().copied().filter(|name| *name != value.as_str()));
    resolve_on_windows_path(&command_names).is_some()
}

#[cfg(windows)]
fn git_config_get(key: &str, current_dir: Option<&Path>) -> Result<Option<String>, String> {
    let mut command = git_command();
    configure_command(&mut command);
    if let Some(path) = current_dir {
        command.current_dir(path);
    }
    let output = command
        .args(["config", "--get", key])
        .output()
        .map_err(|error| error.to_string())?;

    if output.status.success() {
        let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
        return Ok((!value.is_empty()).then_some(value));
    }

    if output.status.code() == Some(1) {
        return Ok(None);
    }

    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Err(if stderr.is_empty() {
        format!("Failed to get git config {key}")
    } else {
        stderr
    })
}

#[cfg(windows)]
fn git_config_global_set(key: &str, value: &str) -> Result<(), String> {
    let mut command = git_command();
    configure_command(&mut command);
    let output = command
        .args(["config", "--global", key, value])
        .output()
        .map_err(|error| error.to_string())?;

    if output.status.success() {
        return Ok(());
    }

    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Err(if stderr.is_empty() {
        format!("Failed to set git config {key}")
    } else {
        stderr
    })
}

#[cfg(windows)]
fn gpg_program_candidates_from_git_exe() -> Vec<PathBuf> {
    let git_exe = active_windows_git_exe_path();
    let Some(root) = git_exe.parent().and_then(|path| path.parent()) else {
        return vec![];
    };

    vec![
        root.join("usr").join("bin").join("gpg.exe"),
        root.join("mingw64").join("bin").join("gpg.exe"),
    ]
}

#[cfg(windows)]
fn known_gpg_program_install_paths() -> Vec<PathBuf> {
    let mut paths = vec![
        PathBuf::from(r"C:\Program Files\Git\usr\bin\gpg.exe"),
        PathBuf::from(r"C:\Program Files\Git\mingw64\bin\gpg.exe"),
        PathBuf::from(r"C:\Program Files (x86)\Git\usr\bin\gpg.exe"),
        PathBuf::from(r"C:\Program Files (x86)\Git\mingw64\bin\gpg.exe"),
        PathBuf::from(r"C:\Program Files\GnuPG\bin\gpg.exe"),
        PathBuf::from(r"C:\Program Files (x86)\GnuPG\bin\gpg.exe"),
        PathBuf::from(r"C:\Program Files\Gpg4win\bin\gpg.exe"),
        PathBuf::from(r"C:\Program Files (x86)\Gpg4win\bin\gpg.exe"),
    ];

    if let Some(program_files) = std::env::var_os("ProgramFiles") {
        let root = PathBuf::from(program_files);
        paths.extend([
            root.join("Git").join("usr").join("bin").join("gpg.exe"),
            root.join("Git").join("mingw64").join("bin").join("gpg.exe"),
            root.join("GnuPG").join("bin").join("gpg.exe"),
            root.join("Gpg4win").join("bin").join("gpg.exe"),
        ]);
    }
    if let Some(program_files_x86) = std::env::var_os("ProgramFiles(x86)") {
        let root = PathBuf::from(program_files_x86);
        paths.extend([
            root.join("Git").join("usr").join("bin").join("gpg.exe"),
            root.join("Git").join("mingw64").join("bin").join("gpg.exe"),
            root.join("GnuPG").join("bin").join("gpg.exe"),
            root.join("Gpg4win").join("bin").join("gpg.exe"),
        ]);
    }
    if let Some(local_appdata) = std::env::var_os("LOCALAPPDATA") {
        paths.extend([
            PathBuf::from(&local_appdata)
                .join("Programs")
                .join("Git")
                .join("usr")
                .join("bin")
                .join("gpg.exe"),
            PathBuf::from(local_appdata)
                .join("Programs")
                .join("Git")
                .join("mingw64")
                .join("bin")
                .join("gpg.exe"),
        ]);
    }

    paths
}

#[cfg(windows)]
pub(crate) fn resolve_known_gpg_program_path() -> Option<PathBuf> {
    resolve_on_windows_path(&["gpg.exe", "gpg"])
        .or_else(|| {
            gpg_program_candidates_from_git_exe()
                .into_iter()
                .find(|candidate| candidate.exists())
        })
        .or_else(|| {
            known_gpg_program_install_paths()
                .into_iter()
                .find(|candidate| candidate.exists())
        })
}

#[cfg(windows)]
pub(crate) fn ensure_windows_gpg_program_configured(
    current_dir: Option<&Path>,
) -> Result<Option<PathBuf>, String> {
    if let Some(configured) = git_config_get("gpg.program", current_dir)? {
        if configured_program_available(&configured, &["gpg.exe", "gpg"]) {
            return Ok(None);
        }
    }

    let Some(path) = resolve_known_gpg_program_path() else {
        return Ok(None);
    };

    git_config_global_set("gpg.program", &path.to_string_lossy())?;
    Ok(Some(path))
}

#[cfg(windows)]
fn known_diff_tool_path_names(tool_key: &str) -> &'static [&'static str] {
    match tool_key {
        "meld" => &["Meld.exe", "meld.exe"],
        "winmerge" => &["WinMergeU.exe", "winmergeu.exe"],
        _ => &[],
    }
}

#[cfg(windows)]
fn known_diff_tool_install_paths(tool_key: &str) -> &'static [&'static str] {
    match tool_key {
        "meld" => &[
            r"C:\Program Files\Meld\Meld.exe",
            r"C:\Program Files (x86)\Meld\Meld.exe",
        ],
        "winmerge" => &[
            r"C:\Program Files\WinMerge\WinMergeU.exe",
            r"C:\Program Files (x86)\WinMerge\WinMergeU.exe",
        ],
        _ => &[],
    }
}

#[cfg(windows)]
fn known_diff_tool_local_appdata_paths(tool_key: &str) -> Vec<std::path::PathBuf> {
    let Some(local_appdata) = std::env::var_os("LOCALAPPDATA") else {
        return vec![];
    };
    let root = std::path::PathBuf::from(local_appdata);
    match tool_key {
        "meld" => vec![root.join("Programs").join("Meld").join("Meld.exe")],
        "winmerge" => vec![root.join("Programs").join("WinMerge").join("WinMergeU.exe")],
        _ => vec![],
    }
}

#[cfg(windows)]
fn resolve_on_windows_path(names: &[&str]) -> Option<std::path::PathBuf> {
    resolve_on_path(names)
}

#[cfg(windows)]
pub(crate) fn resolve_known_diff_tool_path(tool_key: &str) -> Option<std::path::PathBuf> {
    resolve_on_windows_path(known_diff_tool_path_names(tool_key))
        .or_else(|| {
            known_diff_tool_install_paths(tool_key)
                .iter()
                .map(std::path::PathBuf::from)
                .find(|candidate| candidate.exists())
        })
        .or_else(|| {
            known_diff_tool_local_appdata_paths(tool_key)
                .into_iter()
                .find(|candidate| candidate.exists())
        })
}

pub(crate) fn configured_git_command() -> std::process::Command {
    let mut command = git_command();
    configure_command(&mut command);
    command
}

fn resolve_git_exe() -> std::ffi::OsString {
    #[cfg(windows)]
    {
        for candidate in &[
            r"C:\Program Files\Git\cmd\git.exe",
            r"C:\Program Files\Git\bin\git.exe",
            r"C:\Program Files (x86)\Git\cmd\git.exe",
        ] {
            if std::path::Path::new(candidate).exists() {
                return (*candidate).into();
            }
        }
        let git_in_path = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).any(|dir| dir.join("git.exe").exists()))
            .unwrap_or(false);
        if git_in_path {
            return "git".into();
        }
        if let Some(candidate) = bundled_git_exe() {
            return candidate.into_os_string();
        }
    }
    "git".into()
}

#[cfg(windows)]
fn bundled_git_exe() -> Option<PathBuf> {
    BUNDLED_GIT_EXE
        .get()
        .and_then(|candidate| candidate.as_ref())
        .filter(|candidate| candidate.exists())
        .cloned()
}

#[cfg(windows)]
pub(crate) fn is_using_bundled_git_runtime() -> bool {
    let git_exe = active_windows_git_exe_path();
    bundled_git_exe().is_some_and(|bundled| git_exe == bundled)
}

#[cfg(not(windows))]
pub(crate) fn is_using_bundled_git_runtime() -> bool {
    false
}

#[cfg(windows)]
fn configure_bundled_git_environment(command: &mut Command, git_exe: &Path) {
    let Some(bundled_git_exe) = bundled_git_exe() else {
        return;
    };
    if git_exe != bundled_git_exe {
        return;
    }

    let Some(root) = bundled_git_exe.parent().and_then(|path| path.parent()) else {
        return;
    };

    let mut paths = [
        root.join("cmd"),
        root.join("mingw64").join("bin"),
        root.join("usr").join("bin"),
    ]
    .into_iter()
    .filter(|path| path.exists())
    .collect::<Vec<_>>();

    if let Some(path) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&path));
    }
    if let Ok(path) = std::env::join_paths(paths) {
        command.env("PATH", path);
    }
}

#[cfg(windows)]
fn initialise_bundled_git_path(app: &tauri::App) {
    let resource_git_exe = app
        .path()
        .resolve("mingit/cmd/git.exe", tauri::path::BaseDirectory::Resource)
        .ok()
        .filter(|candidate| candidate.exists());

    let msix_layout_git_exe = std::env::current_exe()
        .ok()
        .and_then(|path| {
            path.parent()
                .map(|parent| parent.join("mingit").join("cmd").join("git.exe"))
        })
        .filter(|candidate| candidate.exists());

    let _ = BUNDLED_GIT_EXE.set(resource_git_exe.or(msix_layout_git_exe));
}

/// Read linuxGraphicsMode from the saved config file without starting Tauri.
/// Used to apply WebKit env vars before the WebView is initialised.
#[cfg(target_os = "linux")]
fn read_saved_linux_graphics_mode() -> Option<String> {
    let config_dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".config"))
        })?;
    read_saved_linux_graphics_mode_from_config_dir(&config_dir)
}

#[cfg(target_os = "linux")]
fn read_saved_linux_graphics_mode_from_config_dir(config_dir: &std::path::Path) -> Option<String> {
    let app_dir = config_dir.join("com.cst8t.gitmun");
    let toml_path = app_dir.join("config.toml");
    if toml_path.exists() {
        return config_file::read_linux_graphics_mode_from_toml(&toml_path);
    }

    let json_path = app_dir.join("config.json");
    let text = std::fs::read_to_string(json_path).ok()?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    json.get("linuxGraphicsMode")
        .and_then(|v| v.as_str())
        .map(|s| s.to_ascii_lowercase())
}

#[cfg(all(test, target_os = "linux"))]
mod linux_config_tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn saved_graphics_mode_ignores_json_when_toml_exists_without_mode() {
        let dir = TempDir::new().unwrap();
        let app_dir = dir.path().join("com.cst8t.gitmun");
        std::fs::create_dir_all(&app_dir).unwrap();
        std::fs::write(app_dir.join("config.toml"), "showResultLog = true\n").unwrap();
        std::fs::write(
            app_dir.join("config.json"),
            r#"{"linuxGraphicsMode": "Safe"}"#,
        )
        .unwrap();

        let mode = read_saved_linux_graphics_mode_from_config_dir(dir.path());
        assert_eq!(mode, None);
    }

    #[test]
    fn saved_graphics_mode_reads_json_before_toml_migration() {
        let dir = TempDir::new().unwrap();
        let app_dir = dir.path().join("com.cst8t.gitmun");
        std::fs::create_dir_all(&app_dir).unwrap();
        std::fs::write(
            app_dir.join("config.json"),
            r#"{"linuxGraphicsMode": "Safe"}"#,
        )
        .unwrap();

        let mode = read_saved_linux_graphics_mode_from_config_dir(dir.path());
        assert_eq!(mode.as_deref(), Some("safe"));
    }

    #[test]
    fn amd_graphics_device_requires_amd_display_driver() {
        assert!(linux_is_amd_graphics_device(0x1002, Some(0x03), true));
        assert!(!linux_is_amd_graphics_device(0x1002, Some(0x03), false));
        assert!(!linux_is_amd_graphics_device(0x1002, Some(0x04), true));
        assert!(!linux_is_amd_graphics_device(0x8086, Some(0x03), true));
    }

    #[test]
    fn appimage_x11_auto_forces_software_renderer() {
        assert!(linux_should_force_software_renderer(
            "auto", false, true, false, false, true,
        ));
    }

    #[test]
    fn package_x11_auto_keeps_hardware_renderer() {
        assert!(!linux_should_force_software_renderer(
            "auto", false, true, false, false, false,
        ));
    }
}

#[cfg(target_os = "linux")]
fn apply_linux_appimage_webkit_workarounds() {
    // The GNOME runtime configures WebKit correctly; applying GDK_BACKEND=x11
    // here would break GTK's portal communication and break prefers-color-scheme.
    if std::env::var_os("FLATPAK_ID").is_some() {
        return;
    }

    // Env var takes precedence; otherwise use the saved setting; default to "auto".
    let graphics_mode = std::env::var("GITMUN_GRAPHICS_MODE")
        .map(|v| v.to_lowercase())
        .or_else(|_| read_saved_linux_graphics_mode().ok_or(()))
        .unwrap_or_else(|_| "auto".to_string());

    let is_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some()
        || std::env::var("XDG_SESSION_TYPE")
            .map(|value| value.eq_ignore_ascii_case("wayland"))
            .unwrap_or(false);

    // "native" opts out entirely; every other mode (including the default "auto")
    // applies the dmabuf workaround because some EGL/Mesa stacks corrupt the heap
    // without it, regardless of whether we are running from an AppImage.
    if graphics_mode == "native" {
        let renderer = if std::env::var_os("LIBGL_ALWAYS_SOFTWARE").is_some() {
            "software"
        } else {
            "hardware"
        };
        eprintln!(
            "gitmun: graphics mode=native renderer={renderer} gtk_backend={} wayland={is_wayland}",
            std::env::var("GDK_BACKEND").unwrap_or_else(|_| "default".to_string()),
        );
        return;
    }

    let disabled_dmabuf_renderer = std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_some();
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        unsafe {
            std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
        }
    }

    let disabled_compositing = std::env::var_os("WEBKIT_DISABLE_COMPOSITING_MODE").is_some();
    if std::env::var_os("WEBKIT_DISABLE_COMPOSITING_MODE").is_none() {
        unsafe {
            std::env::set_var("WEBKIT_DISABLE_COMPOSITING_MODE", "1");
        }
    }

    let has_x11_display = std::env::var_os("DISPLAY").is_some();
    let is_appimage =
        std::env::var_os("APPIMAGE").is_some() || std::env::var_os("APPDIR").is_some();

    let is_kde = std::env::var("XDG_CURRENT_DESKTOP")
        .map(|v| v.to_lowercase())
        .map(|v| v.split(':').any(|s| s == "kde"))
        .unwrap_or(false);
    let has_amd_graphics = linux_has_amd_graphics();

    // safe: aggressively maximise compatibility.
    // auto: only apply when Wayland + XWayland, because the X11 backend
    // preserves GTK client-side decorations (CSD), which correctly show
    // the full window title (repo path / project name).
    let prefer_x11 =
        graphics_mode == "safe" || (graphics_mode == "auto" && is_wayland && has_x11_display);
    if prefer_x11 && std::env::var_os("GDK_BACKEND").is_none() {
        unsafe {
            std::env::set_var("GDK_BACKEND", "x11");
        }
    }

    let force_software = linux_should_force_software_renderer(
        &graphics_mode,
        is_wayland,
        has_x11_display,
        is_kde,
        has_amd_graphics,
        is_appimage,
    );
    if force_software && std::env::var_os("LIBGL_ALWAYS_SOFTWARE").is_none() {
        unsafe {
            std::env::set_var("LIBGL_ALWAYS_SOFTWARE", "1");
        }
    }

    let renderer = if std::env::var_os("LIBGL_ALWAYS_SOFTWARE").is_some() {
        "software"
    } else {
        "hardware"
    };
    eprintln!(
        "gitmun: graphics mode={graphics_mode} renderer={renderer} gtk_backend={} \
         wayland={is_wayland} x11_display={has_x11_display} appimage={is_appimage} \
         kde={is_kde} amd_graphics={has_amd_graphics} \
         disable_dmabuf={} disable_compositing={}",
        std::env::var("GDK_BACKEND").unwrap_or_else(|_| "default".to_string()),
        disabled_dmabuf_renderer || std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_some(),
        disabled_compositing || std::env::var_os("WEBKIT_DISABLE_COMPOSITING_MODE").is_some(),
    );
}

#[cfg(target_os = "linux")]
fn linux_should_force_software_renderer(
    graphics_mode: &str,
    is_wayland: bool,
    has_x11_display: bool,
    is_kde: bool,
    has_amd_graphics: bool,
    is_appimage: bool,
) -> bool {
    graphics_mode == "safe"
        // OBS AppImages can combine bundled WebKit/Mesa with host X11 drivers;
        // llvmpipe avoids EGL startup failures on those hosts.
        || (graphics_mode == "auto" && is_appimage && has_x11_display && !is_wayland)
        || (graphics_mode == "auto" && is_wayland && !has_x11_display)
        // KDE Plasma on recent AMD/Mesa stacks can hit XWayland GL issues.
        || (graphics_mode == "auto" && is_wayland && has_x11_display && is_kde && has_amd_graphics)
}

#[cfg(target_os = "linux")]
fn linux_has_amd_graphics() -> bool {
    pci_info::PciInfo::enumerate_pci()
        .map(|devices| {
            devices.into_iter().any(|device| {
                device
                    .ok()
                    .map(|device| {
                        let driver_matches = device
                            .os_driver()
                            .ok()
                            .and_then(|driver| driver.as_deref())
                            .map(|driver| driver == "amdgpu" || driver == "radeon")
                            .unwrap_or(false);

                        linux_is_amd_graphics_device(
                            device.vendor_id(),
                            device.device_class_code().ok(),
                            driver_matches,
                        )
                    })
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

#[cfg(target_os = "linux")]
fn linux_is_amd_graphics_device(
    vendor_id: u16,
    device_class_code: Option<u8>,
    driver_matches: bool,
) -> bool {
    vendor_id == 0x1002 && device_class_code == Some(0x03) && driver_matches
}

#[cfg(target_os = "linux")]
fn sanitize_linux_xdg_env() {
    if let Ok(raw) = std::env::var("XDG_DATA_DIRS") {
        let filtered: Vec<&str> = raw
            .split(':')
            .filter(|entry| {
                if entry.is_empty() {
                    return false;
                }
                match std::fs::canonicalize(entry) {
                    Ok(_) => true,
                    Err(err) => err.raw_os_error() != Some(40),
                }
            })
            .collect();

        if !filtered.is_empty() && filtered.join(":") != raw {
            unsafe {
                std::env::set_var("XDG_DATA_DIRS", filtered.join(":"));
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn configure_linux_webkit_text_input(window: &tauri::WebviewWindow<tauri::Wry>) {
    let _ = window.with_webview(|webview| {
        use webkit2gtk::{WebContextExt, WebViewExt};

        let webview = webview.inner();
        if let Some(context) = webview.context() {
            let languages = linux_spell_checking_languages();
            let language_refs: Vec<&str> = languages.iter().map(String::as_str).collect();
            context.set_spell_checking_languages(&language_refs);
            context.set_spell_checking_enabled(true);
        }

        webview.connect_context_menu(|_, menu, _, _| {
            filter_linux_webkit_text_context_menu(menu);
            false
        });
    });
}

#[cfg(target_os = "linux")]
fn filter_linux_webkit_text_context_menu(menu: &webkit2gtk::ContextMenu) {
    use webkit2gtk::{ContextMenuExt, ContextMenuItemExt};

    for item in menu.items() {
        if item.is_separator() {
            continue;
        }
        if !linux_webkit_text_context_menu_item_is_allowed(&item) {
            menu.remove(&item);
        }
    }

    remove_redundant_linux_webkit_context_menu_separators(menu);
}

#[cfg(target_os = "linux")]
fn linux_webkit_text_context_menu_item_is_allowed(item: &webkit2gtk::ContextMenuItem) -> bool {
    use webkit2gtk::{ContextMenuAction, ContextMenuExt, ContextMenuItemExt};

    if let Some(submenu) = item.submenu() {
        filter_linux_webkit_text_context_menu(&submenu);
        return submenu.n_items() > 0;
    }

    matches!(
        item.stock_action(),
        ContextMenuAction::Copy
            | ContextMenuAction::Cut
            | ContextMenuAction::Paste
            | ContextMenuAction::PasteAsPlainText
            | ContextMenuAction::Delete
            | ContextMenuAction::SelectAll
            | ContextMenuAction::SpellingGuess
            | ContextMenuAction::NoGuessesFound
            | ContextMenuAction::IgnoreSpelling
            | ContextMenuAction::LearnSpelling
            | ContextMenuAction::IgnoreGrammar
    )
}

#[cfg(target_os = "linux")]
fn remove_redundant_linux_webkit_context_menu_separators(menu: &webkit2gtk::ContextMenu) {
    use webkit2gtk::{ContextMenuExt, ContextMenuItemExt};

    let items = menu.items();
    let mut previous_kept_was_separator = true;
    let mut last_separator = None;

    for item in items {
        if item.is_separator() {
            if previous_kept_was_separator {
                menu.remove(&item);
            } else {
                last_separator = Some(item);
                previous_kept_was_separator = true;
            }
        } else {
            last_separator = None;
            previous_kept_was_separator = false;
        }
    }

    if let Some(item) = last_separator {
        menu.remove(&item);
    }
}

#[cfg(target_os = "linux")]
fn linux_spell_checking_languages() -> Vec<String> {
    for key in ["LC_ALL", "LC_CTYPE", "LANG"] {
        if let Ok(value) = std::env::var(key) {
            if let Some(locale) = normalise_linux_spell_checking_locale(&value) {
                return vec![locale];
            }
        }
    }

    vec!["en_GB".to_string()]
}

#[cfg(target_os = "linux")]
fn normalise_linux_spell_checking_locale(value: &str) -> Option<String> {
    let locale = value
        .split(['.', '@'])
        .next()
        .unwrap_or_default()
        .replace('-', "_");

    if locale.is_empty() || locale.eq_ignore_ascii_case("c") || locale.eq_ignore_ascii_case("posix")
    {
        None
    } else {
        Some(locale)
    }
}

fn requires_full_refresh(relative: &Path) -> bool {
    [
        "config",
        "config.worktree",
        "packed-refs",
        "reftable",
        "refs/tags",
        "refs/stash",
        "logs/refs/stash",
        "remotes",
        "branches",
    ]
    .iter()
    .any(|prefix| relative.starts_with(prefix))
}

#[tauri::command]
fn repo_change_generation(
    window: tauri::WebviewWindow,
    repo_path: String,
    watcher: tauri::State<'_, FsWatcherState>,
) -> Option<u64> {
    let guard = watcher.0.lock().ok()?;
    let watch = guard
        .get(window.label())
        .filter(|watch| watch.repo_path == repo_path)?;
    Some(watch.generation.load(Ordering::Acquire))
}

#[tauri::command]
fn watch_repo(
    repo_path: String,
    window: tauri::WebviewWindow,
    watcher: tauri::State<'_, FsWatcherState>,
) -> Result<(), String> {
    let label = window.label().to_owned();
    let active = start_repo_watch(repo_path, move |change| {
        drop(window.emit_to(window.label(), "git-fs-changed", change));
    })?;
    let mut guard = watcher
        .0
        .lock()
        .map_err(|_| "GITMUN_WATCH_UNAVAILABLE".to_string())?;
    guard.insert(label, active);
    Ok(())
}

fn start_repo_watch(
    repo_path: String,
    emit: impl Fn(RepoChange) + Send + 'static,
) -> Result<RepoWatch, String> {
    let git_dir = git::cli::resolve_git_dir(Path::new(&repo_path))
        .ok_or_else(|| "GITMUN_WATCH_UNAVAILABLE".to_string())?;
    let common_dir = git::cli::common_git_dir(&git_dir);
    let root = common_dir.clone();
    let git_dir_index = git_dir.join("index");
    let watched_path = repo_path.clone();
    let generation = Arc::new(AtomicU64::new(0));
    let observed = Arc::clone(&generation);
    let (tx, rx) = std::sync::mpsc::channel();
    let mut new_watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let Ok(event) = res else { return };
        if event.kind.is_access() {
            return;
        }
        let mut relevant = false;
        let mut full = false;
        let mut index_only = true;
        for path in &event.paths {
            if git_watch_path_is_relevant(path) {
                relevant = true;
                index_only &= path == &git_dir_index;
                full |= path.strip_prefix(&root).map_or(true, requires_full_refresh);
            }
        }
        if relevant {
            let next = observed.fetch_add(1, Ordering::AcqRel) + 1;
            drop(tx.send(RepoChange {
                repo_path: watched_path.clone(),
                generation: next,
                requires_full_refresh: full,
                index_only,
            }));
        }
    })
    .map_err(|e| e.to_string())?;

    new_watcher
        .watch(&common_dir, RecursiveMode::Recursive)
        .map_err(|e| e.to_string())?;
    if !git_dir.starts_with(&common_dir) {
        new_watcher
            .watch(&git_dir, RecursiveMode::Recursive)
            .map_err(|e| e.to_string())?;
    }

    std::thread::spawn(move || {
        use std::sync::mpsc::RecvTimeoutError;
        use std::time::Duration;
        while let Ok(mut change) = rx.recv() {
            loop {
                match rx.recv_timeout(Duration::from_millis(400)) {
                    Ok(next) => {
                        change.generation = next.generation;
                        change.requires_full_refresh |= next.requires_full_refresh;
                        change.index_only &= next.index_only;
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        emit(change);
                        break;
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        }
    });
    Ok(RepoWatch {
        watcher: new_watcher,
        repo_path,
        generation,
    })
}

/// Stop watching the currently watched repository.
#[tauri::command]
fn unwatch_repo(window: tauri::Window, watcher: tauri::State<'_, FsWatcherState>) {
    if let Ok(mut guard) = watcher.0.lock()
        && let Some(active) = guard.remove(window.label())
    {
        drop(active.watcher);
    }
}

#[tauri::command]
fn detect_desktop_environment() -> String {
    std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .to_lowercase()
}

#[tauri::command]
fn get_startup_action(state: tauri::State<'_, StartupState>) -> Option<ShellStartupAction> {
    state.0.lock().ok().and_then(|mut g| g.take())
}

#[tauri::command]
fn take_pending_clone_window_options(
    state: tauri::State<'_, PendingCloneWindowOptions>,
) -> Option<CloneWindowStartupOptions> {
    state.0.lock().ok().and_then(|mut g| g.take())
}

#[tauri::command]
fn open_repo_in_new_window(path: String) -> Result<(), String> {
    instance_coordinator::spawn_new_instance_open_repo(&path)
}

#[tauri::command]
async fn open_clone_window(
    options: CloneWindowStartupOptions,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    pending: tauri::State<'_, PendingCloneWindowOptions>,
) -> Result<(), String> {
    if matches!(options, CloneWindowStartupOptions::Copy(_))
        && !state.git_service.get_settings().enable_local_copy
    {
        return Err("localCopy.featureDisabled".to_string());
    }

    if let Some(existing) = app.get_webview_window("clone-repository") {
        {
            let mut guard = pending
                .0
                .lock()
                .map_err(|_| "Internal clone options state error".to_string())?;
            *guard = Some(options.clone());
        }
        drop(app.emit("clone-window-options-updated", ()));
        let _ = existing.show();
        let _ = existing.set_focus();
        return Ok(());
    }

    if let Some(owner) = instance_coordinator::find_sub_window_owner("clone-repository") {
        if instance_coordinator::send_command(
            owner.port,
            &instance_coordinator::CoordinatorCommand::OpenCloneWindow {
                options: options.clone(),
            },
        )
        .is_ok()
        {
            return Ok(());
        }
    }

    {
        let mut guard = pending
            .0
            .lock()
            .map_err(|_| "Internal clone options state error".to_string())?;
        *guard = Some(options);
    }

    window_manager::open_sub_window(
        app,
        "clone-repository".to_string(),
        "Clone Repository".to_string(),
        "clone.html".to_string(),
        520.0,
        640.0,
        false,
        false,
        state,
    )
    .await
}

/// Release builds use the GUI subsystem, so terminal output is lost unless the
/// process attaches to the console it was launched from. Attaching replaces the
/// standard handles, so redirected and piped ones are restored afterwards.
#[cfg(windows)]
fn attach_parent_console() {
    use windows::Win32::Storage::FileSystem::{FILE_TYPE_UNKNOWN, GetFileType};
    use windows::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE,
        SetStdHandle,
    };

    unsafe {
        let redirected = [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE].map(|stream| {
            let handle = GetStdHandle(stream).ok();
            (
                stream,
                handle.filter(|handle| GetFileType(*handle) != FILE_TYPE_UNKNOWN),
            )
        });
        if AttachConsole(ATTACH_PARENT_PROCESS).is_err() {
            return;
        }
        for (stream, handle) in redirected {
            if let Some(handle) = handle {
                drop(SetStdHandle(stream, handle));
            }
        }
    }
}

pub fn run() {
    let mut context = tauri::generate_context!();
    let outcome = shell::cli::parse_cli(std::env::args_os());

    #[cfg(windows)]
    if !matches!(outcome, CliOutcome::Launch(_)) {
        attach_parent_console();
    }

    let startup_action = match outcome {
        CliOutcome::Launch(action) => action,
        CliOutcome::Print(output) => {
            print!("{output}");
            return;
        }
        CliOutcome::Version => {
            println!(
                "gitmun {} ({})",
                context.package_info().version,
                env!("GITMUN_COMMIT_HASH")
            );
            return;
        }
        CliOutcome::Error(output) => {
            eprint!("{output}");
            std::process::exit(2);
        }
    };
    let standalone_action = startup_action
        .as_ref()
        .filter(|action| standalone::handles(&action.action))
        .cloned();
    if standalone_action.is_some() {
        context.config_mut().app.windows.clear();
    } else if let Some(action) = &startup_action {
        standalone::apply_handover(&mut context, action);
    }
    let startup_action_for_setup = startup_action.clone();

    #[cfg(target_os = "linux")]
    sanitize_linux_xdg_env();

    #[cfg(target_os = "linux")]
    apply_linux_appimage_webkit_workarounds();

    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_os::init())
        .manage(AppState {
            git_service: GitService::new(),
            avatar_service: Arc::new(avatar::AvatarService::new(
                AvatarProviderMode::default(),
                true,
            )),
            ai_extension: ai::AiExtensionState::new(),
        })
        .manage(CloneCancelFlag(Arc::new(AtomicBool::new(false))))
        .manage(Arc::new(git::commit_search::CommitSearchManager::default()))
        .manage(Arc::new(commands::signing_keys::GpgKeyListingManager::default()))
        .manage(LocalCopyOperation(Mutex::new(None)))
        .manage(FsWatcherState(Mutex::default()))
        .manage(StartupState(Mutex::new(startup_action)))
        .manage(PendingCloneWindowOptions(Mutex::new(None)))
        .setup(move |app| {
            if standalone_action.is_none() {
                register_msix_application_restart();
            }

            #[cfg(windows)]
            initialise_bundled_git_path(app);

            #[cfg(desktop)]
            app.handle()
                .plugin(tauri_plugin_updater::Builder::new().build())?;

            if let Ok(config_dir) = app.path().app_config_dir() {
                let state = app.state::<AppState>();
                state.ai_extension.initialise_chatgpt(config_dir.join("ai-chatgpt"));
                state
                    .git_service
                    .initialise_config(config_dir.join("config.toml"));

                // Sync avatar service with the loaded settings
                let settings = state.git_service.get_settings();
                state
                    .ai_extension
                    .load_structured_output_modes(&settings.extensions.ai.structured_output_modes);
                if let Some(main_window) = app.get_webview_window("main") {
                    window_manager::refresh_window_themes(app.handle(), &settings.theme_mode);

                    #[cfg(target_os = "linux")]
                    configure_linux_webkit_text_input(&main_window);

                    #[cfg(target_os = "windows")]
                    if crate::is_msix_build() {
                        let _ = main_window.show();
                        let _ = main_window.set_focus();
                    }
                }
                state.avatar_service.set_mode(settings.avatar_provider);
                state
                    .avatar_service
                    .set_try_platform_first(settings.try_platform_first);
            }

            if let Some(action) = standalone_action {
                instance_coordinator::init_standalone(app.handle(), &action.path)?;
                let handle = app.handle().clone();
                std::thread::spawn(move || standalone::launch(handle, action));
                return Ok(());
            }
            instance_coordinator::init(app.handle())?;

            if let Some(action) = startup_action_for_setup.as_ref() {
                if forward_reuse_window_action(action) {
                    instance_coordinator::deregister();
                    std::process::exit(0);
                }
            }

            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == "main" {
                if let tauri::WindowEvent::ThemeChanged(_) = event {
                    window_manager::refresh_system_theme(
                        window.app_handle().clone(),
                        window.state(),
                    );
                }
                if let tauri::WindowEvent::Focused(true) = event {
                    instance_coordinator::notify_focused();
                }
                if let tauri::WindowEvent::Destroyed = event {
                    instance_coordinator::main_window_closed();
                }
            }
            if let tauri::WindowEvent::Destroyed = event {
                if let Ok(mut watchers) = window.state::<FsWatcherState>().0.lock() {
                    watchers.remove(window.label());
                }
                window
                    .state::<Arc<git::commit_search::CommitSearchManager>>()
                    .cancel_window(window.label());
                window
                    .state::<Arc<commands::signing_keys::GpgKeyListingManager>>()
                    .cancel_window(window.label());
                instance_coordinator::unregister_sub_window(window.label().as_ref());
            }
        });

    builder
        .invoke_handler(tauri::generate_handler![
            ai::commands::get_ai_configuration,
            ai::commands::save_ai_configuration,
            ai::commands::set_ai_api_key,
            ai::commands::clear_ai_api_key,
            ai::commands::connect_openrouter,
            ai::commands::connect_chatgpt,
            ai::commands::disconnect_chatgpt,
            ai::commands::acknowledge_chatgpt_plan,
            ai::commands::grant_ai_consent,
            ai::commands::set_ai_repository_policy,
            ai::commands::get_ai_repository_policy,
            ai::commands::set_ai_privacy_settings,
            ai::commands::test_ai_connection,
            ai::commands::test_ai_connection_draft,
            ai::commands::discover_ai_models,
            ai::commands::discover_ai_models_draft,
            ai::commands::discover_ai_model_details_draft,
            ai::commands::delete_ai_profile,
            ai::commands::generate_ai_commit_message,
            ai::commands::generate_ai_commit_messages,
            ai::commands::cancel_ai_operation,
            ai::commands::get_ai_usage_history,
            ai::commands::clear_ai_usage_history,
            ai::commands::get_ai_commit_context_preview,
            ai::commands::get_ai_writing_context_preview,
            ai::commands::generate_ai_writing,
            ai::commands::get_ai_conflict_eligibilities,
            ai::commands::resolve_conflict_with_ai,
            ai::commands::regenerate_ai_conflict_regions,
            ai::commands::get_ai_conflict_context_preview,
            ai::commands::apply_ai_conflict_proposal,
            ai::commands::undo_ai_conflict_proposal,
            ai::commands::undo_ai_conflict_batch,
            commands::settings::get_settings,
            commands::settings::set_backend_mode,
            commands::settings::set_show_result_log,
            commands::settings::set_theme_mode,
            commands::settings::get_theme_bundle,
            commands::settings::set_ui_text_scale,
            commands::settings::set_wrap_diff_lines,
            commands::settings::set_row_striping,
            commands::settings::set_enable_local_copy,
            commands::settings::set_persistent_error_toasts,
            commands::settings::set_error_toast_clear_delay_ms,
            commands::settings::set_ai_commit_context_limit_kib,
            commands::settings::set_ai_conflict_context_limit_kib,
            commands::settings::set_ai_commit_message_max_tokens,
            commands::settings::set_ai_conflict_resolution_max_tokens,
            commands::settings::set_ai_commit_message_prompt,
            commands::settings::set_ai_conflict_resolution_prompt,
            commands::settings::set_panel_layout,
            commands::settings::set_confirm_revert,
            commands::settings::get_config_file_path,
            commands::settings::get_config_folder_path,
            commands::settings::get_build_version,
            commands::settings::get_commit_hash,
            commands::settings::get_app_update_channel,
            commands::settings::is_updater_enabled,
            commands::settings::check_for_app_update,
            commands::settings::download_and_install_app_update,
            commands::store_update::check_microsoft_store_update,
            commands::store_update::open_microsoft_store_update_page,
            commands::settings::get_global_diff_tool,
            commands::settings::get_global_diff_tool_path,
            commands::settings::get_global_default_branch,
            commands::settings::get_global_file_mode,
            commands::settings::get_global_pull_rebase,
            commands::settings::get_global_pull_ff,
            commands::settings::get_global_pull_autostash,
            commands::settings::get_global_fetch_prune,
            commands::settings::get_global_submodule_recurse,
            commands::settings::get_global_push_default,
            commands::settings::get_global_push_auto_setup_remote,
            commands::settings::get_global_core_editor,
            commands::settings::get_global_core_autocrlf,
            commands::settings::get_global_credential_helper,
            commands::settings::get_active_git_executable_path,
            commands::settings::get_active_git_version,
            commands::settings::get_global_gpg_program,
            commands::settings::get_global_gpg_program_path,
            commands::settings::set_global_diff_tool,
            commands::settings::set_global_default_branch,
            commands::settings::set_global_pull_rebase,
            commands::settings::set_global_pull_ff,
            commands::settings::set_global_pull_autostash,
            commands::settings::set_global_fetch_prune,
            commands::settings::set_global_submodule_recurse,
            commands::settings::set_global_push_default,
            commands::settings::set_global_push_auto_setup_remote,
            commands::settings::set_global_core_editor,
            commands::settings::set_global_core_autocrlf,
            commands::settings::set_global_credential_helper,
            commands::settings::set_global_file_mode,
            commands::settings::set_git_executable_path,
            commands::settings::set_gpg_keyserver_verification_enabled,
            commands::settings::set_global_gpg_program,
            commands::settings::set_avatar_provider,
            commands::settings::set_try_platform_first,
            commands::settings::set_default_clone_dir,
            commands::settings::set_commit_date_mode,
            commands::settings::set_push_follow_tags,
            commands::settings::set_commit_primary_action,
            commands::settings::set_commit_message_recommended_length,
            commands::settings::set_auto_check_for_updates_on_launch,
            commands::settings::set_auto_install_updates,
            commands::settings::set_auto_fetch_interval_minutes,
            commands::settings::set_update_endpoint,
            commands::settings::set_linux_graphics_mode,
            commands::settings::get_linux_terminal_options,
            commands::settings::set_linux_terminal_emulator,
            commands::settings::set_linux_terminal_custom_command,
            commands::settings::set_repo_open_behaviour,
            commands::history::get_commit_history,
            commands::history::start_commit_search,
            commands::history::continue_commit_search,
            commands::history::cancel_commit_search,
            commands::history::verify_commits,
            commands::history::merge_branch,
            commands::history::merge_abort,
            commands::history::rebase_start,
            commands::history::rebase_continue,
            commands::history::rebase_abort,
            commands::history::cherry_pick_start,
            commands::history::cherry_pick_continue,
            commands::history::cherry_pick_abort,
            commands::history::revert_commit_start,
            commands::history::revert_continue,
            commands::history::revert_abort,
            commands::history::reset,
            commands::history::conflict_accept_theirs,
            commands::history::conflict_accept_ours,
            commands::history::conflict_mark_resolved,
            commands::history::open_merge_tool,
            commands::recent_repositories::sync_recent_repositories,
            commands::repo::get_commit_markers,
            commands::repo::get_commit_files,
            commands::repo::get_commit_details,
            commands::repo::validate_repo_path,
            commands::repo::init_repo,
            commands::repo::get_repo_display_name,
            commands::repo::get_repo_open_locations,
            commands::repo::open_repo_location,
            commands::repo::clone_repo,
            commands::repo::local_copy_repo,
            commands::repo::path_is_nonempty_dir,
            commands::repo::cancel_clone,
            commands::repo::get_default_clone_dir,
            commands::repo::open_external_diff,
            commands::repo::open_working_tree_diff,
            commands::repo::check_patch_file,
            commands::repo::import_patch_file,
            commands::repo::export_patch_file,
            commands::repo::export_commit_patch_file,
            commands::repo::get_repo_diff_tool,
            commands::repo::analyze_pull,
            commands::repo::inspect_quick_pull,
            commands::repo::decide_quick_pull,
            commands::repo::pull_changes,
            commands::repo::pull_branch,
            commands::repo::pull_with_strategy,
            commands::repo::get_repo_status,
            commands::repo::get_numstat,
            commands::repo::stage_files,
            commands::repo::commit_changes,
            commands::repo::get_commit_message_recovery,
            commands::repo::get_diff,
            commands::repo::unstage_file,
            commands::repo::unstage_files,
            commands::repo::unstage_all,
            commands::repo::stage_all,
            commands::repo::stage_hunk,
            commands::repo::unstage_hunk,
            commands::repo::preview_discard,
            commands::repo::review_remote,
            commands::repo::discard_files,
            commands::repo::submodule_init,
            commands::repo::submodule_update,
            commands::repo::submodule_prepare_update,
            commands::repo::submodule_apply_update,
            commands::repo::submodule_sync,
            commands::repo::submodule_fetch,
            commands::repo::submodule_pull,
            commands::repo::fetch_remote,
            commands::repo::stash,
            commands::repo::list_stash_untracked_paths,
            commands::repo::stash_list,
            commands::repo::stash_apply,
            commands::repo::stash_pop,
            commands::repo::stash_drop,
            commands::repo::get_identity,
            commands::identity_keys::get_identity_signing_context,
            commands::identity_keys::import_ssh_public_key,
            commands::signing_keys::list_gpg_signing_keys,
            commands::signing_keys::cancel_gpg_signing_keys,
            commands::repo::set_identity,
            commands::repo::get_ssh_allowed_signer_status,
            commands::repo::add_ssh_signing_key_to_allowed_signers,
            commands::repo::push_changes,
            commands::repo::fetch_avatar,
            commands::branches::get_branches,
            commands::branches::get_worktrees,
            commands::worktrees::get_open_worktrees,
            commands::worktrees::get_worktree_status,
            commands::worktrees::lock_worktree,
            commands::worktrees::unlock_worktree,
            commands::worktrees::preview_remove_worktree,
            commands::worktrees::remove_worktree,
            commands::worktrees::preview_archive_worktrees,
            commands::worktrees::archive_worktrees,
            commands::worktrees::list_archived_worktrees,
            commands::worktrees::restore_worktree_registration,
            commands::worktrees::delete_worktree_archive,
            commands::branches::validate_worktree,
            commands::branches::create_worktree,
            commands::branches::switch_branch,
            commands::branches::set_branch_upstream,
            commands::branches::create_branch,
            commands::branches::delete_branch,
            commands::branches::rename_branch,
            commands::branches::get_tags,
            commands::branches::delete_tag,
            commands::branches::create_tag,
            commands::branches::push_tag,
            commands::branches::delete_remote_tag,
            commands::branches::delete_remote_branch,
            commands::branches::get_remotes,
            commands::branches::add_remote,
            commands::branches::remove_remote,
            commands::branches::rename_remote,
            commands::branches::set_remote_url,
            commands::branches::prune_remote,
            detect_desktop_environment,
            watch_repo,
            repo_change_generation,
            unwatch_repo,
            window_manager::open_sub_window,
            window_manager::show_window,
            window_manager::get_system_theme_hint,
            window_manager::refresh_system_theme,
            get_startup_action,
            commands::repo::shell_index_snapshot,
            commands::repo::shell_push,
            commands::repo::shell_commit_changes,
            standalone::open_shell_changes,
            standalone::shell_refresh,
            instance_coordinator::register_shell_target,
            open_clone_window,
            open_repo_in_new_window,
            take_pending_clone_window_options,
        ])
        .build(context)
        .expect("failed to run tauri application")
        .run(|_, event| match event {
            tauri::RunEvent::ExitRequested {
                api, code: None, ..
            } if standalone::busy() => api.prevent_exit(),
            tauri::RunEvent::Exit => instance_coordinator::deregister(),
            _ => {}
        });
}

#[cfg(test)]
mod tests {
    use super::{git_watch_path_is_relevant, requires_full_refresh};
    use std::path::Path;

    #[test]
    fn commit_refresh_only_covers_branch_history_and_status() {
        for path in [
            "index",
            "HEAD",
            "logs/HEAD",
            "refs/heads/main",
            "refs/remotes/origin/main",
        ] {
            assert!(!requires_full_refresh(Path::new(path)), "{path}");
        }
        for path in [
            "refs/tags/v1",
            "refs/stash",
            "logs/refs/stash",
            "packed-refs",
            "config",
            "config.worktree",
            "reftable/tables.list",
        ] {
            assert!(requires_full_refresh(Path::new(path)), "{path}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn watcher_distinguishes_commits_from_later_metadata_changes() {
        use std::time::Duration;
        let repo = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let output = crate::configured_git_command()
                .current_dir(repo.path())
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "-b", "main"]);
        let (send, receive) = std::sync::mpsc::channel();
        let watch = super::start_repo_watch(repo.path().to_str().unwrap().to_string(), move |event| {
            drop(send.send(event));
        })
        .unwrap();
        git(&[
            "-c",
            "user.email=test@gitmun.test",
            "-c",
            "user.name=Test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-m",
            "initial",
        ]);
        let commit = receive.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(commit.repo_path, watch.repo_path);
        assert!(!commit.requires_full_refresh);
        assert_eq!(
            commit.generation,
            watch.generation.load(super::Ordering::Acquire)
        );
        git(&["tag", "v1"]);
        git(&["update-ref", "refs/heads/feature", "HEAD"]);
        let later = receive.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(later.generation > commit.generation);
        assert!(later.requires_full_refresh);
    }

    #[test]
    fn git_watch_ignores_lock_files() {
        assert!(!git_watch_path_is_relevant(Path::new(
            r"C:\repo\.git\index.lock"
        )));
        assert!(!git_watch_path_is_relevant(Path::new(
            "/repo/.git/refs/heads/main.lock"
        )));
    }

    #[test]
    fn git_watch_ignores_object_database_writes() {
        assert!(!git_watch_path_is_relevant(Path::new(
            "/repo/.git/objects/ab/1234"
        )));
    }

    #[test]
    fn git_watch_keeps_real_state_changes() {
        assert!(git_watch_path_is_relevant(Path::new("/repo/.git/index")));
        assert!(git_watch_path_is_relevant(Path::new(
            "/repo/.git/refs/heads/main"
        )));
    }
}
