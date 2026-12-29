//! Sasori's model of what the core runs. No UI and no protocol: the protocol
//! crate translates the core into these types, and views only read them.

mod connection;
mod store;
mod terminal;
mod workspace;

pub use connection::ConnectionState;
pub use store::{Change, TerminalStore};
pub use terminal::{AgentState, AgentStatus, Terminal, TerminalId};
pub use workspace::{
    DEFAULT_CHANGES_WIDTH, DEFAULT_EDITOR_WIDTH, DEFAULT_FILES_WIDTH, DEFAULT_SEARCH_WIDTH, DEFAULT_SIDEBAR_WIDTH, Folder, PaneNode, Project,
    Space, SplitAxis, Tab, Workspace, WORKSPACE_DOC, WORKSPACE_VERSION,
};
