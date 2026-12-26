//! Background services the views start. Nothing here runs on the UI thread.

use crate::core_bin;
use sasori_protocol::{Located, Session, SessionEvent};
use std::process::Stdio;

/// Branch and checkout shape of a local project folder, read off the UI thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitInfo {
    pub branch: Option<String>,
    pub worktree: bool,
}

/// Reads the branch and whether `path` is a linked worktree. None when the
/// folder is not a git checkout (or git fails). Never called on the UI thread.
pub fn git_info(path: &str) -> Option<GitInfo> {
    // `--path-format=absolute` keeps a subdirectory's relative common dir comparable to git-dir.
    let output = crate::spawn::command("git")
        .args(["-C", path, "rev-parse", "--abbrev-ref", "HEAD", "--path-format=absolute", "--git-dir", "--git-common-dir"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    parse_git_info(&String::from_utf8_lossy(&output.stdout))
}

fn parse_git_info(output: &str) -> Option<GitInfo> {
    let mut lines = output.lines();
    let branch = lines.next().map(str::trim).filter(|value| !value.is_empty() && *value != "HEAD").map(str::to_owned);
    let git_dir = lines.next().map(str::trim).unwrap_or_default();
    let common = lines.next().map(str::trim).unwrap_or_default();
    if git_dir.is_empty() || common.is_empty() {
        return None;
    }
    Some(GitInfo { branch, worktree: git_dir != common })
}

/// `SASORI_CORE` picks a specific `hc`; otherwise the installed one.
fn locate(may_start: bool) -> Result<Located, String> {
    let configured = std::env::var("SASORI_CORE").ok().filter(|s| !s.is_empty());
    let Some(bin) = core_bin::find(configured.as_deref())? else { return Ok(Located::Missing) };
    core_bin::use_core(bin);
    if may_start {
        tracing::info!("core session: locate(may_start=true) -> Ready");
    } else if core_bin::is_running() {
        tracing::info!("core session: locate(may_start=false) -> Ready");
    } else {
        tracing::info!("core session: locate(may_start=false) -> Stopped");
        return Ok(Located::Stopped);
    }
    Ok(Located::Ready(core_bin::command()))
}

pub fn connect() -> std::io::Result<(Session, async_channel::Receiver<SessionEvent>)> {
    sasori_protocol::start(Box::new(locate))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_rev_parse_lines_identify_branch_and_worktree() {
        let main = parse_git_info("main\n.git\n.git\n").unwrap();
        assert_eq!(main.branch.as_deref(), Some("main"));
        assert!(!main.worktree);
        let linked = parse_git_info("feature/x\nC:/repo/.git/worktrees/x\nC:/repo/.git\n").unwrap();
        assert_eq!(linked.branch.as_deref(), Some("feature/x"));
        assert!(linked.worktree);
        let detached = parse_git_info("HEAD\n.git\n.git\n").unwrap();
        assert!(detached.branch.is_none());
        assert!(parse_git_info("not a repo").is_none());
    }
}
