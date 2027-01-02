use super::*;
use serde_json::{from_value, json};
use tempfile::TempDir;

fn git(p: &Path, args: &[&str]) -> String {
    let o = crate::git_command()
        .current_dir(p)
        .args(args)
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "{args:?} {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8(o.stdout).unwrap().trim_end().into()
}
fn fixture() -> TempDir {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    git(p, &["init", "-b", "main"]);
    git(p, &["config", "user.name", "Safety"]);
    git(p, &["config", "commit.gpgsign", "false"]);
    git(p, &["config", "user.email", "test@example.org"]);
    git(p, &["config", "core.autocrlf", "false"]);
    fs::write(p.join("draft"), "base\n").unwrap();
    git(p, &["add", "."]);
    git(p, &["commit", "-m", "base"]);
    d
}
fn remote(p: &Path) -> TempDir {
    let d = tempfile::tempdir().unwrap();
    git(d.path(), &["init", "--bare", "-b", "unused"]);
    git(p, &["remote", "add", "origin", d.path().to_str().unwrap()]);
    d
}

#[test]
fn remote_deletion_cannot_cross_namespaces() {
    for tag in [true, false] {
        let d = fixture();
        let p = d.path();
        let r = remote(p);
        let other = if tag {
            "refs/heads/release"
        } else {
            "refs/tags/release"
        };
        git(p, &["push", "origin", &format!("HEAD:{other}")]);
        let before = git(r.path(), &["show-ref"]);
        let mut review = CliGitHandler::review_remote(p, "origin", other, false).unwrap();
        review.destination = if tag {
            "refs/tags/release".into()
        } else {
            "refs/heads/release".into()
        };
        let request = json!({"repoPath":p,"remote":"origin","branch":"release","tagName":"release","review":review});
        let result = if tag {
            CliGitHandler.delete_remote_tag(&from_value(request).unwrap())
        } else {
            CliGitHandler.delete_remote_branch(&from_value(request).unwrap())
        };
        assert_eq!(
            git(
                r.path(),
                &["for-each-ref", "--format=%(objectname) %(refname)"]
            ),
            before
        );
        assert!(result.is_err());
    }
}

#[test]
fn moved_tag_is_preserved() {
    let d = fixture();
    let p = d.path();
    let r = remote(p);
    git(p, &["push", "origin", "HEAD:refs/tags/release"]);
    let review = CliGitHandler::review_remote(p, "origin", "refs/tags/release", false).unwrap();
    git(p, &["commit", "--allow-empty", "-m", "peer"]);
    git(p, &["push", "origin", "+HEAD:refs/tags/release"]);
    let before = git(r.path(), &["show-ref"]);
    let result = CliGitHandler.delete_remote_tag(
        &from_value(json!({"repoPath":p,"remote":"origin","tagName":"release","review":review}))
            .unwrap(),
    );
    assert!(result.is_err());
    assert_eq!(git(r.path(), &["show-ref"]), before);
}

#[test]
fn fetch_does_not_approve_a_rewrite() {
    let d = fixture();
    let p = d.path();
    let r = remote(p);
    git(p, &["push", "-u", "origin", "main"]);
    let base = git(p, &["rev-parse", "HEAD"]);
    git(p, &["commit", "--allow-empty", "-m", "local"]);
    let review = CliGitHandler::review_remote(p, "origin", "refs/heads/main", true).unwrap();
    let peer = git(
        r.path(),
        &[
            "-c",
            "user.name=peer",
            "-c",
            "user.email=p@example.org",
            "commit-tree",
            &git(p, &["rev-parse", "HEAD^{tree}"]),
            "-p",
            &base,
            "-m",
            "peer",
        ],
    );
    git(r.path(), &["update-ref", "refs/heads/main", &peer]);
    git(p, &["fetch", "origin"]);
    let mut req: PushRequest = from_value(json!({
        "repoPath":p, "remote":"origin", "remoteBranch":"main",
        "forceWithLease":true, "review":review
    }))
    .unwrap();
    assert!(CliGitHandler.push_changes(&req).is_err());
    assert_eq!(git(r.path(), &["rev-parse", "main"]), peer);
    let fresh = CliGitHandler::review_remote(p, "origin", "refs/heads/main", true).unwrap();
    assert!(fresh.commits.contains(&peer));
    req.review = Some(fresh);
    git(p, &["commit", "--allow-empty", "-m", "changed source"]);
    assert!(
        CliGitHandler
            .push_changes_with_progress(&req, false, Arc::new(|_| {}))
            .is_err()
    );
    assert_eq!(git(r.path(), &["rev-parse", "main"]), peer);
    req.review = Some(CliGitHandler::review_remote(p, "origin", "refs/heads/main", true).unwrap());
    CliGitHandler
        .push_changes_with_progress(&req, false, Arc::new(|_| {}))
        .unwrap();
    assert_eq!(
        git(r.path(), &["rev-parse", "main"]),
        git(p, &["rev-parse", "HEAD"])
    );
}

#[test]
fn stage_exact_paths() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    git(p, &["init"]);
    for name in ["log[1]", "log1", " draft", "draft"] {
        fs::write(p.join(name), name).unwrap();
    }
    let mut req = StageFilesRequest {
        repo_path: p.display().to_string(),
        files: vec!["log[1]".into(), " draft".into()],
    };
    CliGitHandler.stage_files(&req).unwrap();
    assert_eq!(git(p, &["ls-files"]), " draft\nlog[1]");
    req.files = vec!["draft\0log1".into()];
    assert!(CliGitHandler.stage_files(&req).is_err());
}

#[test]
fn export_and_unstage_leave_neighbour_intact() {
    let d = fixture();
    let p = d.path();
    for name in ["log[1]", "log1"] {
        fs::write(p.join(name), "index").unwrap();
    }
    git(p, &["add", "."]);
    fs::write(p.join("log1"), "private").unwrap();
    let oid = git(p, &["rev-parse", ":log1"]);
    let patch = CliGitHandler::git_diff_for_paths(p, true, &["log[1]".into()]).unwrap();
    CliGitHandler
        .unstage_file(&FileRequest {
            repo_path: p.display().to_string(),
            file_path: "log[1]".into(),
        })
        .unwrap();
    assert_eq!(git(p, &["ls-files"]), "draft\nlog1");
    assert_eq!(git(p, &["rev-parse", ":log1"]), oid);
    assert!(!String::from_utf8_lossy(patch.as_ref()).contains("log1"));
}

#[test]
fn hard_reset_keeps_an_existing_gitlink_directory() {
    let d = fixture();
    let p = d.path();
    let head = git(p, &["rev-parse", "HEAD"]);
    git(
        p,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{head},library"),
        ],
    );
    git(p, &["commit", "-m", "Track library"]);
    fs::create_dir(p.join("library")).unwrap();
    fs::write(p.join("library/notes"), "keep").unwrap();
    fs::write(p.join("draft"), "discard").unwrap();
    let request = ResetRequest {
        repo_path: p.display().to_string(),
        mode: ResetMode::Hard,
        target: "HEAD".into(),
    };
    CliGitHandler.reset(&request).unwrap();
    assert_eq!(fs::read(p.join("library/notes")).unwrap(), b"keep");
    assert_ne!(fs::read(p.join("draft")).unwrap(), b"discard");
    git(p, &["rm", "--cached", "library"]);
    assert!(CliGitHandler.reset(&request).is_err());
}

#[test]
fn successful_discard_reports_a_durable_copy() {
    let d = fixture();
    let p = d.path();
    fs::create_dir(p.join("drafts")).unwrap();
    fs::write(p.join("drafts/notes"), "private").unwrap();
    fs::write(p.join("draft"), "edited").unwrap();
    let files = ["drafts".to_owned(), "draft".to_owned()];
    let version = CliGitHandler::preview_discard(p, &files, &files[..1]).unwrap();
    let root = CliGitHandler::discard_reviewed(p, &files, Some(&version))
        .unwrap()
        .unwrap();
    assert!(!p.join("drafts").exists());
    assert_eq!(git(p, &["status", "--porcelain"]), "");
    assert_eq!(
        fs::read(root.join("files/drafts/notes")).unwrap(),
        b"private"
    );
    assert_eq!(fs::read(root.join("files/draft")).unwrap(), b"edited");
    let record = fs::read_to_string(root.join("recovery.json")).unwrap();
    assert!(record.contains("notes") && record.contains("worktree"));
    // Restoring a deleted file has nothing to keep.
    fs::remove_file(p.join("draft")).unwrap();
    let version = CliGitHandler::preview_discard(p, &files[1..], &[]).unwrap();
    assert_eq!(
        CliGitHandler::discard_reviewed(p, &files[1..], Some(&version)).unwrap(),
        None
    );
    assert!(p.join("draft").is_file());
}

#[test]
fn discard_directory_link_keeps_target() {
    let d = fixture();
    let p = d.path();
    let target = tempfile::tempdir().unwrap();
    fs::write(target.path().join("notes"), "keep").unwrap();
    let link = p.join("library");
    #[cfg(unix)]
    std::os::unix::fs::symlink(target.path(), &link).unwrap();
    #[cfg(windows)]
    if let Err(error) = std::os::windows::fs::symlink_dir(target.path(), &link) {
        if error.raw_os_error() == Some(1314) {
            eprintln!(
                "Creating symbolic links requires Windows Developer Mode or the symlink privilege"
            );
            return;
        }
        panic!("{error}");
    }
    let status = CliGitHandler
        .get_repo_status(&CliGitHandler::repo_request(p))
        .unwrap();
    assert_eq!(status.unversioned_items[0].kind, UnversionedItemKind::File);
    let files = ["library".into()];
    let version = CliGitHandler::preview_discard(p, &files, &[]).unwrap();
    CliGitHandler::discard_reviewed(p, &files, Some(&version)).unwrap();
    assert!(link.symlink_metadata().is_err());
    assert_eq!(fs::read(target.path().join("notes")).unwrap(), b"keep");
}

#[test]
fn hard_reset_protects_replacements() {
    for kind in ["file", "ignored", "directory"] {
        let d = fixture();
        let p = d.path();
        git(p, &["rm", "--cached", "draft"]);
        if kind == "ignored" {
            fs::write(p.join(".git/info/exclude"), "draft\n").unwrap();
        }
        let path = if kind == "directory" {
            fs::remove_file(p.join("draft")).unwrap();
            fs::create_dir(p.join("draft")).unwrap();
            p.join("draft/work")
        } else {
            p.join("draft")
        };
        fs::write(&path, "private").unwrap();
        let result = CliGitHandler.reset(&ResetRequest {
            repo_path: p.display().to_string(),
            mode: ResetMode::Hard,
            target: "HEAD".into(),
        });
        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), b"private");
    }
}

