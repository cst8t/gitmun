//! Stashes selected paths without touching anything outside the selection.

use super::recovery::{Entry, RecoveryStore, inspect_entry};
use super::*;

struct SelectedPath<'a> {
    name: &'a str,
    /// What was in the worktree before anything was captured.
    entry: Entry,
    in_index: bool,
    in_head: bool,
    /// Submodules keep their folder. Only the recorded commit is stashed.
    submodule: bool,
}

impl SelectedPath<'_> {
    fn is_tracked(&self) -> bool {
        self.in_head || self.in_index
    }

    fn is_leaf(&self) -> bool {
        matches!(self.entry, Entry::File(_) | Entry::Link(_))
    }
}

fn selection_changed() -> GitError {
    GitError::InvalidInput("stash_selection_changed".into())
}

fn blocked(path: &str) -> GitError {
    GitError::InvalidInput(format!("GITMUN_STASH_PATH_BLOCKED:{path}"))
}

fn recovery_needed(store: &RecoveryStore) -> GitError {
    GitError::InvalidInput(format!("GITMUN_STASH_RECOVERY:{}", store.root.display()))
}

fn cleanup_failed(error: impl std::fmt::Display) -> GitError {
    GitError::InvalidInput(format!("stash_saved_cleanup_failed: {error}"))
}

/// Finds the selected paths in `ls-tree` or `ls-files --stage` records, and whether
/// each is a submodule.
fn recorded_paths(output: &[u8], selected: &HashSet<&str>) -> HashMap<String, bool> {
    output
        .split(|byte| *byte == 0)
        .filter_map(|record| {
            let tab = record.iter().position(|byte| *byte == b'\t')?;
            let name = String::from_utf8_lossy(&record[tab + 1..]);
            selected
                .contains(name.as_ref())
                .then(|| (name.into_owned(), record.starts_with(b"160000 ")))
        })
        .collect()
}

/// Keeps the time of the index. Git compares it with the files it describes to find
/// edits that changed neither the size nor the second of a file's last change.
fn copy_index(from: &Path, to: &mut fs::File) -> std::io::Result<()> {
    let mut source = fs::File::open(from)?;
    std::io::copy(&mut source, to)?;
    to.set_modified(source.metadata()?.modified()?)
}

/// Finds something in a folder that clearing the selection would remove unsaved.
fn unselected_inside(
    folder: &Path,
    name: &str,
    selected: &HashSet<&str>,
) -> std::io::Result<Option<String>> {
    if folder.join(".git").symlink_metadata().is_ok() {
        return Ok(Some(name.to_string()));
    }
    for child in fs::read_dir(folder)? {
        let child = child?;
        let file_name = child.file_name();
        let child_name = format!("{name}/{}", file_name.to_string_lossy());
        if child.file_type()?.is_dir() {
            if let Some(found) = unselected_inside(&child.path(), &child_name, selected)? {
                return Ok(Some(found));
            }
        } else if file_name.to_str().is_none() || !selected.contains(child_name.as_str()) {
            return Ok(Some(child_name));
        }
    }
    Ok(None)
}

