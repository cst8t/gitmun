use super::safety::{path_on_disk, split_record};
use super::*;
use std::ffi::OsString;

/// Pathspecs per command, which keeps Windows command lines within their limit.
const PATHS_PER_COMMAND: usize = 50;

#[derive(Clone, Copy)]
pub(super) enum Incoming {
    Merge,
    Rebase,
    Commit,
    Revert,
    Stash,
    Checkout,
}

impl CliGitHandler {
    /// Git treats ignored files as expendable and replaces them without a warning.
    /// Only branch switching can turn that off, so other operations are checked first.
    pub(super) fn check_ignored_files(
        repo: &Path,
        incoming: Incoming,
        name: &str,
    ) -> GitResult<()> {
        // Git explains an unusable target itself.
        let Some(target) = Self::commit_id(repo, name) else {
            return Ok(());
        };
        let Some(head) = Self::commit_id(repo, "HEAD") else {
            // Only a merge can start a branch that has no commits.
            if matches!(incoming, Incoming::Merge) {
                let tree = Self::run_git_bytes(
                    &["ls-tree", "-r", "--name-only", "-z", &target],
                    Some(repo),
                )?;
                return Self::reject_ignored_files(repo, split_paths(&tree).collect());
            }
            return Ok(());
        };
        // A rebase lists a file once for every commit that touches it.
        let mut paths = HashSet::new();
        let mut changes = |args: &[&str]| -> GitResult<()> {
            let mut command = vec!["diff-tree", "--root", "-r", "--no-commit-id"];
            command.extend(["--no-renames", "--diff-filter=d", "--name-only", "-z"]);
            command.extend(args);
            paths.extend(split_paths(&Self::run_git_bytes(&command, Some(repo))?));
            Ok(())
        };
        let merge_base =
            || Self::run_git_allow_exit_codes(&["merge-base", &head, &target], Some(repo), &[1]);
        match incoming {
            Incoming::Merge => {
                let base = merge_base()?;
                if base == target {
                    return Ok(());
                }
                changes(&[if base.is_empty() { &head } else { &base }, &target])?;
            }
            Incoming::Rebase => {
                if merge_base()? == target {
                    return Ok(());
                }
                changes(&[&head, &target])?;
                // A replayed commit can add a file that a later one stops tracking.
                let replayed = format!("{target}..{head}");
                paths.extend(split_paths(&Self::run_git_bytes(
                    &[
                        "log",
                        "--format=",
                        "--no-renames",
                        "--diff-filter=d",
                        "--name-only",
                        "-z",
                        &replayed,
                    ],
                    Some(repo),
                )?));
            }
            Incoming::Commit => changes(&[&target])?,
            Incoming::Revert => changes(&["-R", &target])?,
            Incoming::Stash => changes(&[&format!("{target}^1"), &target])?,
            Incoming::Checkout if head == target => return Ok(()),
            Incoming::Checkout => changes(&[&head, &target])?,
        }
        Self::reject_ignored_files(repo, paths)
    }

    /// `git submodule update` cannot be told to keep ignored files.
    pub(super) fn check_submodule_checkout(
        submodule: &Path,
        target: &str,
        recursive: bool,
    ) -> GitResult<()> {
        if !submodule.join(".git").exists() {
            return Ok(());
        }
        if Self::commit_id(submodule, target).is_none() {
            let remote = Self::default_remote_name(submodule);
            if Self::run_git(&["fetch", &remote], Some(submodule)).is_err()
                || Self::commit_id(submodule, target).is_none()
            {
                Self::run_git(&["fetch", &remote, target], Some(submodule))?;
            }
        }
        Self::check_ignored_files(submodule, Incoming::Checkout, target)?;
        if recursive {
            Self::check_nested_submodules(submodule, target)?;
        }
        Ok(())
    }

