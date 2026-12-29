//! Background services the views start. Nothing here runs on the UI thread.

use crate::core_bin;
use sasori_protocol::{Located, Session, SessionEvent};
use std::path::Path;
use std::process::Stdio;

/// Branch and checkout shape of a local project folder, read off the UI thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitInfo {
    pub branch: Option<String>,
    pub worktree: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaviconKind {
    Ico,
    Png,
    Svg,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Favicon {
    pub kind: FaviconKind,
    pub bytes: Vec<u8>,
}

/// Finds a project's favicon on disk in the usual project layouts. Runs off the
/// UI thread; unsupported or oversized files are ignored and the UI falls back
/// to the project's initial.
pub fn project_favicon(path: &str) -> Option<Favicon> {
    const MAX_BYTES: u64 = 256 * 1024;
    const CANDIDATES: &[(&str, FaviconKind)] = &[
        ("favicon.ico", FaviconKind::Ico),
        ("favicon.png", FaviconKind::Png),
        ("favicon.svg", FaviconKind::Svg),
        ("public/favicon.ico", FaviconKind::Ico),
        ("public/favicon.png", FaviconKind::Png),
        ("public/favicon.svg", FaviconKind::Svg),
        ("static/favicon.ico", FaviconKind::Ico),
        ("static/favicon.png", FaviconKind::Png),
        ("static/favicon.svg", FaviconKind::Svg),
        ("app/favicon.ico", FaviconKind::Ico),
        ("app/favicon.png", FaviconKind::Png),
        ("src/app/favicon.ico", FaviconKind::Ico),
        ("src/app/favicon.png", FaviconKind::Png),
        ("assets/favicon.ico", FaviconKind::Ico),
        ("assets/favicon.png", FaviconKind::Png),
    ];
    let root = Path::new(path);
    for &(relative, kind) in CANDIDATES {
        let file = root.join(relative);
        let Ok(meta) = std::fs::metadata(&file) else { continue };
        if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_BYTES {
            continue;
        }
        if let Ok(bytes) = std::fs::read(&file) {
            return Some(Favicon { kind, bytes });
        }
    }
    None
}

/// Reads the branch and whether `path` is a linked worktree. None when the
/// folder is not a git checkout (or git fails). Never called on the UI thread.
pub fn git_info(path: &str) -> Option<GitInfo> {
    // `--path-format=absolute` keeps a subdirectory's relative common dir comparable to git-dir.
    let output = crate::spawn::command("git")
        .args(["--no-optional-locks", "-C", path, "rev-parse", "--abbrev-ref", "HEAD", "--path-format=absolute", "--git-dir", "--git-common-dir"])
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

/// Local branches of a project checkout, read off the UI thread.
pub fn git_branches(path: &str) -> Vec<String> {
    let output = crate::spawn::command("git")
        .args(["--no-optional-locks", "-C", path, "for-each-ref", "--sort=refname", "--format=%(refname:short)", "refs/heads"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok();
    let Some(output) = output.filter(|output| output.status.success()) else {
        return Vec::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|branch| !branch.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Whether `path` has uncommitted changes (including untracked files).
pub fn git_is_dirty(path: &str) -> Result<bool, String> {
    let output = crate::spawn::command("git")
        .args(["--no-optional-locks", "-C", path, "status", "--porcelain"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(!output.stdout.is_empty())
    } else {
        Err("Couldn't read the working tree status.".to_owned())
    }
}

/// Switches a local project checkout to another branch off the UI thread.
/// Only fast-forward-capable/normal `git switch`; conflicts and dirty-tree
/// refusals surface as errors instead of forcing or resetting anything.
pub fn git_switch_branch(path: &str, branch: &str) -> Result<(), String> {
    let output = crate::spawn::command("git")
        .args(["-C", path, "switch", branch])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        let error = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        Err(if error.is_empty() { "git switch failed".to_owned() } else { error })
    }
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
    fn project_favicon_finds_common_locations_and_skips_oversized_files() {
        let dir = std::env::temp_dir().join(format!("sasori-favicon-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("public")).unwrap();
        std::fs::write(dir.join("public/favicon.svg"), "<svg></svg>").unwrap();
        let icon = project_favicon(dir.to_str().unwrap()).expect("public favicon");
        assert_eq!(icon.kind, FaviconKind::Svg);
        assert_eq!(icon.bytes, b"<svg></svg>");
        std::fs::write(dir.join("favicon.ico"), vec![0u8; 300 * 1024]).unwrap();
        let icon = project_favicon(dir.to_str().unwrap()).expect("fallback past oversized ico");
        assert_eq!(icon.kind, FaviconKind::Svg);
        let _ = std::fs::remove_dir_all(&dir);
    }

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
