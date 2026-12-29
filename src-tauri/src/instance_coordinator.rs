use crate::git::worktrees::{canonical, resolved};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{Emitter, Manager};

const HEARTBEAT_SECS: u64 = 20;

const STALE_SECS: u64 = 90;

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn new_instance_id() -> String {
    format!("{}-{}", std::process::id(), now_millis())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstanceInfo {
    pub instance_id: String,
    pub pid: u32,
    pub port: u16,
    #[serde(default)]
    pub last_seen: u64,
    pub last_focused: u64,
    pub started_at: u64,
    pub sub_windows: Vec<String>,
    #[serde(default)]
    shell_ready: bool,
    #[serde(default)]
    repository: Option<std::path::PathBuf>,
    #[serde(default)]
    standalone: bool,
    #[serde(default)]
    credential: String,
    #[serde(default)]
    commit_repositories: Vec<std::path::PathBuf>,
}

impl InstanceInfo {
    fn last_seen_at(&self) -> u64 {
        if self.last_seen == 0 {
            self.last_focused.max(self.started_at)
        } else {
            self.last_seen
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct InstanceRegistry {
    instances: HashMap<String, InstanceInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "camelCase")]
pub enum CoordinatorCommand {
    StandaloneAction {
        credential: String,
        action: crate::shell::cli::ShellStartupAction,
    },
    RepositoryUpdated {
        credential: String,
        path: String,
    },
    ShellAction {
        action: crate::shell::cli::ShellStartupAction,
    },
    OpenRepo {
        path: String,
    },
    InitialiseRepo {
        path: String,
    },
    CloneHere {
        options: crate::shell::cli::CloneStartupOptions,
    },
    OpenCloneWindow {
        options: crate::shell::cli::CloneWindowStartupOptions,
    },
    FocusWindow {
        label: String,
    },
    SettingsUpdated,
    Ping,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CoordinatorReply {
    ok: bool,
    message: String,
}

#[derive(Debug, Clone)]
struct CoordinatorHandle {
    instance_id: String,
    registry_path: std::path::PathBuf,
    port: u16,
    credential: String,
    standalone: bool,
    claims: Arc<Mutex<Claims>>,
}

#[derive(Debug, Serialize, Deserialize)]
struct LiveWindow {
    id: String,
    repository: Option<std::path::PathBuf>,
    commits: Vec<std::path::PathBuf>,
}

#[derive(Debug, Default)]
struct Claims {
    repository: Option<std::path::PathBuf>,
    commits: Vec<std::path::PathBuf>,
    released: Vec<std::path::PathBuf>,
    ready: bool,
    closed: bool,
    retired: bool,
    lease: Option<tempfile::NamedTempFile>,
}

const LIVE: &str = "gitmun-live-";

static COORDINATOR: std::sync::OnceLock<Mutex<CoordinatorHandle>> = std::sync::OnceLock::new();

fn with_handle<F, R>(f: F) -> Result<R, String>
where
    F: FnOnce(&CoordinatorHandle) -> Result<R, String>,
{
    let guard = COORDINATOR
        .get()
        .ok_or_else(|| "Coordinator not initialised".to_string())?;
    let handle = guard
        .lock()
        .map_err(|_| "Coordinator lock poisoned".to_string())?;
    f(&handle)
}

fn read_registry(path: &std::path::Path) -> Result<InstanceRegistry, String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    serde_json::from_slice(&data).map_err(|e| e.to_string())
}

fn write_registry(path: &std::path::Path, reg: &InstanceRegistry) -> Result<(), String> {
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let json = serde_json::to_string(reg).map_err(|e| e.to_string())?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(|e| e.to_string())?;
    }
    file.write_all(json.as_bytes()).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())?;
    Ok(())
}

fn with_registry_lock<F, R>(path: &std::path::Path, f: F) -> Result<R, String>
where
    F: FnOnce() -> Result<R, String>,
{
    let lock_path = path.with_extension("lock");
    let lock_file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .open(&lock_path)
        .map_err(|e| e.to_string())?;
    lock_file.lock().map_err(|e| e.to_string())?;
    let result = f();
    drop(lock_file.unlock());
    result
}

/// Read the registry for an update. The caller must hold the registry lock.
fn load_registry(path: &std::path::Path) -> Result<InstanceRegistry, String> {
    let data = match std::fs::read(path) {
        Ok(data) => data,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(InstanceRegistry {
                instances: HashMap::new(),
            });
        }
        Err(error) => return Err(error.to_string()),
    };
    if let Ok(registry) = serde_json::from_slice(&data) {
        return Ok(registry);
    }
    // Live leases block worktree changes until every open window has registered again.
    std::fs::rename(path, path.with_extension("damaged")).map_err(|e| e.to_string())?;
    Ok(InstanceRegistry {
        instances: HashMap::new(),
    })
}