#[test]
fn switch_protects_ignored() {
    let d = fixture();
    let p = d.path();
    git(p, &["switch", "-c", "other"]);
    git(p, &["rm", "draft"]);
    git(p, &["commit", "-m", "remove"]);
    fs::write(p.join(".git/info/exclude"), "draft\n").unwrap();
    fs::write(p.join("draft"), "private").unwrap();
    let index = git(p, &["write-tree"]);
    assert!(
        CliGitHandler
            .switch_branch(&BranchRequest {
                repo_path: p.display().to_string(),
                branch_name: "main".into()
            })
            .is_err()
    );
    assert_eq!(git(p, &["branch", "--show-current"]), "other");
    assert_eq!(git(p, &["write-tree"]), index);
    assert_eq!(fs::read(p.join("draft")).unwrap(), b"private");
}

#[test]
fn stash_cleanup_checks_the_locked_list_and_preserves_neighbours() {
    let d = fixture();
    let p = d.path();
    let list = || stash_ids(p);
    let push = |contents: &str| push_stash(p, contents);
    let first = push("first");
    let second = push("second");
    assert!(CliGitHandler::remove_stash_entry(p, &first, 0).is_err());
    let before = list();
    let third = push("third");
    // The tip still matches, but a single-entry snapshot must not clear the list.
    assert!(CliGitHandler::remove_stash_entry(p, &third, 0).is_err());
    assert!(CliGitHandler::remove_stash_entry(p, &before, 1).is_err());
    assert_eq!(list(), format!("{third}\n{second}\n{first}"));
    let lock = fs::File::create_new(p.join(".git/refs/stash.lock")).unwrap();
    assert!(CliGitHandler::remove_stash_entry(p, &list(), 1).is_err());
    assert_eq!(list(), format!("{third}\n{second}\n{first}"));
    drop(lock);
    fs::remove_file(p.join(".git/refs/stash.lock")).unwrap();
    CliGitHandler::remove_stash_entry(p, &list(), 1).unwrap();
    assert_eq!(list(), format!("{third}\n{first}"));
    assert_eq!(git(p, &["rev-parse", "stash"]), third);
    CliGitHandler::remove_stash_entry(p, &list(), 0).unwrap();
    assert_eq!(list(), first);
    assert_eq!(git(p, &["rev-parse", "stash"]), first);
    git(p, &["pack-refs", "--all"]);
    CliGitHandler::remove_stash_entry(p, &list(), 0).unwrap();
    assert!(list().is_empty());
}

#[test]
fn stale_stash_position() {
    for action in ["drop", "pop", "apply"] {
        let d = fixture();
        let p = d.path();
        fs::write(p.join("draft"), "A").unwrap();
        git(p, &["stash", "push"]);
        let id = git(p, &["rev-parse", "stash"]);
        let req = stash_request(p, 0, &id);
        fs::write(p.join("draft"), "B").unwrap();
        git(p, &["stash", "push"]);
        let before = stash_ids(p);
        match action {
            "drop" => assert!(CliGitHandler.stash_drop(&req).is_err()),
            "pop" => assert!(CliGitHandler.stash_pop(&req).is_err()),
            _ => {
                CliGitHandler.stash_apply(&req).unwrap();
                assert_eq!(fs::read(p.join("draft")).unwrap(), b"A");
            }
        }
        assert_eq!(stash_ids(p), before);
    }
}

#[test]
fn replaced_file_is_never_recursively_removed() {
    let d = fixture();
    let p = d.path();
    let path = p.join("work");
    fs::write(&path, "file").unwrap();
    let files = vec!["work".into()];
    let version = CliGitHandler::preview_discard(p, &files, &[]).unwrap();
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    fs::write(path.join("new"), "private").unwrap();
    assert!(CliGitHandler::discard_reviewed(p, &files, Some(&version)).is_err());
    assert!(path.join("new").exists());
}

#[test]
fn stale_hunk_does_not_mutate_index() {
    let d = fixture();
    let p = d.path();
    let path = p.join("draft");
    let base = (0..40).map(|i| format!("line {i}\n")).collect::<String>();
    fs::write(&path, &base).unwrap();
    git(p, &["commit", "-am", "lines"]);
    let first = base.replace("line 35", "later");
    fs::write(&path, &first).unwrap();
    let diff = CliGitHandler
        .get_diff(&DiffRequest {
            repo_path: p.display().to_string(),
            file_path: "draft".into(),
            staged: false,
        })
        .unwrap();
    let req=from_value(json!({"repoPath":p,"filePath":"draft","hunkIndex":0,"version":serde_json::to_value(diff).unwrap()["version"]})).unwrap();
    fs::write(&path, first.replace("line 1\n", "earlier\n")).unwrap();
    let before = git(p, &["write-tree"]);
    assert!(CliGitHandler.stage_hunk(&req).is_err());
    assert_eq!(git(p, &["write-tree"]), before);
}

#[test]
fn patch_round_trip() {
    let d = fixture();
    let p = d.path();
    for (name, bytes) in [
        ("latin", &b"caf\xe9\n"[..]),
        ("crlf", b"hi\r\n"),
        ("binary", b"x\0y"),
        ("tail", b"no newline"),
    ] {
        fs::write(p.join(name), bytes).unwrap();
    }
    git(p, &["add", "."]);
    let tree = git(p, &["write-tree"]);
    let patch = p.join("change.patch");
    CliGitHandler
        .export_patch_file(&ExportPatchRequest {
            repo_path: p.display().to_string(),
            patch_path: patch.display().to_string(),
            scope: ExportPatchScope::Staged,
            files: vec![],
        })
        .unwrap();
    git(p, &["reset", "--hard"]);
    git(p, &["apply", "--index", "change.patch"]);
    assert_eq!(git(p, &["write-tree"]), tree);
}

#[test]
fn ownership_digits_are_not_authentication() {
    let local = "fatal: detected dubious ownership S-1-5-403-123";
    assert_eq!(
        CliGitHandler::append_auth_help(&["add"], local.into()),
        local
    );
    assert!(
        CliGitHandler::append_auth_help(
            &["fetch"],
            "fatal: The requested URL returned error: 403".into()
        )
        .contains("HTTPS")
    );
}

#[test]
fn publish_and_delete_same_named_refs() {
    for tag in [true, false] {
        let d = fixture();
        let p = d.path();
        let r = remote(p);
        git(p, &["branch", "release"]);
        git(p, &["tag", "release"]);
        git(
            p,
            &["push", "origin", "refs/heads/release:refs/heads/release"],
        );
        CliGitHandler
            .push_tag(&PushTagRequest {
                repo_path: p.display().to_string(),
                remote: "origin".into(),
                tag_name: "release".into(),
            })
            .unwrap();
        let target = if tag {
            "refs/tags/release"
        } else {
            "refs/heads/release"
        };
        let other = if tag {
            "refs/heads/release"
        } else {
            "refs/tags/release"
        };
        let review = CliGitHandler::review_remote(p, "origin", target, false).unwrap();
        let request = json!({"repoPath":p,"remote":"origin","tagName":"release","branch":"release","review":review});
        if tag {
            CliGitHandler
                .delete_remote_tag_with_progress(
                    &from_value(request).unwrap(),
                    false,
                    Arc::new(|_| {}),
                )
                .unwrap();
        } else {
            CliGitHandler
                .delete_remote_branch(&from_value(request).unwrap())
                .unwrap();
        }
        assert_eq!(
            git(r.path(), &["show-ref"]),
            format!("{} {other}", git(p, &["rev-parse", "HEAD"]))
        );
        assert!(
            CliGitHandler::review_remote(p, "origin", target, false)
                .unwrap_err()
                .to_string()
                .contains("GITMUN_REVIEW_ABSENT")
        );
    }
}

#[test]
fn new_ignored_child_or_modified_content_invalidates_discard() {
    let d = fixture();
    let p = d.path();
    fs::write(p.join(".git/info/exclude"), "private\n").unwrap();
    fs::create_dir(p.join("work")).unwrap();
    fs::write(p.join("work/file"), "first").unwrap();
    let files = vec!["work".into()];
    let version = CliGitHandler::preview_discard(p, &files, &files).unwrap();
    fs::write(p.join("work/private"), "ignored").unwrap();
    assert!(CliGitHandler::discard_reviewed(p, &files, Some(&version)).is_err());
    assert!(p.join("work/private").exists());
    let version = CliGitHandler::preview_discard(p, &files, &files).unwrap();
    fs::write(p.join("work/file"), "changed").unwrap();
    assert!(CliGitHandler::discard_reviewed(p, &files, Some(&version)).is_err());
    assert_eq!(fs::read(p.join("work/file")).unwrap(), b"changed");
}

#[test]
fn external_index_update_invalidates_unstage() {
    let d = fixture();
    let p = d.path();
    fs::write(p.join("draft"), "one\n").unwrap();
    let request = DiffRequest {
        repo_path: p.display().to_string(),
        file_path: "draft".into(),
        staged: false,
    };
    let diff = CliGitHandler.get_diff(&request).unwrap();
    let mut hunk = HunkStageRequest {
        repo_path: request.repo_path.clone(),
        file_path: "draft".into(),
        hunk_index: 0,
        version: diff.version.unwrap(),
    };
    CliGitHandler.stage_hunk(&hunk).unwrap();
    let staged = DiffRequest {
        staged: true,
        ..request
    };
    hunk.version = CliGitHandler.get_diff(&staged).unwrap().version.unwrap();
    fs::write(p.join("draft"), "two\n").unwrap();
    git(p, &["add", "draft"]);
    let tree = git(p, &["write-tree"]);
    assert!(CliGitHandler.unstage_hunk(&hunk).is_err());
    assert_eq!(git(p, &["write-tree"]), tree);
    hunk.version = CliGitHandler.get_diff(&staged).unwrap().version.unwrap();
    CliGitHandler.unstage_hunk(&hunk).unwrap();
    assert_eq!(
        git(p, &["write-tree"]),
        git(p, &["rev-parse", "HEAD^{tree}"])
    );
}

