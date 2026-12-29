use std::fs::{File, OpenOptions};
use std::path::Path;
use std::sync::Arc;

use super::quick_pull::{self, RestoreOutcome};
use super::{CliGitHandler, GitError, GitResult};
use crate::git::types::{
    CommitProgressEvent, GitHookAttemptResult, OperationResult, PullAnalysis, PullOutcome,
    PullResult, PullState, PullStrategy, PullStrategyRequest,
};

const LOCK_RETRIES: u32 = 10;

impl CliGitHandler {
    // Linked worktrees share refs/stash, including its numbered reflog entries.
    pub(crate) fn lock_stashes(path: &Path) -> GitResult<File> {
        let common = Self::common_dir(path)?;
        let lock_path = common.join("gitmun-stash.lock");
        let created = !lock_path.exists();
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)?;
        if created {
            super::shared_file::SharedPermissions::of(path)?.apply(&lock_path)?;
        }
        // A process that is just starting can briefly inherit a lock released here.
        let mut attempts = 0;
        while file.try_lock().is_err() {
            if attempts == LOCK_RETRIES {
                return Err(GitError::InvalidInput("GITMUN_QUICK_PULL_PENDING".into()));
            }
            attempts += 1;
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        Self::recover_stash_cleanup(path, &common)?;
        Ok(file)
    }

    pub fn analyse_current_pull(
        &self,
        repo_path: &str,
        fetch_first: bool,
    ) -> GitResult<PullAnalysis> {
        let path = Self::normalise_repo_path(repo_path)?;
        if fetch_first {
            let branch = Self::run_git_allow_exit_codes(
                &["symbolic-ref", "--quiet", "HEAD"],
                Some(&path),
                &[1],
            )?;
            if !branch.is_empty() {
                let remote = Self::run_git(
                    &[
                        "for-each-ref",
                        "--format=%(upstream:remotename)",
                        "--count=1",
                        &branch,
                    ],
                    Some(&path),
                )?;
                if !remote.is_empty() && remote != "." {
                    Self::run_git(&["fetch", "--prune", "--", &remote], Some(&path))?;
                }
            }
        }
        self.build_pull_analysis(&path)
    }

    pub fn quick_pull_with_progress(
        &self,
        request: &PullStrategyRequest,
        quick_pull: bool,
        expected_branch: &str,
        expected_upstream: &str,
        skip_hooks: bool,
        on_progress: Arc<dyn Fn(CommitProgressEvent) + Send + Sync>,
        stage: &dyn Fn(&str),
    ) -> GitResult<GitHookAttemptResult<PullResult>> {
        let path = Self::normalise_repo_path(&request.repo_path)?;
        let _lock = Self::lock_stashes(&path)?;
        let analysis = self.build_pull_analysis(&path)?;
        if analysis.current_branch.as_deref() != Some(expected_branch)
            || analysis.upstream_branch.as_deref() != Some(expected_upstream)
            || !matches!(analysis.state, PullState::BehindOnly | PullState::Divergent)
            || (matches!(request.strategy, PullStrategy::FfOnly) && analysis.ahead != 0)
        {
            return Err(GitError::InvalidInput("GITMUN_QUICK_PULL_CHANGED".into()));
        }
        // Refusing before the stash leaves the working tree alone.
        let pull = Self::prepare_pull(&path, Some(request.strategy))?;
        let record = if quick_pull && analysis.has_working_tree_changes {
            stage("stashing");
            Some(quick_pull::begin(&path, expected_branch)?)
        } else {
            None
        };
        stage("pulling");
        let attempt = if Self::current_branch_name(&path).as_deref() != Some(expected_branch)
            || Self::upstream_branch_name(&path).as_deref() != Some(expected_upstream)
        {
            Err(GitError::InvalidInput("GITMUN_QUICK_PULL_CHANGED".into()))
        } else {
            self.run_prepared_pull(&path, &request.strategy, &pull, skip_hooks, on_progress)
        };
        let outcome = if Self::is_merge_in_progress(&path) || Self::is_rebase_in_progress(&path) {
            PullOutcome::Conflicts
        } else if matches!(attempt, Ok(GitHookAttemptResult::Completed { .. })) {
            PullOutcome::Integrated
        } else {
            PullOutcome::PullFailed
        };
        let restore = if let Some(record) = &record {
            if outcome == PullOutcome::Conflicts {
                Some(RestoreOutcome::Retained)
            } else {
                stage("restoring");
                Some(
                    quick_pull::finish(&path, record, outcome == PullOutcome::PullFailed)
                        .unwrap_or(RestoreOutcome::Retained),
                )
            }
        } else {
            None
        };
        let (operation, hook_warning, output_truncated) = match attempt {
            Ok(GitHookAttemptResult::Completed {
                result,
                hook_warning,
                output_truncated,
            }) => (result, hook_warning, output_truncated),
            Ok(GitHookAttemptResult::HookRejected {
                hook_name,
                exit_status,
                output,
                output_truncated,
                bypass_supported,
            }) => {
                if matches!(restore, None | Some(RestoreOutcome::Restored)) {
                    return Ok(GitHookAttemptResult::HookRejected {
                        hook_name,
                        exit_status,
                        output,
                        output_truncated,
                        bypass_supported,
                    });
                }
                (
                    OperationResult {
                        message: hook_name,
                        output,
                        repo_path: Some(request.repo_path.clone()),
                        backend_used: "git-cli".into(),
                        interpreted_error: None,
                    },
                    None,
                    output_truncated,
                )
            }
            Err(error) if record.is_none() => return Err(error),
            Err(error) => (
                OperationResult {
                    message: error.to_string(),
                    output: None,
                    repo_path: Some(request.repo_path.clone()),
                    backend_used: "git-cli".into(),
                    interpreted_error: None,
                },
                None,
                false,
            ),
        };
        Ok(GitHookAttemptResult::Completed {
            result: PullResult {
                operation,
                outcome,
                restore,
                stash_oid: record.and_then(|record| record.stash_oid),
            },
            hook_warning,
            output_truncated,
        })
    }
}