fn mutate_registry<F>(f: F)
where
    F: FnOnce(&mut InstanceRegistry),
{
    let path = match with_handle(|h| Ok(h.registry_path.clone())) {
        Ok(p) => p,
        Err(_) => return,
    };
    drop(with_registry_lock(&path, || {
        let mut reg = load_registry(&path)?;
        f(&mut reg);
        write_registry(&path, &reg)
    }));
}

pub fn init(app_handle: &tauri::AppHandle) -> Result<(), String> {
    init_inner(app_handle, None)
}

pub fn init_standalone(app_handle: &tauri::AppHandle, repo: &str) -> Result<(), String> {
    init_inner(app_handle, Some(std::path::PathBuf::from(repo)))
}

fn init_inner(
    app_handle: &tauri::AppHandle,
    repository: Option<std::path::PathBuf>,
) -> Result<(), String> {
    let config_dir = app_handle
        .path()
        .app_config_dir()
        .map_err(|e| format!("config dir: {e}"))?;
    std::fs::create_dir_all(&config_dir).map_err(|e| format!("create config dir: {e}"))?;

    let registry_path = config_dir.join("instance-registry.json");
    let instance_id = new_instance_id();

    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("bind: {e}"))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("nonblocking: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("local addr: {e}"))?
        .port();

    let mut random = [0u8; 32];
    getrandom::fill(&mut random).map_err(|e| format!("coordinator credentials: {e}"))?;
    let credential = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let handle = CoordinatorHandle {
        instance_id: instance_id.clone(),
        registry_path,
        port,
        credential,
        standalone: repository.is_some(),
        claims: Arc::new(Mutex::new(Claims {
            repository,
            ..Default::default()
        })),
    };

    COORDINATOR
        .set(Mutex::new(handle.clone()))
        .map_err(|_| "Already initialised".to_string())?;

    drop(register_self(&handle));

    let app = app_handle.clone();
    thread::spawn(move || accept_loop(listener, app));

    let hb_handle = handle;
    thread::spawn(move || heartbeat_loop(hb_handle));

    prune_stale();

    Ok(())
}

pub fn main_window_closed() {
    update_claims(|claims| {
        claims.closed = true;
        claims.ready = false;
        claims.repository = None;
    });
}

fn retire(handle: &CoordinatorHandle) {
    if let Ok(mut claims) = handle.claims.lock() {
        claims.retired = true;
        // Statics are never dropped, so the lease file must be removed here.
        claims.lease = None;
    }
}

pub fn deregister() {
    if let Ok(handle) = with_handle(|h| Ok(h.clone())) {
        retire(&handle);
    }
    mutate_registry(|reg| {
        if let Ok(handle) = with_handle(|h| Ok(h.instance_id.clone())) {
            reg.instances.remove(&handle);
            let our_pid = std::process::id();
            reg.instances.retain(|_, info| info.pid != our_pid);
        }
    });
}

fn heartbeat_loop(handle: CoordinatorHandle) {
    loop {
        thread::sleep(Duration::from_secs(HEARTBEAT_SECS));
        drop(register_self(&handle));
    }
}

fn update_claims(change: impl FnOnce(&mut Claims)) {
    if let Ok(handle) = with_handle(|h| Ok(h.clone())) {
        drop(publish(&handle, Some(change)));
    }
}

fn register_self(handle: &CoordinatorHandle) -> Result<(), String> {
    publish(handle, None::<fn(&mut Claims)>)
}

fn publish(
    handle: &CoordinatorHandle,
    change: Option<impl FnOnce(&mut Claims)>,
) -> Result<(), String> {
    let mut claims = handle.claims.lock().map_err(|e| e.to_string())?;
    if claims.retired {
        return Ok(());
    }
    let changed = change.is_some();
    if let Some(change) = change {
        change(&mut claims);
    }
    // Advertise the new checkout even if the registry lock cannot be opened.
    if changed || claims.lease.is_none() {
        let mut lease = tempfile::Builder::new()
            .prefix(LIVE)
            .tempfile_in(handle.registry_path.parent().ok_or("registry directory")?)
            .map_err(|e| e.to_string())?;
        serde_json::to_writer(
            &mut lease,
            &LiveWindow {
                id: handle.instance_id.clone(),
                repository: claims.repository.clone(),
                commits: claims.commits.clone(),
            },
        )
        .map_err(|e| e.to_string())?;
        lease.as_file().lock_shared().map_err(|e| e.to_string())?;
        claims.lease = Some(lease);
    }
    with_registry_lock(&handle.registry_path, || {
        let now = now_millis();
        let mut reg = load_registry(&handle.registry_path)?;
        let is_new = !reg.instances.contains_key(&handle.instance_id);
        let previous = reg.instances.get(&handle.instance_id);
        let last_focused = previous.map(|info| info.last_focused).unwrap_or(now);
        let started_at = previous.map(|info| info.started_at).unwrap_or(now);
        let sub_windows = previous
            .map(|info| info.sub_windows.clone())
            .unwrap_or_default();

        let mut commits = claims.commits.clone();
        if let Some(previous) = previous {
            for path in &previous.commit_repositories {
                if !claims.released.contains(path) && !commits.contains(path) {
                    commits.push(path.clone());
                }
            }
        }
        reg.instances.insert(
            handle.instance_id.clone(),
            InstanceInfo {
                instance_id: handle.instance_id.clone(),
                pid: std::process::id(),
                port: handle.port,
                last_seen: now,
                last_focused: if is_new { now } else { last_focused },
                started_at,
                shell_ready: claims.ready,
                repository: claims.repository.clone(),
                standalone: handle.standalone || claims.closed,
                credential: handle.credential.clone(),
                commit_repositories: commits,
                sub_windows,
            },
        );
        write_registry(&handle.registry_path, &reg)?;
        claims.released.clear();
        Ok(())
    })
}