#[test]
fn stash_removal_duplicates_and_recovery() {
    let d = fixture();
    let p = d.path();
    fs::write(p.join("draft"), "A").unwrap();
    git(p, &["stash", "push"]);
    let list = CliGitHandler
        .stash_list(&RepoRequest {
            repo_path: p.display().to_string(),
        })
        .unwrap();
    let req = StashRequest {
        repo_path: p.display().to_string(),
        stash_index: 0,
        oid: list[0].oid.clone(),
    };
    assert_eq!(req.oid, git(p, &["rev-parse", "stash"]));
    fs::write(p.join("draft"), "B").unwrap();
    git(p, &["stash", "push"]);
    git(p, &["stash", "store", &req.oid]);
    assert!(CliGitHandler.stash_drop(&req).is_err());
    git(p, &["stash", "drop", "stash@{2}"]);
    CliGitHandler.stash_pop(&req).unwrap();
    assert_eq!(fs::read(p.join("draft")).unwrap(), b"A");
    assert_eq!(
        git(
            p,
            &[
                "rev-parse",
                &format!("refs/gitmun/stash-recovery/{}", req.oid)
            ]
        ),
        req.oid
    );
    assert!(CliGitHandler.stash_drop(&req).is_err());
}

#[test]
fn multi_commit_patch_round_trips_blobs_and_modes() {
    let d = fixture();
    let p = d.path();
    fs::write(p.join("latin"), b"caf\xe9\r\n").unwrap();
    git(p, &["add", "--chmod=+x", "latin"]);
    git(p, &["commit", "-m", "latin"]);
    fs::write(p.join("binary"), b"\0data").unwrap();
    git(p, &["add", "binary"]);
    git(p, &["commit", "-m", "binary"]);
    let fresh = tempfile::tempdir().unwrap();
    git(
        p,
        &["clone", "--quiet", ".", fresh.path().to_str().unwrap()],
    );
    git(fresh.path(), &["checkout", "--detach", "HEAD~2"]);
    let patch = fresh.path().join("changes.patch");
    CliGitHandler
        .export_commit_patch_file(&ExportCommitPatchRequest {
            repo_path: p.display().to_string(),
            patch_path: patch.display().to_string(),
            commit_hashes: vec![
                git(p, &["rev-parse", "HEAD"]),
                git(p, &["rev-parse", "HEAD^"]),
            ],
        })
        .unwrap();
    git(fresh.path(), &["apply", "--cached", "changes.patch"]);
    assert_eq!(
        git(fresh.path(), &["write-tree"]),
        git(p, &["rev-parse", "HEAD^{tree}"])
    );
}

#[test]
fn ignored_directory_survives_branch_creation_and_switch() {
    let d = fixture();
    let p = d.path();
    git(p, &["switch", "-c", "other"]);
    git(p, &["rm", "draft"]);
    git(p, &["commit", "-m", "remove"]);
    fs::write(p.join(".git/info/exclude"), "draft/\n").unwrap();
    fs::create_dir(p.join("draft")).unwrap();
    fs::write(p.join("draft/private"), "local").unwrap();
    let index = git(p, &["write-tree"]);
    let new_branch = from_value(
        json!({"repoPath":p,"baseRef":"main","branchName":"new","checkoutAfterCreation":true}),
    )
    .unwrap();
    assert!(CliGitHandler.create_branch(&new_branch).is_err());
    let switch = BranchRequest {
        repo_path: p.display().to_string(),
        branch_name: "main".into(),
    };
    assert!(
        CliGitHandler
            .switch_branch_with_progress(&switch, Arc::new(|_| {}))
            .is_err()
    );
    assert_eq!(git(p, &["branch", "--show-current"]), "other");
    assert_eq!(git(p, &["write-tree"]), index);
    assert_eq!(fs::read(p.join("draft/private")).unwrap(), b"local");
}

/// Ends the process without unwinding, like a crash or power loss, when a child
/// test process was asked to stop at this point.
pub(super) fn interrupt(point: &str) {
    if std::env::var("GITMUN_TEST_INTERRUPT").is_ok_and(|value| value == point) {
        std::process::abort();
    }
}

/// Runs in a child process only; see `drop_interrupted`.
#[test]
fn interrupted_drop_child() {
    let Ok(repo) = std::env::var("GITMUN_TEST_REPO") else {
        return;
    };
    let oid = std::env::var("GITMUN_TEST_OID").unwrap();
    let request = from_value(json!({"repoPath":repo,"stashIndex":0,"oid":oid})).unwrap();
    drop(CliGitHandler.stash_drop(&request));
}

fn drop_interrupted(p: &Path, oid: &str, point: &str) {
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "git::cli::safety_tests::interrupted_drop_child"])
        .env("GITMUN_TEST_INTERRUPT", point)
        .env("GITMUN_TEST_REPO", p)
        .env("GITMUN_TEST_OID", oid)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(!status.success(), "the child must stop at {point}");
}

fn push_stash(p: &Path, contents: &str) -> String {
    fs::write(p.join("draft"), contents).unwrap();
    git(p, &["stash", "push", "-m", contents]);
    git(p, &["rev-parse", "stash"])
}

fn stash_ids(p: &Path) -> String {
    git(p, &["stash", "list", "--format=%H"])
}

fn track_origin_main(p: &Path) {
    git(p, &["fetch", "origin"]);
    git(p, &["branch", "--set-upstream-to=origin/main"]);
}

fn stash_request(p: &Path, slot: u32, oid: &str) -> StashRequest {
    from_value(json!({"repoPath":p,"stashIndex":slot,"oid":oid})).unwrap()
}

fn saved_copies(root: &Path) -> Vec<Vec<u8>> {
    let mut pending = vec![root.to_owned()];
    let mut found = Vec::new();
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else {
                found.push(fs::read(path).unwrap());
            }
        }
    }
    found
}

#[test]
fn discard_keeps_writes_through_an_open_handle() {
    for name in ["notes", "draft"] {
        let d = fixture();
        let p = d.path();
        fs::write(p.join(name), "reviewed").unwrap();
        let mut editor = fs::OpenOptions::new()
            .append(true)
            .open(p.join(name))
            .unwrap();
        let files = [name.to_owned()];
        let version = CliGitHandler::preview_discard(p, &files, &[]).unwrap();
        CliGitHandler::discard_reviewed(p, &files, Some(&version)).unwrap();
        editor.write_all(b" and unreviewed").unwrap();
        drop(editor);
        assert!(
            saved_copies(&p.join(".git"))
                .iter()
                .any(|bytes| bytes == b"reviewed and unreviewed"),
            "late write to {name} was lost"
        );
    }
}

#[test]
fn discard_recovery_outlives_a_linked_worktree() {
    let d = fixture();
    let p = d.path();
    let parent = tempfile::tempdir().unwrap();
    let linked = parent.path().join("linked");
    git(
        p,
        &["worktree", "add", "--detach", linked.to_str().unwrap()],
    );
    fs::write(linked.join("notes"), "private").unwrap();
    let files = ["notes".to_owned()];
    let version = CliGitHandler::preview_discard(&linked, &files, &[]).unwrap();
    CliGitHandler::discard_reviewed(&linked, &files, Some(&version)).unwrap();
    git(p, &["worktree", "remove", linked.to_str().unwrap()]);
    assert!(
        saved_copies(&p.join(".git"))
            .iter()
            .any(|bytes| bytes == b"private")
    );
}

#[test]
fn interrupted_stash_drop_is_repaired_before_the_next_change() {
    let d = fixture();
    let p = d.path();
    let first = push_stash(p, "first");
    let second = push_stash(p, "second");
    let third = push_stash(p, "third");
    drop_interrupted(p, &third, "reflog-replaced");
    // Any stash mutation must first restore a consistent list, including the
    // stash whose removal was never confirmed.
    CliGitHandler
        .stash_drop(&stash_request(p, 1, &second))
        .unwrap();
    assert_eq!(stash_ids(p), format!("{third}\n{first}"));
    assert_eq!(git(p, &["rev-parse", "refs/stash"]), third);
    assert!(!p.join(".git/refs/stash.lock").exists());
    assert!(!p.join(".git/logs/refs/stash.lock").exists());
    // Git itself can use the list again.
    push_stash(p, "fourth");
}

#[cfg(windows)]
#[test]
fn stash_removal_keeps_windows_permissions() {
    let d = fixture();
    let p = d.path();
    push_stash(p, "first");
    let second = push_stash(p, "second");
    let files = [p.join(".git/refs/stash"), p.join(".git/logs/refs/stash")];
    let access = |path: &Path| {
        let output = std::process::Command::new("icacls")
            .arg(path)
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .take_while(|line| !line.is_empty())
            .map(|line| line.replace(path.to_str().unwrap(), "").trim().to_owned())
            .collect::<Vec<_>>()
    };
    for path in &files {
        // S-1-5-32-546 is the built-in Guests group on every Windows language.
        assert!(
            std::process::Command::new("icacls")
                .arg(path)
                .args(["/grant", "*S-1-5-32-546:(R)"])
                .stdout(Stdio::null())
                .status()
                .unwrap()
                .success()
        );
    }
    let before = files.each_ref().map(|path| access(path));
    CliGitHandler
        .stash_drop(&stash_request(p, 0, &second))
        .unwrap();
    assert_eq!(files.each_ref().map(|path| access(path)), before);
}

#[cfg(unix)]
#[test]
fn stash_removal_keeps_shared_permissions() {
    use std::os::unix::fs::PermissionsExt;
    for packed in [false, true] {
        let d = fixture();
        let p = d.path();
        git(p, &["config", "core.sharedRepository", "group"]);
        push_stash(p, "first");
        let second = push_stash(p, "second");
        if packed {
            git(p, &["pack-refs", "--all"]);
        }
        CliGitHandler
            .stash_drop(&stash_request(p, 0, &second))
            .unwrap();
        for name in [".git/refs/stash", ".git/logs/refs/stash"] {
            let mode = p.join(name).metadata().unwrap().permissions().mode();
            assert_eq!(mode & 0o660, 0o660, "{name} is {mode:o}");
        }
    }
}

