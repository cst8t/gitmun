use crate::shell::{ContextAction, cli::ShellStartupAction, operations};
use crate::{AppState, instance_coordinator, window_manager};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::{
    LazyLock, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use tauri::Manager;
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

static ACTIVE: AtomicUsize = AtomicUsize::new(0);
static OPENING: Mutex<()> = Mutex::new(());
static COPY: LazyLock<serde_json::Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../src/i18n/locales/en/shell.json"))
        .expect("shell locale")
});

pub fn busy() -> bool {
    ACTIVE.load(Ordering::Acquire) != 0
}

pub fn handles(action: &ContextAction) -> bool {
    matches!(
        action,
        ContextAction::Push | ContextAction::Update | ContextAction::Add | ContextAction::Commit
    )
}

fn message(detail: &str) -> &str {
    detail
        .strip_prefix("shell.")
        .and_then(|key| COPY[key].as_str())
        .unwrap_or(detail)
}

#[tauri::command]
pub async fn shell_refresh(app: tauri::AppHandle, repo_path: String) {
    drop(
        tauri::async_runtime::spawn_blocking(move || {
            instance_coordinator::broadcast_refresh(&app, &repo_path)
        })
        .await,
    );
}

#[tauri::command]
pub fn open_shell_changes(
    repo_path: String,
    path: Option<String>,
    staged: bool,
) -> Result<(), String> {
    let mut command =
        std::process::Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    command.args(["--new-window", "open", "--", &repo_path]);
    command.env_remove("GITMUN_CHANGES_FILE");
    if let Some(file) = path {
        command
            .env("GITMUN_CHANGES_FILE", file)
            .env("GITMUN_CHANGES_STAGED", staged.to_string());
    }
    command.spawn().map_err(|e| e.to_string())?;
    Ok(())
}

pub fn apply_handover(context: &mut tauri::Context<tauri::Wry>, action: &ShellStartupAction) {
    if action.action != ContextAction::OpenRepo {
        return;
    }
    let Ok(file) = std::env::var("GITMUN_CHANGES_FILE") else {
        return;
    };
    if file.is_empty()
        || !Path::new(&file)
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
    {
        return;
    }
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("changes", &action.path)
        .append_pair("file", &file)
        .append_pair(
            "staged",
            &std::env::var("GITMUN_CHANGES_STAGED").unwrap_or_default(),
        )
        .finish();
    if let Some(main) = context
        .config_mut()
        .app
        .windows
        .iter_mut()
        .find(|window| window.label == "main")
    {
        main.url = tauri::WebviewUrl::App(format!("index.html?{query}").into());
    }
}

#[cfg(target_os = "linux")]
fn notify(title: &str, body: &str) -> bool {
    std::process::Command::new("notify-send")
        .args([
            "--app-name=Gitmun",
            "--icon=com.cst8t.gitmun",
            "--",
            title,
            body,
        ])
        .status()
        .is_ok_and(|status| status.success())
}

#[cfg(windows)]
fn notify(title: &str, body: &str) -> bool {
    use windows::{
        Data::Xml::Dom::XmlDocument,
        UI::Notifications::{ToastNotification, ToastNotificationManager},
        core::HSTRING,
    };
    let show = || -> windows::core::Result<()> {
        let escape = |s: &str| {
            s.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
        };
        let xml = XmlDocument::new()?;
        xml.LoadXml(&HSTRING::from(format!("<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual></toast>", escape(title), escape(body))))?;
        let notifier = if crate::is_msix_build() {
            ToastNotificationManager::CreateToastNotifier()?
        } else {
            ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from("com.cst8t.gitmun"))?
        };
        notifier.Show(&ToastNotification::CreateToastNotification(&xml)?)
    };
    show().is_ok()
}

#[cfg(not(any(windows, target_os = "linux")))]
fn notify(_title: &str, _body: &str) -> bool {
    false
}