fn prune_stale() {
    let cutoff = now_millis().saturating_sub(STALE_SECS * 1000);
    mutate_registry(|reg| {
        reg.instances
            .retain(|_, info| info.last_seen_at() >= cutoff || info.started_at >= cutoff);
    });
    if let Ok(path) = with_handle(|h| Ok(h.registry_path.clone()))
        && let Some(dir) = path.parent()
    {
        remove_dead_leases(dir, Duration::from_secs(STALE_SECS));
    }
}

/// Remove leases left by a crash. Recent files may belong to a window that is still locking one.
fn remove_dead_leases(dir: &std::path::Path, minimum_age: Duration) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry.file_name().to_string_lossy().starts_with(LIVE)
            || !entry
                .metadata()
                .and_then(|meta| meta.modified())
                .is_ok_and(|time| time.elapsed().is_ok_and(|age| age >= minimum_age))
        {
            continue;
        }
        let dead = std::fs::File::options()
            .read(true)
            .write(true)
            .open(entry.path())
            .is_ok_and(|file| file.try_lock().is_ok());
        if dead {
            drop(std::fs::remove_file(entry.path()));
        }
    }
}

fn accept_loop(listener: TcpListener, app_handle: tauri::AppHandle) {
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                let app = app_handle.clone();
                thread::spawn(move || handle_connection(stream, app));
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(150));
            }
            Err(_) => {
                thread::sleep(Duration::from_millis(500));
            }
        }
    }
}

fn handle_connection(mut stream: TcpStream, app: tauri::AppHandle) {
    drop(stream.set_read_timeout(Some(Duration::from_secs(2))));
    let mut raw = Vec::new();
    let mut buffer = [0u8; 4096];
    let (header_end, content_length) = loop {
        let count = match stream.read(&mut buffer) {
            Ok(count) if count > 0 => count,
            _ => return,
        };
        raw.extend_from_slice(&buffer[..count]);
        if raw.len() > 1024 * 1024 {
            respond(&mut stream, 413, "Request too large");
            return;
        }
        if let Some(end) = raw.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
            let headers = String::from_utf8_lossy(&raw[..end]);
            if !headers
                .lines()
                .next()
                .is_some_and(|line| line.starts_with("POST / HTTP/1."))
                || headers
                    .lines()
                    .any(|line| line.to_ascii_lowercase().starts_with("origin:"))
            {
                respond(&mut stream, 403, "Forbidden");
                return;
            }
            let length = headers.lines().find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            });
            let Some(length) = length.filter(|length| *length <= 1024 * 1024) else {
                respond(&mut stream, 400, "Invalid content length");
                return;
            };
            break (end + 4, length);
        }
    };
    while raw.len() < header_end + content_length {
        let count = match stream.read(&mut buffer) {
            Ok(count) if count > 0 => count,
            _ => return,
        };
        raw.extend_from_slice(&buffer[..count]);
    }
    let body = &raw[header_end..header_end + content_length];

    let cmd: CoordinatorCommand = match serde_json::from_slice(body) {
        Ok(c) => c,
        Err(e) => {
            respond(&mut stream, 400, &format!("Bad JSON: {e}"));
            return;
        }
    };

    let standalone = matches!(&cmd, CoordinatorCommand::StandaloneAction { credential, .. } if valid_credential(credential));
    let (ok, msg) = process_command(cmd, &app);
    respond(&mut stream, if ok { 200 } else { 500 }, &msg);
    drop(stream);
    if standalone
        && !crate::standalone::busy()
        && app.webview_windows().is_empty()
        && with_handle(|handle| Ok(!handle.standalone)).unwrap_or(false)
    {
        app.exit(0);
    }
}

