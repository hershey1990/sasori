//! Sasori's model of what the core runs. No UI and no protocol: the protocol
//! crate translates the core into these types, and views only read them.

mod connection;
mod store;
mod terminal;
mod workspace;

pub use connection::ConnectionState;
pub use store::{Change, TerminalStore};
pub use terminal::{AgentState, AgentStatus, Terminal, TerminalId};
pub use workspace::{PaneNode, Project, Space, SplitAxis, Tab, Workspace, WORKSPACE_DOC, WORKSPACE_VERSION};
