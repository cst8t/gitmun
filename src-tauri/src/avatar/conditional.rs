pub trait ConditionalProvider: Send + Sync {
    fn applies_to(&self, repo_path: &str) -> bool;
    fn fetch(&self, email: &str, repo_path: &str) -> Option<String>;
}

pub(super) fn repository_config(repo_path: &str) -> Option<String> {
    let dir = crate::git::cli::resolve_git_dir(std::path::Path::new(repo_path))?;
    std::fs::read_to_string(crate::git::cli::common_git_dir(&dir).join("config")).ok()
}

pub fn remote_matches_host(repo_path: &str, host: &str) -> bool {
    repository_config(repo_path).is_some_and(|content| content.contains(host))
}
