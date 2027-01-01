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
pub const PI_EXTENSION_VERSION: u32 = 1;
const PI_EXTENSION_FILE: &str = "sasori-agent-state.ts";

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

    fn codex_hooks(&self) -> PathBuf {
        self.home.join(".codex").join("hooks.json")
    }

    fn antigravity_hooks(&self) -> PathBuf {
        self.home.join(".gemini").join("config").join("hooks.json")
    }

    fn antigravity_cli_settings(&self) -> PathBuf {
        self.home.join(".gemini").join("antigravity-cli").join("settings.json")
    }

    fn opencode_plugin(&self) -> PathBuf {
        self.home.join(".config").join("opencode").join("plugins").join("sasori-agent-state.js")
    }

    /// Pi reads `~/.pi/agent/extensions` while Oh My Pi reads
    /// `~/.omp/agent/extensions`. Install into the agent homes that already
    /// exist, or default to Pi's location when neither has been created yet.
    fn pi_extensions(&self) -> Vec<PathBuf> {
        let pi_root = self.home.join(".pi");
        let omp_root = self.home.join(".omp");
        let pi = pi_root.join("agent");
        let omp = omp_root.join("agent");
        let has_pi = pi_root.exists();
        let has_omp = omp_root.exists();
        let dirs = match (has_pi, has_omp) {
            (true, true) => vec![pi, omp],
            (true, false) => vec![pi],
            (false, true) => vec![omp],
            (false, false) => vec![pi],
        };
        dirs.into_iter().map(|dir| dir.join("extensions").join(PI_EXTENSION_FILE)).collect()
    }
}

pub const INTEGRATION_AGENTS: &[(&str, &str)] = &[
    ("claude", "Claude Code"),
    ("opencode", "OpenCode"),
    ("copilot", "GitHub Copilot"),
    ("codex", "Codex"),
    ("pi", "Pi"),
    ("antigravity", "Antigravity"),
];

const ANTIGRAVITY_HOOK_KEY: &str = "sasori-agent-state";
const ANTIGRAVITY_EVENTS: &[&str] = &[
    "SessionStart",
    "PreInvocation",
    "PreToolUse",
    "PostToolUse",
    "PostInvocation",
    "Stop",
];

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

const CODEX_EVENTS: &[&str] = &[
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "PermissionRequest",
    "Interrupt",
    "Stop",
    "SessionEnd",
];

fn antigravity_statusline_command(helper: &Path) -> String {
    format!(
        "\"{}\" --agent antigravity --statusline --read-stdin {INTEGRATION_MARKER}",
        helper.display()
    )
}

fn antigravity_event_commands<'a>(entry: &'a Value, event: &str) -> Vec<&'a str> {
    let mut commands = Vec::new();
    let Some(items) = entry.get(event).and_then(Value::as_array) else { return commands };
    let nested = matches!(event, "PreToolUse" | "PostToolUse");
    for item in items {
        if nested {
            if let Some(hooks) = item.get("hooks").and_then(Value::as_array) {
                for hook in hooks {
                    if let Some(command) = hook.get("command").and_then(Value::as_str) {
                        commands.push(command);
                    }
                }
            }
        } else if let Some(command) = item.get("command").and_then(Value::as_str) {
            commands.push(command);
        }
    }
    commands
}

