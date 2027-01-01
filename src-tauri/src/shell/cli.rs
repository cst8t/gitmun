use crate::git::types::{LocalCopyDestinationMode, LocalCopyMode};
use crate::shell::{ContextAction, WindowRouting};
use clap::error::ErrorKind;
use clap::{Command as ClapCommand, CommandFactory, Parser, Subcommand, ValueEnum};
use clap_complete::{Shell, generate};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ShellStartupAction {
    pub action: ContextAction,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paths: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub routing: Option<WindowRouting>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_options: Option<CloneWindowStartupOptions>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct CloneStartupOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destination: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_directory: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub start_clone: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalCopyStartupOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destination: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub copy_mode: Option<LocalCopyMode>,
    pub destination_mode: LocalCopyDestinationMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub start_copy: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "operationMode", content = "options", rename_all = "camelCase")]
pub enum CloneWindowStartupOptions {
    Clone(CloneStartupOptions),
    Copy(LocalCopyStartupOptions),
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, PartialEq)]
pub enum CliOutcome {
    Launch(Option<ShellStartupAction>),
    Print(String),
    Version,
    Error(String),
}

#[derive(Parser, Debug)]
#[command(
    name = "gitmun",
    version,
    about = "Launch Gitmun from the command line",
    disable_help_subcommand = true
)]
struct Cli {
    #[arg(long, global = true, conflicts_with = "reuse_window")]
    new_window: bool,
    #[arg(long, global = true, conflicts_with = "new_window")]
    reuse_window: bool,
    #[arg(value_name = "PATH")]
    path: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand, Debug)]
enum Command {
    Open {
        #[arg(value_name = "PATH")]
        path: PathBuf,
    },
    Update {
        path: PathBuf,
    },
    Commit {
        path: PathBuf,
    },
    Push {
        path: PathBuf,
    },
    Add {
        #[arg(required = true, num_args = 1..)]
        paths: Vec<PathBuf>,
    },
    Log {
        path: PathBuf,
    },
    Clone {
        #[arg(value_name = "REPO")]
        repo: Option<String>,
        #[arg(value_name = "DESTINATION")]
        destination: Option<PathBuf>,
        #[arg(long, value_name = "DESTINATION", conflicts_with = "destination")]
        to: Option<PathBuf>,
        /// Suggest a repository-named subdirectory within DIRECTORY.
        #[arg(long, value_name = "DIRECTORY", conflicts_with_all = ["destination", "to", "start"])]
        parent: Option<PathBuf>,
        #[arg(long, value_name = "BRANCH")]
        branch: Option<String>,
        #[arg(long)]
        start: bool,
    },
    #[command(hide = true)]
    Copy {
        #[arg(value_name = "SOURCE")]
        source: Option<String>,
        #[arg(value_name = "DESTINATION")]
        destination: Option<PathBuf>,
        #[arg(long, value_name = "DESTINATION", conflicts_with = "destination")]
        to: Option<PathBuf>,
        #[arg(long, value_enum, value_name = "MODE")]
        mode: Option<CliLocalCopyMode>,
        #[arg(long)]
        delete_existing: bool,
        #[arg(long, value_name = "BRANCH")]
        branch: Option<String>,
        #[arg(long)]
        start: bool,
    },
    Init {
        #[arg(value_name = "PATH")]
        path: Option<PathBuf>,
    },
    #[command(hide = true)]
    Initialise {
        #[arg(value_name = "PATH")]
        path: Option<PathBuf>,
    },
    Completions {
        shell: CompletionShell,
    },
    Version,
}

