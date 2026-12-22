use crate::git::types::ThemeMode;
use tauri::webview::NewWindowResponse;
use tauri::{Manager, Theme};
use tauri_plugin_shell::ShellExt;

fn resolve_system_theme(app: &tauri::AppHandle) -> Theme {
    #[cfg(target_os = "linux")]
    if std::env::var_os("FLATPAK_ID").is_some() {
        if let Some(theme) = query_portal_color_scheme() {
            return if theme == "light" {
                Theme::Light
            } else {
                Theme::Dark
            };
        }
    }
    if let Some(window) = app.get_webview_window("main") {
        if let Ok(theme) = window.theme() {
            return theme;
        }
    }
    Theme::Dark
}

fn apply_window_theme(window: &tauri::WebviewWindow, theme_mode: &ThemeMode) {
    #[cfg(target_os = "windows")]
    {
        drop(window.set_theme(match theme_mode {
            ThemeMode::Light => Some(Theme::Light),
            ThemeMode::Dark => Some(Theme::Dark),
            ThemeMode::System => None,
        }));
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (window, theme_mode);
    }
}

pub(crate) fn refresh_window_themes(app: &tauri::AppHandle, mode: &ThemeMode) {
    let windows = app.webview_windows();
    // Clear forced themes before reading the main window's system appearance.
    for window in windows.values() {
        apply_window_theme(window, mode);
    }
    let theme = crate::theme::theme_for_mode(app, mode, resolve_system_theme(app));
    let background = crate::theme::background_colour(&theme);
    let script = theme_script(&theme);
    for window in windows.values() {
        drop(window.set_background_color(Some(background)));
        drop(window.eval(&script));
    }
}

#[tauri::command]
pub fn refresh_system_theme(app: tauri::AppHandle, state: tauri::State<'_, crate::AppState>) {
    if state.git_service.get_settings().theme_mode == ThemeMode::System {
        refresh_window_themes(&app, &ThemeMode::System);
    }
}

fn theme_script(theme: &crate::theme::ThemeDefinition) -> String {
    r#"
      (() => {
          const html = document.documentElement;
          if (!html) return;
          html.dataset.theme = "__GITMUN_THEME__";
          "__GITMUN_THEME_CSS__".split(";").forEach((declaration) => {
            if (!declaration) return;
            const separator = declaration.indexOf(":");
            if (separator <= 0) return;
            html.style.setProperty(
              declaration.slice(0, separator),
              declaration.slice(separator + 1)
            );
          });
      })();
    "#
    .replace("__GITMUN_THEME__", &js_string_value(&theme.mode))
    .replace(
        "__GITMUN_THEME_CSS__",
        &js_string_value(&crate::theme::css_variables(theme)),
    )
}

fn initial_theme_injection_script(
    theme: &crate::theme::ThemeDefinition,
    text_scale: f64,
) -> String {
    theme_script(theme)
        + &r#"
      (() => {
        document.documentElement?.style.setProperty("--text-scale", "__GITMUN_TEXT_SCALE__");
        try {
          const handler = (event) => {
            if (
              event.target &&
              typeof event.target.closest === "function" &&
              event.target.closest("[data-allow-native-context-menu='true']")
            ) {
              return;
            }
            event.preventDefault();
          };
          window.addEventListener("contextmenu", handler, true);
        } catch (_) {}
      })();
    "#
        .replace("__GITMUN_TEXT_SCALE__", &settings_text_scale(text_scale))
}

fn settings_text_scale(text_scale: f64) -> String {
    crate::git::types::Settings::normalised_ui_text_scale(text_scale).to_string()
}