fn antigravity_status(paths: &IntegrationPaths) -> (IntegrationStatus, String) {
    let hooks_path = paths.antigravity_hooks();
    if !hooks_path.exists() {
        return (IntegrationStatus::NotInstalled, format!("Would edit {}", hooks_path.display()));
    }
    let value = match read_json(&hooks_path) {
        Ok(value) => value,
        Err(error) => return (IntegrationStatus::Error, error),
    };
    let settings_path = paths.antigravity_cli_settings();
    let settings = if settings_path.exists() {
        match read_json(&settings_path) {
            Ok(value) => Some(value),
            Err(error) => return (IntegrationStatus::Error, error),
        }
    } else {
        None
    };
    let helper_text = paths.helper.to_string_lossy();
    let entry = value.get(ANTIGRAVITY_HOOK_KEY);
    let mut found = 0usize;
    let mut managed = 0usize;
    if let Some(entry) = entry {
        for event in ANTIGRAVITY_EVENTS {
            let commands = antigravity_event_commands(entry, event);
            let ours: Vec<&str> = commands.into_iter().filter(|command| command.contains(INTEGRATION_MARKER)).collect();
            if !ours.is_empty() {
                managed += 1;
            }
            if ours.iter().any(|command| {
                command.contains(helper_text.as_ref())
                    && command.contains("--agent antigravity")
                    && command.contains(&format!("--event {event}"))
            }) {
                found += 1;
            }
        }
    }
    let statusline = settings.as_ref().and_then(|settings| settings.get("statusLine"));
    let statusline_command = statusline.and_then(|line| line.get("command")).and_then(Value::as_str);
    let statusline_ours = statusline_command.is_some_and(|command| command.contains(INTEGRATION_MARKER));
    let statusline_ok = match statusline_command {
        Some(command) if statusline_ours => {
            command.contains(helper_text.as_ref())
                && command.contains("--agent antigravity")
                && command.contains("--statusline")
        }
        _ if statusline.is_some() => true,
        _ => false,
    };
    let hooks_ok = found == ANTIGRAVITY_EVENTS.len();
    if hooks_ok && statusline_ok {
        let detail = if statusline_ours {
            format!("Hooks in {}; status line configured", hooks_path.display())
        } else {
            format!("Hooks in {}; existing status line kept", hooks_path.display())
        };
        (IntegrationStatus::Installed, detail)
    } else if managed > 0 || statusline_ours {
        (
            IntegrationStatus::Outdated,
            format!("Update hooks/status line in {}", hooks_path.display()),
        )
    } else {
        (IntegrationStatus::NotInstalled, format!("Would edit {}", hooks_path.display()))
    }
}

fn write_antigravity_hooks(paths: &IntegrationPaths) -> Result<(), String> {
    let path = paths.antigravity_hooks();
    let mut root = if path.exists() { read_json(&path)? } else { json!({}) };
    let Some(root_object) = root.as_object_mut() else {
        return Err(format!("{} must contain a JSON object.", path.display()));
    };
    if let Some(existing) = root_object.get(ANTIGRAVITY_HOOK_KEY)
        && !existing.to_string().contains(INTEGRATION_MARKER)
    {
        return Err(format!(
            "{} in {} was not created by Sasori; leaving it untouched.",
            ANTIGRAVITY_HOOK_KEY,
            path.display()
        ));
    }
    let mut entry = Map::new();
    for event in ANTIGRAVITY_EVENTS {
        let command = quote_command(&paths.helper, "antigravity", event);
        let value = if matches!(*event, "PreToolUse" | "PostToolUse") {
            json!([{ "matcher": "*", "hooks": [{ "type": "command", "command": command }] }])
        } else {
            json!([{ "type": "command", "command": command }])
        };
        entry.insert((*event).to_owned(), value);
    }
    root_object.insert(ANTIGRAVITY_HOOK_KEY.to_owned(), Value::Object(entry));
    write_json_atomic(&path, &root)
}

fn write_antigravity_statusline(paths: &IntegrationPaths) -> Result<bool, String> {
    let path = paths.antigravity_cli_settings();
    let mut root = if path.exists() { read_json(&path)? } else { json!({}) };
    let Some(root_object) = root.as_object_mut() else {
        return Err(format!("{} must contain a JSON object.", path.display()));
    };
    let existing = root_object.get("statusLine");
    let ours = existing
        .and_then(|line| line.get("command"))
        .and_then(Value::as_str)
        .is_some_and(|command| command.contains(INTEGRATION_MARKER));
    if existing.is_some() && !ours {
        return Ok(false);
    }
    root_object.insert(
        "statusLine".to_owned(),
        json!({
            "type": "command",
            "command": antigravity_statusline_command(&paths.helper),
            "stack_with_default": true
        }),
    );
    write_json_atomic(&path, &root)?;
    Ok(true)
}