#[test]
fn hard_reset_allows_tracked_files_and_directories_to_swap() {
    let d = fixture();
    let p = d.path();
    let reset = |target: &str| {
        CliGitHandler.reset(&ResetRequest {
            repo_path: p.display().to_string(),
            mode: ResetMode::Hard,
            target: target.into(),
        })
    };
    git(p, &["rm", "draft"]);
    fs::create_dir(p.join("draft")).unwrap();
    fs::write(p.join("draft/chapter"), "one").unwrap();
    git(p, &["add", "."]);
    git(p, &["commit", "-m", "directory"]);
    let directory = git(p, &["rev-parse", "HEAD"]);
    fs::write(p.join("draft/private"), "keep").unwrap();
    assert!(reset("HEAD~1").is_err());
    assert_eq!(fs::read(p.join("draft/private")).unwrap(), b"keep");
    fs::remove_file(p.join("draft/private")).unwrap();
    reset("HEAD~1").unwrap();
    assert!(p.join("draft").is_file());
    reset(&directory).unwrap();
    assert!(p.join("draft/chapter").is_file());
}

#[test]
fn patch_export_ignores_display_configuration() {
    let d = fixture();
    let p = d.path();
    fs::write(p.join(".gitattributes"), "draft diff=shout\n").unwrap();
    git(p, &["add", "."]);
    git(p, &["commit", "-m", "attributes"]);
    git(p, &["config", "diff.shout.textconv", "tr a-z A-Z <"]);
    git(p, &["config", "diff.noprefix", "true"]);
    git(p, &["config", "color.ui", "always"]);
    fs::write(p.join("draft"), "changed\n").unwrap();
    git(p, &["add", "draft"]);
    let tree = git(p, &["write-tree"]);
    git(p, &["commit", "-m", "change"]);
    let hash = git(p, &["rev-parse", "HEAD"]);
    git(p, &["reset", "--soft", "HEAD~1"]);
    let export = tempfile::tempdir().unwrap();
    let staged = export.path().join("staged.patch");
    let unstaged = export.path().join("unstaged.patch");
    let commit = export.path().join("commit.patch");
    let scope = |scope, path: &Path| ExportPatchRequest {
        repo_path: p.display().to_string(),
        patch_path: path.display().to_string(),
        scope,
        files: vec![],
    };
    CliGitHandler
        .export_patch_file(&scope(ExportPatchScope::Staged, &staged))
        .unwrap();
    git(p, &["reset"]);
    CliGitHandler
        .export_patch_file(&scope(ExportPatchScope::Unstaged, &unstaged))
        .unwrap();
    CliGitHandler
        .export_commit_patch_file(&ExportCommitPatchRequest {
            repo_path: p.display().to_string(),
            patch_path: commit.display().to_string(),
            commit_hashes: vec![hash],
        })
        .unwrap();
    git(p, &["reset", "--hard"]);
    for patch in [staged, unstaged, commit] {
        // The recipient does not share this repository's display settings.
        git(
            p,
            &[
                "-c",
                "diff.noprefix=false",
                "apply",
                "--index",
                patch.to_str().unwrap(),
            ],
        );
        assert_eq!(git(p, &["write-tree"]), tree, "{}", patch.display());
        git(p, &["reset", "--hard"]);
    }
}

#[test]
fn hunk_of_a_type_change_never_stages_partial_content() {
    let d = fixture();
    let p = d.path();
    // A symbolic link in the index with a regular file in the worktree.
    fs::write(p.join("target"), "draft").unwrap();
    let link = git(p, &["hash-object", "-w", "target"]);
    git(
        p,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("120000,{link},shortcut"),
        ],
    );
    git(p, &["config", "core.symlinks", "true"]);
    git(p, &["commit", "-m", "link"]);
    fs::write(p.join("shortcut"), "contents\n").unwrap();
    let diff = CliGitHandler
        .get_diff(&DiffRequest {
            repo_path: p.display().to_string(),
            file_path: "shortcut".into(),
            staged: false,
        })
        .unwrap();
    let before = git(p, &["ls-files", "--stage"]);
    for index in 0..diff.hunks.len() {
        let result = CliGitHandler.stage_hunk(&HunkStageRequest {
            version: CliGitHandler::hunk_diff(p, "shortcut", false).unwrap().1,
            repo_path: p.display().to_string(),
            file_path: "shortcut".into(),
            hunk_index: index,
        });
        assert!(result.is_err());
        assert_eq!(git(p, &["ls-files", "--stage"]), before);
    }
}

#[test]
fn stale_hunk_returns_a_stable_code() {
    let d = fixture();
    let p = d.path();
    fs::write(p.join("draft"), "changed\n").unwrap();
    let error = CliGitHandler
        .stage_hunk(&HunkStageRequest {
            version: "old".into(),
            repo_path: p.display().to_string(),
            file_path: "draft".into(),
            hunk_index: 0,
        })
        .unwrap_err();
    assert_eq!(error.to_string(), "Invalid input: GITMUN_HUNK_STALE");
}

#[test]
fn network_subcommands_keep_authentication_help() {
    let denied = "git@example.org: Permission denied (publickey).";
    for args in [
        &["submodule", "update", "--init"][..],
        &["-c", "protocol.file.allow=always", "submodule", "update"],
        &["remote", "prune", "origin"],
    ] {
        assert!(
            CliGitHandler::append_auth_help(args, denied.into()).contains("SSH"),
            "{args:?}"
        );
    }
}

#[test]
fn untracked_name_with_spaces_shows_its_contents() {
    let d = fixture();
    let p = d.path();
    for name in ["meeting notes", " draft"] {
        fs::write(p.join(name), "contents\n").unwrap();
        let diff = CliGitHandler
            .get_diff(&DiffRequest {
                repo_path: p.display().to_string(),
                file_path: name.into(),
                staged: false,
            })
            .unwrap();
        assert_eq!(diff.hunks.len(), 1, "{name:?}");
    }
}

#[test]
fn every_hunk_offered_for_a_new_file_can_be_staged() {
    for intent_to_add in [false, true] {
        let d = fixture();
        let p = d.path();
        fs::write(p.join("notes"), "contents\n").unwrap();
        if intent_to_add {
            git(p, &["add", "--intent-to-add", "notes"]);
        }
        let diff = CliGitHandler
            .get_diff(&DiffRequest {
                repo_path: p.display().to_string(),
                file_path: "notes".into(),
                staged: false,
            })
            .unwrap();
        assert_eq!(diff.hunks.len(), 1);
        // The version is what makes the action available.
        assert_eq!(diff.version.is_some(), intent_to_add);
        if let Some(version) = diff.version {
            let request = json!({
                "repoPath": p, "filePath": "notes", "hunkIndex": 0, "version": version
            });
            CliGitHandler
                .stage_hunk(&from_value(request).unwrap())
                .unwrap();
            assert_eq!(git(p, &["show", ":notes"]), "contents");
        }
    }
}

#[test]
fn every_interruption_point_leaves_a_recoverable_stash_list() {
    for (point, removed) in [
        ("journal-saved", false),
        ("reflog-replaced", false),
        ("reference-replaced", true),
    ] {
        for packed in [false, true] {
            let d = fixture();
            let p = d.path();
            let first = push_stash(p, "first");
            let second = push_stash(p, "second");
            if packed {
                git(p, &["pack-refs", "--all"]);
            }
            let reflog = fs::read(p.join(".git/logs/refs/stash")).unwrap();
            // The interrupted process and the restarted one use different worktrees.
            let parent = tempfile::tempdir().unwrap();
            let linked = parent.path().join("linked");
            git(
                p,
                &["worktree", "add", "--detach", linked.to_str().unwrap()],
            );
            drop_interrupted(&linked, &second, point);
            let listed: Vec<_> = CliGitHandler
                .stash_list(&CliGitHandler::repo_request(p))
                .unwrap()
                .into_iter()
                .map(|stash| stash.oid)
                .collect();
            if removed {
                assert_eq!(listed, [first.clone()], "{point}");
                assert_eq!(git(p, &["rev-parse", "refs/stash"]), first);
            } else {
                assert_eq!(listed, [second.clone(), first.clone()], "{point}");
                assert_eq!(git(p, &["rev-parse", "refs/stash"]), second);
                assert_eq!(fs::read(p.join(".git/logs/refs/stash")).unwrap(), reflog);
            }
            assert!(!p.join(".git/gitmun-stash-cleanup.json").exists());
            assert!(!p.join(".git/refs/stash.lock").exists());
            assert!(!p.join(".git/logs/refs/stash.lock").exists());
            // The dropped commit stays reachable whatever happened.
            assert_eq!(
                git(
                    p,
                    &["rev-parse", &format!("refs/gitmun/stash-recovery/{second}")]
                ),
                second
            );
            push_stash(p, "next");
        }
    }
}

#[test]
fn stash_changes_made_after_an_interruption_are_kept() {
    let d = fixture();
    let p = d.path();
    let first = push_stash(p, "first");
    let second = push_stash(p, "second");
    drop_interrupted(p, &second, "reflog-replaced");
    // Someone clears the stale lock by hand and carries on with Git.
    fs::remove_file(p.join(".git/refs/stash.lock")).unwrap();
    let third = push_stash(p, "third");
    CliGitHandler
        .stash_apply(&stash_request(p, 0, &third))
        .unwrap();
    assert_eq!(stash_ids(p), format!("{third}\n{first}"));
    assert!(!p.join(".git/gitmun-stash-cleanup.json").exists());
}

#[test]
fn unverifiable_stash_state_blocks_changes() {
    let d = fixture();
    let p = d.path();
    push_stash(p, "first");
    let second = push_stash(p, "second");
    drop_interrupted(p, &second, "reflog-replaced");
    let log = p.join(".git/logs/refs/stash");
    let mut contents = fs::read_to_string(&log).unwrap();
    contents = contents.replace("first", "edited");
    fs::write(&log, &contents).unwrap();
    fs::write(p.join("draft"), "more work").unwrap();
    let error = CliGitHandler
        .stash(&from_value(json!({"repoPath":p,"includeUntracked":false,"paths":[]})).unwrap())
        .unwrap_err();
    assert!(error.to_string().contains("GITMUN_STASH_INCONSISTENT:"));
    assert_eq!(fs::read_to_string(&log).unwrap(), contents);
    assert_eq!(fs::read(p.join("draft")).unwrap(), b"more work");
    assert_eq!(git(p, &["rev-parse", "refs/stash"]), second);
}

