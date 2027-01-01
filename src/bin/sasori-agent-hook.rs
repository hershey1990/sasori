//! Small helper invoked by agent hooks and plugins to report status to
//! herdr-core through OSC 7501 on the controlling terminal.
//!
//! It is intentionally silent and always exits successfully: a hook must never
//! break or slow down the agent it is observing.

use base64::Engine as _;
use serde_json::Value;
use std::io::{Read as _, Write as _};

const MANAGED_MARKER: &str = "--managed-by-sasori";

#[derive(Debug, Default)]
struct Args {
    agent: String,
    state: Option<String>,
    event: Option<String>,
    kind: Option<String>,
    msg: Option<String>,
    title: Option<String>,
    read_stdin: bool,
    statusline: bool,
    stdout: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Report {
    agent: String,
    state: String,
    kind: Option<String>,
    msg: Option<String>,
    title: Option<String>,
}

impl Report {
    fn osc(&self) -> String {
        let mut fields = vec![format!("state={}", self.state)];
        if self.state != "clear" {
            fields.push(format!("app={}", self.agent));
            if let Some(kind) = self.kind.as_deref().filter(|kind| !kind.is_empty()) {
                fields.push(format!("kind={kind}"));
            }
            if let Some(title) = self.title.as_deref().filter(|title| !title.trim().is_empty()) {
                fields.push(format!("title={}", base64(title)));
            }
            if let Some(msg) = self.msg.as_deref().filter(|msg| !msg.trim().is_empty()) {
                fields.push(format!("msg={}", base64(msg)));
            }
        }
        format!("\x1b]7501;{}\x1b\\", fields.join(":"))
    }
}

fn base64(text: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(clean_text(text, 300).as_bytes())
}

fn clean_text(text: &str, max_chars: usize) -> String {
    text.chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Args {
    let mut parsed = Args::default();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        let mut value = |name: &str| -> Option<String> {
            let next = iter.next();
            if next.is_none() {
                eprintln!("sasori-agent-hook: {name} needs a value");
            }
            next
        };
        match arg.as_str() {
            "--agent" => parsed.agent = value("--agent").unwrap_or_default(),
            "--state" => parsed.state = value("--state"),
            "--event" => parsed.event = value("--event"),
            "--kind" => parsed.kind = value("--kind"),
            "--msg" => parsed.msg = value("--msg"),
            "--title" => parsed.title = value("--title"),
            "--read-stdin" => parsed.read_stdin = true,
            "--statusline" => parsed.statusline = true,
            "--stdout" => parsed.stdout = true,
            MANAGED_MARKER => {}
            _ => {}
        }
    }
    parsed
}

fn normalized_event(event: &str) -> String {
    event.chars().filter(|ch| ch.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase()
}

fn payload_text<'a>(payload: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(value) = payload.get(*key).and_then(Value::as_str)
            && !value.trim().is_empty()
        {
            return Some(value);
        }
    }
    None
}

fn blocked_kind(payload: &Value, explicit: Option<&str>) -> Option<String> {
    if let Some(kind) = explicit.filter(|kind| !kind.trim().is_empty()) {
        return Some(clean_text(kind, 32).to_ascii_lowercase());
    }
    let hint = payload_text(payload, &["notification_type", "notificationType", "type", "message", "msg"])
        .unwrap_or_default()
        .to_ascii_lowercase();
    if hint.contains("permission") || hint.contains("approve") {
        Some("permission".to_owned())
    } else if hint.contains("auth") || hint.contains("login") {
        Some("auth".to_owned())
    } else {
        Some("question".to_owned())
    }
}

fn antigravity_stop_state(payload: &Value) -> String {
    let error = payload.get("error").and_then(Value::as_str).unwrap_or("");
    let reason = payload.get("terminationReason").and_then(Value::as_str).unwrap_or("");
    if !error.trim().is_empty() || reason.eq_ignore_ascii_case("ERROR") {
        "error".to_owned()
    } else if reason.eq_ignore_ascii_case("USER_CANCELED") {
        "idle".to_owned()
    } else if payload.get("fullyIdle").and_then(Value::as_bool) == Some(false) {
        "working".to_owned()
    } else {
        "done".to_owned()
    }
}