#[derive(Clone, Debug, ValueEnum)]
enum CompletionShell {
    Bash,
    Zsh,
    Fish,
    Powershell,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum CliLocalCopyMode {
    FilesOnly,
    CompleteRepository,
}

impl From<CliLocalCopyMode> for LocalCopyMode {
    fn from(value: CliLocalCopyMode) -> Self {
        match value {
            CliLocalCopyMode::FilesOnly => LocalCopyMode::FilesOnly,
            CliLocalCopyMode::CompleteRepository => LocalCopyMode::CompleteRepository,
        }
    }
}

impl From<CompletionShell> for Shell {
    fn from(value: CompletionShell) -> Self {
        match value {
            CompletionShell::Bash => Shell::Bash,
            CompletionShell::Zsh => Shell::Zsh,
            CompletionShell::Fish => Shell::Fish,
            CompletionShell::Powershell => Shell::PowerShell,
        }
    }
}

pub fn parse_cli(args: impl IntoIterator<Item = OsString>) -> CliOutcome {
    let args = args.into_iter().collect::<Vec<_>>();
    let cli = match Cli::try_parse_from(&args) {
        Ok(cli) => cli,
        Err(error) if error.kind() == ErrorKind::DisplayVersion => return CliOutcome::Version,
        Err(error) => {
            let text = error.to_string();
            return if error.use_stderr() {
                CliOutcome::Error(text)
            } else {
                CliOutcome::Print(text)
            };
        }
    };

    let routing = routing_for(&cli);
    match cli.command {
        Some(Command::Update { path }) => repository_action(ContextAction::Update, path, routing),
        Some(Command::Commit { path }) => repository_action(ContextAction::Commit, path, routing),
        Some(Command::Push { path }) => repository_action(ContextAction::Push, path, routing),
        Some(Command::Log { path }) => repository_action(ContextAction::Log, path, routing),
        Some(Command::Add { paths }) => {
            let mut action = match repository_action(ContextAction::Add, paths[0].clone(), routing)
            {
                CliOutcome::Launch(Some(action)) => action,
                outcome => return outcome,
            };
            for path in &paths[1..] {
                if path.to_str().is_none() {
                    return cli_error("Path is not valid UTF-8");
                }
                match repository_root(path) {
                    Ok(root) if dunce::simplified(&root) == Path::new(&action.path) => {}
                    Ok(_) => return cli_error("Paths belong to different repositories"),
                    Err(error) => return cli_error(&error),
                }
            }
            action.paths = Some(paths.iter().map(|path| normalise_cli_path(path)).collect());
            CliOutcome::Launch(Some(action))
        }
        Some(Command::Open { path }) => launch_action(ContextAction::OpenRepo, path, routing),
        Some(Command::Clone {
            repo,
            destination,
            to,
            parent,
            branch,
            start,
        }) => clone_action(repo, destination.or(to), parent, branch, start, routing),
        Some(Command::Copy {
            source,
            destination,
            to,
            mode,
            delete_existing,
            branch,
            start,
        }) => copy_action(
            source,
            destination.or(to),
            mode,
            delete_existing,
            branch,
            start,
            routing,
        ),
        Some(Command::Init { path }) | Some(Command::Initialise { path }) => launch_action(
            ContextAction::InitialiseRepo,
            path.unwrap_or_else(current_dir_path),
            routing,
        ),
        Some(Command::Completions { shell }) => completion_script(shell),
        Some(Command::Version) => CliOutcome::Version,
        None => {
            if let Some(path) = cli.path {
                launch_action(ContextAction::OpenRepo, path, routing)
            } else {
                CliOutcome::Launch(None)
            }
        }
    }
}

fn routing_for(cli: &Cli) -> Option<WindowRouting> {
    if cli.new_window {
        Some(WindowRouting::NewWindow)
    } else if cli.reuse_window {
        Some(WindowRouting::ReuseWindow)
    } else {
        None
    }
}

fn completion_script(shell: CompletionShell) -> CliOutcome {
    let full_command = Cli::command();
    let arguments = full_command.get_arguments().cloned().collect::<Vec<_>>();
    let subcommands = full_command
        .get_subcommands()
        .filter(|subcommand| subcommand.get_name() != "copy")
        .cloned()
        .collect::<Vec<_>>();
    let mut command = ClapCommand::new("gitmun")
        .version(env!("CARGO_PKG_VERSION"))
        .args(arguments)
        .subcommands(subcommands);
    let mut output = Vec::new();
    generate(Shell::from(shell), &mut command, "gitmun", &mut output);
    CliOutcome::Print(String::from_utf8_lossy(&output).into_owned())
}

pub fn repository_root(path: &Path) -> Result<PathBuf, String> {
    let absolute = std::path::absolute(path).map_err(|error| error.to_string())?;
    let path = absolute.as_path();
    if path.file_name().is_some_and(|name| name == ".git") {
        return Err("Git metadata is not a working tree".into());
    }
    let metadata = std::fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    let directory = if metadata.is_dir() {
        path
    } else {
        path.parent().ok_or("Invalid path")?
    };
    let directory = directory
        .canonicalize()
        .map_err(|error| error.to_string())?;
    if directory
        .components()
        .any(|component| component.as_os_str() == ".git")
    {
        return Err("Git metadata is not a working tree".into());
    }
    let output = crate::configured_git_command()
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(&directory)
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err("Not a Git working tree".into());
    }
    let root = String::from_utf8(output.stdout).map_err(|error| error.to_string())?;
    PathBuf::from(root.trim_end_matches(['\r', '\n']))
        .canonicalize()
        .map_err(|error| error.to_string())
}