#[test]
fn another_process_lock_is_never_removed() {
    let d = fixture();
    let p = d.path();
    push_stash(p, "first");
    let second = push_stash(p, "second");
    drop_interrupted(p, &second, "journal-saved");
    let lock = p.join(".git/refs/stash.lock");
    fs::remove_file(&lock).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(50));
    fs::write(&lock, "").unwrap();
    let error = CliGitHandler
        .stash_drop(&stash_request(p, 0, &second))
        .unwrap_err();
    assert!(
        error.to_string().contains("GITMUN_STASH_LOCKED:"),
        "{error}"
    );
    assert!(lock.exists());
    assert_eq!(stash_ids(p).lines().count(), 2);
}

#[test]
fn a_replacement_lock_with_the_same_timestamp_is_kept() {
    for name in ["refs/stash.lock", "logs/refs/stash.lock"] {
        for point in ["journal-saved", "reflog-replaced"] {
            let d = fixture();
            let p = d.path();
            push_stash(p, "first");
            let second = push_stash(p, "second");
            drop_interrupted(p, &second, point);
            let journal = p.join(".git/gitmun-stash-cleanup.json");
            let reflog = fs::read(p.join(".git/logs/refs/stash")).unwrap();
            let lock = p.join(".git").join(name);
            drop(fs::remove_file(&lock));
            let mut writer = fs::File::create_new(&lock).unwrap();
            writer.write_all(b"another writer").unwrap();
            writer
                .set_modified(journal.metadata().unwrap().modified().unwrap())
                .unwrap();
            let error = CliGitHandler
                .stash_drop(&stash_request(p, 0, &second))
                .unwrap_err()
                .to_string();
            assert!(error.contains("GITMUN_STASH_LOCKED:"), "{name}: {error}");
            assert_eq!(fs::read(&lock).unwrap(), b"another writer", "{name}");
            assert_eq!(fs::read(p.join(".git/logs/refs/stash")).unwrap(), reflog);
            assert_eq!(git(p, &["rev-parse", "refs/stash"]), second);
            assert!(journal.exists());

            // The repair resumes once the other writer has finished.
            drop(writer);
            fs::remove_file(&lock).unwrap();
            CliGitHandler
                .stash_apply(&stash_request(p, 0, &second))
                .unwrap();
            assert_eq!(stash_ids(p).lines().count(), 2, "{name} {point}");
            assert!(!journal.exists());
        }
    }
}

#[test]
fn reftable_keeps_stashes_that_cannot_be_removed_safely() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let created = crate::git_command()
        .current_dir(p)
        .args(["init", "-b", "main", "--ref-format=reftable"])
        .output()
        .unwrap();
    if !created.status.success() {
        eprintln!("This Git version does not support reftable");
        return;
    }
    git(p, &["config", "user.name", "Safety"]);
    git(p, &["config", "user.email", "test@example.org"]);
    git(p, &["config", "core.autocrlf", "false"]);
    fs::write(p.join("draft"), "base\n").unwrap();
    git(p, &["add", "."]);
    git(p, &["commit", "-m", "base"]);
    let first = push_stash(p, "first");
    let second = push_stash(p, "second");
    let list = stash_ids(p);
    for result in [
        CliGitHandler.stash_drop(&stash_request(p, 0, &second)),
        CliGitHandler.stash_pop(&stash_request(p, 1, &first)),
    ] {
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("GITMUN_STASH_REFTABLE")
        );
    }
    // Quick Pull uses the removal directly.
    assert!(CliGitHandler::remove_stash_entry(p, &list, 0).is_err());
    assert_eq!(stash_ids(p), list);
    assert_eq!(fs::read(p.join("draft")).unwrap(), b"base\n");
    git(p, &["stash", "drop"]);
    CliGitHandler
        .stash_pop(&stash_request(p, 0, &first))
        .unwrap();
    assert!(stash_ids(p).is_empty());
}

/// Tracks `draft` and `later`, runs `smudge` whenever Git writes `draft`, and
/// leaves reviewed edits in both files.
fn discard_with_filter(smudge: &str) -> (TempDir, GitResult<()>) {
    let d = fixture();
    let p = d.path();
    fs::write(p.join("later"), "base\n").unwrap();
    fs::write(p.join(".gitattributes"), "draft filter=probe\n").unwrap();
    git(p, &["add", "."]);
    git(p, &["commit", "-m", "filter"]);
    git(p, &["config", "filter.probe.clean", "cat"]);
    git(p, &["config", "filter.probe.smudge", smudge]);
    git(p, &["config", "filter.probe.required", "true"]);
    for name in ["draft", "later"] {
        fs::write(p.join(name), format!("edited {name}")).unwrap();
    }
    let files = ["draft".to_owned(), "later".to_owned()];
    let version = CliGitHandler::preview_discard(p, &files, &[]).unwrap();
    let result = CliGitHandler::discard_reviewed(p, &files, Some(&version)).map(drop);
    (d, result)
}

#[test]
fn discard_never_overwrites_a_file_saved_while_it_runs() {
    let (d, result) = discard_with_filter("cat; echo unreviewed > later");
    assert!(result.is_err());
    assert_eq!(
        fs::read_to_string(d.path().join("later")).unwrap().trim(),
        "unreviewed"
    );
}

#[test]
fn failed_discard_puts_the_files_back() {
    let (d, result) = discard_with_filter("false");
    assert!(result.is_err());
    for name in ["draft", "later"] {
        let saved = saved_copies(&d.path().join(".git"));
        let edited = format!("edited {name}").into_bytes();
        assert!(
            fs::read(d.path().join(name)).is_ok_and(|bytes| bytes == edited)
                || saved.contains(&edited),
            "{name} was lost"
        );
    }
}

#[cfg(windows)]
#[test]
fn hard_reset_across_a_case_rename_still_works() {
    let d = fixture();
    let p = d.path();
    git(p, &["mv", "draft", "Draft"]);
    git(p, &["commit", "-m", "rename"]);
    let request = |target: &str| ResetRequest {
        repo_path: p.display().to_string(),
        mode: ResetMode::Hard,
        target: target.into(),
    };
    CliGitHandler.reset(&request("HEAD~1")).unwrap();
    assert_eq!(git(p, &["ls-files"]), "draft");
    // An untracked file that differs only in case is still protected.
    git(p, &["rm", "draft"]);
    fs::write(p.join("DRAFT"), "private").unwrap();
    assert!(CliGitHandler.reset(&request("HEAD")).is_err());
    assert_eq!(fs::read(p.join("DRAFT")).unwrap(), b"private");
}

#[test]
fn an_unfinished_journal_does_not_block_stash_changes() {
    let d = fixture();
    let p = d.path();
    let first = push_stash(p, "first");
    let second = push_stash(p, "second");
    // Only Gitmun writes this file, and only while holding its own stash lock.
    fs::write(p.join(".git/gitmun-stash-cleanup.json.lock"), "{").unwrap();
    CliGitHandler
        .stash_drop(&stash_request(p, 0, &second))
        .unwrap();
    assert_eq!(stash_ids(p), first);
}

const LOCAL_DATA: &str = "local only\n";

/// `main` ignores `.env`. `incoming` is one commit ahead and tracks it.
fn ignored_file_fixture() -> TempDir {
    let d = fixture();
    let p = d.path();
    fs::write(p.join(".gitignore"), ".env\n").unwrap();
    git(p, &["add", "."]);
    git(p, &["commit", "-m", "ignore"]);
    git(p, &["switch", "-c", "incoming"]);
    fs::write(p.join(".env"), "tracked\n").unwrap();
    git(p, &["add", "-f", ".env"]);
    git(p, &["commit", "-m", "track"]);
    git(p, &["switch", "main"]);
    d
}

fn commit_file(p: &Path, name: &str) {
    fs::write(p.join(name), name).unwrap();
    git(p, &["add", name]);
    git(p, &["commit", "-m", name]);
}

fn assert_ignored_file_kept<T>(p: &Path, label: &str, run: impl Fn() -> GitResult<T>) {
    let head = git(p, &["rev-parse", "HEAD"]);
    fs::write(p.join(".env"), LOCAL_DATA).unwrap();
    let result = run();
    assert_eq!(
        fs::read_to_string(p.join(".env")).unwrap_or_default(),
        LOCAL_DATA,
        "{label} lost the ignored file"
    );
    let error = result.err().expect(label).to_string();
    assert!(
        error.ends_with("GITMUN_INTEGRATION_COLLISION:.env"),
        "{label}: {error}"
    );
    assert_eq!(git(p, &["rev-parse", "HEAD"]), head, "{label}");

    fs::remove_file(p.join(".env")).unwrap();
    assert!(run().is_ok(), "{label} without a collision");
}

#[test]
fn merge_keeps_ignored_files() {
    for options in [json!({}), json!({"noFf": true}), json!({"ffOnly": true})] {
        for with_progress in [true, false] {
            let d = ignored_file_fixture();
            let p = d.path();
            let mut request = options.clone();
            request["repoPath"] = json!(p);
            request["branchName"] = json!("incoming");
            assert_ignored_file_kept(p, &format!("merge {options}"), || {
                let request = from_value(request.clone()).unwrap();
                if with_progress {
                    CliGitHandler
                        .merge_branch_with_progress(&request, false, Arc::new(|_| {}))
                        .map(drop)
                } else {
                    CliGitHandler.merge_branch(&request).map(drop)
                }
            });
        }
    }
}

#[test]
fn pull_keeps_ignored_files() {
    for (strategy, diverged) in [("ff-only", false), ("merge", true), ("rebase", true)] {
        for with_progress in [true, false] {
            let d = ignored_file_fixture();
            let p = d.path();
            let r = remote(p);
            git(p, &["push", "origin", "incoming:main"]);
            track_origin_main(p);
            if diverged {
                commit_file(p, "ours");
            }
            let request: PullStrategyRequest =
                from_value(json!({"repoPath": p, "strategy": strategy})).unwrap();
            assert_ignored_file_kept(p, &format!("pull {strategy}"), || {
                if with_progress {
                    CliGitHandler
                        .pull_with_strategy_with_progress(&request, false, Arc::new(|_| {}))
                        .map(drop)
                } else {
                    CliGitHandler.pull_with_strategy(&request).map(drop)
                }
            });
            drop(r);
        }
    }
}