fn process_command(cmd: CoordinatorCommand, app: &tauri::AppHandle) -> (bool, String) {
    match cmd {
        CoordinatorCommand::StandaloneAction { credential, action } => {
            if !valid_credential(&credential) || !valid_standalone_action(&action) {
                return (false, "invalid standalone action".into());
            }
            let ok = crate::standalone::dispatch(app, action);
            (ok, if ok { "ok" } else { "action failed" }.into())
        }
        CoordinatorCommand::RepositoryUpdated { credential, path } => {
            if !valid_credential(&credential) {
                return (false, "invalid credential".into());
            }
            drop(app.emit("shell-refresh", path));
            (true, "ok".into())
        }
        CoordinatorCommand::ShellAction { action } => {
            use crate::shell::ContextAction;
            let valid_action = matches!(action.action, ContextAction::Log);
            let root = std::path::Path::new(&action.path);
            let valid_root = root.is_absolute()
                && crate::shell::cli::repository_root(root)
                    .is_ok_and(|resolved| dunce::simplified(&resolved) == dunce::simplified(root));
            let valid_paths = action.paths.is_none();
            if !valid_action || !valid_root || !valid_paths {
                return (false, "invalid shell action".into());
            }
            let Some(window) = app.get_webview_window("main") else {
                return (false, "window not found".into());
            };
            if app.emit("instance-shell-action", action).is_err() {
                return (false, "shell action failed".into());
            }
            drop(window.show());
            drop(window.unminimize());
            drop(window.set_focus());
            (true, "ok".into())
        }
        CoordinatorCommand::OpenRepo { path } => {
            drop(app.emit("instance-open-repo", path.clone()));
            (true, path)
        }
        CoordinatorCommand::InitialiseRepo { path } => {
            drop(app.emit("instance-initialise-repo", path.clone()));
            (true, path)
        }
        CoordinatorCommand::CloneHere { options } => {
            if options.start_clone
                || options.destination.is_some()
                || options.parent_directory.is_none()
            {
                return (false, "invalid clone parent".into());
            }
            match tauri::async_runtime::block_on(crate::open_clone_window(
                crate::shell::cli::CloneWindowStartupOptions::Clone(options),
                app.clone(),
                app.state(),
                app.state(),
            )) {
                Ok(()) => (true, "ok".into()),
                Err(error) => (false, error),
            }
        }
        CoordinatorCommand::OpenCloneWindow { options } => {
            if matches!(
                options,
                crate::shell::cli::CloneWindowStartupOptions::Copy(_)
            ) && app
                .try_state::<crate::AppState>()
                .is_none_or(|state| !state.git_service.get_settings().enable_local_copy)
            {
                return (false, "localCopy.featureDisabled".into());
            }
            if let Some(clone_window) = app.get_webview_window("clone-repository") {
                if let Some(state) = app.try_state::<crate::PendingCloneWindowOptions>() {
                    if let Ok(mut guard) = state.0.lock() {
                        *guard = Some(options);
                    }
                }
                drop(app.emit("clone-window-options-updated", ()));
                drop(clone_window.show());
                drop(clone_window.set_focus());
                (true, "focused".into())
            } else {
                (false, "clone window not found".into())
            }
        }
        CoordinatorCommand::FocusWindow { label } => {
            if let Some(target_window) = app.get_webview_window(&label) {
                drop(target_window.show());
                drop(target_window.set_focus());
                (true, "focused".into())
            } else {
                (false, "window not found".into())
            }
        }
        CoordinatorCommand::SettingsUpdated => {
            let handle = app.clone();
            drop(app.run_on_main_thread(move || {
                if let Some(mode) = handle
                    .state::<crate::AppState>()
                    .git_service
                    .reload_theme_mode()
                {
                    crate::window_manager::refresh_window_themes(&handle, &mode);
                }
                drop(handle.emit("instance-settings-updated", ()));
            }));
            (true, "ok".into())
        }
        CoordinatorCommand::Ping => (true, "pong".into()),
    }
}

fn valid_credential(credential: &str) -> bool {
    !credential.is_empty()
        && with_handle(|handle| Ok(handle.credential == credential)).unwrap_or(false)
}

fn valid_standalone_action(action: &crate::shell::cli::ShellStartupAction) -> bool {
    use crate::shell::ContextAction;
    if !matches!(
        action.action,
        ContextAction::Update | ContextAction::Commit | ContextAction::Push | ContextAction::Add
    ) {
        return false;
    }
    let root = std::path::Path::new(&action.path);
    if !root.is_absolute()
        || !crate::shell::cli::repository_root(root)
            .is_ok_and(|resolved| dunce::simplified(&resolved) == dunce::simplified(root))
    {
        return false;
    }
    match (&action.action, &action.paths) {
        (ContextAction::Add, Some(paths)) => {
            !paths.is_empty()
                && paths
                    .iter()
                    .all(|path| std::path::Path::new(path).is_absolute())
        }
        (ContextAction::Add, None) => false,
        (_, None) => true,
        _ => false,
    }
}

