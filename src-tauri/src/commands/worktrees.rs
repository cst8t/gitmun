use crate::git::worktrees::management::{
    self, Removal, Status,
    archives::{self, Archive, Candidate, Outcome, Review},
};
use crate::instance_coordinator::{refresh_worktree_windows, with_open_checkouts};
use std::path::{Path, PathBuf};

async fn run<T: Send + 'static>(
    action: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(action)
        .await
        .map_err(|e| e.to_string())?
}

async fn mutate<T: Send + 'static>(
    repo: String,
    action: impl FnOnce(&str, &mut bool) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    run(move || apply_mutation(&repo, action, refresh_worktree_windows)).await
}

fn apply_mutation<T>(
    repo: &str,
    action: impl FnOnce(&str, &mut bool) -> Result<T, String>,
    refresh: impl FnOnce(&[PathBuf]),
) -> Result<T, String> {
    let mut attempted = false;
    let result = action(repo, &mut attempted);
    if (result.is_ok() || attempted)
        && let Ok(trees) = crate::git::worktrees::registered(Path::new(repo))
    {
        let targets = trees
            .into_iter()
            .filter(|t| !t.is_bare && !t.is_prunable)
            .filter_map(|t| dunce::canonicalize(t.path).ok())
            .collect::<Vec<_>>();
        refresh(&targets);
    }
    result
}

#[tauri::command]
pub async fn get_open_worktrees(repo_path: String) -> Result<Vec<String>, String> {
    run(move || {
        let trees =
            crate::git::worktrees::registered(Path::new(&repo_path)).map_err(|e| e.to_string())?;
        let active = dunce::canonicalize(repo_path).map_err(|e| e.to_string())?;
        with_open_checkouts(|open| {
            Ok(trees
                .into_iter()
                .filter(|t| {
                    let path =
                        dunce::canonicalize(&t.path).unwrap_or_else(|_| PathBuf::from(&t.path));
                    path != active && open.iter().any(|p| p.starts_with(&path))
                })
                .map(|t| t.path)
                .collect())
        })
    })
    .await
}

#[tauri::command]
pub async fn get_worktree_status(repo_path: String, target: String) -> Result<Status, String> {
    run(move || management::inspect(&repo_path, &target).map_err(|e| e.to_string())).await
}

#[tauri::command]
pub async fn lock_worktree(
    repo_path: String,
    target: String,
    reason: String,
) -> Result<(), String> {
    mutate(repo_path, move |repo, _| {
        management::set_lock(repo, &target, management::LockAction::Lock(&reason))
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn unlock_worktree(repo_path: String, review: management::Unlock) -> Result<(), String> {
    mutate(repo_path, move |repo, _| {
        management::set_lock(repo, &review.path, management::LockAction::Unlock(&review))
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn preview_remove_worktree(repo_path: String, target: String) -> Result<Removal, String> {
    run(move || {
        let preview = management::preview(&repo_path, &target).map_err(|e| e.to_string())?;
        with_open_checkouts(|open| {
            management::ensure_unused(Path::new(&target), open).map_err(|e| e.to_string())
        })?;
        Ok(preview)
    })
    .await
}

#[tauri::command]
pub async fn remove_worktree(
    repo_path: String,
    preview: Removal,
    acknowledged: bool,
) -> Result<(), String> {
    mutate(repo_path, move |repo, attempted| {
        with_open_checkouts(|open| {
            management::remove(repo, &preview, acknowledged, open, attempted)
                .map_err(|e| e.to_string())
        })
    })
    .await
}

#[tauri::command]
pub async fn preview_archive_worktrees(repo_path: String) -> Result<Vec<Review>, String> {
    run(move || {
        let open = with_open_checkouts(|paths| Ok(paths.to_vec()))?;
        archives::preview(&repo_path, &open).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
pub async fn archive_worktrees(
    repo_path: String,
    selection: Vec<Candidate>,
) -> Result<Vec<Outcome>, String> {
    mutate(repo_path, move |repo, attempted| {
        with_open_checkouts(|open| {
            archives::archive(repo, &selection, open, attempted).map_err(|e| e.to_string())
        })
    })
    .await
}

#[tauri::command]
pub async fn list_archived_worktrees(repo_path: String) -> Result<Vec<Archive>, String> {
    run(move || archives::list(&repo_path).map_err(|e| e.to_string())).await
}

#[tauri::command]
pub async fn restore_worktree_registration(
    repo_path: String,
    archive: Archive,
) -> Result<(), String> {
    mutate(repo_path, move |repo, attempted| {
        with_open_checkouts(|open| {
            archives::restore(repo, &archive, open, attempted).map_err(|e| e.to_string())
        })
    })
    .await
}

#[tauri::command]
pub async fn delete_worktree_archive(
    repo_path: String,
    archive: Archive,
    acknowledged: bool,
) -> Result<(), String> {
    mutate(repo_path, move |repo, attempted| {
        with_open_checkouts(|open| {
            archives::delete(repo, &archive, acknowledged, open, attempted)
                .map_err(|e| e.to_string())
        })
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktree_mutations_notify_after_writes_and_preserve_errors() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        assert!(
            crate::configured_git_command()
                .current_dir(&root)
                .arg("init")
                .output()
                .unwrap()
                .status
                .success()
        );
        for (attempted, outcome) in [
            (false, Err("GITMUN_WORKTREE_CHANGED")),
            (true, Err("GITMUN_WORKTREE_PARTIAL")),
            (true, Err("git failed")),
            (true, Ok(())),
        ] {
            let mut notified = false;
            let result = apply_mutation(
                root.to_str().unwrap(),
                |_, write| {
                    *write = attempted;
                    outcome.map_err(str::to_owned)
                },
                |paths| {
                    notified = true;
                    assert_eq!(paths, std::slice::from_ref(&root));
                },
            );
            assert_eq!(notified, attempted);
            assert_eq!(result, outcome.map_err(str::to_owned));
        }
    }
}