fn resolve_statusline_report(args: &Args, payload: &Value) -> Option<Report> {
    let agent = clean_agent(&args.agent)?;
    let pending = payload.get("tool_confirmation_pending").and_then(Value::as_bool).unwrap_or(false);
    let agent_state = payload.get("agent_state").and_then(Value::as_str).unwrap_or("");
    let title = payload_text(payload, &["conversation_title", "conversationTitle", "title"]).map(str::to_owned);
    let (state, kind, msg) = if pending {
        (
            "blocked".to_owned(),
            Some("permission".to_owned()),
            Some("Waiting for tool approval".to_owned()),
        )
    } else if agent_state.eq_ignore_ascii_case("authenticating") {
        ("blocked".to_owned(), Some("auth".to_owned()), Some("Sign in to Antigravity".to_owned()))
    } else if agent_state.eq_ignore_ascii_case("error") {
        ("error".to_owned(), None, None)
    } else {
        return None;
    };
    Some(Report { agent, state, kind, msg, title })
}

fn resolve_report(args: &Args, payload: &Value) -> Option<Report> {
    let event = args.event.as_deref().map(normalized_event);
    let state = if let Some(state) = args.state.as_deref().map(str::trim).filter(|state| !state.is_empty()) {
        state.to_ascii_lowercase()
    } else {
        match event.as_deref()? {
            "sessionstart" | "start" => "idle".to_owned(),
            "userpromptsubmit" | "userpromptsubmitted" | "promptsubmitted" => "working".to_owned(),
            "preinvocation" | "postinvocation" => "working".to_owned(),
            "pretooluse" | "posttooluse" | "posttoolusefailure" | "pretool" | "posttool" | "tooluse" => "working".to_owned(),
            "notification" | "permissionrequest" | "permissionasked" | "questionasked" => "blocked".to_owned(),
            "stop" | "agentstop" | "done" => {
                if args.agent.eq_ignore_ascii_case("antigravity") && event.as_deref() == Some("stop") {
                    antigravity_stop_state(payload)
                } else {
                    "done".to_owned()
                }
            }
            "interrupt" | "interrupted" => "idle".to_owned(),
            "erroroccurred" | "error" | "sessionerror" => "error".to_owned(),
            "sessionend" | "end" | "clear" => "clear".to_owned(),
            _ => return None,
        }
    };
    if state.is_empty() {
        return None;
    }
    let kind = if state == "blocked" {
        if args.kind.as_deref().is_some_and(|kind| !kind.trim().is_empty()) {
            blocked_kind(payload, args.kind.as_deref())
        } else if matches!(event.as_deref(), Some("permissionrequest" | "permissionasked")) {
            Some("permission".to_owned())
        } else {
            blocked_kind(payload, None)
        }
    } else {
        None
    };
    let msg = args.msg.clone().or_else(|| {
        payload_text(payload, &["message", "msg", "reason", "error", "notification_type", "notificationType"])
            .map(str::to_owned)
    });
    let title = args
        .title
        .clone()
        .or_else(|| payload_text(payload, &["title", "session_title", "sessionTitle"]).map(str::to_owned));
    Some(Report { agent: clean_agent(&args.agent)?, state, kind, msg, title })
}

fn clean_agent(agent: &str) -> Option<String> {
    let agent = agent.trim().to_ascii_lowercase();
    if agent.is_empty() || !agent.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_') {
        None
    } else {
        Some(agent)
    }
}

fn should_emit() -> bool {
    std::env::var_os("HC_TERMINAL_ID").is_some_and(|value| !value.is_empty())
}

fn write_terminal(bytes: &[u8]) -> bool {
    #[cfg(windows)]
    {
        use std::ffi::c_void;

        type Handle = *mut c_void;
        const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;
        const GENERIC_READ_WRITE: u32 = 0xC000_0000;
        const FILE_SHARE_READ_WRITE: u32 = 0x0000_0003;
        const OPEN_EXISTING: u32 = 3;

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn CreateFileW(
                lp_file_name: *const u16,
                desired_access: u32,
                share_mode: u32,
                security_attributes: *mut c_void,
                creation_disposition: u32,
                flags_and_attributes: u32,
                template_file: Handle,
            ) -> Handle;
            fn WriteFile(handle: Handle, buffer: *const u8, bytes_to_write: u32, written: *mut u32, overlapped: *mut c_void) -> i32;
            fn CloseHandle(handle: Handle) -> i32;
        }

        let name: Vec<u16> = "CONOUT$\0".encode_utf16().collect();
        let handle = unsafe {
            CreateFileW(name.as_ptr(), GENERIC_READ_WRITE, FILE_SHARE_READ_WRITE, std::ptr::null_mut(), OPEN_EXISTING, 0, std::ptr::null_mut())
        };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut offset = 0usize;
        let mut ok = true;
        while offset < bytes.len() {
            let mut written = 0u32;
            let chunk = &bytes[offset..];
            let result = unsafe { WriteFile(handle, chunk.as_ptr(), chunk.len() as u32, &mut written, std::ptr::null_mut()) };
            if result == 0 || written == 0 {
                ok = false;
                break;
            }
            offset += written as usize;
        }
        unsafe {
            CloseHandle(handle);
        }
        ok
    }
    #[cfg(unix)]
    {
        use std::os::fd::FromRawFd as _;

        let fd = unsafe { libc::open(c"/dev/tty".as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC) };
        if fd < 0 {
            return false;
        }
        let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
        file.write_all(bytes).is_ok() && file.flush().is_ok()
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = bytes;
        false
    }
}