fn js_string_value(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn centred_sub_window_position(
    app: &tauri::AppHandle,
    width: f64,
    height: f64,
) -> Option<(f64, f64)> {
    let main_window = app.get_webview_window("main")?;
    let scale_factor = main_window.scale_factor().ok()?;
    let outer_position = main_window.outer_position().ok()?;
    let outer_size = main_window.outer_size().ok()?;
    let inner_size = main_window.inner_size().ok()?;

    let main_x = outer_position.x as f64 / scale_factor;
    let main_y = outer_position.y as f64 / scale_factor;
    let main_width = outer_size.width as f64 / scale_factor;
    let main_height = outer_size.height as f64 / scale_factor;

    // Use the main window's current decoration thickness to better estimate
    // the child window's outer frame on the active platform.
    let decoration_width = outer_size.width.saturating_sub(inner_size.width) as f64 / scale_factor;
    let decoration_height =
        outer_size.height.saturating_sub(inner_size.height) as f64 / scale_factor;

    let child_outer_width = width + decoration_width;
    let child_outer_height = height + decoration_height;

    Some((
        (main_x + (main_width - child_outer_width) / 2.0).round(),
        (main_y + (main_height - child_outer_height) / 2.0).round(),
    ))
}

fn should_open_url_externally(url: &url::Url) -> bool {
    matches!(url.scheme(), "http" | "https") && url.host_str() != Some("tauri.localhost")
}

#[allow(deprecated)]
fn open_url_in_system_browser(app: &tauri::AppHandle, url: &url::Url) {
    let _ = app.shell().open(url.to_string(), None);
}

#[tauri::command]
pub async fn open_sub_window(
    app: tauri::AppHandle,
    label: String,
    title: String,
    path: String,
    width: f64,
    height: f64,
    resizable: bool,
    show_immediately: bool,
    state: tauri::State<'_, crate::AppState>,
) -> Result<(), String> {
    let settings = state.git_service.get_settings();
    let theme =
        crate::theme::theme_for_mode(&app, &settings.theme_mode, resolve_system_theme(&app));
    let background_colour = crate::theme::background_colour(&theme);

    if let Some(existing) = app.get_webview_window(&label) {
        drop(existing.set_background_color(Some(background_colour)));
        apply_window_theme(&existing, &settings.theme_mode);
        #[cfg(target_os = "linux")]
        crate::configure_linux_webkit_text_input(&existing);
        let _ = existing.show();
        let _ = existing.set_focus();
        return Ok(());
    }

    if let Some(owner) = crate::instance_coordinator::find_sub_window_owner(&label) {
        if crate::instance_coordinator::send_command(
            owner.port,
            &crate::instance_coordinator::CoordinatorCommand::FocusWindow {
                label: label.clone(),
            },
        )
        .is_ok()
        {
            return Ok(());
        }
    }

    let mut builder =
        tauri::WebviewWindowBuilder::new(&app, &label, tauri::WebviewUrl::App(path.clone().into()))
            .title(title)
            .inner_size(width, height)
            .resizable(resizable)
            .decorations(true)
            .closable(true)
            .minimizable(true)
            .maximizable(false)
            .focused(show_immediately)
            .visible(show_immediately)
            .background_color(background_colour)
            .initialization_script(initial_theme_injection_script(
                &theme,
                settings.ui_text_scale,
            ));

    if label == "attributions" {
        let app_handle_for_navigation = app.clone();
        let app_handle_for_new_window = app.clone();
        builder = builder
            .on_navigation(move |url| {
                if should_open_url_externally(url) {
                    open_url_in_system_browser(&app_handle_for_navigation, url);
                    false
                } else {
                    true
                }
            })
            .on_new_window(move |url, _features| {
                if should_open_url_externally(&url) {
                    open_url_in_system_browser(&app_handle_for_new_window, &url);
                }
                NewWindowResponse::Deny
            });
    }

    if let Some((x, y)) = centred_sub_window_position(&app, width, height) {
        builder = builder.position(x, y);
    }

    let window = builder.build().map_err(|e| e.to_string())?;
    apply_window_theme(&window, &settings.theme_mode);

    #[cfg(target_os = "linux")]
    {
        let window_for_resize = window.clone();
        window
            .run_on_main_thread(move || {
                use gtk::prelude::GtkWindowExt;

                if let Ok(gtk_window) = window_for_resize.gtk_window() {
                    // Apply this before mapping so KWin lays out the title-bar
                    // buttons before Tao's first configure event.
                    gtk_window.set_resizable(resizable);
                }
            })
            .map_err(|e| e.to_string())?;
        crate::configure_linux_webkit_text_input(&window);
    }

    crate::instance_coordinator::register_sub_window(&label);
    // WebView2 on Windows can fail to navigate when the window is created
    // from the backend - the WebView2 controller initialises asynchronously
    // and the initial URL set via WebviewUrl::App may be lost. Eval calls
    // are queued internally until the controller is ready, so this reliably
    // kicks off navigation once WebView2 is initialised.
    #[cfg(target_os = "windows")]
    {
        let navigate_js = format!(
            "if (window.location.href === 'about:blank') {{ window.location.href = 'http://tauri.localhost/{}'; }}",
            path
        );
        drop(window.eval(&navigate_js));
    }

    Ok(())
}

/// Called by the frontend once React has rendered. Shows and focuses the
/// window - Rust shows the window directly, avoiding the IPC-latency issues
/// that plagued the JS `getCurrentWindow().show()` approach.
///
/// Works for both secondary windows and the main window.
#[tauri::command]
pub fn show_window(
    app: tauri::AppHandle,
    label: String,
    state: tauri::State<'_, crate::AppState>,
) -> Result<(), String> {
    let settings = state.git_service.get_settings();
    let theme =
        crate::theme::theme_for_mode(&app, &settings.theme_mode, resolve_system_theme(&app));
    let background_colour = crate::theme::background_colour(&theme);

    if let Some(window) = app.get_webview_window(&label) {
        drop(window.set_background_color(Some(background_colour)));
        apply_window_theme(&window, &settings.theme_mode);

        window.show().map_err(|e| e.to_string())?;

        #[cfg(target_os = "linux")]
        {
            // Hidden Tao windows reject focus until their first draw, so enable
            // it before presenting. KWin also needs present() to attach its
            // interactive server-side decorations.
            if let Ok(gtk_win) = window.gtk_window() {
                use gtk::prelude::GtkWindowExt;
                gtk_win.set_accept_focus(true);
                gtk_win.present();
            }
        }

        window.set_focus().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn query_portal_color_scheme() -> Option<&'static str> {
    // xdg-desktop-portal Settings.Read returns (<uint32 N>,)
    // 0 = no preference, 1 = prefer dark, 2 = prefer light
    let output = std::process::Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--dest",
            "org.freedesktop.portal.Desktop",
            "--object-path",
            "/org/freedesktop/portal/desktop",
            "--method",
            "org.freedesktop.portal.Settings.Read",
            "org.freedesktop.appearance",
            "color-scheme",
        ])
        .output()
        .ok()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    if stdout.contains("uint32 1") {
        Some("dark")
    } else if stdout.contains("uint32 2") {
        Some("light")
    } else {
        None
    }
}

#[tauri::command]
pub fn get_system_theme_hint(app: tauri::AppHandle) -> String {
    match resolve_system_theme(&app) {
        Theme::Light => "light".to_string(),
        _ => "dark".to_string(),
    }
}