/// Claim a Changes window for this repository or forward to its current owner.
/// `None` means this process holds the claim and should open the window itself.
pub fn forward_standalone(
    action: &crate::shell::cli::ShellStartupAction,
) -> Option<Result<bool, String>> {
    use crate::shell::ContextAction;
    let handle = match with_handle(|handle| Ok(handle.clone())) {
        Ok(handle) => handle,
        Err(error) => return Some(Err(error)),
    };
    let cutoff = now_millis().saturating_sub(STALE_SECS * 1000);
    let repository = std::path::PathBuf::from(&action.path);
    let target = if action.action == ContextAction::Commit {
        match claim_commit(
            &handle,
            &repository,
            cutoff,
            action.routing != Some(crate::shell::WindowRouting::NewWindow),
        ) {
            Ok(owner) => owner,
            Err(error) => return Some(Err(error)),
        }
    } else {
        if action.routing == Some(crate::shell::WindowRouting::NewWindow) {
            return None;
        }
        let registry = read_registry(&handle.registry_path).ok()?;
        registry
            .instances
            .values()
            .filter(|info| {
                info.instance_id != handle.instance_id
                    && !info.standalone
                    && info.shell_ready
                    && !info.credential.is_empty()
                    && info.last_seen_at() >= cutoff
            })
            .max_by_key(|info| {
                (
                    info.repository.as_deref() == Some(repository.as_path()),
                    info.last_focused,
                )
            })
            .cloned()
    };
    let target = target?;
    if target.instance_id == handle.instance_id {
        return None;
    }
    Some(send_command_with_timeout(
        target.port,
        &CoordinatorCommand::StandaloneAction {
            credential: target.credential,
            action: action.clone(),
        },
        None,
    ))
}

fn claim_commit(
    handle: &CoordinatorHandle,
    repository: &std::path::Path,
    cutoff: u64,
    reuse: bool,
) -> Result<Option<InstanceInfo>, String> {
    with_registry_lock(&handle.registry_path, || {
        let registry_text =
            std::fs::read_to_string(&handle.registry_path).map_err(|error| error.to_string())?;
        let mut registry: InstanceRegistry =
            serde_json::from_str(&registry_text).map_err(|error| error.to_string())?;
        let owner = registry
            .instances
            .values()
            .find(|info| {
                info.last_seen_at() >= cutoff
                    && info
                        .commit_repositories
                        .iter()
                        .any(|path| path == repository)
            })
            .cloned();
        if owner.is_none() {
            let target_id = if reuse {
                registry
                    .instances
                    .values()
                    .filter(|info| {
                        info.instance_id != handle.instance_id
                            && !info.standalone
                            && info.shell_ready
                            && !info.credential.is_empty()
                            && info.last_seen_at() >= cutoff
                    })
                    .max_by_key(|info| {
                        (
                            info.repository.as_deref() == Some(repository),
                            info.last_focused,
                        )
                    })
                    .map(|info| info.instance_id.clone())
            } else {
                None
            }
            .unwrap_or_else(|| handle.instance_id.clone());
            let target = registry
                .instances
                .get_mut(&target_id)
                .ok_or("coordinator missing")?;
            target.commit_repositories.push(repository.to_path_buf());
            let target = target.clone();
            write_registry(&handle.registry_path, &registry)?;
            return Ok(Some(target));
        }
        Ok(owner)
    })
}

pub fn retain_standalone_commit(repo: &str) {
    update_claims(|claims| {
        let path = std::path::PathBuf::from(repo);
        claims.released.retain(|p| p != &path);
        if !claims.commits.contains(&path) {
            claims.commits.push(path);
        }
    });
}

pub fn release_standalone_commit(repo: &str) {
    update_claims(|claims| {
        let path = std::path::PathBuf::from(repo);
        claims.commits.retain(|p| p != &path);
        claims.released.push(path);
    });
}

pub fn broadcast_refresh(app: &tauri::AppHandle, path: &str) {
    drop(app.emit("shell-refresh", path));
    notify_other_instances(|_| vec![path.to_owned()]);
}

pub(crate) fn refresh_worktree_windows(paths: &[std::path::PathBuf]) {
    notify_other_instances(|info| worktree_targets(info, paths));
}

fn worktree_targets(info: &InstanceInfo, paths: &[std::path::PathBuf]) -> Vec<String> {
    let mut targets = info
        .repository
        .iter()
        .chain(&info.commit_repositories)
        .filter_map(|path| canonical(path).ok())
        .filter(|path| paths.contains(path))
        .filter_map(|path| path.into_os_string().into_string().ok())
        .collect::<Vec<_>>();
    targets.sort_unstable();
    targets.dedup();
    targets
}

fn notify_other_instances(targets: impl Fn(&InstanceInfo) -> Vec<String>) {
    let Ok(handle) = with_handle(|handle| Ok(handle.clone())) else {
        return;
    };
    let cutoff = now_millis().saturating_sub(STALE_SECS * 1000);
    let Ok(registry) = read_registry(&handle.registry_path) else {
        return;
    };
    for info in registry.instances.values() {
        if info.instance_id != handle.instance_id
            && info.last_seen_at() >= cutoff
            && !info.credential.is_empty()
        {
            for path in targets(info) {
                drop(send_command(
                    info.port,
                    &CoordinatorCommand::RepositoryUpdated {
                        credential: info.credential.clone(),
                        path,
                    },
                ));
            }
        }
    }
}

