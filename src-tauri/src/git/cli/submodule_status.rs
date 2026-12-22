use std::collections::{HashMap, HashSet};
use std::path::Path;

use super::{CliGitHandler, ConfiguredSubmodule, GitResult, SubmoduleStatus};

#[derive(Default)]
struct Gitlinks {
    index_commits: HashMap<String, String>,
    head_commits: HashMap<String, String>,
    conflicted_paths: HashSet<String>,
    gitlink_paths: HashSet<String>,
}

impl Gitlinks {
    fn from_status(outcome: &gix::status::Outcome) -> Option<Self> {
        use gix::index::entry::{Mode, Stage};

        let index = &outcome.worktree_index;
        if index.is_sparse() {
            return None;
        }
        // Gix already materialised the HEAD tree for the staged diff.
        let head = &outcome.tree_index.as_ref()?.tree_index;
        let mut links = Self::default();
        for entry in index.entries() {
            let conflicted = entry.stage() != Stage::Unconflicted;
            if !conflicted && entry.mode != Mode::COMMIT {
                continue;
            }
            let path = String::from_utf8_lossy(entry.path(index)).into_owned();
            if conflicted {
                links.conflicted_paths.insert(path.clone());
            }
            if entry.mode == Mode::COMMIT {
                links.gitlink_paths.insert(path.clone());
                if !conflicted {
                    links.index_commits.insert(path, entry.id.to_string());
                }
            }
        }
        for entry in head
            .entries()
            .iter()
            .filter(|entry| entry.mode == Mode::COMMIT)
        {
            let path = String::from_utf8_lossy(entry.path(head)).into_owned();
            links.head_commits.insert(path, entry.id.to_string());
        }
        Some(links)
    }
}

impl CliGitHandler {
    pub(super) fn collect_configured_submodules(
        repo_path: &Path,
    ) -> GitResult<Vec<ConfiguredSubmodule>> {
        if !repo_path.join(".gitmodules").exists() {
            return Ok(Vec::new());
        }
        let output = Self::run_git_allow_exit_codes(
            &["config", "--null", "--file", ".gitmodules", "--list"],
            Some(repo_path),
            &[1],
        )?;
        let mut values = HashMap::new();
        for record in output.split('\0') {
            if let Some((key, value)) = record.split_once('\n') {
                values.insert(key.to_owned(), value.to_owned());
            }
        }
        let mut configured = Vec::new();
        for (key, path) in &values {
            let Some(name) = Self::submodule_name_from_key(key, ".path") else {
                continue;
            };
            if path.is_empty() {
                continue;
            }
            configured.push(ConfiguredSubmodule {
                name: name.to_string(),
                path: path.clone(),
                configured_url: values
                    .get(&format!("submodule.{name}.url"))
                    .filter(|value| !value.is_empty())
                    .cloned(),
                branch: values
                    .get(&format!("submodule.{name}.branch"))
                    .filter(|value| !value.is_empty())
                    .cloned(),
            });
        }
        configured.sort_by(|left, right| left.path.cmp(&right.path));
        Ok(configured)
    }

