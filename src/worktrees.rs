//! Worktree creation from a branch, issue, PR or new name. All git/gh calls
//! run in background tasks; the shell updates its workspace only after the
//! worktree exists.

use crate::spawn;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorktreeSource {
    Name,
    Branch,
    Issue,
    Pr,
}

impl WorktreeSource {
    pub const ALL: &'static [Self] = &[Self::Name, Self::Branch, Self::Issue, Self::Pr];

    pub fn label(self) -> &'static str {
        match self {
            Self::Name => "New branch",
            Self::Branch => "Branch",
            Self::Issue => "Issue",
            Self::Pr => "PR",
        }
    }

    pub fn placeholder(self) -> &'static str {
        match self {
            Self::Name => "feature/short-name",
            Self::Branch => "existing-branch",
            Self::Issue => "#123 or URL",
            Self::Pr => "#45 or URL",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeRequest {
    pub source: WorktreeSource,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreatedWorktree {
    pub path: String,
    pub branch: String,
    pub source: WorktreeSource,
}

fn output(mut command: Command, label: &str) -> Result<String, String> {
    let result = command.stdin(Stdio::null()).output().map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => format!("{label} isn't installed or isn't on PATH."),
        _ => format!("Couldn't run {label}: {error}"),
    })?;
    if result.status.success() {
        Ok(String::from_utf8_lossy(&result.stdout).trim().to_owned())
    } else {
        let error = String::from_utf8_lossy(&result.stderr).trim().to_owned();
        Err(if error.is_empty() { format!("{label} failed") } else { error })
    }
}

fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = spawn::command("git");
    command.arg("-C").arg(root).args(args);
    output(command, "git")
}

fn git_ok(root: &Path, args: &[&str]) -> bool {
    let mut command = spawn::command("git");
    command.arg("-C").arg(root).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    command.status().is_ok_and(|status| status.success())
}

/// Validates a branch/name token and rejects path traversal or option-like
/// values before it reaches git.
pub fn validate_branch_name(value: &str) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty() {
        return Err("Enter a branch, issue, PR or worktree name.".to_owned());
    }
    if value.starts_with('-') || value.contains("..") || value.contains('\\') || value.contains(' ') || value.contains('\t') || value.contains('\n') {
        return Err("Use a branch-friendly name without spaces, slashes at the start or '..'.".to_owned());
    }
    if value.len() > 120 {
        return Err("That name is too long.".to_owned());
    }
    Ok(value.to_owned())
}

pub fn parse_issue_number(value: &str) -> Result<u64, String> {
    parse_number(value).ok_or_else(|| "Enter an issue number (for example #123 or its URL).".to_owned())
}

pub fn parse_pr_number(value: &str) -> Result<u64, String> {
    parse_number(value).ok_or_else(|| "Enter a PR number (for example #45 or its URL).".to_owned())
}

