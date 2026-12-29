//! Per-agent status integrations. Each integration makes the agent report its
//! state through `sasori-agent-hook`, which writes OSC 7501 to the controlling
//! terminal so herdr-core can track it like any other status-reporting program.
//!
//! All files are managed explicitly by the person from Settings; installs are
//! idempotent, preserve unrelated hooks, and can be removed cleanly.

use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

pub const INTEGRATION_MARKER: &str = "--managed-by-sasori";
pub const OPENCODE_PLUGIN_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntegrationStatus {
    NotInstalled,
    Installed,
    Outdated,
    Error,
}

impl IntegrationStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::NotInstalled => "Not installed",
            Self::Installed => "Installed",
            Self::Outdated => "Update available",
            Self::Error => "Error",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntegrationInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub detected: bool,
    pub status: IntegrationStatus,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntegrationPaths {
    pub home: PathBuf,
    pub helper: PathBuf,
}

impl IntegrationPaths {
    pub fn current() -> Self {
        // An isolated Sasori home (development, tests) also isolates agent
        // integration files, so they never touch the person's real configs.
        let home = std::env::var_os("SASORI_HOME")
            .filter(|value| !value.is_empty())
            .map(|root| PathBuf::from(root).join("agent-home"))
            .or_else(|| std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()).map(PathBuf::from))
            .or_else(|| std::env::var_os("HOME").filter(|value| !value.is_empty()).map(PathBuf::from))
            .or_else(std::env::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let helper_name = if cfg!(windows) { "sasori-agent-hook.exe" } else { "sasori-agent-hook" };
        let helper = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|parent| parent.join(helper_name)))
            .unwrap_or_else(|| PathBuf::from(helper_name));
        Self { home, helper }
    }

    fn claude_settings(&self) -> PathBuf {
        self.home.join(".claude").join("settings.json")
    }

    fn copilot_config(&self) -> PathBuf {
        self.home.join(".copilot").join("config.json")
    }

    fn opencode_plugin(&self) -> PathBuf {
        self.home.join(".config").join("opencode").join("plugins").join("sasori-agent-state.js")
    }
}

pub const INTEGRATION_AGENTS: &[(&str, &str)] = &[("claude", "Claude Code"), ("opencode", "OpenCode"), ("copilot", "GitHub Copilot")];

const CLAUDE_EVENTS: &[&str] = &[
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "Notification",
    "Stop",
    "SessionEnd",
];

const COPILOT_EVENTS: &[&str] = &[
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "Notification",
    "PermissionRequest",
    "ErrorOccurred",
    "Stop",
    "SessionEnd",
];

pub fn statuses() -> Vec<IntegrationInfo> {
    let paths = IntegrationPaths::current();
    let detected = crate::agents::detect();
    statuses_for(&paths, &detected)
}

pub fn statuses_for(paths: &IntegrationPaths, detected: &[crate::agents::AgentInfo]) -> Vec<IntegrationInfo> {
    INTEGRATION_AGENTS
        .iter()
        .map(|(id, label)| {
            let (status, detail) = integration_status(id, paths);
            IntegrationInfo {
                id,
                label,
                detected: detected.iter().any(|agent| agent.id == *id),
                status,
                detail,
            }
        })
        .collect()
}

pub fn integration_status(id: &str, paths: &IntegrationPaths) -> (IntegrationStatus, String) {
    match id {
        "claude" => hooks_status(&paths.claude_settings(), CLAUDE_EVENTS, &paths.helper, paths),
        "copilot" => hooks_status(&paths.copilot_config(), COPILOT_EVENTS, &paths.helper, paths),
        "opencode" => opencode_status(paths),
        _ => (IntegrationStatus::Error, "Unknown integration.".to_owned()),
    }
}

pub fn install(id: &str, paths: &IntegrationPaths) -> Result<String, String> {
    if !paths.helper.is_file() {
        return Err(format!("Missing helper binary at {}.", paths.helper.display()));
    }
    match id {
        "claude" => {
            merge_hooks(&paths.claude_settings(), "claude", CLAUDE_EVENTS, &paths.helper)?;
            Ok("Claude Code integration installed.".to_owned())
        }
        "copilot" => {
            merge_hooks(&paths.copilot_config(), "copilot", COPILOT_EVENTS, &paths.helper)?;
            Ok("GitHub Copilot integration installed.".to_owned())
        }
        "opencode" => {
            write_opencode_plugin(paths)?;
            Ok("OpenCode integration installed.".to_owned())
        }
        _ => Err("Unknown integration.".to_owned()),
    }
}