fn main() {
    let args = parse_args(std::env::args().skip(1));
    let mut stdin_text = String::new();
    if args.read_stdin {
        let _ = std::io::stdin().read_to_string(&mut stdin_text);
    }
    let payload: Value = serde_json::from_str(&stdin_text).unwrap_or(Value::Null);
    let report = if args.statusline {
        resolve_statusline_report(&args, &payload)
    } else {
        resolve_report(&args, &payload)
    };
    let Some(report) = report else { return };
    let osc = report.osc();
    if args.stdout {
        let _ = std::io::stdout().write_all(osc.as_bytes());
        let _ = std::io::stdout().flush();
        return;
    }
    // Antigravity hooks expect a JSON object on stdout; {} leaves the event unchanged.
    if report.agent == "antigravity" && !args.statusline {
        let _ = std::io::stdout().write_all(b"{}");
        let _ = std::io::stdout().flush();
    }
    if !should_emit() {
        return;
    }
    let _ = write_terminal(osc.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn args(parts: &[&str]) -> Args {
        parse_args(parts.iter().map(|part| (*part).to_owned()))
    }

    #[test]
    fn claude_hook_events_map_to_status_reports() {
        assert_eq!(resolve_report(&args(&["--agent", "claude", "--event", "UserPromptSubmit"]), &Value::Null).unwrap().state, "working");
        assert_eq!(resolve_report(&args(&["--agent", "claude", "--event", "Stop"]), &Value::Null).unwrap().state, "done");
        assert_eq!(resolve_report(&args(&["--agent", "claude", "--event", "SessionEnd"]), &Value::Null).unwrap().state, "clear");
        let blocked = resolve_report(
            &args(&["--agent", "claude", "--event", "Notification"]),
            &json!({"notification_type": "permission_prompt", "message": "Allow Bash?"}),
        )
        .unwrap();
        assert_eq!(blocked.state, "blocked");
        assert_eq!(blocked.kind.as_deref(), Some("permission"));
        assert_eq!(blocked.msg.as_deref(), Some("Allow Bash?"));
    }

    #[test]
    fn copilot_hook_events_map_to_status_reports() {
        assert_eq!(resolve_report(&args(&["--agent", "copilot", "--event", "SessionStart"]), &Value::Null).unwrap().state, "idle");
        assert_eq!(
            resolve_report(&args(&["--agent", "copilot", "--event", "UserPromptSubmit"]), &Value::Null).unwrap().state,
            "working"
        );
        let permission = resolve_report(&args(&["--agent", "copilot", "--event", "PermissionRequest"]), &json!({"toolName": "shell"})).unwrap();
        assert_eq!(permission.state, "blocked");
        assert_eq!(permission.kind.as_deref(), Some("permission"));
        assert_eq!(resolve_report(&args(&["--agent", "copilot", "--event", "Stop"]), &Value::Null).unwrap().state, "done");
        assert_eq!(
            resolve_report(&args(&["--agent", "copilot", "--event", "ErrorOccurred"]), &Value::Null).unwrap().state,
            "error"
        );
        assert_eq!(resolve_report(&args(&["--agent", "copilot", "--event", "SessionEnd"]), &Value::Null).unwrap().state, "clear");
    }

    #[test]
    fn codex_hook_events_map_to_status_reports() {
        assert_eq!(resolve_report(&args(&["--agent", "codex", "--event", "SessionStart"]), &Value::Null).unwrap().state, "idle");
        assert_eq!(
            resolve_report(&args(&["--agent", "codex", "--event", "UserPromptSubmit"]), &Value::Null).unwrap().state,
            "working"
        );
        assert_eq!(resolve_report(&args(&["--agent", "codex", "--event", "PreToolUse"]), &Value::Null).unwrap().state, "working");
        let permission = resolve_report(
            &args(&["--agent", "codex", "--event", "PermissionRequest"]),
            &json!({"tool_name": "shell"}),
        )
        .unwrap();
        assert_eq!(permission.state, "blocked");
        assert_eq!(permission.kind.as_deref(), Some("permission"));
        assert_eq!(resolve_report(&args(&["--agent", "codex", "--event", "Interrupt"]), &Value::Null).unwrap().state, "idle");
        assert_eq!(resolve_report(&args(&["--agent", "codex", "--event", "Stop"]), &Value::Null).unwrap().state, "done");
        assert_eq!(resolve_report(&args(&["--agent", "codex", "--event", "SessionEnd"]), &Value::Null).unwrap().state, "clear");
    }

    #[test]
    fn antigravity_hooks_and_statusline_map_to_status_reports() {
        assert_eq!(resolve_report(&args(&["--agent", "antigravity", "--event", "SessionStart"]), &Value::Null).unwrap().state, "idle");
        assert_eq!(
            resolve_report(&args(&["--agent", "antigravity", "--event", "PreInvocation"]), &Value::Null).unwrap().state,
            "working"
        );
        assert_eq!(
            resolve_report(&args(&["--agent", "antigravity", "--event", "PreToolUse"]), &Value::Null).unwrap().state,
            "working"
        );
        assert_eq!(
            resolve_report(&args(&["--agent", "antigravity", "--event", "PostToolUse"]), &Value::Null).unwrap().state,
            "working"
        );
        let done = resolve_report(
            &args(&["--agent", "antigravity", "--event", "Stop"]),
            &json!({"terminationReason": "NO_TOOL_CALL", "fullyIdle": true}),
        )
        .unwrap();
        assert_eq!(done.state, "done");
        let cancelled = resolve_report(
            &args(&["--agent", "antigravity", "--event", "Stop"]),
            &json!({"terminationReason": "USER_CANCELED", "fullyIdle": true}),
        )
        .unwrap();
        assert_eq!(cancelled.state, "idle");
        let error = resolve_report(
            &args(&["--agent", "antigravity", "--event", "Stop"]),
            &json!({"terminationReason": "ERROR", "error": "model failed", "fullyIdle": true}),
        )
        .unwrap();
        assert_eq!(error.state, "error");
        assert_eq!(error.msg.as_deref(), Some("model failed"));

        let statusline_args = args(&["--agent", "antigravity", "--statusline"]);
        assert!(statusline_args.statusline);
        let pending = resolve_statusline_report(&statusline_args, &json!({"tool_confirmation_pending": true, "agent_state": "tool_use"})).unwrap();
        assert_eq!(pending.state, "blocked");
        assert_eq!(pending.kind.as_deref(), Some("permission"));
        let auth = resolve_statusline_report(&statusline_args, &json!({"agent_state": "authenticating"})).unwrap();
        assert_eq!(auth.kind.as_deref(), Some("auth"));
        assert!(resolve_statusline_report(&statusline_args, &json!({"agent_state": "working"})).is_none());
    }

    #[test]
    fn direct_state_and_osc_encoding_are_bounded_and_base64() {
        let report = resolve_report(
            &args(&["--agent", "opencode", "--state", "blocked", "--kind", "question", "--msg", "Pick one\nline two"]),
            &Value::Null,
        )
        .unwrap();
        let osc = report.osc();
        assert!(osc.starts_with("\x1b]7501;state=blocked:app=opencode:kind=question:msg="));
        assert!(osc.ends_with("\x1b\\"));
        assert!(!osc.contains('\n'));
        let encoded = osc.rsplit("msg=").next().unwrap().trim_end_matches("\x1b\\");
        let decoded = base64::engine::general_purpose::STANDARD.decode(encoded).unwrap();
        assert_eq!(String::from_utf8(decoded).unwrap(), "Pick one line two");
        let clear = resolve_report(&args(&["--agent", "claude", "--event", "SessionEnd"]), &Value::Null).unwrap().osc();
        assert_eq!(clear, "\x1b]7501;state=clear\x1b\\");
    }

    #[test]
    fn unknown_events_and_missing_agents_do_not_emit() {
        assert!(resolve_report(&args(&["--agent", "claude", "--event", "SomethingElse"]), &Value::Null).is_none());
        assert!(resolve_report(&args(&["--event", "Stop"]), &Value::Null).is_none());
        assert!(resolve_report(&args(&["--agent", "bad agent", "--state", "working"]), &Value::Null).is_none());
    }

    #[test]
    fn managed_marker_is_ignored() {
        let parsed = args(&["--agent", "claude", "--event", "Stop", "--managed-by-sasori"]);
        assert_eq!(parsed.agent, "claude");
        assert_eq!(parsed.event.as_deref(), Some("Stop"));
    }
}
