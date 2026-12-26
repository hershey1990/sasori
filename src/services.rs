//! Background services the views start. Nothing here runs on the UI thread.

use crate::core_bin;
use sasori_protocol::{Session, SessionEvent};

/// `SASORI_CORE` picks a specific `hc`; otherwise the installed one.
fn locate() -> Result<Option<std::process::Command>, String> {
    let configured = std::env::var("SASORI_CORE").ok().filter(|s| !s.is_empty());
    let Some(bin) = core_bin::find(configured.as_deref())? else { return Ok(None) };
    core_bin::use_core(bin);
    Ok(Some(core_bin::command()))
}

pub fn connect() -> std::io::Result<(Session, async_channel::Receiver<SessionEvent>)> {
    sasori_protocol::start(Box::new(locate))
}