pub fn uninstall(id: &str, paths: &IntegrationPaths) -> Result<String, String> {
    match id {
        "claude" => {
            remove_hooks(&paths.claude_settings())?;
            Ok("Claude Code integration removed.".to_owned())
        }
        "copilot" => {
            remove_hooks(&paths.copilot_config())?;
            Ok("GitHub Copilot integration removed.".to_owned())
        }
        "opencode" => {
            let plugin = paths.opencode_plugin();
            if plugin.exists() {
                let content = std::fs::read_to_string(&plugin).unwrap_or_default();
                if !content.contains("SASORI_MANAGED_INTEGRATION=opencode") {
                    return Err(format!("{} was not created by Sasori; leaving it untouched.", plugin.display()));
                }
                std::fs::remove_file(&plugin).map_err(|error| format!("Couldn't remove {}: {error}", plugin.display()))?;
            }
            Ok("OpenCode integration removed.".to_owned())
        }
        _ => Err("Unknown integration.".to_owned()),
    }
}

fn quote_command(helper: &Path, agent: &str, event: &str) -> String {
    format!(
        "\"{}\" --agent {agent} --event {event} --read-stdin {INTEGRATION_MARKER}",
        helper.display()
    )
}

fn hooks_status(path: &Path, events: &[&str], helper: &Path, _paths: &IntegrationPaths) -> (IntegrationStatus, String) {
    if !path.exists() {
        return (IntegrationStatus::NotInstalled, format!("Would edit {}", path.display()));
    }
    let value = match read_json(path) {
        Ok(value) => value,
        Err(error) => return (IntegrationStatus::Error, error),
    };
    let Some(hooks) = value.get("hooks").and_then(Value::as_object) else {
        return (IntegrationStatus::NotInstalled, format!("No Sasori hooks in {}", path.display()));
    };
    let helper_text = helper.to_string_lossy();
    let mut found = 0usize;
    let mut managed = 0usize;
    for event in events {
        let commands = event_commands(hooks.get(*event));
        let ours: Vec<&str> = commands.into_iter().filter(|command| command.contains(INTEGRATION_MARKER)).collect();
        if !ours.is_empty() {
            managed += 1;
        }
        if ours.iter().any(|command| command.contains(helper_text.as_ref()) && command.contains(&format!("--event {event}"))) {
            found += 1;
        }
    }
    if found == events.len() {
        (IntegrationStatus::Installed, format!("Hooks in {}", path.display()))
    } else if managed > 0 {
        (IntegrationStatus::Outdated, format!("Update hooks in {}", path.display()))
    } else {
        (IntegrationStatus::NotInstalled, format!("Would edit {}", path.display()))
    }
}

fn event_commands<'a>(event: Option<&'a Value>) -> Vec<&'a str> {
    let mut commands = Vec::new();
    let Some(blocks) = event.and_then(Value::as_array) else { return commands };
    for block in blocks {
        if let Some(hooks) = block.get("hooks").and_then(Value::as_array) {
            for hook in hooks {
                if let Some(command) = hook.get("command").and_then(Value::as_str) {
                    commands.push(command);
                }
            }
        }
    }
    commands
}

fn read_json(path: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(path).map_err(|error| format!("Couldn't read {}: {error}", path.display()))?;
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(&text).map_err(|error| format!("{} is not valid JSON: {error}", path.display()))
}

fn write_json_atomic(path: &Path, value: &Value) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("Couldn't create {}: {error}", parent.display()))?;
    }
    if path.exists() {
        let backup = PathBuf::from(format!("{}.sasori.bak", path.display()));
        if !backup.exists() {
            std::fs::copy(path, &backup).map_err(|error| format!("Couldn't back up {}: {error}", path.display()))?;
        }
    }
    let text = serde_json::to_string_pretty(value).map_err(|error| format!("Couldn't encode {}: {error}", path.display()))?;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("config.json");
    let temp = parent.join(format!(".{name}.sasori-{}.tmp", std::process::id()));
    std::fs::write(&temp, text).map_err(|error| format!("Couldn't write {}: {error}", temp.display()))?;
    std::fs::rename(&temp, path).map_err(|error| {
        let _ = std::fs::remove_file(&temp);
        format!("Couldn't replace {}: {error}", path.display())
    })
}

