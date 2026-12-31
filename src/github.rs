//! GitHub issues and pull requests through the `gh` CLI. Commands run off the
//! UI thread; any failure (gh missing, auth, non-GitHub remote) is reported as
//! a readable error for the shell.

use crate::spawn;
use serde::{Deserialize, Serialize};
use std::process::Stdio;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GithubItem {
    pub number: u64,
    pub title: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub is_pr: bool,
    #[serde(default)]
    pub updated_at: String,
}

fn run_gh(path: &str, args: &[&str], token: Option<&str>) -> Result<Vec<u8>, String> {
    let mut command = spawn::command("gh");
    command.current_dir(path).args(args).stdin(Stdio::null());
    if let Some(token) = token {
        command.env("GH_TOKEN", token);
    }
    let output = command.output().map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => "GitHub CLI (gh) isn't installed or isn't on PATH.".to_owned(),
        _ => format!("Couldn't run gh: {error}"),
    })?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if error.is_empty() { "gh failed".to_owned() } else { error });
    }
    Ok(output.stdout)
}

fn might_be_another_account(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    [
        "could not resolve to a repository",
        "gh auth login",
        "not logged into",
        "authentication",
        "http 401",
        "http 403",
        "http 404",
        "not found",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn other_accounts_from_status(value: &serde_json::Value) -> Vec<String> {
    let mut accounts = Vec::new();
    let Some(hosts) = value.get("hosts").and_then(|hosts| hosts.as_object()) else {
        return accounts;
    };
    for entries in hosts.values().filter_map(|host| host.as_array()) {
        for entry in entries {
            let state = entry.get("state").and_then(|state| state.as_str()).unwrap_or("success");
            let active = entry.get("active").and_then(|active| active.as_bool()).unwrap_or(false);
            let Some(login) = entry.get("login").and_then(|login| login.as_str()) else {
                continue;
            };
            if state == "success" && !active && !login.is_empty() && !accounts.iter().any(|known| known == login) {
                accounts.push(login.to_owned());
            }
        }
    }
    accounts
}

fn other_accounts() -> Vec<String> {
    let mut command = spawn::command("gh");
    command.args(["auth", "status", "--json", "hosts"]).stdin(Stdio::null());
    let Ok(output) = command.output() else { return Vec::new() };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&output.stdout) else { return Vec::new() };
    other_accounts_from_status(&value)
}

fn account_token(login: &str) -> Option<String> {
    let mut command = spawn::command("gh");
    command
        .args(["auth", "token", "--hostname", "github.com", "--user", login])
        .stdin(Stdio::null());
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let token = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (!token.is_empty()).then_some(token)
}

/// Runs a gh command, trying the other authenticated GitHub accounts when the
/// active one cannot see the repository. The active account wins when it works.
fn run_gh_with_account_fallback(path: &str, args: &[&str]) -> Result<Vec<u8>, String> {
    match run_gh(path, args, None) {
        Ok(output) => Ok(output),
        Err(first_error) => {
            if might_be_another_account(&first_error) {
                for login in other_accounts() {
                    let Some(token) = account_token(&login) else { continue };
                    if let Ok(output) = run_gh(path, args, Some(&token)) {
                        return Ok(output);
                    }
                }
            }
            Err(first_error)
        }
    }
}

fn list(path: &str, kind: &str, is_pr: bool, state: &str) -> Result<Vec<GithubItem>, String> {
    let fields = if is_pr {
        "number,title,state,url,author,updatedAt,mergedAt"
    } else {
        "number,title,state,url,author,updatedAt"
    };
    let output = run_gh_with_account_fallback(
        path,
        &[kind, "list", "--state", state, "--limit", "50", "--json", fields],
    )?;
    let value: serde_json::Value = serde_json::from_slice(&output).map_err(|error| format!("Invalid gh reply: {error}"))?;
    parse_items(&value, is_pr)
}

/// Returns whether the repository has any remote hosted on GitHub. SSH host
/// aliases such as `github-gettalento` count as GitHub; Bitbucket remotes don't.
pub fn has_github_remote(path: &str) -> bool {
    let Ok(output) = spawn::command("git").current_dir(path).args(["remote", "-v"]).output() else {
        return false;
    };
    if !output.status.success() {
        return false;
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.split_whitespace().nth(1))
        .any(is_github_remote_url)
}

fn remote_host(url: &str) -> Option<String> {
    let url = url.trim();
    if url.is_empty() {
        return None;
    }
    if let Some((_, rest)) = url.split_once("://") {
        let authority = rest.split('/').next().unwrap_or(rest);
        let host = authority.rsplit_once('@').map(|(_, host)| host).unwrap_or(authority);
        let host = host.split(':').next().unwrap_or(host);
        return (!host.is_empty()).then(|| host.to_owned());
    }
    let (before_path, _) = url.split_once(':')?;
    let host = before_path.rsplit_once('@').map(|(_, host)| host).unwrap_or(before_path);
    (!host.is_empty()).then(|| host.to_owned())
}

fn is_github_remote_url(url: &str) -> bool {
    let Some(host) = remote_host(url) else { return false };
    let host = host.to_ascii_lowercase();
    host == "github.com" || host.starts_with("github.") || host.starts_with("github-")
}

fn parse_items(value: &serde_json::Value, is_pr: bool) -> Result<Vec<GithubItem>, String> {
    let entries = value.as_array().ok_or_else(|| "Unexpected gh reply.".to_owned())?;
    Ok(entries
        .iter()
        .filter_map(|entry| {
            let merged = entry.get("mergedAt").and_then(|v| v.as_str()).is_some_and(|value| !value.is_empty());
            let state = if merged {
                "MERGED".to_owned()
            } else {
                entry.get("state").and_then(|v| v.as_str()).unwrap_or_default().to_ascii_uppercase()
            };
            Some(GithubItem {
                number: entry.get("number")?.as_u64()?,
                title: entry.get("title").and_then(|v| v.as_str()).unwrap_or_default().to_owned(),
                state,
                url: entry.get("url").and_then(|v| v.as_str()).unwrap_or_default().to_owned(),
                author: entry
                    .get("author")
                    .and_then(|author| author.get("login").or(Some(author)))
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_owned(),
                is_pr,
                updated_at: entry.get("updatedAt").and_then(|v| v.as_str()).unwrap_or_default().to_owned(),
            })
        })
        .collect())
}

/// Links summary shown in the project hover card.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GithubLinks {
    /// Open pull requests and issues.
    pub open: Vec<GithubItem>,
    /// Closed or merged items outside the recent `Suggested` window.
    pub merged_closed: Vec<GithubItem>,
    /// Most recent closed/merged pull requests and issues (up to 8).
    pub suggested: Vec<GithubItem>,
}