fn respond(stream: &mut TcpStream, status: u16, msg: &str) {
    let reason = if status == 200 {
        "OK"
    } else if status == 400 {
        "Bad Request"
    } else {
        "Internal Server Error"
    };
    let body = serde_json::to_string(&CoordinatorReply {
        ok: status == 200,
        message: msg.to_string(),
    })
    .unwrap_or_else(|_| "{\"ok\":false,\"message\":\"response serialisation failed\"}".to_string());
    let _ = stream.write_all(
        format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .as_bytes(),
    );
}

pub fn notify_focused() {
    mutate_registry(|reg| {
        let own_id = with_handle(|h| Ok(h.instance_id.clone())).unwrap_or_default();
        if let Some(info) = reg.instances.get_mut(&own_id) {
            info.last_seen = now_millis();
            info.last_focused = now_millis();
        }
    });
}

pub fn register_sub_window(label: &str) {
    mutate_registry(|reg| {
        let own_id = with_handle(|h| Ok(h.instance_id.clone())).unwrap_or_default();
        if let Some(info) = reg.instances.get_mut(&own_id) {
            if !info.sub_windows.contains(&label.to_string()) {
                info.sub_windows.push(label.to_string());
            }
        }
    });
}

pub fn unregister_sub_window(label: &str) {
    mutate_registry(|reg| {
        let own_id = with_handle(|h| Ok(h.instance_id.clone())).unwrap_or_default();
        if let Some(info) = reg.instances.get_mut(&own_id) {
            info.sub_windows.retain(|w| w != label);
        }
    });
}

pub fn find_sub_window_owner(label: &str) -> Option<InstanceInfo> {
    let path = with_handle(|h| Ok(h.registry_path.clone())).ok()?;
    let reg = read_registry(&path).ok()?;
    let cutoff = now_millis().saturating_sub(STALE_SECS * 1000);

    for info in reg.instances.values() {
        if info.sub_windows.contains(&label.to_string()) && info.last_seen_at() >= cutoff {
            return Some(info.clone());
        }
    }
    None
}

#[tauri::command]
pub fn register_shell_target(repo_path: Option<String>) {
    update_claims(|claims| {
        claims.repository =
            repo_path.map(|p| std::fs::canonicalize(&p).unwrap_or_else(|_| p.into()));
        claims.ready = true;
    });
}

pub fn find_recent_instance(repository: Option<&std::path::Path>) -> Option<InstanceInfo> {
    let path = with_handle(|h| Ok(h.registry_path.clone())).ok()?;
    let own_id = with_handle(|h| Ok(h.instance_id.clone())).ok()?;
    let reg = read_registry(&path).ok()?;
    let cutoff = now_millis().saturating_sub(STALE_SECS * 1000);

    reg.instances
        .values()
        .filter(|info| {
            info.instance_id != own_id && !info.standalone && info.last_seen_at() >= cutoff
        })
        .filter(|info| repository.is_none() || info.shell_ready)
        .max_by_key(|info| {
            (
                repository.is_some() && info.repository.as_deref() == repository,
                info.last_focused,
            )
        })
        .cloned()
}

pub fn send_command(target_port: u16, cmd: &CoordinatorCommand) -> Result<(), String> {
    send_command_with_timeout(target_port, cmd, Some(Duration::from_secs(2))).and_then(|success| {
        if success {
            Ok(())
        } else {
            Err("Coordinator command failed".into())
        }
    })
}

fn send_command_with_timeout(
    target_port: u16,
    cmd: &CoordinatorCommand,
    timeout: Option<Duration>,
) -> Result<bool, String> {
    let json = serde_json::to_string(cmd).map_err(|e| e.to_string())?;
    let req = format!(
        "POST / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        target_port,
        json.len(),
        json,
    );

    let mut stream = TcpStream::connect_timeout(
        &format!("127.0.0.1:{target_port}")
            .parse()
            .map_err(|e: std::net::AddrParseError| e.to_string())?,
        Duration::from_secs(2),
    )
    .map_err(|e| e.to_string())?;
    stream.set_read_timeout(timeout).ok();
    stream.set_write_timeout(Some(Duration::from_secs(2))).ok();
    stream
        .write_all(req.as_bytes())
        .map_err(|e| e.to_string())?;

    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).map_err(|e| e.to_string())?;
    let raw = String::from_utf8_lossy(&buf);
    let status_ok = raw.starts_with("HTTP/1.1 200");
    let body = raw
        .find("\r\n\r\n")
        .map(|idx| raw[idx + 4..].trim())
        .unwrap_or_default();
    let reply = serde_json::from_str::<CoordinatorReply>(body).ok();
    if status_ok && reply.as_ref().is_some_and(|r| r.ok) {
        Ok(true)
    } else if reply
        .as_ref()
        .is_some_and(|r| !r.ok && r.message == "action failed")
    {
        Ok(false)
    } else {
        Err(reply
            .map(|r| r.message)
            .filter(|message| !message.is_empty())
            .unwrap_or_else(|| "Coordinator command failed".to_string()))
    }
}