fn parse_number(value: &str) -> Option<u64> {
    let value = value.trim();
    let cleaned = value.trim_start_matches('#');
    if let Ok(number) = cleaned.parse::<u64>() {
        return Some(number);
    }
    value
        .split(|c: char| !c.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .filter_map(|part| part.parse::<u64>().ok())
        .last()
}

fn repo_root(root: &Path) -> Result<PathBuf, String> {
    let raw = git(root, &["rev-parse", "--show-toplevel"])?;
    let path = PathBuf::from(raw.trim());
    path.is_dir().then_some(path).ok_or_else(|| "The project folder isn't a git checkout.".to_owned())
}

fn target_path(repo: &Path, slug: &str) -> Result<PathBuf, String> {
    let name = repo.file_name().and_then(|name| name.to_str()).unwrap_or("worktree");
    let parent = repo.parent().ok_or_else(|| "The repository has no parent folder.".to_owned())?;
    let target = parent.join(format!("{name}-{slug}"));
    if target.exists() {
        return Err(format!("{} already exists.", target.display()));
    }
    Ok(target)
}

fn slug_branch(branch: &str) -> String {
    branch.rsplit('/').next().unwrap_or(branch).replace(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.'), "-")
}

fn create_from_worktree(repo: &Path, target: &Path, branch: &str, source: WorktreeSource, local: bool, create: bool) -> Result<CreatedWorktree, String> {
    let target_arg = target.to_string_lossy().into_owned();
    if create {
        git(repo, &["worktree", "add", "-b", branch, &target_arg, "HEAD"]).map_err(|error| format!("Couldn't create worktree: {error}"))?;
    } else if local {
        git(repo, &["worktree", "add", &target_arg, branch]).map_err(|error| format!("Couldn't create worktree: {error}"))?;
    } else {
        git(repo, &["worktree", "add", "--track", "-b", branch, &target_arg, &format!("origin/{branch}")])
            .map_err(|error| format!("Couldn't create worktree: {error}"))?;
    }
    Ok(CreatedWorktree { path: target.to_string_lossy().into_owned(), branch: branch.to_owned(), source })
}

pub fn create_worktree(project_root: &str, request: &WorktreeRequest) -> Result<CreatedWorktree, String> {
    let root = Path::new(project_root);
    let repo = repo_root(root)?;
    match request.source {
        WorktreeSource::Name => {
            let branch = validate_branch_name(&request.value)?;
            if git_ok(&repo, &["show-ref", "--verify", "--quiet", &format!("refs/heads/{branch}")]) {
                return Err(format!("Branch {branch} already exists. Choose Branch to open it in a worktree."));
            }
            let target = target_path(&repo, &slug_branch(&branch))?;
            create_from_worktree(&repo, &target, &branch, request.source, true, true)
        }
        WorktreeSource::Branch => {
            let branch = validate_branch_name(&request.value)?;
            let local = git_ok(&repo, &["show-ref", "--verify", "--quiet", &format!("refs/heads/{branch}")]);
            let remote = git_ok(&repo, &["show-ref", "--verify", "--quiet", &format!("refs/remotes/origin/{branch}")]);
            if !local && !remote {
                return Err(format!("Branch {branch} doesn't exist locally or on origin."));
            }
            if !local && remote {
                let _ = git(&repo, &["fetch", "origin", &branch]);
            }
            let target = target_path(&repo, &slug_branch(&branch))?;
            create_from_worktree(&repo, &target, &branch, request.source, local, false)
        }
        WorktreeSource::Issue => {
            let number = parse_issue_number(&request.value)?;
            let branch = format!("issue-{number}");
            if git_ok(&repo, &["show-ref", "--verify", "--quiet", &format!("refs/heads/{branch}")]) {
                return Err(format!("Branch {branch} already exists."));
            }
            let target = target_path(&repo, &branch)?;
            create_from_worktree(&repo, &target, &branch, request.source, true, true)
        }
        WorktreeSource::Pr => {
            let number = parse_pr_number(&request.value)?;
            let mut command = spawn::command("gh");
            command.current_dir(&repo).args(["pr", "view", &number.to_string(), "--json", "headRefName", "--jq", ".headRefName"]);
            let branch = output(command, "gh")?;
            let branch = validate_branch_name(&branch).map_err(|_| "GitHub returned an invalid branch name.".to_owned())?;
            let local = git_ok(&repo, &["show-ref", "--verify", "--quiet", &format!("refs/heads/{branch}")]);
            if !local {
                git(&repo, &["fetch", "origin", &branch]).map_err(|error| format!("Couldn't fetch PR branch: {error}"))?;
            }
            let target = target_path(&repo, &slug_branch(&branch))?;
            let created = create_from_worktree(&repo, &target, &branch, request.source, local, false);
            if created.is_err() && !local {
                let _ = git(&repo, &["branch", "-D", &branch]);
            }
            created
        }
    }
}

fn normalized_path(path: &Path) -> String {
    let mut value = path.to_string_lossy().replace('\\', "/").to_lowercase();
    while value.len() > 1 && value.ends_with('/') {
        value.pop();
    }
    value
}

/// Removes a linked worktree after checking it is not the main checkout.
pub fn remove_worktree(project_root: &str, path: &str) -> Result<(), String> {
    let root = Path::new(project_root);
    let repo = repo_root(root)?;
    let candidate = Path::new(path);
    if normalized_path(candidate) == normalized_path(&repo) {
        return Err("The main checkout can't be removed as a worktree.".to_owned());
    }
    git(&repo, &["worktree", "remove", path]).map_err(|error| format!("Couldn't remove worktree: {error}"))?;
    let _ = git(&repo, &["worktree", "prune"]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git_repo(name: &str) -> PathBuf {
        let dir = crate::test_tmp().join(format!("sasori-worktrees-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for args in [
            vec!["init"],
            vec!["config", "user.email", "sasori@example.test"],
            vec!["config", "user.name", "Sasori Tests"],
            vec!["commit", "--allow-empty", "-m", "init"],
        ] {
            let mut command = spawn::command("git");
            command.current_dir(&dir).args(args);
            let status = command.status().expect("git is available");
            assert!(status.success());
        }
        dir
    }

    #[test]
    fn parses_issue_and_pr_numbers_from_short_forms_and_urls() {
        assert_eq!(parse_issue_number("#123").unwrap(), 123);
        assert_eq!(parse_issue_number("https://github.com/a/b/issues/42").unwrap(), 42);
        assert_eq!(parse_pr_number("https://github.com/a/b/pull/7/files").unwrap(), 7);
        assert!(parse_issue_number("nope").is_err());
        assert!(validate_branch_name("-bad").is_err());
        assert!(validate_branch_name("a b").is_err());
        assert_eq!(validate_branch_name(" feat/worktree ").unwrap(), "feat/worktree");
    }

    #[test]
    fn creates_branch_and_name_worktrees_and_removes_them() {
        let repo = git_repo("create");
        let first = create_worktree(
            repo.to_str().unwrap(),
            &WorktreeRequest { source: WorktreeSource::Name, value: "feature/a".into() },
        )
        .unwrap();
        assert_eq!(first.branch, "feature/a");
        assert!(Path::new(&first.path).join(".git").is_file());
        let second = create_worktree(
            repo.to_str().unwrap(),
            &WorktreeRequest { source: WorktreeSource::Branch, value: "feature/a".into() },
        );
        assert!(second.is_err(), "an already checked out branch is refused by git");
        let issue = create_worktree(
            repo.to_str().unwrap(),
            &WorktreeRequest { source: WorktreeSource::Issue, value: "#12".into() },
        )
        .unwrap();
        assert_eq!(issue.branch, "issue-12");
        assert!(Path::new(&issue.path).is_dir());
        remove_worktree(repo.to_str().unwrap(), &issue.path).unwrap();
        assert!(!Path::new(&issue.path).exists());
        remove_worktree(repo.to_str().unwrap(), &first.path).unwrap();
        let _ = std::fs::remove_dir_all(&repo);
        let _ = std::fs::remove_dir_all(&first.path);
    }
}
