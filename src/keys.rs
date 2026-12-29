//! Default keys, the ones herdr-app shipped on Windows for what Sasori has so far.

use crate::action::ShellAction;
use gpui::{App, KeyBinding};

const TERMINAL: &[(&str, &str)] = &[
    ("ctrl-backspace", "send:\u{17}"),
    ("ctrl-left", "send:\u{1b}b"),
    ("ctrl-right", "send:\u{1b}f"),
    ("ctrl-shift-c", "terminal.copy"),
    ("ctrl-shift-v", "terminal.paste"),
    ("ctrl-shift-f", "terminal.search"),
    ("ctrl-v", "terminal.paste_image"),
    ("ctrl-insert", "terminal.copy"),
    ("shift-insert", "terminal.paste"),
];

const GLOBAL: &[(&str, &str)] = &[
    ("ctrl-shift-t", "terminal.new"),
    ("ctrl-p", "palette.open"),
    ("ctrl-shift-p", "palette.open"),
    ("ctrl-shift-w", "pane.close"),
    ("ctrl-shift-e", "pane.split_right"),
    ("ctrl-shift-d", "pane.split_down"),
    ("ctrl-shift-z", "pane.zoom"),
    ("ctrl-shift-b", "pane.files_toggle"),
    ("ctrl-alt-f", "files.search"),
    ("ctrl-s", "files.save"),
    ("ctrl-tab", "tab.next"),
    ("ctrl-shift-tab", "tab.prev"),
    ("ctrl-alt-left", "pane.resize_left"),
    ("ctrl-alt-right", "pane.resize_right"),
];

fn binding(keys: &'static str, id: &'static str, context: Option<&'static str>) -> KeyBinding {
    KeyBinding::new(keys, ShellAction::new(id), context)
}

/// Editor-only bindings run inside gpui-base's `Input mode=editor` context.
const EDITOR: &[(&str, &str)] = &[("ctrl-f", "editor.find"), ("ctrl-g", "editor.go_to_line")];

pub fn install(cx: &mut App) {
    cx.bind_keys(GLOBAL.iter().map(|(k, id)| binding(k, id, None)));
    cx.bind_keys(TERMINAL.iter().map(|(k, id)| binding(k, id, Some("Terminal"))));
    cx.bind_keys(EDITOR.iter().map(|(k, id)| binding(k, id, Some("Input && mode == editor"))));
    if cfg!(target_os = "macos") {
        cx.bind_keys([("cmd-c", "terminal.copy"), ("cmd-v", "terminal.paste"), ("cmd-f", "terminal.search")].map(|(k, id)| binding(k, id, Some("Terminal"))));
        cx.bind_keys([("cmd-f", "editor.find"), ("cmd-g", "editor.go_to_line")].map(|(k, id)| binding(k, id, Some("Input && mode == editor"))));
    }
}
