//! One core connection after another: connect, check compatibility, subscribe
//! and report domain changes; reconnect with backoff when it drops. Runs on its
//! own thread, so the UI never waits on the core.

use crate::client::{Core, EventLines, Mismatch, Stream, check};
use crate::mapping;
use sasori_domain::{ConnectionState, Terminal, TerminalId};
use std::process::Command;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

const NO_CORE_RETRY: Duration = Duration::from_secs(5);
/// How often a stopped core is looked at again, without starting it.
const STOPPED_RETRY: Duration = Duration::from_secs(3);
/// The person may update the core; Sasori never does it for them.
const UPDATE_RETRY: Duration = Duration::from_secs(30);
const MAX_BACKOFF_SECS: u64 = 10;

pub enum SessionEvent {
    State(ConnectionState),
    /// A new connection: terminal views attach through it.
    Connected(Arc<Core>),
    /// Every live terminal, after subscribing or missing events.
    Reset(Vec<Terminal>),
    /// A workspace document changed; an empty name means read every document
    /// again (for example after missed events).
    DocChanged(String),
    Upsert(Terminal),
    Removed(TerminalId),
}

/// What looking for the core found.
pub enum Located {
    /// No herdr-core is installed.
    Missing,
    /// Installed but not running, and it may not be started.
    Stopped,
    /// Run `connect` with this `hc`.
    Ready(Command),
}

/// Finds the core to use. The flag says whether connecting may start it.
pub type Locate = Box<dyn FnMut(bool) -> Result<Located, String> + Send>;

/// The running session. Dropping it stops retrying.
pub struct Session {
    wake: mpsc::Sender<()>,
}

impl Session {
    /// The person asked: try now, starting the core if it is stopped.
    pub fn retry_now(&self) {
        let _ = self.wake.send(());
    }
}

pub fn start(locate: Locate) -> std::io::Result<(Session, async_channel::Receiver<SessionEvent>)> {
    let (events, received) = async_channel::unbounded();
    let (wake, woken) = mpsc::channel();
    std::thread::Builder::new().name("sasori-session".into()).spawn(move || run(locate, events, woken))?;
    Ok((Session { wake }, received))
}

enum End {
    /// Nobody listens any more.
    Closed,
    NoCore,
    Stopped,
    Incompatible(String),
    /// Failed or lost; `connected` if it got as far as subscribing.
    Dropped { reason: String, connected: bool },
}

fn run(mut locate: Locate, events: async_channel::Sender<SessionEvent>, woken: mpsc::Receiver<()>) {
    let send_state = |state| events.send_blocking(SessionEvent::State(state)).is_ok();
    if !send_state(ConnectionState::Connecting) {
        return;
    }
    let mut attempt = 0;
    // Opening Sasori starts the core; later only the person does.
    let mut may_start = true;
    loop {
        let end = connection(&mut locate, may_start, &events);
        let (state, wait) = match end {
            End::Closed => return,
            End::NoCore => (ConnectionState::NoCore, NO_CORE_RETRY),
            End::Stopped => (ConnectionState::Stopped, STOPPED_RETRY),
            End::Incompatible(message) => (ConnectionState::UpdateRequired { message }, UPDATE_RETRY),
            End::Dropped { reason, connected } => {
                if connected {
                    may_start = false;
                }
                attempt = if connected { 1 } else { attempt + 1 };
                let secs = backoff_secs(attempt);
                (ConnectionState::Reconnecting { reason, attempt, retry_secs: secs }, Duration::from_secs(secs))
            }
        };
        tracing::info!("core session: state {state:?} (may_start={may_start})");
        if !send_state(state) {
            return;
        }
        match woken.recv_timeout(wait) {
            Ok(()) => {
                while woken.try_recv().is_ok() {}
                tracing::info!("core session: retry requested by the person");
                may_start = true;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn backoff_secs(attempt: u32) -> u64 {
    (1u64 << attempt.saturating_sub(1).min(8)).min(MAX_BACKOFF_SECS)
}

fn connection(locate: &mut Locate, may_start: bool, events: &async_channel::Sender<SessionEvent>) -> End {
    let failed = |reason: String| End::Dropped { reason, connected: false };
    let command = match locate(may_start) {
        Ok(Located::Ready(command)) => command,
        Ok(Located::Missing) => return End::NoCore,
        Ok(Located::Stopped) => return End::Stopped,
        Err(e) => return failed(e),
    };
    let core = match Core::connect(command) {
        Ok(core) => core,
        Err(e) => return failed(format!("{e:#}")),
    };
    if let Err(mismatch) = check(&core.hello) {
        return End::Incompatible(describe(&mismatch));
    }
    let (channel, stream, snapshot) = match core.subscribe() {
        Ok(subscribed) => subscribed,
        Err(e) => return failed(format!("{e:#}")),
    };
    let mut lines = EventLines::new(&snapshot);
    let core_version = core.hello["version"].as_str().unwrap_or("unknown").to_owned();
    let announced = [
        SessionEvent::Connected(core.clone()),
        SessionEvent::State(ConnectionState::Connected { core_version }),
        SessionEvent::Reset(live(&lines)),
    ];
    for event in announced {
        if events.send_blocking(event).is_err() {
            return End::Closed;
        }
    }
    let lost = || End::Dropped { reason: "Lost the connection to herdr-core.".into(), connected: true };
    loop {
        let Ok(Stream::Data(bytes)) = stream.recv_blocking() else { return lost() };
        let pushed = lines.push(&bytes);
        core.credit(channel, bytes.len());
        let changes = if pushed.resynced {
            vec![SessionEvent::Reset(live(&lines))]
        } else {
            let mut changed = pushed.changed;
            changed.dedup();
            changed.iter().filter_map(|address| change(&lines, address)).collect()
        };
        for event in changes {
            if events.send_blocking(event).is_err() {
                return End::Closed;
            }
        }
        if pushed.docs {
            let names = if pushed.resynced { vec![String::new()] } else { pushed.changed_docs };
            for name in names {
                if events.send_blocking(SessionEvent::DocChanged(name)).is_err() {
                    return End::Closed;
                }
            }
        }
    }
}

fn live(lines: &EventLines) -> Vec<Terminal> {
    lines.live()["terminals"].as_array().into_iter().flatten().filter_map(mapping::terminal).collect()
}

fn change(lines: &EventLines, address: &str) -> Option<SessionEvent> {
    match lines.live_record(address) {
        Some(record) => mapping::terminal(record).map(SessionEvent::Upsert),
        None => Some(SessionEvent::Removed(TerminalId::new(address))),
    }
}

fn describe(mismatch: &Mismatch) -> String {
    match mismatch {
        Mismatch::TooOld { have, need } => format!("herdr-core {have} is too old. Sasori needs {need} or newer: run `hc update`."),
        Mismatch::Newer { generation } => format!("herdr-core speaks protocol generation {generation}. Update Sasori."),
        Mismatch::Missing(methods) => format!("herdr-core lacks {}. Run `hc update`.", methods.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_up_to_ten_seconds() {
        let waits: Vec<_> = (1..=6).map(backoff_secs).collect();
        assert_eq!(waits, [1, 2, 4, 8, 10, 10]);
        assert_eq!(backoff_secs(1000), 10);
    }
}