fn report(app: &tauri::AppHandle, repo: &str, title: &str, result: Result<String, String>) -> bool {
    match result {
        Ok(detail) => {
            let text = message(&detail);
            println!("{text}");
            if !notify(title, text) {
                app.dialog().message(text).title(title).blocking_show();
            }
            true
        }
        Err(error) => {
            let text = message(&error);
            eprintln!("{text}");
            if app
                .dialog()
                .message(text)
                .title(title)
                .kind(MessageDialogKind::Error)
                .buttons(MessageDialogButtons::OkCancelCustom(
                    message("shell.openInGitmun").into(),
                    message("shell.close").into(),
                ))
                .blocking_show()
            {
                if let Err(error) = open_shell_changes(repo.to_owned(), None, false) {
                    app.dialog()
                        .message(error)
                        .title(title)
                        .kind(MessageDialogKind::Error)
                        .blocking_show();
                }
            }
            false
        }
    }
}

fn changes(app: &tauri::AppHandle, repo: &str, label: String) -> Result<(), String> {
    let _opening = OPENING.lock().map_err(|_| "shell.repositoryBusy")?;
    if let Some(window) = app.get_webview_window(&label) {
        drop(window.unminimize());
        return window_manager::show_window(app.clone(), label, app.state());
    }
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("repo", repo)
        .finish();
    tauri::async_runtime::block_on(window_manager::open_sub_window(
        app.clone(),
        label.clone(),
        message("shell.commitTitle").into(),
        format!("standalone.html?{query}"),
        520.,
        680.,
        true,
        false,
        app.state(),
    ))?;
    let window = app
        .get_webview_window(&label)
        .ok_or("shell.forwardFailed")?;
    drop(window.set_min_size(Some(tauri::LogicalSize::new(420., 440.))));
    let repository = repo.to_owned();
    window.on_window_event(move |event| {
        if matches!(event, tauri::WindowEvent::Destroyed) {
            instance_coordinator::release_standalone_commit(&repository);
        }
    });
    Ok(())
}

pub fn dispatch(app: &tauri::AppHandle, action: ShellStartupAction) -> bool {
    ACTIVE.fetch_add(1, Ordering::AcqRel);
    let repo = &action.path;
    let name = Path::new(repo)
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    let title = format!("Gitmun · {name}");
    let success = if action.action == ContextAction::Commit {
        let label = format!("changes-{:x}", Sha256::digest(repo.as_bytes()));
        instance_coordinator::retain_standalone_commit(repo);
        match changes(app, repo, label.clone()) {
            Ok(()) => true,
            Err(error) => {
                if app.get_webview_window(&label).is_none() {
                    instance_coordinator::release_standalone_commit(repo);
                }
                report(app, repo, &title, Err(error))
            }
        }
    } else {
        let progress = match action.action {
            ContextAction::Push => "shell.push",
            ContextAction::Update => "shell.update",
            _ => "shell.add",
        };
        let (finished, pending) = std::sync::mpsc::channel::<()>();
        let progress_title = title.clone();
        std::thread::spawn(move || {
            if matches!(
                pending.recv_timeout(std::time::Duration::from_secs(3)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ) {
                notify(&progress_title, message(progress));
            }
        });
        let result = operations::execute(&app.state::<AppState>().git_service, &action);
        drop(finished);
        instance_coordinator::broadcast_refresh(app, repo);
        report(app, repo, &title, result)
    };
    ACTIVE.fetch_sub(1, Ordering::AcqRel);
    success
}

pub fn launch(app: tauri::AppHandle, action: ShellStartupAction) {
    let success = match instance_coordinator::forward_standalone(&action) {
        Some(Ok(success)) => success,
        Some(Err(error)) => {
            eprintln!("{error}");
            report(
                &app,
                &action.path,
                "Gitmun",
                Err("shell.forwardFailed".into()),
            )
        }
        None => dispatch(&app, action),
    };
    if app.webview_windows().is_empty() {
        app.exit(i32::from(!success));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_direct_actions_skip_main_window_creation() {
        use ContextAction::*;
        for action in [Push, Update, Commit, Add] {
            assert!(handles(&action));
        }
        for action in [OpenRepo, Log, CloneRepo, LocalCopyRepo, InitialiseRepo] {
            assert!(!handles(&action));
        }
    }

    #[test]
    fn reports_shell_codes_without_replacing_git_diagnostics() {
        assert_eq!(message("shell.noUpstream"), COPY["noUpstream"]);
        assert_eq!(message("remote rejected push"), "remote rejected push");
    }
}