    fn inspect_gitlinks(repo_path: &Path) -> Gitlinks {
        let index = Self::run_git_allow_exit_codes_without_optional_locks(
            &["-c", "submodule.recurse=false", "ls-files", "--stage", "-z"],
            Some(repo_path),
            &[1],
        )
        .unwrap_or_default();
        let mut index_commits = HashMap::new();
        let mut conflicted_paths = HashSet::new();
        let mut gitlink_paths = HashSet::new();
        for record in index.split('\0') {
            let Some((metadata, path)) = record.split_once('\t') else {
                continue;
            };
            let mut fields = metadata.split_ascii_whitespace();
            let (Some(mode), Some(commit), Some(stage)) =
                (fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            if stage != "0" {
                conflicted_paths.insert(path.to_owned());
            }
            if mode == "160000" {
                gitlink_paths.insert(path.to_owned());
                if stage == "0" {
                    index_commits.insert(path.to_owned(), commit.to_owned());
                }
            }
        }
        let tree = Self::run_git_allow_exit_codes_without_optional_locks(
            &[
                "-c",
                "submodule.recurse=false",
                "ls-tree",
                "-r",
                "-z",
                "HEAD",
            ],
            Some(repo_path),
            &[1, 128],
        )
        .unwrap_or_default();
        let mut head_commits = HashMap::new();
        for record in tree.split('\0') {
            let Some((metadata, path)) = record.split_once('\t') else {
                continue;
            };
            let mut fields = metadata.split_ascii_whitespace();
            if fields.next() == Some("160000") && fields.next() == Some("commit") {
                if let Some(commit) = fields.next() {
                    head_commits.insert(path.to_owned(), commit.to_owned());
                }
            }
        }
        Gitlinks {
            index_commits,
            head_commits,
            conflicted_paths,
            gitlink_paths,
        }
    }

    pub(crate) fn collect_submodules_for_status(
        repo_path: &Path,
        dirty_submodule_paths: Option<&HashSet<String>>,
        outcome: Option<&gix::status::Outcome>,
    ) -> Vec<SubmoduleStatus> {
        let mut configured = Self::collect_configured_submodules(repo_path).unwrap_or_default();
        let Gitlinks {
            index_commits,
            head_commits,
            conflicted_paths,
            gitlink_paths,
        } = outcome
            .and_then(Gitlinks::from_status)
            .unwrap_or_else(|| Self::inspect_gitlinks(repo_path));
        let known: HashSet<_> = configured.iter().map(|item| item.path.clone()).collect();
        for path in gitlink_paths
            .iter()
            .chain(head_commits.keys())
            .collect::<HashSet<_>>()
        {
            if !known.contains(path) {
                configured.push(ConfiguredSubmodule {
                    name: path.clone(),
                    path: path.clone(),
                    configured_url: None,
                    branch: None,
                });
            }
        }
        if configured.is_empty() {
            return Vec::new();
        }
        configured.sort_by(|left, right| left.path.cmp(&right.path));

        let local = Self::run_git_allow_exit_codes(
            &["config", "--null", "--get-regexp", r"^submodule\..*\.url$"],
            Some(repo_path),
            &[1],
        )
        .unwrap_or_default();
        let local_urls: HashMap<_, _> = local
            .split('\0')
            .filter_map(|record| record.split_once('\n'))
            .collect();
        let base_url = configured
            .iter()
            .any(|item| {
                item.configured_url
                    .as_deref()
                    .is_some_and(Self::is_relative_submodule_url)
            })
            .then(|| Self::superproject_base_url(repo_path));
        let status = dirty_submodule_paths
            .is_none()
            .then(|| {
                Self::run_git_allow_exit_codes_without_optional_locks(
                    &[
                        "status",
                        "--porcelain=v2",
                        "-z",
                        "--ignore-submodules=none",
                        "--untracked-files=no",
                        "--no-renames",
                    ],
                    Some(repo_path),
                    &[],
                )
            })
            .and_then(Result::ok);
        let dirty_paths: Option<HashSet<String>> = status.map(|output| {
            output
                .split('\0')
                .filter_map(|record| {
                    let fields: Vec<_> = record.splitn(9, ' ').collect();
                    if fields.len() != 9 || fields[0] != "1" {
                        return None;
                    }
                    let flags = fields[2].as_bytes();
                    if flags.len() == 4
                        && flags[0] == b'S'
                        && (flags[2] != b'.' || flags[3] != b'.')
                    {
                        Some(fields[8].to_owned())
                    } else {
                        None
                    }
                })
                .collect()
        });

        configured
            .into_iter()
            .map(|submodule| {
                let worktree_path = repo_path.join(&submodule.path);
                let expected_commit = index_commits.get(&submodule.path).cloned();
                let parent_head_commit = head_commits.get(&submodule.path).cloned();
                let repository = if worktree_path.join(".git").exists() {
                    gix::open(&worktree_path).ok()
                } else {
                    None
                };
                let checked_out_commit = repository
                    .as_ref()
                    .and_then(|repo| repo.head_id().ok().map(|id| id.to_string()))
                    .or_else(|| {
                        if repository.is_none() {
                            Self::submodule_checked_out_commit(repo_path, &submodule.path)
                        } else {
                            None
                        }
                    });
                let initialised = checked_out_commit.is_some();
                let conflict = conflicted_paths.contains(&submodule.path);
                let uninitialised = !initialised && expected_commit.is_some() && !conflict;
                let missing = !worktree_path.exists() && !uninitialised;
                let dirty = initialised
                    && dirty_submodule_paths
                        .or(dirty_paths.as_ref())
                        .map(|paths| paths.contains(&submodule.path))
                        .unwrap_or_else(|| Self::submodule_is_dirty(repo_path, &submodule.path));
                let out_of_sync = expected_commit
                    .as_ref()
                    .zip(checked_out_commit.as_ref())
                    .is_some_and(|(expected, checked)| expected != checked);
                let staged_gitlink = !conflict && parent_head_commit != expected_commit;
                let unstaged_gitlink =
                    !conflict && initialised && expected_commit != checked_out_commit;
                let local_url = local_urls
                    .get(format!("submodule.{}.url", submodule.name).as_str())
                    .filter(|url| !url.is_empty())
                    .map(|url| (*url).to_owned());
                let sync_required = submodule
                    .configured_url
                    .as_ref()
                    .zip(local_url.as_ref())
                    .is_some_and(|(url, local)| {
                        let resolved = if Self::is_relative_submodule_url(url) {
                            Self::join_relative_submodule_url(
                                base_url.as_deref().unwrap_or_default(),
                                url,
                            )
                        } else {
                            url.clone()
                        };
                        resolved != *local
                    });
                let state = Self::classify_submodule(
                    conflict,
                    missing,
                    uninitialised,
                    sync_required,
                    dirty,
                    out_of_sync,
                );
                let current_branch = repository
                    .as_ref()
                    .and_then(|repo| {
                        repo.head_name()
                            .ok()
                            .flatten()
                            .map(|name| name.shorten().to_string())
                    })
                    .or_else(|| {
                        if initialised && repository.is_none() {
                            Self::submodule_current_branch(repo_path, &submodule.path)
                        } else {
                            None
                        }
                    });
                let upstream_branch = repository
                    .as_ref()
                    .and_then(|repo| {
                        let name = repo.head_name().ok().flatten()?;
                        let upstream = repo
                            .branch_remote_tracking_ref_name(
                                name.as_ref(),
                                gix::remote::Direction::Fetch,
                            )?
                            .ok()?;
                        repo.find_reference(upstream.as_ref()).ok()?;
                        Some(upstream.shorten().to_string())
                    })
                    .or_else(|| {
                        let needs_fallback = repository.as_ref().is_some_and(|repo| {
                            current_branch.as_ref().is_some_and(|branch| {
                                repo.config_snapshot()
                                    .string(format!("branch.{branch}.merge").as_str())
                                    .is_some()
                            })
                        });
                        if initialised && (repository.is_none() || needs_fallback) {
                            Self::upstream_branch_name(&worktree_path)
                        } else {
                            None
                        }
                    });
                SubmoduleStatus {
                    path: submodule.path,
                    name: submodule.name,
                    configured_url: submodule.configured_url,
                    local_url,
                    branch: submodule.branch,
                    current_branch,
                    expected_commit,
                    parent_head_commit,
                    checked_out_commit,
                    staged_gitlink,
                    unstaged_gitlink,
                    upstream_branch,
                    initialised,
                    missing,
                    dirty,
                    out_of_sync,
                    sync_required,
                    state,
                }
            })
            .collect()
    }
}