fn repository_action(
    action: ContextAction,
    path: PathBuf,
    routing: Option<WindowRouting>,
) -> CliOutcome {
    if path.to_str().is_none() {
        return cli_error("Path is not valid UTF-8");
    }
    if action != ContextAction::Add && !path.is_dir() {
        return cli_error("Expected a working directory");
    }
    match repository_root(&path) {
        Ok(root) if root.to_str().is_some() => launch_action(action, root, routing),
        Ok(_) => cli_error("Repository path is not valid UTF-8"),
        Err(error) => cli_error(&error),
    }
}

fn launch_action(
    action: ContextAction,
    path: PathBuf,
    routing: Option<WindowRouting>,
) -> CliOutcome {
    CliOutcome::Launch(Some(ShellStartupAction {
        action,
        path: normalise_cli_path(&path),
        paths: None,
        routing,
        window_options: None,
    }))
}

fn clone_action(
    repo_url: Option<String>,
    destination: Option<PathBuf>,
    parent: Option<PathBuf>,
    branch: Option<String>,
    start_clone: bool,
    routing: Option<WindowRouting>,
) -> CliOutcome {
    let destination = destination.map(|path| normalise_cli_path(&path));
    let parent_directory = parent.map(|path| normalise_cli_path(&path));
    let path = destination
        .clone()
        .or_else(|| parent_directory.clone())
        .unwrap_or_else(|| current_dir_path().to_string_lossy().into_owned());

    let options = CloneStartupOptions {
        repo_url,
        destination: if parent_directory.is_some() {
            None
        } else {
            Some(path.clone())
        },
        parent_directory,
        branch,
        start_clone,
    };

    CliOutcome::Launch(Some(ShellStartupAction {
        action: ContextAction::CloneRepo,
        path,
        paths: None,
        routing,
        window_options: Some(CloneWindowStartupOptions::Clone(options)),
    }))
}

fn copy_action(
    source: Option<String>,
    destination: Option<PathBuf>,
    mode: Option<CliLocalCopyMode>,
    delete_existing: bool,
    branch: Option<String>,
    start_copy: bool,
    routing: Option<WindowRouting>,
) -> CliOutcome {
    if start_copy && source.is_none() {
        return cli_error("SOURCE is required when --start is used");
    }
    if start_copy && destination.is_none() {
        return cli_error("DESTINATION is required when --start is used");
    }
    if start_copy && mode.is_none() {
        return cli_error("--mode is required when --start is used");
    }
    if delete_existing && !matches!(mode, Some(CliLocalCopyMode::FilesOnly)) {
        return cli_error("--delete-existing requires --mode files-only");
    }

    let source = source.map(normalise_copy_source);
    let destination = destination.map(|path| normalise_cli_path(&path));
    let path = destination
        .clone()
        .unwrap_or_else(|| current_dir_path().to_string_lossy().into_owned());
    let options = LocalCopyStartupOptions {
        source,
        destination,
        copy_mode: mode.map(LocalCopyMode::from),
        destination_mode: if delete_existing {
            LocalCopyDestinationMode::DeleteExisting
        } else {
            LocalCopyDestinationMode::DropOnTop
        },
        branch,
        start_copy,
    };

    CliOutcome::Launch(Some(ShellStartupAction {
        action: ContextAction::LocalCopyRepo,
        path,
        paths: None,
        routing,
        window_options: Some(CloneWindowStartupOptions::Copy(options)),
    }))
}

fn cli_error(message: &str) -> CliOutcome {
    CliOutcome::Error(format!("error: {message}\n"))
}

