//! Detects locally installed agent CLIs so the project context menu can start
//! a session for each available agent. Detection only inspects PATH and common
//! install folders; starting the session happens through herdr-core.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentInfo {
    pub id: String,
    pub label: String,
    pub command: PathBuf,
}

struct AgentSpec {
    id: &'static str,
    label: &'static str,
    names: &'static [&'static str],
}

const SPECS: &[AgentSpec] = &[
    AgentSpec {
        id: "claude",
        label: "Claude",
        names: &["claude.exe", "claude.cmd", "claude.bat", "claude"],
    },
    AgentSpec {
        id: "codex",
        label: "Codex",
        names: &["codex.exe", "codex.cmd", "codex.bat", "codex"],
    },
    AgentSpec {
        id: "opencode",
        label: "OpenCode",
        names: &["opencode.exe", "opencode.cmd", "opencode.bat", "opencode"],
    },
    AgentSpec {
        id: "copilot",
        label: "Copilot",
        names: &["copilot.exe", "copilot.cmd", "copilot.bat", "copilot"],
    },
    AgentSpec {
        id: "pi",
        label: "Pi",
        names: &["pi.exe", "pi.cmd", "pi.bat", "pi", "omp.exe", "omp.cmd", "omp.bat", "omp"],
    },
    AgentSpec {
        id: "antigravity",
        label: "Antigravity",
        names: &["agy.exe", "agy.cmd", "agy.bat", "agy"],
    },
];

/// Resolves a detected agent's command path by id.
pub fn resolve(id: &str) -> Option<PathBuf> {
    detect().into_iter().find(|agent| agent.id == id).map(|agent| agent.command)
}

/// Reads PATH and common install folders once. Runs off the UI thread.
pub fn detect() -> Vec<AgentInfo> {
    let path_var = std::env::var_os("PATH");
    detect_from(path_var.as_deref(), &known_dirs())
}

fn detect_from(path_var: Option<&std::ffi::OsStr>, extra_dirs: &[PathBuf]) -> Vec<AgentInfo> {
    let mut dirs: Vec<PathBuf> = path_var
        .map(|value| std::env::split_paths(value).filter(|dir| !dir.as_os_str().is_empty()).collect())
        .unwrap_or_default();
    for dir in extra_dirs {
        if !dir.as_os_str().is_empty() && !dirs.iter().any(|existing| existing == dir) {
            dirs.push(dir.clone());
        }
    }
    let mut found = Vec::new();
    for spec in SPECS {
        let mut command = None;
        'names: for name in spec.names {
            for dir in &dirs {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    command = Some(candidate);
                    break 'names;
                }
            }
        }
        if let Some(command) = command {
            found.push(AgentInfo { id: spec.id.to_owned(), label: spec.label.to_owned(), command });
        }
    }
    found
}

fn known_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
    if let Some(home) = var("USERPROFILE").or_else(|| var("HOME")) {
        dirs.push(home.join(".local").join("bin"));
        dirs.push(home.join(".opencode").join("bin"));
        dirs.push(home.join(".bun").join("bin"));
    }
    if cfg!(windows) {
        if let Some(appdata) = var("APPDATA") {
            dirs.push(appdata.join("npm"));
        }
        if let Some(local) = var("LOCALAPPDATA") {
            dirs.push(local.join("omp"));
            dirs.push(local.join("agy").join("bin"));
        }
    }
    dirs
}

/// The argv passed to `terminal.run` to start the agent interactively.
pub fn command_argv(agent: &AgentInfo) -> Vec<String> {
    let path = agent.command.to_string_lossy().into_owned();
    if cfg!(windows) && is_script(&agent.command) {
        vec!["cmd.exe".to_owned(), "/D".to_owned(), "/S".to_owned(), "/C".to_owned(), format!("\"{path}\"")]
    } else {
        vec![path]
    }
}

fn is_script(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = crate::test_tmp().join(format!("sasori-agents-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn detects_agents_in_recommended_order_from_path() {
        let dir = temp_dir("detect");
        let claude = dir.join(if cfg!(windows) { "claude.cmd" } else { "claude" });
        let omp = dir.join(if cfg!(windows) { "omp.exe" } else { "omp" });
        std::fs::write(&claude, "fake").unwrap();
        std::fs::write(&omp, "fake").unwrap();
        let path = std::env::join_paths([&dir]).unwrap();
        let found = detect_from(Some(&path), &[]);
        let ids: Vec<&str> = found.iter().map(|agent| agent.id.as_str()).collect();
        assert_eq!(ids, vec!["claude", "pi"]);
        let copilot = dir.join(if cfg!(windows) { "copilot.cmd" } else { "copilot" });
        std::fs::write(&copilot, "fake").unwrap();
        let found = detect_from(Some(&path), &[]);
        let ids: Vec<&str> = found.iter().map(|agent| agent.id.as_str()).collect();
        assert_eq!(ids, vec!["claude", "copilot", "pi"]);
        assert_eq!(found.iter().find(|agent| agent.id == "claude").unwrap().command, claude);
        assert_eq!(found.iter().find(|agent| agent.id == "copilot").unwrap().command, copilot);
        assert_eq!(found.iter().find(|agent| agent.id == "pi").unwrap().command, omp);
        let agy = dir.join(if cfg!(windows) { "agy.cmd" } else { "agy" });
        std::fs::write(&agy, "fake").unwrap();
        let found = detect_from(Some(&path), &[]);
        let ids: Vec<&str> = found.iter().map(|agent| agent.id.as_str()).collect();
        assert_eq!(ids, vec!["claude", "copilot", "pi", "antigravity"]);
        assert_eq!(found.iter().find(|agent| agent.id == "antigravity").unwrap().label, "Antigravity");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn command_argv_runs_windows_scripts_through_cmd_and_executables_directly() {
        let script = AgentInfo { id: "claude".into(), label: "Claude".into(), command: PathBuf::from(r"C:\tools\claude.cmd") };
        let exe = AgentInfo { id: "opencode".into(), label: "OpenCode".into(), command: PathBuf::from(r"C:\tools\opencode.exe") };
        let script_argv = command_argv(&script);
        if cfg!(windows) {
            assert_eq!(&script_argv[..4], ["cmd.exe", "/D", "/S", "/C"]);
            assert!(script_argv[4].contains("claude.cmd"));
        } else {
            assert_eq!(script_argv, vec![script.command.to_string_lossy().into_owned()]);
        }
        assert_eq!(command_argv(&exe), vec![exe.command.to_string_lossy().into_owned()]);
    }
}