#[test]
fn quick_pull_checks_ignored_files_before_stashing() {
    let d = ignored_file_fixture();
    let p = d.path();
    let r = remote(p);
    git(p, &["push", "origin", "incoming:main"]);
    track_origin_main(p);
    fs::write(p.join("draft"), "edited\n").unwrap();
    let request: PullStrategyRequest =
        from_value(json!({"repoPath": p, "strategy": "ff-only"})).unwrap();
    let stages = std::sync::Mutex::new(Vec::new());
    assert_ignored_file_kept(p, "quick pull", || {
        CliGitHandler
            .quick_pull_with_progress(
                &request,
                true,
                "main",
                "origin/main",
                false,
                Arc::new(|_| {}),
                &|stage| stages.lock().unwrap().push(stage.to_owned()),
            )
            .map(drop)
    });
    assert_eq!(
        *stages.lock().unwrap(),
        ["stashing", "pulling", "restoring"],
        "the refused pull must not touch the stash"
    );
    assert_eq!(fs::read_to_string(p.join("draft")).unwrap(), "edited\n");
    drop(r);
}

#[test]
fn rebase_keeps_ignored_files() {
    for with_progress in [true, false] {
        let d = ignored_file_fixture();
        let p = d.path();
        commit_file(p, "ours");
        assert_ignored_file_kept(p, "rebase", || {
            let request = from_value(json!({"repoPath": p, "onto": "incoming"})).unwrap();
            if with_progress {
                CliGitHandler
                    .rebase_start_with_progress(&request, Arc::new(|_| {}))
                    .map(drop)
            } else {
                CliGitHandler.rebase_start(&request).map(drop)
            }
        });
    }
}

#[test]
fn rebase_keeps_a_file_that_a_replayed_commit_tracked() {
    let d = ignored_file_fixture();
    let p = d.path();
    commit_file(p, "ours");
    git(p, &["switch", "incoming"]);
    git(p, &["rm", "--cached", ".env"]);
    git(p, &["commit", "-m", "untrack"]);
    assert_ignored_file_kept(p, "rebase", || {
        CliGitHandler.rebase_start(&from_value(json!({"repoPath": p, "onto": "main"})).unwrap())
    });
}

#[test]
fn cherry_pick_and_revert_keep_ignored_files() {
    let d = ignored_file_fixture();
    let p = d.path();
    let commit = git(p, &["rev-parse", "incoming"]);
    assert_ignored_file_kept(p, "cherry-pick", || {
        CliGitHandler
            .cherry_pick_start(&from_value(json!({"repoPath": p, "commitHash": commit})).unwrap())
    });
    git(p, &["rm", ".env"]);
    git(p, &["commit", "-m", "untrack"]);
    let commit = git(p, &["rev-parse", "HEAD"]);
    assert_ignored_file_kept(p, "revert", || {
        CliGitHandler
            .revert_commit_start(&from_value(json!({"repoPath": p, "commitHash": commit})).unwrap())
    });
}

#[test]
fn stash_keeps_ignored_files() {
    let d = ignored_file_fixture();
    let p = d.path();
    fs::write(p.join(".env"), "stashed\n").unwrap();
    git(p, &["add", "-f", ".env"]);
    git(p, &["stash"]);
    let oid = git(p, &["rev-parse", "stash@{0}"]);
    assert_ignored_file_kept(p, "stash pop", || {
        CliGitHandler.stash_pop(&stash_request(p, 0, &oid))
    });
}

#[test]
fn ignored_directories_and_parents_are_kept() {
    for (local, incoming) in [("cache/data", "cache"), ("cache", "cache/data")] {
        let d = fixture();
        let p = d.path();
        fs::write(p.join(".gitignore"), "cache\n").unwrap();
        git(p, &["add", "."]);
        git(p, &["commit", "-m", "ignore"]);
        git(p, &["switch", "-c", "incoming"]);
        let write = |name: &str, contents: &str| {
            fs::create_dir_all(p.join(name).parent().unwrap()).unwrap();
            fs::write(p.join(name), contents).unwrap();
        };
        write(incoming, "tracked");
        git(p, &["add", "-f", incoming]);
        git(p, &["commit", "-m", "track"]);
        git(p, &["switch", "main"]);
        write(local, LOCAL_DATA);
        let result = CliGitHandler
            .merge_branch(&from_value(json!({"repoPath": p, "branchName": "incoming"})).unwrap());
        assert_eq!(
            fs::read_to_string(p.join(local)).unwrap_or_default(),
            LOCAL_DATA,
            "{local} was lost"
        );
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("GITMUN_INTEGRATION_COLLISION:cache")
        );
    }
}

#[test]
fn locally_untracked_files_do_not_block_a_merge() {
    let d = ignored_file_fixture();
    let p = d.path();
    git(p, &["switch", "incoming"]);
    git(p, &["branch", "-f", "main"]);
    commit_file(p, "theirs");
    git(p, &["switch", "main"]);
    git(p, &["rm", "--cached", ".env"]);
    git(p, &["commit", "-m", "untrack"]);
    fs::write(p.join(".env"), LOCAL_DATA).unwrap();
    CliGitHandler
        .merge_branch(&from_value(json!({"repoPath": p, "branchName": "incoming"})).unwrap())
        .unwrap();
    assert_eq!(fs::read_to_string(p.join(".env")).unwrap(), LOCAL_DATA);
    assert!(p.join("theirs").exists());
}

#[test]
fn hunk_staging_ignores_patch_configuration() {
    for (key, value) in [
        ("apply.whitespace", "fix"),
        ("apply.whitespace", "error"),
        ("diff.context", "0"),
    ] {
        let d = fixture();
        let p = d.path();
        fs::write(p.join("draft"), "one\ntwo\nthree\n").unwrap();
        git(p, &["add", "."]);
        git(p, &["commit", "-m", "lines"]);
        git(p, &["config", key, value]);
        fs::write(p.join("draft"), "one\ntwo  \nthree\n").unwrap();
        let request = |staged| {
            from_value(json!({
                "repoPath": p,
                "filePath": "draft",
                "hunkIndex": 0,
                "version": CliGitHandler::hunk_diff(p, "draft", staged).unwrap().1,
            }))
            .unwrap()
        };
        CliGitHandler
            .stage_hunk(&request(false))
            .unwrap_or_else(|error| panic!("{key}={value}: {error}"));
        assert_eq!(git(p, &["diff", "--name-only"]), "", "{key}={value}");
        CliGitHandler.unstage_hunk(&request(true)).unwrap();
        assert_eq!(git(p, &["diff", "--cached", "--name-only"]), "");
    }
}

#[test]
fn exported_patches_apply_when_no_context_is_displayed() {
    let d = fixture();
    let p = d.path();
    fs::write(p.join("draft"), "one\ntwo\nthree\n").unwrap();
    git(p, &["add", "."]);
    git(p, &["commit", "-m", "lines"]);
    git(p, &["config", "diff.context", "0"]);
    fs::write(p.join("draft"), "one\ninserted\ntwo\nthree\n").unwrap();
    git(p, &["commit", "-am", "insert"]);
    let tree = git(p, &["write-tree"]);
    let hash = git(p, &["rev-parse", "HEAD"]);
    let export = tempfile::tempdir().unwrap();
    let patch = export.path().join("commit.patch");
    CliGitHandler
        .export_commit_patch_file(&ExportCommitPatchRequest {
            repo_path: p.display().to_string(),
            patch_path: patch.display().to_string(),
            commit_hashes: vec![hash],
        })
        .unwrap();
    git(p, &["reset", "--hard", "HEAD~1"]);
    git(p, &["apply", "--index", patch.to_str().unwrap()]);
    assert_eq!(git(p, &["write-tree"]), tree);
}

#[test]
fn pull_checks_commits_that_arrive_after_the_last_fetch() {
    for (strategy, diverged) in [("ff-only", false), ("merge", true), ("rebase", true)] {
        for mode in ["progress", "plain", "quick"] {
            let d = ignored_file_fixture();
            let p = d.path();
            let r = remote(p);
            git(p, &["switch", "incoming"]);
            git(p, &["reset", "--hard", "main"]);
            commit_file(p, "harmless");
            git(p, &["push", "origin", "incoming:main"]);
            fs::write(p.join(".env"), "tracked\n").unwrap();
            git(p, &["add", "-f", ".env"]);
            git(p, &["commit", "-m", "track"]);
            git(p, &["switch", "main"]);
            track_origin_main(p);
            if diverged {
                commit_file(p, "ours");
            }
            // Pushing to the path leaves origin/main behind the remote.
            git(p, &["push", r.path().to_str().unwrap(), "incoming:main"]);
            if mode == "quick" {
                fs::write(p.join("draft"), "edited\n").unwrap();
            }
            let request: PullStrategyRequest =
                from_value(json!({"repoPath": p, "strategy": strategy})).unwrap();
            assert_ignored_file_kept(p, &format!("{mode} pull {strategy}"), || match mode {
                "progress" => CliGitHandler
                    .pull_with_strategy_with_progress(&request, false, Arc::new(|_| {}))
                    .map(drop),
                "plain" => CliGitHandler.pull_with_strategy(&request).map(drop),
                _ => CliGitHandler
                    .quick_pull_with_progress(
                        &request,
                        true,
                        "main",
                        "origin/main",
                        false,
                        Arc::new(|_| {}),
                        &|_| {},
                    )
                    .map(drop),
            });
            assert!(git(p, &["ls-files"]).contains("harmless"));
            if mode == "quick" {
                assert_eq!(fs::read_to_string(p.join("draft")).unwrap(), "edited\n");
                assert_eq!(git(p, &["stash", "list"]), "");
            }
        }
    }
}