fn install_antigravity(paths: &IntegrationPaths) -> Result<String, String> {
    write_antigravity_hooks(paths)?;
    let statusline_written = write_antigravity_statusline(paths)?;
    Ok(if statusline_written {
        "Antigravity integration installed.".to_owned()
    } else {
        "Antigravity integration installed. Existing status line was kept.".to_owned()
    })
}

fn remove_antigravity(paths: &IntegrationPaths) -> Result<String, String> {
    let hooks_path = paths.antigravity_hooks();
    if hooks_path.exists() {
        let mut root = read_json(&hooks_path)?;
        if let Some(root_object) = root.as_object_mut()
            && root_object
                .get(ANTIGRAVITY_HOOK_KEY)
                .is_some_and(|entry| entry.to_string().contains(INTEGRATION_MARKER))
        {
            root_object.remove(ANTIGRAVITY_HOOK_KEY);
            write_json_atomic(&hooks_path, &root)?;
        }
    }
    let settings_path = paths.antigravity_cli_settings();
    if settings_path.exists() {
        let mut root = read_json(&settings_path)?;
        if let Some(root_object) = root.as_object_mut()
            && root_object
                .get("statusLine")
                .and_then(|line| line.get("command"))
                .and_then(Value::as_str)
                .is_some_and(|command| command.contains(INTEGRATION_MARKER))
        {
            root_object.remove("statusLine");
            write_json_atomic(&settings_path, &root)?;
        }
    }
    Ok("Antigravity integration removed.".to_owned())
}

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
        "codex" => codex_status(paths),
        "opencode" => opencode_status(paths),
        "pi" => pi_status(paths),
        "antigravity" => antigravity_status(paths),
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
        "codex" => {
            merge_hooks(&paths.codex_hooks(), "codex", CODEX_EVENTS, &paths.helper)?;
            Ok("Codex integration installed. Approve the new hooks when Codex asks.".to_owned())
        }
        "pi" => {
            write_pi_extension(paths)?;
            Ok("Pi integration installed.".to_owned())
        }
        "antigravity" => install_antigravity(paths),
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
        "codex" => {
            remove_hooks(&paths.codex_hooks())?;
            Ok("Codex integration removed.".to_owned())
        }
        "pi" => {
            remove_pi_extension(paths)?;
            Ok("Pi integration removed.".to_owned())
        }
        "antigravity" => remove_antigravity(paths),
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
    let helper = serde_json::to_string(&paths.helper.to_string_lossy().to_string()).map_err(|error| error.to_string())?;
    let content = opencode_plugin_source(&helper);
    write_text_atomic(&plugin, &content)
}