fn normalise_copy_source(source: String) -> String {
    let path = Path::new(&source);
    if path.exists() {
        normalise_cli_path(path)
    } else {
        source
    }
}

fn current_dir_path() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn normalise_cli_path(path: &Path) -> String {
    let resolved = if path.is_absolute() {
        path.to_path_buf()
    } else {
        current_dir_path().join(path)
    };
    dunce::simplified(&resolved).to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> CliOutcome {
        parse_cli(args.iter().map(OsString::from))
    }

    fn cwd_path(path: &str) -> String {
        current_dir_path().join(path).to_string_lossy().into_owned()
    }

    #[test]
    fn repository_commands_resolve_root_and_keep_selected_paths() {
        let directory = tempfile::tempdir().unwrap();
        assert!(
            crate::configured_git_command()
                .arg("init")
                .arg(directory.path())
                .output()
                .unwrap()
                .status
                .success()
        );
        let file = directory.path().join("file [1].txt");
        std::fs::write(&file, "content").unwrap();
        let file_name = file.to_str().unwrap();
        let second = directory.path().join("second.txt");
        std::fs::write(&second, "content").unwrap();
        let second_name = second.to_str().unwrap();
        let CliOutcome::Launch(Some(action)) = parse(&["gitmun", "add", file_name, second_name])
        else {
            panic!("expected add action")
        };
        assert_eq!(action.action, ContextAction::Add);
        assert_eq!(
            PathBuf::from(action.path),
            dunce::canonicalize(directory.path()).unwrap()
        );
        assert_eq!(action.paths.unwrap(), vec![file_name, second_name]);
        for (command, expected) in [
            ("update", ContextAction::Update),
            ("commit", ContextAction::Commit),
            ("push", ContextAction::Push),
            ("log", ContextAction::Log),
        ] {
            let CliOutcome::Launch(Some(action)) = parse(&[
                "gitmun",
                "--reuse-window",
                command,
                directory.path().to_str().unwrap(),
            ]) else {
                panic!("expected repository action");
            };
            assert_eq!(action.action, expected);
            assert_eq!(action.routing, Some(WindowRouting::ReuseWindow));
            assert!(matches!(
                parse(&["gitmun", command, file_name]),
                CliOutcome::Error(_)
            ));
        }
    }

    #[cfg(windows)]
    #[test]
    fn normalises_shell_drive_paths_only_when_safe() {
        assert_eq!(
            normalise_cli_path(Path::new(r"\\?\C:\Users\conor\Downloads")),
            r"C:\Users\conor\Downloads"
        );
        let verbatim = r"\\?\C:\folder.";
        assert_eq!(normalise_cli_path(Path::new(verbatim)), verbatim);
    }

    #[test]
    fn parses_bare_launch() {
        assert_eq!(parse(&["gitmun"]), CliOutcome::Launch(None));
    }

    #[test]
    fn parses_positional_path_as_open_repo() {
        assert_eq!(
            parse(&["gitmun", "."]),
            CliOutcome::Launch(Some(ShellStartupAction {
                action: ContextAction::OpenRepo,
                path: cwd_path("."),
                paths: None,
                routing: None,
                window_options: None,
            }))
        );
    }

    #[test]
    fn parses_open_command() {
        let path = cwd_path("project");

        assert_eq!(
            parse(&["gitmun", "open", &path]),
            CliOutcome::Launch(Some(ShellStartupAction {
                action: ContextAction::OpenRepo,
                path,
                paths: None,
                routing: None,
                window_options: None,
            }))
        );
    }

    #[test]
    fn parses_clone_defaulting_to_current_dir() {
        assert_eq!(
            parse(&["gitmun", "clone"]),
            CliOutcome::Launch(Some(ShellStartupAction {
                action: ContextAction::CloneRepo,
                path: current_dir_path().to_string_lossy().into_owned(),
                paths: None,
                routing: None,
                window_options: Some(CloneWindowStartupOptions::Clone(CloneStartupOptions {
                    repo_url: None,
                    destination: Some(current_dir_path().to_string_lossy().into_owned()),
                    parent_directory: None,
                    branch: None,
                    start_clone: false,
                })),
            }))
        );
    }

    #[test]
    fn parses_clone_repo_and_destination() {
        let destination = cwd_path("projects/repo");

        assert_eq!(
            parse(&[
                "gitmun",
                "clone",
                "git@github.com:owner/repo.git",
                &destination,
            ]),
            CliOutcome::Launch(Some(ShellStartupAction {
                action: ContextAction::CloneRepo,
                path: destination.clone(),
                paths: None,
                routing: None,
                window_options: Some(CloneWindowStartupOptions::Clone(CloneStartupOptions {
                    repo_url: Some("git@github.com:owner/repo.git".to_string()),
                    destination: Some(destination),
                    parent_directory: None,
                    branch: None,
                    start_clone: false,
                })),
            }))
        );
    }

    #[test]
    fn parses_clone_destination_option() {
        let destination = cwd_path("projects");

        assert_eq!(
            parse(&["gitmun", "clone", "--to", &destination]),
            CliOutcome::Launch(Some(ShellStartupAction {
                action: ContextAction::CloneRepo,
                path: destination.clone(),
                paths: None,
                routing: None,
                window_options: Some(CloneWindowStartupOptions::Clone(CloneStartupOptions {
                    repo_url: None,
                    destination: Some(destination),
                    parent_directory: None,
                    branch: None,
                    start_clone: false,
                })),
            }))
        );
    }

    #[test]
    fn parses_clone_parent_and_rejects_conflicting_options() {
        let parent = cwd_path("projects with spaces");
        let CliOutcome::Launch(Some(action)) =
            parse(&["gitmun", "--reuse-window", "clone", "--parent", &parent])
        else {
            panic!("expected clone action");
        };
        assert_eq!(action.path, parent);
        assert_eq!(action.routing, Some(WindowRouting::ReuseWindow));
        assert_eq!(
            action.window_options,
            Some(CloneWindowStartupOptions::Clone(CloneStartupOptions {
                parent_directory: Some(parent.clone()),
                ..Default::default()
            }))
        );
        assert_eq!(
            serde_json::to_value(action.window_options).expect("serialise clone options"),
            serde_json::json!({
                "operationMode": "clone",
                "options": { "parentDirectory": parent }
            })
        );

        for args in [
            vec!["gitmun", "clone", "--parent", "projects", "--to", "dest"],
            vec!["gitmun", "clone", "url", "dest", "--parent", "projects"],
            vec!["gitmun", "clone", "--parent", "projects", "--start"],
        ] {
            assert!(matches!(parse(&args), CliOutcome::Error(_)), "{args:?}");
        }
    }

    #[test]
    fn parses_clone_start_flag() {
        assert_eq!(
            parse(&[
                "gitmun",
                "clone",
                "https://example.test/repo.git",
                "--start"
            ]),
            CliOutcome::Launch(Some(ShellStartupAction {
                action: ContextAction::CloneRepo,
                path: current_dir_path().to_string_lossy().into_owned(),
                paths: None,
                routing: None,
                window_options: Some(CloneWindowStartupOptions::Clone(CloneStartupOptions {
                    repo_url: Some("https://example.test/repo.git".to_string()),
                    destination: Some(current_dir_path().to_string_lossy().into_owned()),
                    parent_directory: None,
                    branch: None,
                    start_clone: true,
                })),
            }))
        );
    }

    #[test]
    fn parses_clone_branch_option() {
        assert_eq!(
            parse(&[
                "gitmun",
                "clone",
                "https://example.test/repo.git",
                "--branch",
                "feature/name"
            ]),
            CliOutcome::Launch(Some(ShellStartupAction {
                action: ContextAction::CloneRepo,
                path: current_dir_path().to_string_lossy().into_owned(),
                paths: None,
                routing: None,
                window_options: Some(CloneWindowStartupOptions::Clone(CloneStartupOptions {
                    repo_url: Some("https://example.test/repo.git".to_string()),
                    destination: Some(current_dir_path().to_string_lossy().into_owned()),
                    parent_directory: None,
                    branch: Some("feature/name".to_string()),
                    start_clone: false,
                })),
            }))
        );
    }

    #[test]
    fn parses_copy_branch_option() {
        let destination = cwd_path("copies/repo");

        assert_eq!(
            parse(&[
                "gitmun",
                "copy",
                "https://example.test/repo.git",
                &destination,
                "--mode",
                "files-only",
                "--branch",
                "release/1.0"
            ]),
            CliOutcome::Launch(Some(ShellStartupAction {
                action: ContextAction::LocalCopyRepo,
                path: destination.clone(),
                paths: None,
                routing: None,
                window_options: Some(CloneWindowStartupOptions::Copy(LocalCopyStartupOptions {
                    source: Some("https://example.test/repo.git".to_string()),
                    destination: Some(destination),
                    copy_mode: Some(LocalCopyMode::FilesOnly),
                    destination_mode: LocalCopyDestinationMode::DropOnTop,
                    branch: Some("release/1.0".to_string()),
                    start_copy: false,
                },)),
            }))
        );
    }

    #[test]
    fn parses_init_defaulting_to_current_dir() {
        assert_eq!(
            parse(&["gitmun", "init"]),
            CliOutcome::Launch(Some(ShellStartupAction {
                action: ContextAction::InitialiseRepo,
                path: current_dir_path().to_string_lossy().into_owned(),
                paths: None,
                routing: None,
                window_options: None,
            }))
        );
    }

    #[test]
    fn parses_window_routing() {
        assert_eq!(
            parse(&["gitmun", "--reuse-window", "open", "."]),
            CliOutcome::Launch(Some(ShellStartupAction {
                action: ContextAction::OpenRepo,
                path: cwd_path("."),
                paths: None,
                routing: Some(WindowRouting::ReuseWindow),
                window_options: None,
            }))
        );
    }

    #[test]
    fn parses_bare_copy() {
        assert_eq!(
            parse(&["gitmun", "copy"]),
            CliOutcome::Launch(Some(ShellStartupAction {
                action: ContextAction::LocalCopyRepo,
                path: current_dir_path().to_string_lossy().into_owned(),
                paths: None,
                routing: None,
                window_options: Some(CloneWindowStartupOptions::Copy(LocalCopyStartupOptions {
                    source: None,
                    destination: None,
                    copy_mode: None,
                    destination_mode: LocalCopyDestinationMode::DropOnTop,
                    branch: None,
                    start_copy: false,
                },)),
            }))
        );
    }

    #[test]
    fn parses_copy_source_and_destination() {
        let destination = cwd_path("copies/repo");

        assert_eq!(
            parse(&[
                "gitmun",
                "copy",
                "https://example.test/repo.git",
                &destination,
                "--mode",
                "complete-repository",
            ]),
            CliOutcome::Launch(Some(ShellStartupAction {
                action: ContextAction::LocalCopyRepo,
                path: destination.clone(),
                paths: None,
                routing: None,
                window_options: Some(CloneWindowStartupOptions::Copy(LocalCopyStartupOptions {
                    source: Some("https://example.test/repo.git".to_string()),
                    destination: Some(destination),
                    copy_mode: Some(LocalCopyMode::CompleteRepository),
                    destination_mode: LocalCopyDestinationMode::DropOnTop,
                    branch: None,
                    start_copy: false,
                },)),
            }))
        );
    }

    #[test]
    fn normalises_existing_copy_source_and_destination() {
        let destination = cwd_path("copies/repo");

        assert_eq!(
            parse(&[
                "gitmun",
                "copy",
                ".",
                "--to",
                "copies/repo",
                "--mode",
                "files-only",
            ]),
            CliOutcome::Launch(Some(ShellStartupAction {
                action: ContextAction::LocalCopyRepo,
                path: destination.clone(),
                paths: None,
                routing: None,
                window_options: Some(CloneWindowStartupOptions::Copy(LocalCopyStartupOptions {
                    source: Some(cwd_path(".")),
                    destination: Some(destination),
                    copy_mode: Some(LocalCopyMode::FilesOnly),
                    destination_mode: LocalCopyDestinationMode::DropOnTop,
                    branch: None,
                    start_copy: false,
                },)),
            }))
        );
    }

    #[test]
    fn parses_started_delete_existing_copy() {
        let destination = cwd_path("copies/repo");

        assert_eq!(
            parse(&[
                "gitmun",
                "--reuse-window",
                "copy",
                "https://example.test/repo.git",
                &destination,
                "--mode",
                "files-only",
                "--delete-existing",
                "--start",
            ]),
            CliOutcome::Launch(Some(ShellStartupAction {
                action: ContextAction::LocalCopyRepo,
                path: destination.clone(),
                paths: None,
                routing: Some(WindowRouting::ReuseWindow),
                window_options: Some(CloneWindowStartupOptions::Copy(LocalCopyStartupOptions {
                    source: Some("https://example.test/repo.git".to_string()),
                    destination: Some(destination),
                    copy_mode: Some(LocalCopyMode::FilesOnly),
                    destination_mode: LocalCopyDestinationMode::DeleteExisting,
                    branch: None,
                    start_copy: true,
                },)),
            }))
        );
    }

    #[test]
    fn copy_start_requires_source_destination_and_mode() {
        for (args, expected) in [
            (vec!["gitmun", "copy", "--start"], "SOURCE is required"),
            (
                vec!["gitmun", "copy", "source", "--start"],
                "DESTINATION is required",
            ),
            (
                vec!["gitmun", "copy", "source", "destination", "--start"],
                "--mode is required",
            ),
        ] {
            match parse(&args) {
                CliOutcome::Error(text) => assert!(text.contains(expected)),
                other => panic!("expected error outcome, got {other:?}"),
            }
        }
    }

    #[test]
    fn delete_existing_requires_files_only_mode() {
        for args in [
            vec!["gitmun", "copy", "--delete-existing"],
            vec![
                "gitmun",
                "copy",
                "--mode",
                "complete-repository",
                "--delete-existing",
            ],
        ] {
            match parse(&args) {
                CliOutcome::Error(text) => {
                    assert!(text.contains("--delete-existing requires --mode files-only"));
                }
                other => panic!("expected error outcome, got {other:?}"),
            }
        }
    }

    #[test]
    fn copy_rejects_two_destinations() {
        match parse(&[
            "gitmun",
            "copy",
            "source",
            "destination",
            "--to",
            "other-destination",
        ]) {
            CliOutcome::Error(text) => assert!(text.contains("cannot be used with")),
            other => panic!("expected error outcome, got {other:?}"),
        }
    }

    #[test]
    fn parses_copy_in_new_window() {
        match parse(&["gitmun", "--new-window", "copy"]) {
            CliOutcome::Launch(Some(action)) => {
                assert_eq!(action.routing, Some(WindowRouting::NewWindow));
                assert_eq!(action.action, ContextAction::LocalCopyRepo);
            }
            other => panic!("expected launch outcome, got {other:?}"),
        }
    }

    #[test]
    fn serialises_copy_window_options_for_the_frontend() {
        let options = CloneWindowStartupOptions::Copy(LocalCopyStartupOptions {
            source: Some("/source".to_string()),
            destination: Some("/destination".to_string()),
            copy_mode: Some(LocalCopyMode::FilesOnly),
            destination_mode: LocalCopyDestinationMode::DropOnTop,
            branch: None,
            start_copy: true,
        });

        assert_eq!(
            serde_json::to_value(options).expect("serialise startup options"),
            serde_json::json!({
                "operationMode": "copy",
                "options": {
                    "source": "/source",
                    "destination": "/destination",
                    "copyMode": "filesOnly",
                    "destinationMode": "dropOnTop",
                    "startCopy": true
                }
            })
        );
    }

    #[test]
    fn help_prints_without_launching() {
        match parse(&["gitmun", "--help"]) {
            CliOutcome::Print(text) => {
                assert!(text.contains("Usage:"));
                assert!(!text.contains("\n  copy"));
            }
            other => panic!("expected print outcome, got {other:?}"),
        }
    }

    #[test]
    fn version_command_and_flags_report_the_version() {
        for argument in ["version", "--version", "-V"] {
            assert_eq!(parse(&["gitmun", argument]), CliOutcome::Version);
        }
    }

    #[test]
    fn completions_print_without_launching() {
        match parse(&["gitmun", "completions", "bash"]) {
            CliOutcome::Print(text) => {
                assert!(text.contains("gitmun"));
                assert!(!text.contains("_copy"));
            }
            other => panic!("expected print outcome, got {other:?}"),
        }
    }

    #[test]
    fn unknown_flag_errors_without_launching() {
        match parse(&["gitmun", "--unknown"]) {
            CliOutcome::Error(text) => assert!(text.contains("--unknown")),
            other => panic!("expected error outcome, got {other:?}"),
        }
    }
}