#[test]
fn hunks_are_applied_where_they_were_reviewed() {
    let lines = |text: &str| {
        text.split(' ')
            .map(|line| format!("{line}\n"))
            .collect::<String>()
    };
    let repeated = "x ".repeat(40);
    let cases = [
        // Each entry is the old file, the new file and the new file without its first hunk.
        ("a b c d e f g", "a 1 2 b c d e 3 f g", "a b c d e 3 f g"),
        ("a b c d e f g", "a d e 3 f g", "a b c d e 3 f g"),
        ("a b c d d d g", "a 1 2 b c d d g", "a b c d d g"),
        ("a b c d e f g", "a 1 2 b c d e F g", "a b c d e F g"),
        ("a b c d e f g", "1 2 a b c d e f", "a b c d e f"),
        (
            &format!("a b c d e f g {repeated}z"),
            &format!(
                "1 2 3 4 5 6 7 a b c d e f g {}y {}z",
                "x ".repeat(10),
                "x ".repeat(30)
            ),
            &format!("a b c d e f g {}y {}z", "x ".repeat(10), "x ".repeat(30)),
        ),
    ];
    for (old, new, second_only) in cases {
        for context in ["0", "1", "3"] {
            let d = fixture();
            let p = d.path();
            fs::write(p.join("draft"), lines(old)).unwrap();
            git(p, &["add", "."]);
            git(p, &["commit", "-m", "lines"]);
            git(p, &["config", "diff.context", context]);
            fs::write(p.join("draft"), lines(new)).unwrap();
            let label = format!("{new}, context {context}");
            let diff = CliGitHandler::hunk_diff(p, "draft", false).unwrap().0;
            if String::from_utf8(diff).unwrap().matches("\n@@ ").count() != 2 {
                assert_ne!(context, "0", "{label}");
                continue;
            }
            let request = |staged, index| {
                from_value(json!({
                    "repoPath": p,
                    "filePath": "draft",
                    "hunkIndex": index,
                    "version": CliGitHandler::hunk_diff(p, "draft", staged).unwrap().1,
                }))
                .unwrap()
            };
            let index = || git(p, &["show", ":draft"]) + "\n";
            CliGitHandler.stage_hunk(&request(false, 1)).unwrap();
            assert_eq!(index(), lines(second_only), "stage {label}");
            CliGitHandler.unstage_hunk(&request(true, 0)).unwrap();
            assert_eq!(index(), lines(old), "unstage {label}");

            git(p, &["add", "draft"]);
            CliGitHandler.unstage_hunk(&request(true, 1)).unwrap();
            CliGitHandler.unstage_hunk(&request(true, 0)).unwrap();
            assert_eq!(index(), lines(old), "unstage both {label}");

            git(p, &["add", "draft"]);
            CliGitHandler.unstage_hunk(&request(true, 0)).unwrap();
            assert_eq!(index(), lines(second_only), "unstage first {label}");
        }
    }
}

#[test]
fn pull_integrates_only_the_commit_it_checked() {
    for (strategy, subject) in [
        ("ff-only", "harmless"),
        ("merge", "Merge branch 'main' of "),
        ("rebase", "ours"),
    ] {
        let d = ignored_file_fixture();
        let p = d.path();
        let r = remote(p);
        let url = r.path().to_str().unwrap();
        git(p, &["switch", "-c", "harmless"]);
        commit_file(p, "harmless");
        git(p, &["push", "origin", "harmless:main"]);
        fs::write(p.join(".env"), "tracked\n").unwrap();
        git(p, &["add", "-f", ".env"]);
        git(p, &["commit", "-m", "track"]);
        git(p, &["switch", "main"]);
        track_origin_main(p);
        if strategy != "ff-only" {
            commit_file(p, "ours");
        }
        fs::write(p.join(".env"), LOCAL_DATA).unwrap();
        let request: PullStrategyRequest =
            from_value(json!({"repoPath": p, "strategy": strategy})).unwrap();
        CliGitHandler
            .quick_pull_with_progress(
                &request,
                false,
                "main",
                "origin/main",
                false,
                Arc::new(|_| {}),
                &|stage| {
                    if stage == "pulling" {
                        git(p, &["push", url, "harmless:main"]);
                        git(p, &["fetch", "origin"]);
                    }
                },
            )
            .unwrap();
        assert_eq!(
            fs::read_to_string(p.join(".env")).unwrap(),
            LOCAL_DATA,
            "{strategy}"
        );
        assert!(git(p, &["ls-files"]).contains("harmless"), "{strategy}");
        let message = git(p, &["log", "-1", "--format=%s"]);
        assert!(message.starts_with(subject), "{strategy}: {message}");
    }
}

#[test]
fn rebase_pull_does_not_replay_commits_the_upstream_dropped() {
    let d = fixture();
    let p = d.path();
    let r = remote(p);
    let base = git(p, &["rev-parse", "HEAD"]);
    commit_file(p, "dropped");
    git(p, &["push", "-u", "origin", "HEAD:main"]);
    commit_file(p, "ours");
    git(p, &["switch", "-c", "rewritten", &base]);
    commit_file(p, "replacement");
    let url = r.path().to_str().unwrap();
    git(p, &["push", "--force", url, "rewritten:main"]);
    git(p, &["switch", "main"]);
    git(p, &["fetch", "origin"]);
    let request: PullStrategyRequest =
        from_value(json!({"repoPath": p, "strategy": "rebase"})).unwrap();
    CliGitHandler
        .pull_with_strategy_with_progress(&request, false, Arc::new(|_| {}))
        .unwrap();
    assert_eq!(
        git(p, &["log", "--format=%s", &format!("{base}..HEAD")]),
        "ours\nreplacement"
    );
}

#[test]
fn configured_pull_matches_git_pull() {
    assert_pull_matches_git(&[
        &[],
        &[("pull.rebase", "false")],
        &[("pull.rebase", "true")],
        &[("pull.rebase", "true"), ("branch.main.rebase", "false")],
        &[("pull.rebase", "merges")],
        &[("pull.ff", "only")],
        &[("pull.ff", "only"), ("pull.rebase", "true")],
        &[("pull.ff", "false")],
        &[("pull.rebase", "false"), ("merge.log", "true")],
    ]);
}

#[test]
fn special_rebase_settings_match_git_pull() {
    assert_pull_matches_git(&[
        &[("pull.rebase", "interactive")],
        &[("pull.rebase", "i")],
        &[("branch.main.rebase", "interactive")],
        &[("pull.rebase", "true"), ("branch.main.rebase", "bogus")],
        &[("pull.rebase", "Interactive")],
        &[("pull.rebase", "")],
    ]);
}

fn assert_pull_matches_git(configurations: &[&[(&str, &str)]]) {
    for configuration in configurations {
        for diverged in [false, true] {
            let run = |pull: &dyn Fn(&Path) -> bool| {
                let d = fixture();
                let p = d.path();
                git(p, &["switch", "-c", "incoming"]);
                commit_file(p, "theirs");
                git(p, &["switch", "main"]);
                let r = remote(p);
                git(p, &["push", "origin", "incoming:main"]);
                track_origin_main(p);
                // An interactive rebase stops here instead of waiting for an editor.
                git(p, &["config", "sequence.editor", "false"]);
                if diverged {
                    commit_file(p, "ours");
                }
                for (key, value) in *configuration {
                    git(p, &["config", key, value]);
                }
                let pulled = pull(p);
                let log = git(p, &["log", "--topo-order", "--format=%T %B"]);
                (pulled, log.replace(r.path().to_str().unwrap(), "REMOTE"))
            };
            let expected = run(&|p| CliGitHandler::run_git(&["pull"], Some(p)).is_ok());
            let label = format!("{configuration:?}, diverged: {diverged}");
            let request =
                |p: &Path| -> RepoRequest { from_value(json!({ "repoPath": p })).unwrap() };
            let plain = run(&|p| CliGitHandler.pull_changes(&request(p)).is_ok());
            assert_eq!(plain, expected, "{label}");
            if !diverged {
                continue;
            }
            let progress = run(&|p| {
                CliGitHandler
                    .pull_changes_with_progress(&request(p), false, Arc::new(|_| {}))
                    .is_ok()
            });
            assert_eq!(progress, expected, "{label}, with progress");
        }
    }
}

#[test]
fn unsupported_rebase_settings_return_stable_codes() {
    for (key, value, code) in [
        (
            "pull.rebase",
            "interactive",
            "GITMUN_INTEGRATION_REBASE_INTERACTIVE:pull.rebase",
        ),
        (
            "branch.main.rebase",
            "i",
            "GITMUN_INTEGRATION_REBASE_INTERACTIVE:branch.main.rebase",
        ),
        (
            "branch.main.rebase",
            "bogus",
            "GITMUN_INTEGRATION_REBASE_INVALID:branch.main.rebase",
        ),
    ] {
        let d = fixture();
        let p = d.path();
        let _remote = remote(p);
        git(p, &["switch", "-c", "incoming"]);
        commit_file(p, "theirs");
        git(p, &["push", "origin", "incoming:main"]);
        git(p, &["switch", "main"]);
        commit_file(p, "ours");
        track_origin_main(p);
        git(p, &["config", key, value]);
        let head = git(p, &["rev-parse", "HEAD"]);
        let request: RepoRequest = from_value(json!({"repoPath": p})).unwrap();
        let error = CliGitHandler
            .pull_changes(&request)
            .unwrap_err()
            .to_string();
        assert!(error.ends_with(code), "{error}");
        assert_eq!(git(p, &["rev-parse", "HEAD"]), head);
    }
}

#[test]
fn choosing_to_merge_overrides_fast_forward_only() {
    let d = fixture();
    let p = d.path();
    let _remote = remote(p);
    git(p, &["switch", "-c", "incoming"]);
    commit_file(p, "theirs");
    git(p, &["push", "origin", "incoming:main"]);
    git(p, &["switch", "main"]);
    commit_file(p, "ours");
    track_origin_main(p);
    git(p, &["config", "pull.ff", "only"]);
    let request: PullStrategyRequest =
        from_value(json!({"repoPath": p, "strategy": "merge"})).unwrap();
    CliGitHandler.pull_with_strategy(&request).unwrap();
    assert_eq!(git(p, &["rev-list", "--count", "--merges", "HEAD"]), "1");
}

#[test]
fn first_pull_into_an_empty_clone_adopts_the_upstream() {
    let d = fixture();
    let p = d.path();
    let r = remote(p);
    git(r.path(), &["symbolic-ref", "HEAD", "refs/heads/main"]);
    let parent = tempfile::tempdir().unwrap();
    let url = r.path().to_str().unwrap();
    git(parent.path(), &["clone", url, "empty"]);
    let clone = parent.path().join("empty");
    git(p, &["push", "origin", "main"]);
    let request: RepoRequest = from_value(json!({"repoPath": clone})).unwrap();

    git(&clone, &["config", "pull.rebase", "true"]);
    fs::write(clone.join(".git/info/exclude"), "draft\n").unwrap();
    fs::write(clone.join("draft"), LOCAL_DATA).unwrap();
    let error = CliGitHandler.pull_changes(&request).unwrap_err();
    assert!(
        error.to_string().contains("GITMUN_INTEGRATION_COLLISION:draft"),
        "{error}"
    );
    assert_eq!(fs::read_to_string(clone.join("draft")).unwrap(), LOCAL_DATA);

    fs::remove_file(clone.join("draft")).unwrap();
    CliGitHandler.pull_changes(&request).unwrap();
    assert_eq!(git(&clone, &["rev-parse", "HEAD"]), git(p, &["rev-parse", "HEAD"]));
    assert_eq!(git(&clone, &["status", "--porcelain"]), "");
}

