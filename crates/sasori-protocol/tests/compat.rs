//! Against a real herdr-core: handshake, terminal attach and streams, events,
//! reconnection, a restarted core and recovery from missed events.
//!
//! Each test runs its own private core (session, state and config under the
//! temp folder) and stops only that one. Run with `just compat [hc]`; the `hc`
//! comes from `SASORI_CORE`, else PATH.

use sasori_domain::{ConnectionState, Terminal};
use sasori_protocol::{Core, EventLines, Located, Session, SessionEvent, Stream, check, start};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

const PATIENCE: Duration = Duration::from_secs(30);

#[derive(Clone)]
struct PrivateCore {
    session: String,
    root: PathBuf,
}

impl PrivateCore {
    fn new(name: &str) -> Self {
        let session = format!("sasori-compat-{name}-{}", std::process::id());
        let root = std::env::temp_dir().join(&session);
        std::fs::create_dir_all(&root).unwrap();
        Self { session, root }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(std::env::var_os("SASORI_CORE").unwrap_or_else(|| "hc".into()));
        command
            .env("HC_SESSION", &self.session)
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env_remove("HC_SOCKET")
            .env_remove("HC_TERMINAL_ID");
        command
    }

    fn server(&self, verb: &str) -> bool {
        self.command()
            .args(["server", verb])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    fn connect(&self) -> Arc<Core> {
        Core::connect(self.command()).expect("connect to the private core")
    }

    fn session(&self) -> (Session, async_channel::Receiver<SessionEvent>) {
        let core = self.clone();
        start(Box::new(move |may_start| {
            Ok(if may_start || core.server("status") { Located::Ready(core.command()) } else { Located::Stopped })
        }))
        .unwrap()
    }
}

/// Stops the private core and removes its folder when a test ends.
struct Cleanup(PrivateCore);

impl Drop for Cleanup {
    fn drop(&mut self) {
        self.0.server("stop");
        let _ = std::fs::remove_dir_all(&self.0.root);
    }
}

/// Prints `marker`, then stays running.
fn program(marker: &str) -> Vec<String> {
    let argv: &[&str] = if cfg!(windows) { &["cmd", "/d", "/c"] } else { &["sh", "-c"] };
    let line = if cfg!(windows) {
        format!("echo {marker}&& ping -n 120 127.0.0.1 >nul")
    } else {
        format!("echo {marker}; sleep 120")
    };
    argv.iter().map(|s| s.to_string()).chain([line]).collect()
}

fn run(core: &Core, marker: &str) -> String {
    core.run(program(marker), None, json!({}), None, Some((80, 24)), Value::Null).expect("terminal.run")
}

fn wait_for<T>(events: &async_channel::Receiver<SessionEvent>, what: &str, mut pick: impl FnMut(SessionEvent) -> Option<T>) -> T {
    let deadline = Instant::now() + PATIENCE;
    while Instant::now() < deadline {
        match events.try_recv() {
            Ok(event) => {
                if let Some(found) = pick(event) {
                    return found;
                }
            }
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    panic!("timed out waiting for {what}");
}

fn connected_core(events: &async_channel::Receiver<SessionEvent>) -> (Arc<Core>, Vec<Terminal>) {
    let core = wait_for(events, "a connection", |e| match e {
        SessionEvent::Connected(core) => Some(core),
        _ => None,
    });
    let terminals = wait_for(events, "the snapshot", |e| match e {
        SessionEvent::Reset(terminals) => Some(terminals),
        _ => None,
    });
    (core, terminals)
}

fn read_until(core: &Core, channel: u32, stream: &async_channel::Receiver<Stream>, marker: &str) {
    let deadline = Instant::now() + PATIENCE;
    let mut seen = Vec::new();
    while !String::from_utf8_lossy(&seen).contains(marker) {
        assert!(Instant::now() < deadline, "no {marker:?} in {:?}", String::from_utf8_lossy(&seen));
        match stream.try_recv() {
            Ok(Stream::Data(bytes)) => {
                core.credit(channel, bytes.len());
                seen.extend(bytes);
            }
            Ok(Stream::Closed(why)) => panic!("stream closed: {why}"),
            Ok(Stream::Lost) => panic!("lost the core"),
            Ok(Stream::SizeControl { .. }) | Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

#[test]
#[ignore = "needs herdr-core: just compat"]
fn handshake_run_attach_and_events() {
    let private = PrivateCore::new("attach");
    let _cleanup = Cleanup(private.clone());
    let (_session, events) = private.session();
    let (core, terminals) = connected_core(&events);
    assert_eq!(check(&core.hello), Ok(()), "hello: {}", core.hello);
    assert!(terminals.is_empty());

    let id = run(&core, "SASORI-COMPAT");
    let terminal = wait_for(&events, "the new terminal", |e| match e {
        SessionEvent::Upsert(t) if t.id.as_str() == id => Some(t),
        _ => None,
    });
    assert!(!terminal.program.is_empty());

    let attached = core.attach(&id, 80, 24, json!({}), false).expect("terminal.attach");
    read_until(&core, attached.channel, &attached.stream, "SASORI-COMPAT");
    core.resize(attached.channel, 100, 30);
    core.detach(attached.channel);

    core.call("terminal.kill", json!({"terminal": id})).expect("terminal.kill");
    wait_for(&events, "its removal", |e| match e {
        SessionEvent::Removed(gone) if gone.as_str() == id => Some(()),
        _ => None,
    });
}

#[test]
#[ignore = "needs herdr-core: just compat"]
fn a_stopped_core_waits_for_the_person_and_a_restarted_one_keeps_terminals() {
    let private = PrivateCore::new("restart");
    let _cleanup = Cleanup(private.clone());
    let (session, events) = private.session();
    let (core, _) = connected_core(&events);

    let id = run(&core, "SASORI-KEPT");
    assert!(private.server("restart"), "hc server restart");
    let (core, terminals) = connected_core(&events);
    assert!(terminals.iter().any(|t| t.id.as_str() == id), "restart lost {id}: {terminals:?}");
    let attached = core.attach(&id, 80, 24, json!({}), false).unwrap();
    read_until(&core, attached.channel, &attached.stream, "SASORI-KEPT");

    assert!(private.server("stop"));
    wait_for(&events, "the stopped state", |e| match e {
        SessionEvent::State(ConnectionState::Stopped) => Some(()),
        _ => None,
    });
    std::thread::sleep(Duration::from_secs(4));
    assert!(!private.server("status"), "Sasori must not start a stopped core on its own");

    session.retry_now();
    let (core, _) = connected_core(&events);
    assert_eq!(check(&core.hello), Ok(()));
}

#[test]
#[ignore = "needs herdr-core: just compat"]
fn workspace_documents_round_trip_with_conflict_checks_and_events() {
    let private = PrivateCore::new("docs");
    let _cleanup = Cleanup(private.clone());
    let (_session, events) = private.session();
    let (core, _) = connected_core(&events);

    let (initial, zero) = core.doc_get("sasori-test").expect("doc.get missing");
    assert!(initial.is_null());
    assert_eq!(zero, 0);
    let value = json!({"version": 1, "projects": [], "spaces": []});
    let version = core.doc_set("sasori-test", value.clone(), 0).expect("doc.set");
    assert_eq!(version, 1);
    wait_for(&events, "the document event", |e| match e {
        SessionEvent::DocChanged(name) if name == "sasori-test" => Some(()),
        _ => None,
    });
    let (read, read_version) = core.doc_get("sasori-test").expect("doc.get after set");
    assert_eq!((read, read_version), (value, 1));
    let stale = core.doc_set("sasori-test", json!({"stale": true}), 0).expect_err("stale version must conflict");
    assert_eq!(sasori_protocol::error_kind(&stale), Some("conflict"));
    let version = core.doc_set("sasori-test", json!({"version": 2}), 1).expect("doc.set v2");
    assert_eq!(version, 2);
}

#[test]
#[ignore = "needs herdr-core: just compat"]
fn missed_events_are_replaced_by_a_fresh_snapshot() {
    let private = PrivateCore::new("missed");
    let _cleanup = Cleanup(private.clone());
    let core = private.connect();
    let (channel, stream, snapshot) = core.subscribe().expect("events.subscribe");
    let mut lines = EventLines::new(&snapshot);
    let id = run(&core, "SASORI-MISSED");

    // More events than the granted credit (1.25 MiB) plus what the core keeps for
    // a reader that stopped (4 MiB), without reading any.
    let filler = "x".repeat(8 * 1024);
    for round in 0..1000 {
        core.call("terminal.label", json!({"terminal": id, "labels": {"sasori.filler": format!("{round}-{filler}")}}))
            .expect("terminal.label");
    }
    let last = format!("999-{filler}");

    let deadline = Instant::now() + PATIENCE;
    let mut resynced = false;
    while lines.live_record(&id).is_none_or(|t| t["labels"]["sasori.filler"] != last.as_str()) {
        assert!(Instant::now() < deadline, "never caught up (resynced: {resynced})");
        match stream.try_recv() {
            Ok(Stream::Data(bytes)) => {
                resynced |= lines.push(&bytes).resynced;
                core.credit(channel, bytes.len());
            }
            Ok(_) => panic!("the event stream ended"),
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    assert!(resynced, "the core sent the whole backlog: no `missed` to recover from");
}
