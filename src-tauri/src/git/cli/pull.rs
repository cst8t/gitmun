use super::*;

/// One fetched and checked commit, with the command that integrates it.
///
/// `git pull` would fetch again and could bring in commits that were never checked.
pub(super) struct PreparedPull {
    pub(super) args: Vec<String>,
    pub(super) rebases: bool,
    submodule_mode: Option<&'static str>,
}

enum ConfiguredRebase {
    Off,
    On,
    KeepMerges,
    /// Holds the setting that asks for it.
    Interactive(String),
}

struct Fetched {
    commit: String,
    /// The line that `git fmt-merge-msg` describes.
    source: Vec<u8>,
}

impl CliGitHandler {
    /// Without a requested strategy this follows `pull.rebase`, `branch.<name>.rebase`
    /// and `pull.ff`.
    pub(super) fn prepare_pull(
        repo: &Path,
        requested: Option<PullStrategy>,
    ) -> GitResult<PreparedPull> {
        let Fetched { commit, source } = Self::fetch_upstream(repo)?;
        let unborn = Self::commit_id(repo, "HEAD").is_none();
        let fast_forwards = unborn || Self::fast_forwards(repo, &commit)?;
        let ff = Self::config_value(repo, "pull.ff")?;
        let mut keep_merges = false;
        let strategy = match requested {
            // A branch without commits can only adopt the upstream commit.
            _ if unborn => PullStrategy::FfOnly,
            Some(strategy) => strategy,
            // This setting takes precedence over a configured rebase.
            None if ff == "only" => PullStrategy::Merge,
            None => match Self::configured_rebase(repo)? {
                Some(ConfiguredRebase::Off) => PullStrategy::Merge,
                Some(ConfiguredRebase::On) => PullStrategy::Rebase,
                Some(ConfiguredRebase::KeepMerges) => {
                    keep_merges = true;
                    PullStrategy::Rebase
                }
                // Git opens no editor when there is nothing to replay.
                Some(ConfiguredRebase::Interactive(_)) if fast_forwards => PullStrategy::Rebase,
                Some(ConfiguredRebase::Interactive(key)) => {
                    return Err(GitError::InvalidInput(format!(
                        "GITMUN_INTEGRATION_REBASE_INTERACTIVE:{key}"
                    )));
                }
                None if fast_forwards || !ff.is_empty() => PullStrategy::Merge,
                // Git asks for a choice when the branches have diverged.
                None => PullStrategy::FfOnly,
            },
        };
        let rebases = matches!(strategy, PullStrategy::Rebase);

        let incoming = if rebases {
            Incoming::Rebase
        } else {
            Incoming::Merge
        };
        Self::check_ignored_files(repo, incoming, &commit)?;
        let submodule_mode = if Self::config_flag(repo, "submodule.recurse")? {
            Self::check_nested_submodules(repo, &commit)?;
            Some(if rebases { "--rebase" } else { "--checkout" })
        } else {
            None
        };

        let message;
        let mut args = Vec::new();
        match strategy {
            PullStrategy::Rebase if fast_forwards => {
                args.extend(["merge", "--ff-only"]);
                if Self::config_flag(repo, "rebase.autoStash")? {
                    args.push("--autostash");
                }
                args.push(&commit);
            }
            PullStrategy::Rebase => {
                args.push("rebase");
                if keep_merges {
                    args.push("--rebase-merges");
                }
                args.extend(["--onto", &commit]);
            }
            PullStrategy::FfOnly => {
                args.extend(["merge", "--ff-only", "--no-autostash", &commit]);
            }
            PullStrategy::Merge => {
                args.push("merge");
                match ff.as_str() {
                    "" => {}
                    // Choosing to merge overrides the setting, as `--no-rebase` does.
                    "only" if requested.is_some() => args.push("--ff"),
                    "only" => args.push("--ff-only"),
                    _ if Self::config_flag(repo, "pull.ff")? => args.push("--ff"),
                    _ => args.push("--no-ff"),
                }
                message = Self::run_git_with_stdin(&["fmt-merge-msg"], repo, &source)?;
                args.extend(["--no-log", "-m", message.trim(), &commit]);
            }
        }
        let mut args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
        if rebases && !fast_forwards {
            args.push(Self::rebase_upstream(repo, &commit)?);
        }
        Ok(PreparedPull {
            args,
            rebases,
            submodule_mode,
        })
    }