impl GithubLinks {
    pub fn open_count(&self) -> usize {
        self.open.len()
    }
}

fn classify_links(mut items: Vec<GithubItem>) -> GithubLinks {
    items.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then_with(|| b.number.cmp(&a.number)));
    items.dedup_by(|a, b| a.number == b.number && a.is_pr == b.is_pr);
    let (open, closed): (Vec<GithubItem>, Vec<GithubItem>) = items.into_iter().partition(|item| item.state == "OPEN");
    let suggested: Vec<GithubItem> = closed.iter().take(8).cloned().collect();
    let merged_closed: Vec<GithubItem> = closed.into_iter().skip(8).collect();
    GithubLinks { open, merged_closed, suggested }
}

/// Lists open issues and PRs for the repository modal.
pub fn list_items(path: &str) -> Result<Vec<GithubItem>, String> {
    let mut items = list(path, "pr", true, "open")?;
    items.extend(list(path, "issue", false, "open")?);
    items.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then_with(|| b.number.cmp(&a.number)));
    Ok(items)
}

/// Lists the GitHub links summary for the project hover card.
pub fn list_links(path: &str) -> Result<GithubLinks, String> {
    let mut items = list(path, "pr", true, "all")?;
    items.extend(list(path, "issue", false, "all")?);
    Ok(classify_links(items))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_issue_and_pr_rows() {
        let rows = parse_items(
            &json!([
                {"number": 5, "title": "Fix build", "state": "OPEN", "url": "https://x/5", "author": {"login": "ana"}, "updatedAt": "2026-01-02T00:00:00Z"}
            ]),
            true,
        )
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].number, 5);
        assert_eq!(rows[0].author, "ana");
        assert!(rows[0].is_pr);
        assert!(parse_items(&json!({"message": "bad"}), false).is_err());
        let merged = parse_items(
            &json!([
                {"number": 6, "title": "Merged", "state": "CLOSED", "mergedAt": "2026-01-03T00:00:00Z", "url": "https://x/6", "author": {"login": "bo"}, "updatedAt": "2026-01-03T00:00:00Z"}
            ]),
            true,
        )
        .unwrap();
        assert_eq!(merged[0].state, "MERGED");
    }

    #[test]
    fn detects_github_remotes_including_ssh_aliases() {
        assert!(is_github_remote_url("git@github.com:owner/repo.git"));
        assert!(is_github_remote_url("https://github.com/owner/repo.git"));
        assert!(is_github_remote_url("ssh://git@github.com/owner/repo.git"));
        assert!(is_github_remote_url("git@github-gettalento:GetTalento/repo.git"));
        assert!(is_github_remote_url("git@github-meltstudio:owner/repo.git"));
        assert!(!is_github_remote_url("git@ssh.bitbucket.org:smbs_team/mapui.git"));
        assert!(!is_github_remote_url("https://bitbucket.org/team/repo.git"));
        assert!(!is_github_remote_url("git@gitlab.com:owner/repo.git"));
        assert!(!is_github_remote_url(""));
    }

    #[test]
    fn finds_other_authenticated_accounts() {
        let status = json!({
            "hosts": {
                "github.com": [
                    {"state": "success", "active": true, "login": "active"},
                    {"state": "success", "active": false, "login": "other"},
                    {"state": "success", "active": false, "login": "other"},
                    {"state": "error", "active": false, "login": "broken"}
                ]
            }
        });
        assert_eq!(other_accounts_from_status(&status), vec!["other".to_owned()]);
        assert!(might_be_another_account(
            "GraphQL: Could not resolve to a Repository with the name 'Org/repo'. (repository)"
        ));
        assert!(!might_be_another_account("rate limit exceeded"));
    }

    #[test]
    fn classify_links_splits_open_suggested_and_older_merged() {
        let item = |number: u64, state: &str, day: u32, is_pr: bool| GithubItem {
            number,
            title: format!("item {number}"),
            state: state.to_owned(),
            url: format!("https://x/{number}"),
            author: "ana".into(),
            is_pr,
            updated_at: format!("2026-01-{day:02}T00:00:00Z"),
        };
        let mut items = vec![item(100, "OPEN", 20, true), item(101, "OPEN", 21, false)];
        for index in 0..11u32 {
            items.push(item(50 - index as u64, "MERGED", index + 1, true));
        }
        let links = classify_links(items);
        assert_eq!(links.open_count(), 2);
        assert_eq!(links.suggested.len(), 8);
        assert_eq!(links.merged_closed.len(), 3);
        assert_eq!(links.suggested[0].number, 40, "newest closed item first");
        assert_eq!(links.merged_closed.last().unwrap().number, 50, "older merged items stay in their section");
    }
}
