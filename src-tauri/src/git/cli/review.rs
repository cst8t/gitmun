use super::*;
use crate::git::types::RemoteReview;
use sha2::{Digest, Sha256};

impl CliGitHandler {
    pub fn review_remote(
        repo: &Path,
        remote: &str,
        destination: &str,
        rewrite: bool,
    ) -> GitResult<RemoteReview> {
        Self::ensure_valid_remote_name(repo, remote)?;
        if !destination.starts_with("refs/heads/")
            && (rewrite || !destination.starts_with("refs/tags/"))
        {
            return Err(GitError::InvalidInput("GITMUN_REVIEW_INVALID_REF".into()));
        }
        Self::run_git(&["check-ref-format", destination], Some(repo))?;
        // Read from the endpoint that the push will change, and never from several.
        let url = Self::run_git(
            &["remote", "get-url", "--push", "--all", remote],
            Some(repo),
        )?;
        let source = if url == Self::run_git(&["remote", "get-url", remote], Some(repo))? {
            remote
        } else {
            url.as_str()
        };
        if url.contains('\n')
            || Self::run_git(&["ls-remote", "--get-url", "--", source], Some(repo))? != url
        {
            return Err(GitError::InvalidInput("GITMUN_REVIEW_ENDPOINT".into()));
        }
        let refs = Self::run_git(
            &["ls-remote", "--refs", "--", source, destination],
            Some(repo),
        )?;
        let oid = refs
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .find(|(_, name)| *name == destination)
            .map(|(oid, _)| oid.to_owned())
            .ok_or_else(|| GitError::InvalidInput("GITMUN_REVIEW_ABSENT".into()))?;
        let mut review = RemoteReview {
            remote: remote.into(),
            destination: destination.into(),
            endpoint: format!("{:x}", Sha256::digest(&url)),
            oid,
            branch: None,
            source: None,
            commits: String::new(),
        };
        if rewrite {
            let branch = Self::run_git(&["symbolic-ref", "HEAD"], Some(repo))?;
            let source = Self::run_git(&["rev-parse", "--verify", &branch], Some(repo))?;
            review.commits = Self::run_git(
                &[
                    "log",
                    "--format=%H %s",
                    &format!("{source}..{}", review.oid),
                    "--",
                ],
                Some(repo),
            )
            .map_err(|_| GitError::InvalidInput("GITMUN_REVIEW_FETCH".into()))?;
            review.source = Some(source);
            review.branch = Some(branch);
        }
        Ok(review)
    }

    fn reviewed_lease(
        repo: &Path,
        remote: &str,
        destination: &str,
        review: &RemoteReview,
        rewrite: bool,
    ) -> GitResult<String> {
        if &Self::review_remote(repo, remote, destination, rewrite)? != review {
            return Err(GitError::InvalidInput("GITMUN_REVIEW_CHANGED".into()));
        }
        Ok(format!("--force-with-lease={destination}:{}", review.oid))
    }

    pub(super) fn deletion_args(
        repo: &Path,
        remote: &str,
        destination: &str,
        review: &RemoteReview,
    ) -> GitResult<Vec<String>> {
        let lease = Self::reviewed_lease(repo, remote, destination, review, false)?;
        Ok(vec![
            "push".into(),
            "--no-follow-tags".into(),
            lease,
            remote.into(),
            format!(":{destination}"),
        ])
    }

    pub(super) fn rewrite_args(
        repo: &Path,
        request: &PushRequest,
        current: &str,
    ) -> GitResult<Option<(String, String)>> {
        if !request.force_with_lease || request.branch_name.is_some() {
            return Ok(None);
        }
        let invalid = || GitError::InvalidInput("GITMUN_REVIEW_CHANGED".into());
        let review = request.review.as_ref().ok_or_else(invalid)?;
        let (remote, branch) =
            Self::tracked_push_destination(repo, current).map_err(|_| invalid())?;
        if request.remote.as_ref() != Some(&remote)
            || request.remote_branch.as_ref() != Some(&branch)
            || review.branch != Some(format!("refs/heads/{current}"))
        {
            return Err(invalid());
        }
        let lease =
            Self::reviewed_lease(repo, &remote, &format!("refs/heads/{branch}"), review, true)?;
        Ok(Some((lease, review.source.clone().ok_or_else(invalid)?)))
    }
}