fn write_text_atomic(path: &Path, content: &str) -> Result<(), String> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent).map_err(|error| format!("Couldn't create {}: {error}", parent.display()))?;
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("plugin");
    let temp = parent.join(format!(".{name}.sasori-{}.tmp", std::process::id()));
    std::fs::write(&temp, content).map_err(|error| format!("Couldn't write {}: {error}", temp.display()))?;
    std::fs::rename(&temp, path).map_err(|error| {
        let _ = std::fs::remove_file(&temp);
        format!("Couldn't replace {}: {error}", path.display())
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

fn codex_status(paths: &IntegrationPaths) -> (IntegrationStatus, String) {
    let path = paths.codex_hooks();
    let (status, detail) = hooks_status(&path, CODEX_EVENTS, &paths.helper, paths);
    if matches!(status, IntegrationStatus::Installed) {
        (status, format!("Hooks in {}; approve in Codex", path.display()))
    } else {
        (status, detail)
    }
}

fn pi_status(paths: &IntegrationPaths) -> (IntegrationStatus, String) {
    let files = paths.pi_extensions();
    let marker = format!("SASORI_MANAGED_INTEGRATION=pi v{PI_EXTENSION_VERSION}");
    let helper_json = serde_json::to_string(&paths.helper.to_string_lossy().to_string()).unwrap_or_default();
    let mut current = 0usize;
    let mut managed = 0usize;
    for file in &files {
        if !file.exists() {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(file) else {
            return (IntegrationStatus::Error, format!("Couldn't read {}", file.display()));
        };
        if content.contains("SASORI_MANAGED_INTEGRATION=pi") {
            managed += 1;
            if content.contains(&marker) && content.contains(&helper_json) {
                current += 1;
            }
        } else if !content.trim().is_empty() {
            return (IntegrationStatus::NotInstalled, format!("Would edit {}", file.display()));
        }
    }
    let label = files.iter().map(|file| file.display().to_string()).collect::<Vec<_>>().join(", ");
    if current == files.len() {
        (IntegrationStatus::Installed, format!("Extension at {label}"))
    } else if managed > 0 {
        (IntegrationStatus::Outdated, format!("Update extension at {label}"))
    } else {
        (IntegrationStatus::NotInstalled, format!("Would write {label}"))
    }
}

fn write_pi_extension(paths: &IntegrationPaths) -> Result<(), String> {
    let files = paths.pi_extensions();
    for file in &files {
        if !file.exists() {
            continue;
        }
        let existing = std::fs::read_to_string(file).unwrap_or_default();
        if !existing.contains("SASORI_MANAGED_INTEGRATION=pi") && !existing.trim().is_empty() {
            return Err(format!("{} already exists and was not created by Sasori; leaving it untouched.", file.display()));
        }
    }
    let helper = serde_json::to_string(&paths.helper.to_string_lossy().to_string()).map_err(|error| error.to_string())?;
    let content = pi_extension_source(&helper);
    for file in &files {
        write_text_atomic(file, &content)?;
    }
    Ok(())
}

fn remove_pi_extension(paths: &IntegrationPaths) -> Result<(), String> {
    let files = paths.pi_extensions();
    let mut removable = Vec::new();
    for file in &files {
        if !file.exists() {
            continue;
        }
        let content = std::fs::read_to_string(file).unwrap_or_default();
        if !content.contains("SASORI_MANAGED_INTEGRATION=pi") {
            return Err(format!("{} was not created by Sasori; leaving it untouched.", file.display()));
        }
        removable.push(file.clone());
    }
    for file in removable {
        std::fs::remove_file(&file).map_err(|error| format!("Couldn't remove {}: {error}", file.display()))?;
    }
    Ok(())
}

fn pi_extension_source(helper_json: &str) -> String {
    let template = r#"// managed by Sasori; reinstalling or updating overwrites this file.
// SASORI_MANAGED_INTEGRATION=pi v__VERSION__
// @ts-nocheck
import { spawn } from "node:child_process";

const HELPER = __HELPER__;
const AGENT = "pi";
const SETTLE_MS = 300;
const RETRY_GRACE_MS = 2500;
const RETRYABLE_ERROR = /overloaded|provider.?returned.?error|rate.?limit|too many requests|429|500|502|503|504|service.?unavailable|server.?error|internal.?error|network.?error|connection.?error|connection.?refused|connection.?lost|websocket.?closed|websocket.?error|other side closed|fetch failed|upstream.?connect|reset before headers|socket hang up|ended without|http2 request did not get a response|timed? out|timeout|terminated|retry delay/i;

function send(args) {
  if (!process.env.HC_TERMINAL_ID) return;
  try {
    const child = spawn(HELPER, ["--agent", AGENT, ...args, "--managed-by-sasori"], {
      stdio: "ignore",
      windowsHide: true,
    });
    child.on("error", () => {});
    child.unref();
  } catch {}
}

function isSubagent(ctx) {
  return ctx?.agent?.kind === "sub";
}

function lastAssistantError(event) {
  const messages = Array.isArray(event?.messages) ? event.messages : [];
  for (let i = messages.length - 1; i >= 0; i -= 1) {
    const message = messages[i];
    if (message?.role === "assistant") {
      if (message.stopReason === "error") return String(message.errorMessage || "Agent error");
      return "";
    }
  }
  return "";
}

function askMessage(event) {
  const questions = Array.isArray(event?.args?.questions) ? event.args.questions : [];
  const first = questions.find((question) => typeof question?.question === "string");
  return first?.question || "Waiting for user input";
}

export default function (pi) {
  if (!process.env.HC_TERMINAL_ID) return;
  if (process.env.OMPCODE === "1") return;

  let running = false;
  let blocked = 0;
  let blockedKind = "question";
  let blockedMessage = "";
  let terminalState = { state: "idle" };
  let lastError = "";
  let lastKey = "";
  let settleTimer;
  let retryTimer;

  function clearTimer(timer) {
    if (timer) clearTimeout(timer);
  }

  function clearTimers() {
    clearTimer(settleTimer);
    clearTimer(retryTimer);
    settleTimer = undefined;
    retryTimer = undefined;
  }

  function report(state, kind, msg) {
    const args = ["--state", state];
    if (kind) args.push("--kind", kind);
    if (msg && String(msg).trim()) args.push("--msg", String(msg).trim().slice(0, 240));
    const key = args.join("|");
    if (key === lastKey) return;
    lastKey = key;
    send(args);
  }

  function publish(force = false) {
    if (force) lastKey = "";
    if (blocked > 0) {
      report("blocked", blockedKind, blockedMessage);
    } else if (running) {
      report("working");
    } else {
      report(terminalState.state, undefined, terminalState.msg);
    }
  }

  function resetSession(ctx) {
    clearTimers();
    running = typeof ctx?.isIdle === "function" ? ctx.isIdle() === false : false;
    blocked = 0;
    blockedMessage = "";
    lastError = "";
    terminalState = running ? { state: "working" } : { state: "idle" };
    publish(true);
  }

  function on(name, handler) {
    try {
      pi.on(name, handler);
    } catch {}
  }

  on("session_start", (_event, ctx) => {
    if (isSubagent(ctx)) return;
    resetSession(ctx);
  });
  on("session_switch", (_event, ctx) => {
    if (isSubagent(ctx)) return;
    resetSession(ctx);
  });
  on("session_clear", (_event, ctx) => {
    if (isSubagent(ctx) || running || blocked > 0) return;
    terminalState = { state: "idle" };
    publish();
  });
  on("session_shutdown", (_event, ctx) => {
    if (isSubagent(ctx)) return;
    clearTimers();
    running = false;
    blocked = 0;
    report("clear");
  });

  on("agent_start", (_event, ctx) => {
    if (isSubagent(ctx)) return;
    clearTimers();
    blocked = 0;
    blockedMessage = "";
    lastError = "";
    running = true;
    terminalState = { state: "working" };
    publish();
  });
  on("agent_end", (event, ctx) => {
    if (isSubagent(ctx) || !running) return;
    if (event?.willContinue === true) return;
    const error = lastAssistantError(event);
    lastError = error;
    if (error && RETRYABLE_ERROR.test(error)) {
      clearTimer(settleTimer);
      clearTimer(retryTimer);
      retryTimer = setTimeout(() => {
        retryTimer = undefined;
        if (!running) return;
        running = false;
        terminalState = { state: "error", msg: lastError };
        publish();
      }, RETRY_GRACE_MS);
      retryTimer.unref?.();
      return;
    }
    clearTimer(settleTimer);
    settleTimer = setTimeout(() => {
      settleTimer = undefined;
      if (!running) return;
      running = false;
      terminalState = lastError ? { state: "error", msg: lastError } : { state: "done" };
      publish();
    }, SETTLE_MS);
    settleTimer.unref?.();
  });
  on("agent_settled", (event, ctx) => {
    if (isSubagent(ctx) || !running) return;
    clearTimers();
    running = false;
    terminalState = event?.aborted ? { state: "idle" } : lastError ? { state: "error", msg: lastError } : { state: "done" };
    lastError = "";
    publish();
  });

  function block(kind, message) {
    blocked += 1;
    blockedKind = kind;
    blockedMessage = message || "";
    publish();
  }

  function unblock() {
    blocked = Math.max(0, blocked - 1);
    if (blocked === 0) blockedMessage = "";
    publish();
  }

  on("ui_prompt_start", (event, ctx) => {
    if (isSubagent(ctx)) return;
    block(event?.kind === "confirm" ? "permission" : "question", event?.title || "Waiting for user input");
  });
  on("ui_prompt_end", (_event, ctx) => {
    if (isSubagent(ctx)) return;
    unblock();
  });
  on("tool_approval_requested", (event, ctx) => {
    if (isSubagent(ctx)) return;
    block("permission", event?.reason || `${event?.toolName || "Tool"} approval`);
  });
  on("tool_approval_resolved", (_event, ctx) => {
    if (isSubagent(ctx)) return;
    unblock();
  });
  on("tool_execution_start", (event, ctx) => {
    if (isSubagent(ctx) || event?.toolName !== "ask") return;
    block("question", askMessage(event));
  });
  on("tool_execution_end", (event, ctx) => {
    if (isSubagent(ctx) || event?.toolName !== "ask") return;
    unblock();
  });
}
"#;
    template
        .replace("__VERSION__", &PI_EXTENSION_VERSION.to_string())
        .replace("__HELPER__", helper_json)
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

    #[test]
    fn codex_hooks_merge_preserve_other_hooks_with_backup_and_uninstall_cleanly() {
        let paths = paths("codex");
        let hooks = paths.codex_hooks();
        std::fs::create_dir_all(hooks.parent().unwrap()).unwrap();
        std::fs::write(
            &hooks,
            serde_json::to_string_pretty(&json!({
                "description": "existing hooks",
                "hooks": {
                    "Stop": [{"hooks": [{"type": "command", "command": "other-tool --keep"}]}],
                    "PreToolUse": [{"matcher": "^Bash$", "hooks": [{"type": "command", "command": "other-pre --keep"}]}]
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let result = install("codex", &paths).unwrap();
        assert!(result.contains("Codex") && result.contains("Approve"));
        let (status, detail) = integration_status("codex", &paths);
        assert_eq!(status, IntegrationStatus::Installed);
        assert!(detail.contains("approve in Codex"));
        let value = read_json(&hooks).unwrap();
        assert_eq!(value["description"], "existing hooks");
        assert!(value["hooks"]["Stop"].to_string().contains("other-tool --keep"));
        assert!(value["hooks"]["PreToolUse"].to_string().contains("other-pre --keep"));
        let start = event_commands(value["hooks"].get("SessionStart"));
        assert!(start.iter().any(|command| command.contains(INTEGRATION_MARKER) && command.contains("--agent codex")));
        let permission = event_commands(value["hooks"].get("PermissionRequest"));
        assert!(permission.iter().any(|command| command.contains("--event PermissionRequest")));
        let interrupt = event_commands(value["hooks"].get("Interrupt"));
        assert!(interrupt.iter().any(|command| command.contains("--event Interrupt")));
        assert!(PathBuf::from(format!("{}.sasori.bak", hooks.display())).exists());

        let second = install("codex", &paths).unwrap();
        assert!(second.contains("installed"));
        let value = read_json(&hooks).unwrap();
        let count = value["hooks"]["Stop"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|block| block.to_string().contains(INTEGRATION_MARKER))
            .count();
        assert_eq!(count, 1, "reinstalling does not duplicate hooks");

        let stale = IntegrationPaths { helper: paths.helper.with_file_name("other-helper.exe"), ..paths.clone() };
        assert_eq!(integration_status("codex", &stale).0, IntegrationStatus::Outdated);

        uninstall("codex", &paths).unwrap();
        let value = read_json(&hooks).unwrap();
        assert!(value["hooks"].get("SessionStart").is_none());
        assert!(value["hooks"].get("PermissionRequest").is_none());
        assert!(value["hooks"]["Stop"].to_string().contains("other-tool --keep"));
        assert!(value["hooks"]["PreToolUse"].to_string().contains("other-pre --keep"));
        assert_eq!(value["description"], "existing hooks");
    }

    #[test]
    fn pi_extension_installs_for_omp_agent_home_and_leaves_other_extensions_untouched() {
        let paths = paths("pi-omp");
        let omp_extensions = paths.home.join(".omp").join("agent").join("extensions");
        std::fs::create_dir_all(&omp_extensions).unwrap();
        let herdr = omp_extensions.join("herdr-omp-agent-state.ts");
        std::fs::write(&herdr, "// managed by herdr").unwrap();
        let extension = omp_extensions.join(PI_EXTENSION_FILE);
        assert_eq!(integration_status("pi", &paths).0, IntegrationStatus::NotInstalled);

        install("pi", &paths).unwrap();
        assert_eq!(integration_status("pi", &paths).0, IntegrationStatus::Installed);
        let content = std::fs::read_to_string(&extension).unwrap();
        assert!(content.contains("SASORI_MANAGED_INTEGRATION=pi v1"));
        assert!(content.contains("agent_start"));
        assert!(content.contains("agent_settled"));
        assert!(content.contains("ui_prompt_start"));
        assert!(content.contains("tool_approval_requested"));
        assert!(content.contains("--managed-by-sasori"));
        let helper_json = serde_json::to_string(&paths.helper.to_string_lossy().to_string()).unwrap();
        assert!(content.contains(&helper_json));
        assert_eq!(std::fs::read_to_string(&herdr).unwrap(), "// managed by herdr");
        assert!(!paths.home.join(".pi").exists(), "an OMP-only home does not grow a Pi directory");

        let stale = IntegrationPaths { helper: paths.helper.with_file_name("new-helper.exe"), ..paths.clone() };
        assert_eq!(integration_status("pi", &stale).0, IntegrationStatus::Outdated);

        uninstall("pi", &paths).unwrap();
        assert!(!extension.exists());
        assert_eq!(std::fs::read_to_string(&herdr).unwrap(), "// managed by herdr");
        assert_eq!(integration_status("pi", &paths).0, IntegrationStatus::NotInstalled);
    }

    #[test]
    fn antigravity_hooks_merge_preserve_other_hooks_and_statusline() {
        let paths = paths("antigravity");
        let hooks = paths.antigravity_hooks();
        let settings = paths.antigravity_cli_settings();
        std::fs::create_dir_all(hooks.parent().unwrap()).unwrap();
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(
            &hooks,
            serde_json::to_string_pretty(&json!({
                "user-tool": { "Stop": [{ "type": "command", "command": "other-hook --keep" }] }
            }))
            .unwrap(),
        )
        .unwrap();
        std::fs::write(&settings, serde_json::to_string_pretty(&json!({"themeMode": "dark"})).unwrap()).unwrap();

        let result = install("antigravity", &paths).unwrap();
        assert!(result.contains("Antigravity integration installed"));
        let (status, detail) = integration_status("antigravity", &paths);
        assert_eq!(status, IntegrationStatus::Installed);
        assert!(detail.contains("status line configured"));

        let value = read_json(&hooks).unwrap();
        assert!(value["user-tool"].to_string().contains("other-hook --keep"));
        let entry = &value[ANTIGRAVITY_HOOK_KEY];
        let start = antigravity_event_commands(entry, "SessionStart");
        assert!(start.iter().any(|command| command.contains(INTEGRATION_MARKER) && command.contains("--agent antigravity")));
        let pre = antigravity_event_commands(entry, "PreToolUse");
        assert!(pre.iter().any(|command| command.contains("--event PreToolUse")));
        assert_eq!(entry["PreToolUse"][0]["matcher"], "*");
        let stop = antigravity_event_commands(entry, "Stop");
        assert!(stop.iter().any(|command| command.contains("--event Stop")));
        assert!(PathBuf::from(format!("{}.sasori.bak", hooks.display())).exists());

        let settings_value = read_json(&settings).unwrap();
        assert_eq!(settings_value["themeMode"], "dark");
        let command = settings_value["statusLine"]["command"].as_str().unwrap();
        assert!(command.contains("--agent antigravity") && command.contains("--statusline"));
        assert_eq!(settings_value["statusLine"]["stack_with_default"], true);
        assert!(PathBuf::from(format!("{}.sasori.bak", settings.display())).exists());

        install("antigravity", &paths).unwrap();
        let value = read_json(&hooks).unwrap();
        let count = antigravity_event_commands(&value[ANTIGRAVITY_HOOK_KEY], "Stop")
            .into_iter()
            .filter(|command| command.contains(INTEGRATION_MARKER))
            .count();
        assert_eq!(count, 1, "reinstalling does not duplicate hooks");

        let stale = IntegrationPaths { helper: paths.helper.with_file_name("new-helper.exe"), ..paths.clone() };
        assert_eq!(integration_status("antigravity", &stale).0, IntegrationStatus::Outdated);

        uninstall("antigravity", &paths).unwrap();
        let value = read_json(&hooks).unwrap();
        assert!(value.get(ANTIGRAVITY_HOOK_KEY).is_none());
        assert!(value["user-tool"].to_string().contains("other-hook --keep"));
        let settings_value = read_json(&settings).unwrap();
        assert!(settings_value.get("statusLine").is_none());
        assert_eq!(settings_value["themeMode"], "dark");
        assert_eq!(integration_status("antigravity", &paths).0, IntegrationStatus::NotInstalled);
    }

    #[test]
    fn antigravity_keeps_existing_statusline_and_refuses_unmanaged_hook_key() {
        let paths = paths("antigravity-existing");
        let settings = paths.antigravity_cli_settings();
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        let original = json!({"statusLine": {"type": "command", "command": "other-status --keep"}});
        std::fs::write(&settings, serde_json::to_string_pretty(&original).unwrap()).unwrap();
        let result = install("antigravity", &paths).unwrap();
        assert!(result.contains("Existing status line was kept"));
        let (status, detail) = integration_status("antigravity", &paths);
        assert_eq!(status, IntegrationStatus::Installed);
        assert!(detail.contains("existing status line kept"));
        assert_eq!(read_json(&settings).unwrap(), original);

        let hooks = paths.antigravity_hooks();
        std::fs::create_dir_all(hooks.parent().unwrap()).unwrap();
        std::fs::write(&hooks, serde_json::to_string_pretty(&json!({ "sasori-agent-state": {"Stop": []} })).unwrap()).unwrap();
        let error = install("antigravity", &paths).unwrap_err();
        assert!(error.contains("was not created by Sasori"));
        assert_eq!(read_json(&hooks).unwrap()[ANTIGRAVITY_HOOK_KEY]["Stop"], json!([]));
        uninstall("antigravity", &paths).unwrap();
        assert!(read_json(&hooks).unwrap().get(ANTIGRAVITY_HOOK_KEY).is_some());
    }

    #[test]
    fn pi_extension_manages_both_agent_homes_and_refuses_unmanaged_files() {
        let paths = paths("pi-both");
        let pi_extensions = paths.home.join(".pi").join("agent").join("extensions");
        let omp_extensions = paths.home.join(".omp").join("agent").join("extensions");
        std::fs::create_dir_all(&pi_extensions).unwrap();
        std::fs::create_dir_all(&omp_extensions).unwrap();
        let pi_file = pi_extensions.join(PI_EXTENSION_FILE);
        let omp_file = omp_extensions.join(PI_EXTENSION_FILE);

        install("pi", &paths).unwrap();
        assert!(pi_file.exists() && omp_file.exists());
        assert_eq!(integration_status("pi", &paths).0, IntegrationStatus::Installed);

        std::fs::remove_file(&omp_file).unwrap();
        assert_eq!(integration_status("pi", &paths).0, IntegrationStatus::Outdated);
        install("pi", &paths).unwrap();
        assert_eq!(integration_status("pi", &paths).0, IntegrationStatus::Installed);

        uninstall("pi", &paths).unwrap();
        assert!(!pi_file.exists() && !omp_file.exists());

        std::fs::write(&pi_file, "// user extension").unwrap();
        let error = install("pi", &paths).unwrap_err();
        assert!(error.contains("was not created by Sasori"));
        assert!(!omp_file.exists(), "a collision does not partially install the other home");
        assert_eq!(std::fs::read_to_string(&pi_file).unwrap(), "// user extension");
        let error = uninstall("pi", &paths).unwrap_err();
        assert!(error.contains("leaving it untouched"));
        assert_eq!(std::fs::read_to_string(&pi_file).unwrap(), "// user extension");
    }
}