pub fn broadcast_settings_updated() {
    let path = match with_handle(|h| Ok(h.registry_path.clone())) {
        Ok(p) => p,
        Err(_) => return,
    };
    let own_id = match with_handle(|h| Ok(h.instance_id.clone())) {
        Ok(id) => id,
        Err(_) => return,
    };
    let cutoff = now_millis().saturating_sub(STALE_SECS * 1000);
    let Ok(reg) = read_registry(&path) else {
        return;
    };

    for (id, info) in &reg.instances {
        if *id == own_id || info.last_seen_at() < cutoff {
            continue;
        }
        let _ = send_command(info.port, &CoordinatorCommand::SettingsUpdated);
    }
}

pub fn spawn_new_instance_open_repo(path: &str) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("exe path: {e}"))?;
    std::process::Command::new(exe)
        .arg("open")
        .arg(path)
        .spawn()
        .map_err(|e| format!("spawn: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn missing_open_worktree_still_matches_git_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("linked");
        std::fs::create_dir(&path).unwrap();
        let registered = std::fs::canonicalize(&path).unwrap();
        let git_path = dunce::canonicalize(&path).unwrap();
        std::fs::rename(&path, dir.path().join("moved")).unwrap();
        let open = [resolved(&registered)];
        assert!(crate::git::worktrees::management::ensure_unused(&git_path, &open).is_err());
    }

    fn handle(path: &std::path::Path, id: &str) -> CoordinatorHandle {
        CoordinatorHandle {
            instance_id: id.into(),
            registry_path: path.to_path_buf(),
            port: 0,
            credential: "secret".into(),
            standalone: true,
            claims: Default::default(),
        }
    }

    #[test]
    fn worktree_refresh_targets_related_checkouts_once_per_instance() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dunce::canonicalize(dir.path()).unwrap();
        let registry = repo.join("registry.json");
        let peer = handle(&registry, "peer");
        peer.claims.lock().unwrap().repository = Some(std::fs::canonicalize(&repo).unwrap());
        register_self(&peer).unwrap();
        let mut info = read_registry(&registry)
            .unwrap()
            .instances
            .remove("peer")
            .unwrap();
        let unrelated = repo.parent().unwrap().to_owned();
        info.commit_repositories = vec![repo.clone(), unrelated.clone(), repo.join("gone")];
        let paths = std::slice::from_ref(&repo);
        assert_eq!(worktree_targets(&info, paths), [repo.to_str().unwrap()]);
        info.repository = Some(unrelated);
        info.commit_repositories.clear();
        assert!(worktree_targets(&info, paths).is_empty());
    }

    #[test]
    fn worktree_coverage_requires_every_live_claim_after_registry_failure() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let path = root.join("registry.json");
        let first = handle(&path, "first");
        let second = handle(&path, "second");
        let project = root.join("project");
        let commit = root.join("commit");
        publish(
            &first,
            Some(|claims: &mut Claims| claims.repository = Some(project.clone())),
        )
        .unwrap();
        publish(
            &second,
            Some(|claims: &mut Claims| claims.commits.push(commit.clone())),
        )
        .unwrap();
        let paths = read_open_checkouts(&path).unwrap();
        assert!(paths.contains(&project) && paths.contains(&commit));
        std::fs::write(&path, b"{").unwrap();
        assert!(read_open_checkouts(&path).is_err());
        register_self(&first).unwrap();
        assert_eq!(std::fs::read(path.with_extension("damaged")).unwrap(), b"{");
        assert!(read_open_checkouts(&path).is_err());
        register_self(&second).unwrap();
        assert!(read_open_checkouts(&path).unwrap().contains(&commit));

        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::create_dir(&tmp).unwrap();
        let next = root.join("next");
        assert!(
            publish(
                &first,
                Some(|claims: &mut Claims| claims.repository = Some(next.clone()))
            )
            .is_err()
        );
        assert!(read_open_checkouts(&path).is_err());
        std::fs::remove_dir(tmp).unwrap();
        register_self(&first).unwrap();
        let paths = read_open_checkouts(&path).unwrap();
        assert!(paths.contains(&next) && paths.contains(&commit) && !paths.contains(&project));

        let lock = path.with_extension("lock");
        std::fs::remove_file(&lock).unwrap();
        std::fs::create_dir(&lock).unwrap();
        assert!(
            publish(
                &first,
                Some(|claims: &mut Claims| { claims.repository = Some(project.clone()) })
            )
            .is_err()
        );
        std::fs::remove_dir(&lock).unwrap();
        assert!(read_open_checkouts(&path).is_err());
        register_self(&first).unwrap();
        let paths = read_open_checkouts(&path).unwrap();
        assert!(paths.contains(&project) && !paths.contains(&next));
    }

    #[test]
    fn leases_are_removed_on_exit_and_after_a_crash() {
        let dir = tempfile::tempdir().unwrap();
        let leases = || {
            std::fs::read_dir(dir.path())
                .unwrap()
                .flatten()
                .filter(|entry| entry.file_name().to_string_lossy().starts_with(LIVE))
                .count()
        };
        let live = handle(&dir.path().join("registry.json"), "live");
        register_self(&live).unwrap();
        std::fs::write(dir.path().join(format!("{LIVE}crashed")), "{}").unwrap();
        remove_dead_leases(dir.path(), Duration::from_secs(60));
        assert_eq!(leases(), 2);
        remove_dead_leases(dir.path(), Duration::ZERO);
        assert_eq!(leases(), 1);
        retire(&live);
        register_self(&live).unwrap();
        assert_eq!(leases(), 0);
    }

    #[test]
    fn concurrent_commit_claims_have_one_owner() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("registry.json");
        let first = handle(&path, "first");
        let second = handle(&path, "second");
        register_self(&first).unwrap();
        register_self(&second).unwrap();
        let workers = [first, second].map(|handle| {
            std::thread::spawn(move || {
                let owner = claim_commit(&handle, std::path::Path::new("/repo"), 0, false)
                    .unwrap()
                    .unwrap();
                owner.instance_id
            })
        });
        let [first, second] = workers.map(|worker| worker.join().unwrap());
        assert_eq!(first, second);
    }

    #[cfg(unix)]
    #[test]
    fn registry_replacement_is_private_even_with_an_existing_public_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("registry.json");
        std::fs::write(&path, "{}").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_registry(
            &path,
            &InstanceRegistry {
                instances: HashMap::new(),
            },
        )
        .unwrap();
        assert_eq!(
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn send_command_reads_a_fragmented_response() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 1024];
            stream.read(&mut request).unwrap();
            stream
                .write_all(b"HTTP/1.1 200 OK\r\n\r\n{\"ok\":")
                .unwrap();
            std::thread::sleep(Duration::from_millis(20));
            stream.write_all(b"true,\"message\":\"ok\"}").unwrap();
        });
        assert!(send_command(port, &CoordinatorCommand::Ping).is_ok());
        server.join().unwrap();
    }

    #[test]
    fn standalone_action_failure_is_distinct_from_transport_failure() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 1024];
            stream.read(&mut request).unwrap();
            stream.write_all(b"HTTP/1.1 500 Internal Server Error\r\n\r\n{\"ok\":false,\"message\":\"action failed\"}").unwrap();
        });
        assert_eq!(
            send_command_with_timeout(
                port,
                &CoordinatorCommand::Ping,
                Some(Duration::from_secs(2))
            ),
            Ok(false)
        );
        server.join().unwrap();
    }

    #[test]
    fn coordinator_credentials_reject_missing_and_wrong_values() {
        let dir = tempfile::tempdir().unwrap();
        COORDINATOR
            .set(Mutex::new(handle(
                &dir.path().join("registry.json"),
                "test",
            )))
            .unwrap();
        assert!(!valid_credential(""));
        assert!(!valid_credential("incorrect"));
        assert!(valid_credential("secret"));
    }
}

