use std::fmt;

/// A terminal's address: `t7` here, `machine/t7` on another machine.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TerminalId(String);

impl TerminalId {
    pub fn new(address: impl Into<String>) -> Self {
        Self(address.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// None for this computer.
    pub fn machine(&self) -> Option<&str> {
        self.0.split_once('/').map(|(machine, _)| machine)
    }
}

impl fmt::Display for TerminalId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// What a program says it is doing (OSC 7501). Words Sasori doesn't know are
/// kept, so a newer core or agent never disappears from the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentState {
    Idle,
    Working,
    Blocked,
    Done,
    Failed,
    Other(String),
}

impl AgentState {
    pub fn from_word(word: &str) -> Self {
        match word {
            "idle" => Self::Idle,
            "working" => Self::Working,
            "blocked" => Self::Blocked,
            "done" => Self::Done,
            "error" => Self::Failed,
            other => Self::Other(other.to_owned()),
        }
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Idle => "Idle",
            Self::Working => "Working",
            Self::Blocked => "Blocked",
            Self::Done => "Done",
            Self::Failed => "Error",
            Self::Other(word) => word,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentStatus {
    pub state: AgentState,
    pub app: Option<String>,
    pub message: Option<String>,
}

/// One live terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Terminal {
    pub id: TerminalId,
    pub name: Option<String>,
    pub title: String,
    /// The foreground program, or the one the terminal started with.
    pub program: String,
    pub cwd: String,
    pub status: Option<AgentStatus>,
    /// The terminal that started this one, for sub-agent grouping.
    pub parent: Option<TerminalId>,
    /// When the current status (or creation, if never reported) started, in
    /// Unix milliseconds. Used for the sidebar's relative activity text.
    pub activity_ms: Option<u64>,
}

impl Terminal {
    /// The name the person gave it, else the program's title, else the program.
    pub fn label(&self) -> &str {
        // cmd titles itself with its own full path, which says less than "cmd".
        let title = Some(self.title.as_str()).filter(|t| !is_program_path(t));
        self.name
            .as_deref()
            .into_iter()
            .chain(title)
            .chain([self.program.as_str()])
            .map(str::trim)
            .find(|s| !s.is_empty())
            .unwrap_or_else(|| self.id.as_str())
    }

    /// The last folder of `cwd`, for either path style: the terminal may run
    /// on a Unix machine while Sasori runs on Windows.
    pub fn folder(&self) -> &str {
        let trimmed = self.cwd.trim_end_matches(['/', '\\']);
        trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed)
    }
}

fn is_program_path(title: &str) -> bool {
    let title = title.trim();
    title.contains(['/', '\\']) && title.to_ascii_lowercase().ends_with(".exe")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terminal() -> Terminal {
        Terminal { id: TerminalId::new("t1"), name: None, title: String::new(), program: "pwsh".into(), cwd: String::new(), status: None, parent: None, activity_ms: None }
    }

    #[test]
    fn label_prefers_name_then_title_then_program() {
        let mut t = terminal();
        assert_eq!(t.label(), "pwsh");
        t.title = "  ".into();
        assert_eq!(t.label(), "pwsh");
        t.title = "vim".into();
        assert_eq!(t.label(), "vim");
        t.title = r"C:\Windows\system32\cmd.EXE".into();
        assert_eq!(t.label(), "pwsh");
        t.name = Some("api".into());
        assert_eq!(t.label(), "api");
    }

    #[test]
    fn folder_reads_windows_and_unix_paths() {
        let mut t = terminal();
        for (cwd, folder) in [(r"C:\src\sasori", "sasori"), ("/home/a/app/", "app"), ("", "")] {
            t.cwd = cwd.into();
            assert_eq!(t.folder(), folder, "{cwd}");
        }
    }

    #[test]
    fn remote_addresses_name_their_machine() {
        assert_eq!(TerminalId::new("t1").machine(), None);
        assert_eq!(TerminalId::new("vps/t1").machine(), Some("vps"));
    }
}
