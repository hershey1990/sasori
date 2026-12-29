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

fn list(path: &str, kind: &str, is_pr: bool) -> Result<Vec<GithubItem>, String> {
    let mut command = spawn::command("gh");
    command
        .current_dir(path)
        .args([kind, "list", "--limit", "30", "--json", "number,title,state,url,author,updatedAt"])
        .stdin(Stdio::null());
    let output = command.output().map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => "GitHub CLI (gh) isn't installed or isn't on PATH.".to_owned(),
        _ => format!("Couldn't run gh: {error}"),
    })?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if error.is_empty() { format!("gh {kind} list failed") } else { error });
    }
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).map_err(|error| format!("Invalid gh reply: {error}"))?;
    parse_items(&value, is_pr)
}

fn parse_items(value: &serde_json::Value, is_pr: bool) -> Result<Vec<GithubItem>, String> {
    let entries = value.as_array().ok_or_else(|| "Unexpected gh reply.".to_owned())?;
    Ok(entries
        .iter()
        .filter_map(|entry| {
            Some(GithubItem {
                number: entry.get("number")?.as_u64()?,
                title: entry.get("title").and_then(|v| v.as_str()).unwrap_or_default().to_owned(),
                state: entry.get("state").and_then(|v| v.as_str()).unwrap_or_default().to_ascii_uppercase(),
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

/// Lists open/closed issues and PRs for the repository at `path`.
pub fn list_items(path: &str) -> Result<Vec<GithubItem>, String> {
    let mut items = list(path, "pr", true)?;
    let issues = list(path, "issue", false)?;
    items.extend(issues);
    items.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then_with(|| b.number.cmp(&a.number)));
    Ok(items)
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
    }
}