    pub(super) fn update_pulled_submodules(repo: &Path, pull: &PreparedPull) -> GitResult<()> {
        if let Some(mode) = pull.submodule_mode {
            Self::run_git(&["submodule", "update", "--recursive", mode], Some(repo))?;
        }
        Ok(())
    }

    /// Fetches the upstream of the current branch once, and names what arrived.
    fn fetch_upstream(repo: &Path) -> GitResult<Fetched> {
        let remote = Self::default_remote_name(repo);
        Self::run_git(&["fetch", "--", &remote], Some(repo))?;
        let fetched = match resolve_git_dir(repo) {
            Some(directory) => fs::read(directory.join("FETCH_HEAD"))?,
            None => Vec::new(),
        };
        let mut upstreams = fetched
            .split_inclusive(|byte| *byte == b'\n')
            .filter(|line| line.split(|byte| *byte == b'\t').nth(1) == Some(b""));
        let (Some(line), None) = (upstreams.next(), upstreams.next()) else {
            return Err(GitError::CommandFailed {
                command: "git fetch".into(),
                stderr: "fatal: no such ref was fetched".into(),
                exit_code: None,
            });
        };
        let id = line.split(|byte| *byte == b'\t').next().unwrap_or_default();
        let id = format!("{}^{{commit}}", String::from_utf8_lossy(id));
        Ok(Fetched {
            commit: Self::run_git(&["rev-parse", "--verify", &id], Some(repo))?,
            source: line.to_owned(),
        })
    }

    /// Commits that the upstream has dropped since the branch left it are not replayed.
    fn rebase_upstream(repo: &Path, target: &str) -> GitResult<String> {
        let Some(tracking) = Self::upstream_branch_name(repo) else {
            return Ok(target.to_owned());
        };
        let fork = Self::run_git_allow_exit_codes(
            &["merge-base", "--fork-point", &tracking, "HEAD"],
            Some(repo),
            &[1],
        )?;
        if fork.is_empty() {
            return Ok(target.to_owned());
        }
        let base = Self::run_git_allow_exit_codes(
            &["merge-base", "--octopus", "HEAD", target, &fork],
            Some(repo),
            &[1],
        )?;
        Ok(if base == fork {
            target.to_owned()
        } else {
            fork
        })
    }

    fn configured_rebase(repo: &Path) -> GitResult<Option<ConfiguredRebase>> {
        let branch = Self::current_branch_name(repo).unwrap_or_default();
        for key in [format!("branch.{branch}.rebase"), "pull.rebase".to_owned()] {
            match Self::config_value(repo, &key)?.as_str() {
                "merges" | "m" => return Ok(Some(ConfiguredRebase::KeepMerges)),
                "interactive" | "i" => return Ok(Some(ConfiguredRebase::Interactive(key))),
                _ => {}
            }
            // Git decides what counts as a boolean, and rejects everything else.
            let flag = Self::run_git_allow_exit_codes(
                &["config", "--type=bool", "--get", &key],
                Some(repo),
                &[1],
            )
            .map_err(|_| {
                GitError::InvalidInput(format!("GITMUN_INTEGRATION_REBASE_INVALID:{key}"))
            })?;
            match flag.as_str() {
                "true" => return Ok(Some(ConfiguredRebase::On)),
                "false" => return Ok(Some(ConfiguredRebase::Off)),
                _ => {}
            }
        }
        Ok(None)
    }

    pub(super) fn config_value(repo: &Path, key: &str) -> GitResult<String> {
        Self::run_git_allow_exit_codes(&["config", "--get", key], Some(repo), &[1])
    }

    pub(super) fn config_flag(repo: &Path, key: &str) -> GitResult<bool> {
        let value = Self::run_git_allow_exit_codes(
            &["config", "--type=bool", "--get", key],
            Some(repo),
            &[1],
        )?;
        Ok(value == "true")
    }

    fn fast_forwards(repo: &Path, commit: &str) -> GitResult<bool> {
        let missing = Self::run_git(
            &["rev-list", "--max-count=1", "HEAD", "--not", commit],
            Some(repo),
        )?;
        Ok(missing.is_empty())
    }
}