fn merge_hooks(path: &Path, agent: &str, events: &[&str], helper: &Path) -> Result<(), String> {
    let mut root = if path.exists() { read_json(path)? } else { json!({}) };
    let Some(root_object) = root.as_object_mut() else {
        return Err(format!("{} must contain a JSON object.", path.display()));
    };
    let hooks = root_object
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| format!("{} has a non-object hooks field.", path.display()))?;
    for event in events {
        let entry = hooks.entry((*event).to_owned()).or_insert_with(|| Value::Array(Vec::new()));
        let blocks = entry
            .as_array_mut()
            .ok_or_else(|| format!("{} has a non-array hook list for {event}.", path.display()))?;
        blocks.retain_mut(|block| {
            let remove_block = if let Some(inner) = block.get_mut("hooks").and_then(Value::as_array_mut) {
                inner.retain(|hook| {
                    !hook
                        .get("command")
                        .and_then(Value::as_str)
                        .is_some_and(|command| command.contains(INTEGRATION_MARKER))
                });
                inner.is_empty()
            } else {
                false
            };
            !remove_block
        });
        blocks.push(json!({
            "hooks": [{
                "type": "command",
                "command": quote_command(helper, agent, event)
            }]
        }));
    }
    write_json_atomic(path, &root)
}

fn remove_hooks(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }
    let mut root = read_json(path)?;
    let Some(root_object) = root.as_object_mut() else { return Ok(()) };
    let Some(hooks) = root_object.get_mut("hooks").and_then(Value::as_object_mut) else { return Ok(()) };
    hooks.retain(|_, value| {
        let Some(blocks) = value.as_array_mut() else { return true };
        blocks.retain_mut(|block| {
            let remove_block = if let Some(inner) = block.get_mut("hooks").and_then(Value::as_array_mut) {
                inner.retain(|hook| {
                    !hook
                        .get("command")
                        .and_then(Value::as_str)
                        .is_some_and(|command| command.contains(INTEGRATION_MARKER))
                });
                inner.is_empty()
            } else {
                false
            };
            !remove_block
        });
        !blocks.is_empty()
    });
    if hooks.is_empty() {
        root_object.remove("hooks");
    }
    write_json_atomic(path, &root)
}

fn opencode_status(paths: &IntegrationPaths) -> (IntegrationStatus, String) {
    let plugin = paths.opencode_plugin();
    if !plugin.exists() {
        return (IntegrationStatus::NotInstalled, format!("Would write {}", plugin.display()));
    }
    let Ok(content) = std::fs::read_to_string(&plugin) else {
        return (IntegrationStatus::Error, format!("Couldn't read {}", plugin.display()));
    };
    let marker = format!("SASORI_MANAGED_INTEGRATION=opencode v{OPENCODE_PLUGIN_VERSION}");
    let helper_json = serde_json::to_string(&paths.helper.to_string_lossy().to_string()).unwrap_or_default();
    if content.contains(&marker) && content.contains(&helper_json) {
        (IntegrationStatus::Installed, format!("Plugin at {}", plugin.display()))
    } else if content.contains("SASORI_MANAGED_INTEGRATION=opencode") {
        (IntegrationStatus::Outdated, format!("Update plugin at {}", plugin.display()))
    } else {
        (IntegrationStatus::NotInstalled, format!("Would edit {}", plugin.display()))
    }
}

fn write_opencode_plugin(paths: &IntegrationPaths) -> Result<(), String> {
    let plugin = paths.opencode_plugin();
    if plugin.exists() {
        let existing = std::fs::read_to_string(&plugin).unwrap_or_default();
        if !existing.contains("SASORI_MANAGED_INTEGRATION=opencode") && !existing.trim().is_empty() {
            return Err(format!("{} already exists and was not created by Sasori; leaving it untouched.", plugin.display()));
        }
    }
    if let Some(parent) = plugin.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("Couldn't create {}: {error}", parent.display()))?;
    }
    let helper = serde_json::to_string(&paths.helper.to_string_lossy().to_string()).map_err(|error| error.to_string())?;
    let content = opencode_plugin_source(&helper);
    let parent = plugin.parent().unwrap_or_else(|| Path::new("."));
    let temp = parent.join(format!(".sasori-agent-state-{}.tmp", std::process::id()));
    std::fs::write(&temp, content).map_err(|error| format!("Couldn't write {}: {error}", temp.display()))?;
    std::fs::rename(&temp, &plugin).map_err(|error| {
        let _ = std::fs::remove_file(&temp);
        format!("Couldn't replace {}: {error}", plugin.display())
    })
}