const UNCERTAIN: &str = "GITMUN_WORKTREE_REGISTRY";

fn read_open_checkouts(path: &std::path::Path) -> Result<Vec<std::path::PathBuf>, String> {
    let registry = read_registry(path).map_err(|_| UNCERTAIN)?;
    let cutoff = now_millis().saturating_sub(STALE_SECS * 1000);
    let live = registry
        .instances
        .values()
        .filter(|entry| entry.last_seen_at() >= cutoff)
        .collect::<Vec<_>>();
    let entries = std::fs::read_dir(path.parent().ok_or(UNCERTAIN)?).map_err(|_| UNCERTAIN)?;
    for entry in entries {
        let entry = entry.map_err(|_| UNCERTAIN)?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with(LIVE) {
            continue;
        }
        let file = std::fs::File::options()
            .read(true)
            .write(true)
            .open(entry.path())
            .map_err(|_| UNCERTAIN)?;
        match file.try_lock() {
            Ok(()) => continue,
            Err(std::fs::TryLockError::WouldBlock) => (),
            Err(_) => return Err(UNCERTAIN.into()),
        }
        let window: LiveWindow = serde_json::from_reader(file).map_err(|_| UNCERTAIN)?;
        if !live.iter().any(|info| {
            info.instance_id == window.id
                && (info.standalone || info.shell_ready)
                && info.repository == window.repository
                && window
                    .commits
                    .iter()
                    .all(|p| info.commit_repositories.contains(p))
        }) {
            return Err(UNCERTAIN.into());
        }
    }
    Ok(live
        .into_iter()
        .flat_map(|entry| entry.repository.iter().chain(&entry.commit_repositories))
        .map(|path| resolved(path))
        .collect())
}

/// List the checkouts open in any Gitmun window. The registry lock is released on return because
/// other windows take it on their main thread.
pub(crate) fn open_checkouts() -> Result<Vec<std::path::PathBuf>, String> {
    let handle = with_handle(|h| Ok(h.clone())).map_err(|_| UNCERTAIN)?;
    with_registry_lock(&handle.registry_path, || {
        read_open_checkouts(&handle.registry_path)
    })
    .map_err(|_| UNCERTAIN.into())
}