    pub(super) fn check_nested_submodules(repo: &Path, commit: &str) -> GitResult<()> {
        let tree = Self::run_git_bytes(&["ls-tree", "-r", "-z", commit], Some(repo))?;
        for entry in tree.split(|byte| *byte == 0) {
            let Some((details, path)) = split_record(entry) else {
                continue;
            };
            if let Some(commit) = details.strip_prefix(b"160000 commit ") {
                let commit = String::from_utf8_lossy(commit);
                Self::check_submodule_checkout(&repo.join(&path), &commit, true).map_err(
                    |error| match collision_path(&error) {
                        Some(name) => collision(&format!("{}/{name}", path.display())),
                        None => error,
                    },
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn submodule_collision(error: GitError) -> GitError {
        if collision_path(&error).is_some() {
            Self::submodule_input_error("SUBMODULE_COLLISION", error)
        } else {
            error
        }
    }

    pub(super) fn commit_id(repo: &Path, name: &str) -> Option<String> {
        let name = format!("{name}^{{commit}}");
        Self::run_git(
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "--end-of-options",
                &name,
            ],
            Some(repo),
        )
        .ok()
    }

    fn reject_ignored_files(repo: &Path, paths: HashSet<PathBuf>) -> GitResult<()> {
        let mut directories = HashSet::new();
        let present = paths
            .iter()
            .filter_map(|path| existing_obstacle(repo, path, &mut directories))
            .collect::<HashSet<_>>();
        if present.is_empty() {
            return Ok(());
        }
        let ignore_case = Self::config_flag(repo, "core.ignorecase")?;
        let tracked = split_paths(&Self::run_git_bytes(&["ls-files", "-z"], Some(repo))?)
            .map(|path| Self::path_key(&path, ignore_case))
            .collect::<HashSet<_>>();
        let magic = if ignore_case {
            "literal,icase"
        } else {
            "literal"
        };
        let pathspecs = present
            .into_iter()
            .filter(|path| !tracked.contains(&Self::path_key(path, ignore_case)))
            .map(|path| {
                let mut pathspec = OsString::from(format!(":({magic})"));
                pathspec.push(path);
                pathspec
            })
            .collect::<Vec<_>>();
        for pathspecs in pathspecs.chunks(PATHS_PER_COMMAND) {
            let mut args = vec!["ls-files", "--others", "--ignored", "--exclude-standard"];
            args.extend(["-z", "--"]);
            let mut command = crate::git_command();
            Self::configure_command(&mut command);
            let output = command
                .current_dir(repo)
                .args(&args)
                .args(pathspecs)
                .output()?;
            if !output.status.success() {
                return Err(Self::command_failed(&args, &output));
            }
            if let Some(path) = split_paths(&output.stdout).next() {
                return Err(collision(&path.display().to_string()));
            }
        }
        Ok(())
    }
}

const COLLISION: &str = "GITMUN_INTEGRATION_COLLISION:";

fn collision(path: &str) -> GitError {
    GitError::InvalidInput(format!("{COLLISION}{path}"))
}

fn collision_path(error: &GitError) -> Option<&str> {
    match error {
        GitError::InvalidInput(message) => message.strip_prefix(COLLISION),
        _ => None,
    }
}

fn split_paths(bytes: &[u8]) -> impl Iterator<Item = PathBuf> {
    bytes
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
        .map(path_on_disk)
}

/// The path itself, or the parent that is not a directory.
fn existing_obstacle<'a>(
    repo: &Path,
    path: &'a Path,
    directories: &mut HashSet<&'a Path>,
) -> Option<&'a Path> {
    let mut parents = path.ancestors().skip(1).collect::<Vec<_>>();
    // The last ancestor is the repository itself.
    parents.pop();
    for parent in parents.into_iter().rev() {
        if directories.contains(parent) {
            continue;
        }
        if !repo.join(parent).symlink_metadata().ok()?.is_dir() {
            return Some(parent);
        }
        directories.insert(parent);
    }
    repo.join(path).symlink_metadata().ok().map(|_| path)
}