fn opencode_plugin_source(helper_json: &str) -> String {
    format!(
        r#"// managed by Sasori; reinstalling or updating overwrites this file.
// SASORI_MANAGED_INTEGRATION=opencode v{OPENCODE_PLUGIN_VERSION}
import {{ spawn }} from "node:child_process";

const HELPER = {helper_json};
const AGENT = "opencode";

function send(args) {{
  if (!process.env.HC_TERMINAL_ID) return;
  try {{
    const child = spawn(HELPER, ["--agent", AGENT, ...args, "--managed-by-sasori"], {{
      stdio: "ignore",
    }});
    child.on("error", () => {{}});
    child.unref();
  }} catch {{}}
}}

function nodeMessage(value) {{
  if (!value) return "";
  if (typeof value === "string") return value;
  if (typeof value.message === "string") return value.message;
  return "";
}}

const STATUS_MAP = new Map([
  ["idle", "idle"],
  ["active", "working"],
  ["busy", "working"],
  ["pending", "working"],
  ["retry", "working"],
  ["running", "working"],
  ["streaming", "working"],
  ["working", "working"],
  ["error", "error"],
]);

export const SasoriAgentStatePlugin = async () => {{
  if (!process.env.HC_TERMINAL_ID) return {{}};
  const childSessions = new Set();
  let last = "";

  function reportState(state, kind, message) {{
    const args = ["--state", state];
    if (kind) args.push("--kind", kind);
    if (message && message.trim()) args.push("--msg", message.slice(0, 240));
    const key = args.slice(1).join("|");
    if (key === last) return;
    last = key;
    send(args);
  }}

  return {{
    "chat.message": async () => {{
      reportState("working");
    }},
    event: async ({{ event }}) => {{
      if (!event) return;
      const type = event.type;
      const properties = event.properties ?? {{}};
      const info = properties.info;
      if (info && info.id && info.parentID) {{
        childSessions.add(info.id);
      }}
      const sessionID = typeof properties.sessionID === "string" ? properties.sessionID : undefined;
      if (sessionID && childSessions.has(sessionID)) return;

      switch (type) {{
        case "chat.message":
        case "tool.execute.before":
        case "tool.execute.after":
        case "permission.replied":
        case "question.replied":
        case "question.rejected":
        case "session.compacted":
        case "session.created":
          reportState("working");
          break;
        case "permission.asked":
          reportState("blocked", "permission");
          break;
        case "question.asked":
          reportState("blocked", "question");
          break;
        case "session.status": {{
          const status = properties.status;
          const kind = typeof status === "string" ? status : status?.type;
          const state = typeof kind === "string" ? STATUS_MAP.get(kind.toLowerCase()) : undefined;
          if (state === "error") reportState("error", undefined, nodeMessage(properties.error));
          else if (state) reportState(state);
          break;
        }}
        case "session.error":
          reportState("error", undefined, nodeMessage(properties.error));
          break;
        case "session.idle":
          reportState("idle");
          break;
        case "session.deleted":
          reportState("clear");
          break;
        default:
          break;
      }}
    }},
  }};
}};

export default {{
  id: "sasori.agent-state",
  server: SasoriAgentStatePlugin,
  setup() {{}},
}};
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(name: &str) -> IntegrationPaths {
        let root = crate::test_tmp().join(format!("sasori-integrations-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        let helper = root.join(if cfg!(windows) { "sasori-agent-hook.exe" } else { "sasori-agent-hook" });
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(root).unwrap();
        std::fs::write(&helper, "fake").unwrap();
        IntegrationPaths { home, helper }
    }

    #[test]
    fn claude_hooks_merge_preserve_other_hooks_and_uninstall_cleanly() {
        let paths = paths("claude");
        let settings = paths.claude_settings();
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(
            &settings,
            serde_json::to_string_pretty(&json!({
                "model": "sonnet",
                "hooks": {
                    "Stop": [{"hooks": [{"type": "command", "command": "other-tool --keep"}]}]
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let result = install("claude", &paths).unwrap();
        assert!(result.contains("Claude"));
        assert_eq!(integration_status("claude", &paths).0, IntegrationStatus::Installed);
        let value = read_json(&settings).unwrap();
        let stop = value["hooks"]["Stop"].as_array().unwrap();
        assert!(stop.iter().any(|block| block.to_string().contains("other-tool --keep")), "user hooks stay");
        let commands = event_commands(value["hooks"].get("SessionStart"));
        assert!(commands.iter().any(|command| command.contains(INTEGRATION_MARKER) && command.contains("--agent claude")));
        assert_eq!(value["model"], "sonnet");
        assert!(PathBuf::from(format!("{}.sasori.bak", settings.display())).exists());

        let second = install("claude", &paths).unwrap();
        assert!(second.contains("installed"));
        let value = read_json(&settings).unwrap();
        let count = value["hooks"]["Stop"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|block| block.to_string().contains(INTEGRATION_MARKER))
            .count();
        assert_eq!(count, 1, "reinstalling does not duplicate hooks");

        let stale = paths.helper.with_file_name("other-helper.exe");
        let old = IntegrationPaths { helper: stale, ..paths.clone() };
        assert_eq!(integration_status("claude", &old).0, IntegrationStatus::Outdated);

        uninstall("claude", &paths).unwrap();
        let value = read_json(&settings).unwrap();
        assert!(value["hooks"].get("SessionStart").is_none());
        assert_eq!(value["hooks"]["Stop"].as_array().unwrap().len(), 1);
        assert_eq!(value["model"], "sonnet");
    }

    #[test]
    fn copilot_hooks_share_the_config_without_touching_existing_hooks() {
        let paths = paths("copilot");
        let config = paths.copilot_config();
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        std::fs::write(
            &config,
            serde_json::to_string_pretty(&json!({
                "hooks": {
                    "SessionStart": [{"hooks": [{"type": "command", "command": "ghostex-hook --keep"}]}]
                },
                "other": true
            }))
            .unwrap(),
        )
        .unwrap();
        install("copilot", &paths).unwrap();
        assert_eq!(integration_status("copilot", &paths).0, IntegrationStatus::Installed);
        let value = read_json(&config).unwrap();
        assert!(value["hooks"]["SessionStart"].to_string().contains("ghostex-hook --keep"));
        let permission = event_commands(value["hooks"].get("PermissionRequest"));
        assert!(permission.iter().any(|command| command.contains("--agent copilot") && command.contains("--event PermissionRequest")));
        uninstall("copilot", &paths).unwrap();
        let value = read_json(&config).unwrap();
        assert_eq!(value["hooks"]["SessionStart"].as_array().unwrap().len(), 1);
        assert!(value["hooks"].get("Stop").is_none());
    }

    #[test]
    fn opencode_plugin_is_written_updated_and_removed() {
        let paths = paths("opencode");
        assert_eq!(integration_status("opencode", &paths).0, IntegrationStatus::NotInstalled);
        install("opencode", &paths).unwrap();
        assert_eq!(integration_status("opencode", &paths).0, IntegrationStatus::Installed);
        let plugin = paths.opencode_plugin();
        let content = std::fs::read_to_string(&plugin).unwrap();
        assert!(content.contains("SASORI_MANAGED_INTEGRATION=opencode v1"));
        assert!(content.contains("permission.asked"));
        assert!(content.contains("session.status"));
        let helper_json = serde_json::to_string(&paths.helper.to_string_lossy().to_string()).unwrap();
        assert!(content.contains(&helper_json));
        let stale = IntegrationPaths { helper: paths.helper.with_file_name("new-helper.exe"), ..paths.clone() };
        assert_eq!(integration_status("opencode", &stale).0, IntegrationStatus::Outdated);
        uninstall("opencode", &paths).unwrap();
        assert!(!plugin.exists());
        assert_eq!(integration_status("opencode", &paths).0, IntegrationStatus::NotInstalled);
    }
}
