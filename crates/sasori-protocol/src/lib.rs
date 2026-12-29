//! The only code that knows herdr-core's protocol: the `hc connect` transport,
//! the types generated from its schema, the compatibility gate and the session
//! that turns core events into Sasori's domain.

mod client;
mod guard;
mod mapping;
mod schema;
mod session;

pub use client::*;
pub use guard::{assert_off_ui_thread, mark_ui_thread};
pub use session::{Locate, Located, Session, SessionEvent, start};
