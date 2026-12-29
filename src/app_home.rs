//! Sasori's home folder, and the guard that keeps development builds away
//! from the person's real core.

use std::path::PathBuf;

/// `SASORI_HOME`, else `%APPDATA%\Sasori` (`$XDG_CONFIG_HOME/sasori` elsewhere).
pub fn dir() -> PathBuf {
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    env("SASORI_HOME").unwrap_or_else(|| {
        let base = if cfg!(windows) {
            env("APPDATA")
        } else {
            env("XDG_CONFIG_HOME").or_else(|| std::env::home_dir().map(|h| h.join(".config")))
        };
        base.unwrap_or_else(std::env::temp_dir).join(if cfg!(windows) { "Sasori" } else { "sasori" })
    })
}

/// Variables a debug build needs so it never reaches the real core or home.
const ISOLATION: &[&str] = &["SASORI_HOME", "HC_SESSION", "XDG_STATE_HOME", "XDG_CONFIG_HOME"];

/// What is missing for an isolated run.
pub fn isolation_problems(env: impl Fn(&str) -> Option<String>) -> Vec<&'static str> {
    ISOLATION
        .iter()
        .copied()
        .filter(|name| {
            let value = env(name).unwrap_or_default();
            let value = value.trim();
            value.is_empty() || (*name == "HC_SESSION" && value == "default")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_session_is_not_isolated() {
        let env = |session: &'static str| {
            move |name: &str| Some(if name == "HC_SESSION" { session.to_owned() } else { "x".to_owned() })
        };
        assert_eq!(isolation_problems(env("default")), ["HC_SESSION"]);
        assert!(isolation_problems(env("sasori-dev")).is_empty());
        assert_eq!(isolation_problems(|_| None), ISOLATION);
    }
}
