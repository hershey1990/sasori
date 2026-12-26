//! Sasori's model of what the core runs. No UI and no protocol: the protocol
//! crate translates the core into these types, and views only read them.

mod connection;
mod store;
mod terminal;

pub use connection::ConnectionState;
pub use store::{Change, TerminalStore};
pub use terminal::{AgentState, AgentStatus, Terminal, TerminalId};
