use super::is_protected_path;
use std::path::Path;

/// Validates that a local Git branch deletion is strictly safe:
/// - Never allows `main`, `master`, or `HEAD`
/// - Never allows flag-like branch names (starting with `-`, preventing `-D` / `--force` injection)
/// - Never allows invalid git ref characters or protected/traversal repo paths
pub fn validate_safe_branch_delete(repo: &str, branch: &str) -> Result<(), &'static str> {
    let repo_t = repo.trim();
    if repo_t.is_empty() || repo_t.starts_with('-') {
        return Err("Invalid or flag-like repository path");
    }
    if !Path::new(repo_t).is_absolute() {
        return Err("Repository path must be absolute");
    }
    if is_protected_path(repo_t).is_some() {
        return Err("Protected or unsafe repository path");
    }
    let br = branch.trim();
    if br.is_empty() {
        return Err("Empty branch name");
    }
    if br.starts_with('-') {
        return Err("Invalid branch name: flag injection blocked");
    }
    let lower = br.to_lowercase();
    if matches!(lower.as_str(), "main" | "master" | "head") {
        return Err("Protected primary branch (main/master/HEAD) cannot be deleted");
    }
    if br.contains("..")
        || br.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || matches!(c, '~' | '^' | ':' | '\\' | '?' | '*' | '[')
        })
    {
        return Err("Invalid characters in branch name");
    }
    Ok(())
}

fn run_git_quiet(repo: &Path, args: &[&str]) -> Option<String> {
    let out = crate::project_guard::run_git_output(repo, args)?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        None
    }
}

/// Lists local branches already merged into HEAD that are safe to delete with `git branch -d`.
/// Returns an empty Vec if the working tree is dirty, git is unavailable, or no safe branches exist.
pub fn list_safe_merged_branches(repo: &Path) -> Vec<String> {
    let Some(status) = run_git_quiet(repo, &["status", "--porcelain"]) else {
        return Vec::new();
    };
    if !status.is_empty() {
        return Vec::new();
    }
    let current = run_git_quiet(repo, &["rev-parse", "--abbrev-ref", "HEAD"])
        .unwrap_or_else(|| "HEAD".to_string());
    // Use plumbing `for-each-ref` so user `color.branch=always` or custom formatting cannot corrupt names.
    let Some(merged_out) = run_git_quiet(
        repo,
        &[
            "for-each-ref",
            "--merged=HEAD",
            "--format=%(refname:short)",
            "refs/heads",
        ],
    ) else {
        return Vec::new();
    };
    let repo_str = repo.to_string_lossy();
    merged_out
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed == current || trimmed.starts_with('(') {
                return None;
            }
            if validate_safe_branch_delete(&repo_str, trimmed).is_ok() {
                Some(trimmed.to_string())
            } else {
                None
            }
        })
        .collect()
}