#[test]
fn a_name_that_is_not_utf8_does_not_block_a_reset() {
    let d = fixture();
    let p = d.path();
    let blob = git(p, &["rev-parse", "HEAD:draft"]);
    let mut entry = format!("100644 {blob}\tcaf").into_bytes();
    entry.extend([0xe9, 0]);
    CliGitHandler::run_git_with_stdin(&["update-index", "-z", "--index-info"], p, &entry).unwrap();
    let tree = git(p, &["write-tree"]);
    CliGitHandler::check_reset_paths(p, &tree).unwrap();
}

/// The name that Git gives a file on disk when a tree holds these bytes. macOS
/// refuses names that are not UTF-8, so tests that create them skip it.
#[cfg(not(target_os = "macos"))]
fn name_on_disk(bytes: &[u8]) -> PathBuf {
    #[cfg(unix)]
    return <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(bytes).into();
    // Git for Windows keeps printable Latin-1 characters and spells out the rest.
    #[cfg(windows)]
    return match bytes {
        b"\xff.local" => "\u{ff}.local".into(),
        b"\x85.local" => "85.local".into(),
        _ => unreachable!(),
    };
}

/// Commits `name` on top of `HEAD` as the branch `incoming`, without checking it out.
#[cfg(not(target_os = "macos"))]
fn commit_raw_name(p: &Path, name: &[u8]) {
    git(p, &["switch", "-c", "incoming"]);
    let mut contents = tempfile::NamedTempFile::new().unwrap();
    contents.write_all(b"incoming\n").unwrap();
    let path = contents.path().to_str().unwrap();
    let blob = git(p, &["hash-object", "-w", "--no-filters", "--", path]);
    let mut entry = format!("100644 {blob}\t").into_bytes();
    entry.extend(name);
    entry.push(0);
    CliGitHandler::run_git_with_stdin(&["update-index", "-z", "--index-info"], p, &entry).unwrap();
    git(p, &["commit", "-m", "incoming"]);
    git(p, &["reset", "--hard"]);
    git(p, &["switch", "main"]);
}

#[cfg(not(target_os = "macos"))]
#[test]
fn merge_keeps_ignored_files_with_names_that_are_not_utf8() {
    for name in [&b"\xff.local"[..], b"\x85.local"] {
        let d = fixture();
        let p = d.path();
        fs::write(p.join(".gitignore"), "*.local\n").unwrap();
        git(p, &["add", "."]);
        git(p, &["commit", "-m", "ignore"]);
        commit_raw_name(p, name);
        let head = git(p, &["rev-parse", "HEAD"]);
        let local = p.join(name_on_disk(name));
        assert!(!local.exists());
        fs::write(&local, LOCAL_DATA).unwrap();
        let request = from_value(json!({"repoPath": p, "branchName": "incoming"})).unwrap();
        let result = CliGitHandler.merge_branch(&request);
        assert_eq!(fs::read_to_string(&local).unwrap(), LOCAL_DATA, "{name:?}");
        let error = result.err().unwrap().to_string();
        assert!(error.contains("GITMUN_INTEGRATION_COLLISION:"), "{error}");
        assert_eq!(git(p, &["rev-parse", "HEAD"]), head);

        // This also proves that the name above is the one Git writes to.
        fs::remove_file(&local).unwrap();
        CliGitHandler.merge_branch(&request).unwrap();
        assert_eq!(
            fs::read_to_string(&local).unwrap(),
            "incoming\n",
            "{name:?}"
        );
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn a_similar_tracked_name_does_not_hide_an_ignored_file() {
    let d = fixture();
    let p = d.path();
    fs::write(p.join(".gitignore"), "*.local\n").unwrap();
    let tracked = name_on_disk(b"\xfe.local");
    fs::write(p.join(&tracked), "tracked\n").unwrap();
    git(p, &["add", "--force", "."]);
    git(p, &["commit", "-m", "tracked"]);
    commit_raw_name(p, b"\xff.local");
    let local = p.join(name_on_disk(b"\xff.local"));
    fs::write(&local, LOCAL_DATA).unwrap();
    let request = from_value(json!({"repoPath": p, "branchName": "incoming"})).unwrap();
    assert!(CliGitHandler.merge_branch(&request).is_err());
    assert_eq!(fs::read_to_string(&local).unwrap(), LOCAL_DATA);
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn hard_reset_tells_names_that_are_not_utf8_apart() {
    let d = fixture();
    let p = d.path();
    let reset = |target: &str| {
        CliGitHandler.reset(&ResetRequest {
            repo_path: p.display().to_string(),
            mode: ResetMode::Hard,
            target: target.into(),
        })
    };
    fs::write(p.join(name_on_disk(b"\xfe.local")), "tracked\n").unwrap();
    git(p, &["add", "."]);
    git(p, &["commit", "-m", "tracked"]);
    commit_raw_name(p, b"\xff.local");
    let local = p.join(name_on_disk(b"\xff.local"));
    fs::write(&local, LOCAL_DATA).unwrap();
    let head = git(p, &["rev-parse", "HEAD"]);
    let result = reset("incoming");
    assert_eq!(fs::read_to_string(&local).unwrap(), LOCAL_DATA);
    let error = result.err().unwrap().to_string();
    assert!(error.contains("GITMUN_RESET_COLLISION:"), "{error}");
    assert_eq!(git(p, &["rev-parse", "HEAD"]), head);
    fs::remove_file(&local).unwrap();
    reset("incoming").unwrap();

    // The same names inside a folder that the target replaces with a file.
    git(p, &["rm", "draft"]);
    fs::create_dir(p.join("draft")).unwrap();
    fs::write(p.join("draft").join(name_on_disk(b"\xfe")), "tracked\n").unwrap();
    git(p, &["add", "."]);
    git(p, &["commit", "-m", "directory"]);
    let local = p.join("draft").join(name_on_disk(b"\xff"));
    fs::write(&local, LOCAL_DATA).unwrap();
    assert!(reset("HEAD~1").is_err());
    assert_eq!(fs::read_to_string(&local).unwrap(), LOCAL_DATA);
    fs::remove_file(&local).unwrap();
    reset("HEAD~1").unwrap();
    assert!(p.join("draft").is_file());
}

#[cfg(not(target_os = "macos"))]
#[test]
fn patch_export_reports_unsupported_names_with_a_stable_code() {
    let d = fixture();
    let p = d.path();
    // A tracked name works on Windows too, where no file can have such a name.
    commit_raw_name(p, b"\xff.local");
    git(p, &["switch", "incoming"]);
    fs::remove_file(p.join(name_on_disk(b"\xff.local"))).unwrap();
    let export = |scope: &str| {
        let target = tempfile::tempdir().unwrap();
        let request = json!({
            "repoPath": p, "patchPath": target.path().join("changes.patch"), "scope": scope
        });
        let error = CliGitHandler
            .export_patch_file(&from_value(request).unwrap())
            .unwrap_err();
        assert!(
            error
                .to_string()
                .ends_with("GITMUN_ERROR_PATCH_EXPORT_FILENAME_ENCODING"),
            "{scope}: {error}"
        );
    };
    export("unstaged");
    export("all");
    #[cfg(unix)]
    {
        git(p, &["reset", "--hard", "main"]);
        fs::write(p.join(name_on_disk(b"\xff.local")), "untracked\n").unwrap();
        export("unstaged");
        export("all");
    }
}

#[test]
fn review_errors_do_not_contain_push_credentials() {
    let d = fixture();
    let p = d.path();
    let _fetch = remote(p);
    let url = "https://user:s3cret@example.test/team/a.git";
    git(p, &["remote", "set-url", "--push", "origin", url]);
    // Nothing may reach the network.
    git(p, &["config", "protocol.allow", "never"]);
    let lookup = CliGitHandler::review_remote(p, "origin", "refs/heads/main", false);
    let resolution =
        CliGitHandler::run_git(&["ls-remote", "--get-url", "--unknown", "--", url], Some(p));
    for error in [lookup.unwrap_err(), resolution.unwrap_err()] {
        let message = error.to_string();
        assert!(
            message.contains("https://***@example.test/team/a.git"),
            "{message}"
        );
        assert!(
            !message.contains("s3cret") && !message.contains("user:"),
            "{message}"
        );
    }
}

#[test]
fn review_reads_the_endpoint_that_a_push_changes() {
    let d = fixture();
    let p = d.path();
    let _fetch = remote(p);
    let push = tempfile::tempdir().unwrap();
    git(push.path(), &["init", "--bare", "-b", "unused"]);
    let url = push.path().to_str().unwrap();
    git(p, &["remote", "set-url", "--push", "origin", url]);
    git(p, &["push", "origin", "main:topic"]);
    let review = CliGitHandler::review_remote(p, "origin", "refs/heads/topic", false).unwrap();
    assert_eq!(review.oid, git(p, &["rev-parse", "HEAD"]));
    let request: DeleteRemoteBranchRequest = from_value(json!({
        "repoPath": p, "remote": "origin", "branch": "topic", "review": review
    }))
    .unwrap();
    CliGitHandler.delete_remote_branch(&request).unwrap();
    assert_eq!(git(push.path(), &["for-each-ref"]), "");

    git(p, &["remote", "set-url", "--add", "--push", "origin", "elsewhere.git"]);
    let error = CliGitHandler::review_remote(p, "origin", "refs/heads/topic", false).unwrap_err();
    assert!(error.to_string().contains("GITMUN_REVIEW_ENDPOINT"));
}

#[cfg(unix)]
#[test]
fn recovery_directory_follows_shared_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let d = fixture();
    let p = d.path();
    git(p, &["config", "core.sharedRepository", "group"]);
    fs::write(p.join("draft"), "changed\n").unwrap();
    CliGitHandler::discard_reviewed(p, &["draft".into()], None).unwrap();
    let mode = p.join(".git/gitmun-recovery").metadata().unwrap().permissions().mode();
    assert_eq!(mode & 0o070, 0o070);
}
