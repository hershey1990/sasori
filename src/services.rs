//! Background services the views start. Nothing here runs on the UI thread.

use crate::core_bin;
use sasori_protocol::{Located, Session, SessionEvent};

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