/// Finds a file or link that stands where a folder of `name` belongs.
fn unselected_parent(
    repo: &Path,
    name: &str,
    selected: &HashSet<&str>,
) -> std::io::Result<Option<String>> {
    for (offset, _) in name.match_indices('/') {
        let parent = &name[..offset];
        match repo.join(parent).symlink_metadata() {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Ok((!selected.contains(parent)).then(|| parent.to_string())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        }
    }
    Ok(None)
}

/// Removes a folder only if nothing but folders is left in it.
fn remove_empty_folders(folder: &Path) {
    if let Ok(children) = fs::read_dir(folder) {
        for child in children.flatten() {
            if child.file_type().is_ok_and(|kind| kind.is_dir()) {
                remove_empty_folders(&child.path());
            }
        }
    }
    drop(fs::remove_dir(folder));
}

impl CliGitHandler {
    /// Runs Git on another index, with NUL-separated paths as its input.
    fn run_git_with_index(
        repo: &Path,
        index: &Path,
        args: &[&str],
        paths: &[&str],
    ) -> GitResult<String> {
        let mut command =
            crate::git_command_with_environment(&[("GIT_INDEX_FILE", index.as_os_str())]);
        Self::configure_command(&mut command);
        let mut input = Vec::new();
        for path in paths {
            input.extend_from_slice(path.as_bytes());
            input.push(0);
        }
        let output = Self::git_bytes_with_stdin(command, args, repo, &input)?;
        Ok(String::from_utf8_lossy(&output).trim_end().to_string())
    }

    fn reset_paths(repo: &Path, index: &Path, paths: &[String]) -> GitResult<()> {
        let args = [
            "--literal-pathspecs",
            "reset",
            "--quiet",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ];
        let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
        Self::run_git_with_index(repo, index, &args, &paths).map(drop)
    }

    /// Records exactly these paths. Unlike `git add`, this never includes the
    /// contents of a folder that has replaced a file.
    fn record_paths(repo: &Path, index: &Path, paths: &[&str]) -> GitResult<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let args = [
            "update-index",
            "--add",
            "--remove",
            "--replace",
            "-z",
            "--stdin",
        ];
        Self::run_git_with_index(repo, index, &args, paths).map(drop)
    }

    /// Inspects the selection, and stops if clearing it would remove anything else.
    fn inspect_selection<'a>(
        repo: &Path,
        paths: &'a [String],
        selected: &HashSet<&str>,
        include_untracked: bool,
    ) -> GitResult<Vec<SelectedPath<'a>>> {
        let head = recorded_paths(
            &Self::run_git_bytes(&["ls-tree", "-r", "-z", "HEAD"], Some(repo))?,
            selected,
        );
        let index = recorded_paths(
            &Self::run_git_bytes(&["ls-files", "--stage", "-z"], Some(repo))?,
            selected,
        );
        let is_recorded = |name: &String| head.contains_key(name) || index.contains_key(name);
        // Listing untracked files reads the whole worktree.
        let untracked: HashSet<String> = if include_untracked && !paths.iter().all(is_recorded) {
            Self::stashable_untracked_paths(repo)?.into_iter().collect()
        } else {
            HashSet::new()
        };
        let mut inspected = Vec::with_capacity(paths.len());
        for name in paths {
            let full = repo.join(name);
            let (head_entry, index_entry) = (head.get(name), index.get(name));
            let tracked = is_recorded(name);
            if !tracked && !untracked.contains(name) {
                return Err(selection_changed());
            }
            if head_entry.is_some()
                && let Some(parent) = unselected_parent(repo, name, selected)?
            {
                return Err(blocked(&parent));
            }
            let entry = inspect_entry(&full).map_err(|error| match error {
                GitError::InvalidInput(_) => blocked(name),
                error => error,
            })?;
            let submodule =
                entry == Entry::Directory && *head_entry.or(index_entry).unwrap_or(&false);
            if entry == Entry::Directory
                && !submodule
                && let Some(child) = unselected_inside(&full, name, selected)?
            {
                return Err(blocked(&child));
            }
            let path = SelectedPath {
                name,
                entry,
                in_index: index_entry.is_some(),
                in_head: head_entry.is_some(),
                submodule,
            };
            if !tracked && !path.is_leaf() {
                return Err(selection_changed());
            }
            inspected.push(path);
        }
        Self::ignore_old_case_names(repo, &mut inspected)?;
        Ok(inspected)
    }

    /// Where case is ignored, the old name of a renamed file also finds the new one.
    fn ignore_old_case_names(repo: &Path, paths: &mut [SelectedPath<'_>]) -> GitResult<()> {
        let is_old_name = |path: &SelectedPath| path.in_head && !path.in_index && path.is_leaf();
        if !paths.iter().any(is_old_name) || !Self::config_flag(repo, "core.ignoreCase")? {
            return Ok(());
        }
        let current: HashSet<String> = paths
            .iter()
            .filter(|path| path.in_index)
            .map(|path| path.name.to_lowercase())
            .collect();
        for path in paths {
            if is_old_name(path) && current.contains(&path.name.to_lowercase()) {
                path.entry = Entry::Missing;
            }
        }
        Ok(())
    }

    fn require_only_selected(
        repo: &Path,
        head_tree: &str,
        tree: &str,
        selected: &HashSet<&str>,
    ) -> GitResult<()> {
        if tree == head_tree {
            return Ok(());
        }
        let changed = Self::run_git_bytes(
            &[
                "diff-tree",
                "-r",
                "-z",
                "--name-only",
                "--no-renames",
                head_tree,
                tree,
            ],
            Some(repo),
        )?;
        for path in changed
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty())
        {
            let path = String::from_utf8_lossy(path);
            if !selected.contains(path.as_ref()) {
                return Err(blocked(&path));
            }
        }
        Ok(())
    }

    pub(super) fn stash_selection(
        repo: &Path,
        request: &StashPushRequest,
        paths: &[String],
    ) -> GitResult<String> {
        let index_path = PathBuf::from(Self::run_git(
            &["rev-parse", "--path-format=absolute", "--git-path", "index"],
            Some(repo),
        )?);
        let lock_path = shared_file::lock_path(&index_path);
        let mut index_lock = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)?;
        let result = Self::store_and_clear(repo, request, paths, &index_path, &mut index_lock);
        drop(index_lock);
        match result {
            Ok((output, notice)) => {
                if let Err(error) = fs::rename(&lock_path, &index_path) {
                    drop(fs::remove_file(&lock_path));
                    return Err(cleanup_failed(error));
                }
                notice.map_or(Ok(output), Err)
            }
            Err(error) => {
                drop(fs::remove_file(&lock_path));
                Err(error)
            }
        }
    }

    /// Fills the index lock with the index to install. An error leaves the current
    /// index in place. The second value is a problem to report after installing it.
    ///
    /// Stash includes the entire index, even with pathspecs. Isolate it while the
    /// real index is locked, so unrelated staged entries never change.
    fn store_and_clear(
        repo: &Path,
        request: &StashPushRequest,
        names: &[String],
        index_path: &Path,
        index_lock: &mut fs::File,
    ) -> GitResult<(String, Option<GitError>)> {
        let temporary = tempfile::tempdir()?;
        let stash_index = temporary.path().join("stash-index");
        let final_index = temporary.path().join("final-index");
        for copy in [&stash_index, &final_index] {
            copy_index(index_path, &mut fs::File::create_new(copy)?)?;
        }
        let revisions = Self::run_git(&["rev-parse", "HEAD", "HEAD^{tree}"], Some(repo))?;
        let (head, head_tree) = revisions.split_once('\n').ok_or_else(selection_changed)?;
        let selected: HashSet<&str> = names.iter().map(String::as_str).collect();
        let paths = Self::inspect_selection(repo, names, &selected, request.include_untracked)?;

        let excluded = Self::staged_paths_excluding(repo, &selected)?;
        if !excluded.is_empty() {
            Self::reset_paths(repo, &stash_index, &excluded)?;
        }
        let index_tree = Self::run_git_with_index(repo, &stash_index, &["write-tree"], &[])?;
        let changed: Vec<&str> = paths
            .iter()
            .filter(|path| path.is_tracked() && (path.in_index || path.is_leaf() || path.submodule))
            .map(|path| path.name)
            .collect();
        Self::record_paths(repo, &stash_index, &changed)?;
        let worktree_tree = Self::run_git_with_index(repo, &stash_index, &["write-tree"], &[])?;
        Self::require_only_selected(repo, head_tree, &index_tree, &selected)?;
        Self::require_only_selected(repo, head_tree, &worktree_tree, &selected)?;

        let untracked: Vec<&str> = paths
            .iter()
            .filter(|path| !path.is_tracked())
            .map(|path| path.name)
            .collect();
        if index_tree == head_tree && worktree_tree == head_tree && untracked.is_empty() {
            copy_index(index_path, index_lock)?;
            return Ok(("No local changes to save".to_string(), None));
        }

        let index_commit = Self::run_git(
            &["commit-tree", &index_tree, "-p", head, "-m", "index"],
            Some(repo),
        )?;
        let mut commit_args = vec![
            "commit-tree",
            worktree_tree.as_str(),
            "-p",
            head,
            "-p",
            index_commit.as_str(),
        ];
        let untracked_commit = if untracked.is_empty() {
            None
        } else {
            let untracked_index = temporary.path().join("untracked-index");
            Self::run_git_with_index(repo, &untracked_index, &["read-tree", "--empty"], &[])?;
            Self::record_paths(repo, &untracked_index, &untracked)?;
            let tree = Self::run_git_with_index(repo, &untracked_index, &["write-tree"], &[])?;
            Some(Self::run_git(
                &["commit-tree", &tree, "-m", "untracked files"],
                Some(repo),
            )?)
        };
        if let Some(ref commit) = untracked_commit {
            commit_args.extend(["-p", commit.as_str()]);
        }
        let message = request
            .message
            .as_deref()
            .map(str::trim)
            .filter(|message| !message.is_empty())
            .unwrap_or("WIP");
        commit_args.extend(["-m", message]);
        let stash_commit = Self::run_git(&commit_args, Some(repo))?;
        Self::reset_paths(repo, &final_index, names)?;
        copy_index(&final_index, index_lock)?;
        index_lock.sync_all()?;

        let restore: Vec<&str> = paths
            .iter()
            .filter(|path| path.in_head && !path.submodule)
            .map(|path| path.name)
            .collect();
        let added: Vec<PathBuf> = paths
            .iter()
            .filter(|path| path.is_leaf() && path.in_index && !path.in_head)
            .map(|path| repo.join(path.name))
            .collect();
        let replaced_by_folder: Vec<PathBuf> = paths
            .iter()
            .filter(|path| path.entry == Entry::Directory && !path.submodule)
            .map(|path| repo.join(path.name))
            .collect();
        let remove: Vec<(PathBuf, Entry)> = paths
            .into_iter()
            .filter(SelectedPath::is_leaf)
            .map(|path| (repo.join(path.name), path.entry))
            .collect();
        // Created first, so that a failure here still leaves nothing half done.
        let mut store = if remove.is_empty() {
            None
        } else {
            Some(RecoveryStore::create(repo, "stash", &remove)?)
        };
        if let Err(error) = Self::run_git(
            &["stash", "store", "-m", message, &stash_commit],
            Some(repo),
        ) {
            if let Some(store) = &store {
                store.put_back();
            }
            return Err(error);
        }

        if let Some(store) = &mut store {
            for (path, entry) in remove {
                if let Err(error) = store.take(repo, path, &entry) {
                    return Err(if !store.put_back() {
                        recovery_needed(store)
                    } else if matches!(error, GitError::InvalidInput(_)) {
                        GitError::InvalidInput("GITMUN_STASH_NOT_CLEARED".into())
                    } else {
                        cleanup_failed(error)
                    });
                }
            }
        }
        for path in &replaced_by_folder {
            remove_empty_folders(path);
        }
        for path in &added {
            for parent in path
                .ancestors()
                .skip(1)
                .take_while(|parent| *parent != repo)
            {
                if fs::remove_dir(parent).is_err() {
                    break;
                }
            }
        }
        let notice = Self::restore_from_index(repo, &final_index, &restore, store.as_ref());
        Ok((String::new(), notice))
    }

    /// The old contents have moved away. Without --force, Git refuses to overwrite
    /// anything saved at these paths in the meantime.
    fn restore_from_index(
        repo: &Path,
        index: &Path,
        paths: &[&str],
        store: Option<&RecoveryStore>,
    ) -> Option<GitError> {
        if paths.is_empty() {
            return None;
        }
        let args = ["checkout-index", "-z", "--stdin"];
        let error = Self::run_git_with_index(repo, index, &args, paths).err()?;
        let incomplete = paths
            .iter()
            .any(|path| repo.join(path).symlink_metadata().is_err());
        Some(match store {
            _ if !incomplete => GitError::InvalidInput("GITMUN_STASH_SAVED_NEWER".into()),
            Some(store) => {
                store.keep();
                recovery_needed(store)
            }
            None => cleanup_failed(error),
        })
    }
}
