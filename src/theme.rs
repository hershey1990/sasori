//! Semantic design tokens. `declared` mirrors design/tokens.json. The design's
//! layers don't use those variables (gap G13), so the surfaces and text use
//! values observed in the screen exports; docs/decisiones.md lists them.

/// Variables declared in the design file.
#[allow(dead_code)]
pub mod declared {
    pub const TEXT_PRIMARY: u32 = 0xE6EDF4;
    pub const ACCENT_ACTION: u32 = 0xD2F36B;
    pub const STATUS_ERROR: u32 = 0xFF9B9B;
    pub const SPACE_4: f32 = 4.0;
    pub const SPACE_8: f32 = 8.0;
    pub const SPACE_16: f32 = 16.0;
    pub const RADIUS_CONTROL: f32 = 6.0;
}

/// Provisional: observed in the exports, not approved variables.
pub mod observed {
    pub const SURFACE_SHELL: u32 = 0x18191C;
    pub const SURFACE_STATUS: u32 = 0x202126;
    pub const SURFACE_TERMINAL: u32 = 0x0E0F11;
    pub const SURFACE_HOVER: u32 = 0x222328;
    pub const SURFACE_SELECTED: u32 = 0x383A3F;
    pub const BORDER: u32 = 0x303137;
    pub const TEXT_SECONDARY: u32 = 0xA3A8B1;
    pub const TEXT_MUTED: u32 = 0x81858C;
    pub const STATUS_WORKING: u32 = 0xE5B65B;
    pub const STATUS_BLOCKED: u32 = 0xE79770;
    pub const STATUS_DONE: u32 = 0x55BC8E;
    pub const STATUS_IDLE: u32 = 0x62676E;
    // Sidebar values observed in design/screens/01-workspace-files@2x.png.
    pub const SIDEBAR_CARD: u32 = 0x2A2C30;
    pub const TITLEBAR_BG: u32 = 0x17181B;
    pub const TITLEBAR_CONTROLS: u32 = 0x151619;
    pub const WINDOW_CONTROL_ICON: u32 = 0xD7D9DC;
    pub const WINDOW_CONTROL_HOVER: u32 = 0x2A2C30;
    pub const WINDOW_CLOSE_HOVER: u32 = 0xE81123;
    pub const TITLEBAR_TEXT: u32 = 0xE2E4E8;
    pub const TITLEBAR_MUTED: u32 = 0xAEB3BB;
    // Workspace tab bar and pane borders observed in screen 01.
    pub const TAB_BAR_BG: u32 = 0x1C1D21;
    pub const TAB_ACTIVE_BG: u32 = 0x292B30;
    pub const TAB_ACTIVE_TEXT: u32 = 0xF0E7E1;
    pub const TAB_ACTIVE_INDICATOR: u32 = 0xDA916E;
    pub const TAB_TEXT: u32 = 0xB8BCC3;
    pub const TAB_TERMINAL_TEXT: u32 = 0xC5C9CE;
    pub const PANE_HEADING: u32 = 0x191A1D;
    pub const PANE_TITLE: u32 = 0xD7DADE;
    pub const PANE_TITLE_ACTIVE: u32 = 0xF0E7E1;
    pub const PANE_CLAUDE_TITLE: u32 = 0xE7B398;
    pub const PANE_CONTROL: u32 = 0xAEB6C2;
    pub const PANE_CONTROL_HOVER: u32 = 0x24262B;
    pub const SIDEBAR_CARD_BORDER: u32 = 0x393B40;
    pub const SIDEBAR_CARD_TITLE: u32 = 0xF1F2F4;
    pub const SIDEBAR_ICON: u32 = 0xAEB6C2;
    pub const SIDEBAR_CARD_BADGE_BG: u32 = 0x34363A;
    pub const SIDEBAR_CARD_BADGE_BORDER: u32 = 0x4A4D52;
    pub const SIDEBAR_CARD_BADGE_TEXT: u32 = 0xB4B8BF;
    pub const SIDEBAR_HOVER: u32 = 0x32343A;
    pub const SIDEBAR_MUTED: u32 = 0x969CA5;
    pub const SIDEBAR_WORKTREE_TEXT: u32 = 0xD5D8DC;
    pub const SIDEBAR_WORKTREE_BRANCH: u32 = 0x8B9099;
    pub const SIDEBAR_PROJECT_ACTIVE: u32 = 0xE3E5E8;
    pub const SIDEBAR_PROJECT_INACTIVE: u32 = 0xE2E4E7;
    pub const SIDEBAR_COUNT: u32 = 0x969BA4;
    pub const SIDEBAR_SUMMARY: u32 = 0xA2A6AD;
    pub const SIDEBAR_AGENT_TEXT: u32 = 0xE3E5E8;
    pub const SIDEBAR_AGENT_DONE_TEXT: u32 = 0xD9DDE1;
    pub const SIDEBAR_AGENT_SELECTED_TEXT: u32 = 0xECEEF0;
    pub const SIDEBAR_AGENT_ACTIVITY: u32 = 0xA9ADB5;
    pub const SIDEBAR_ATTENTION: u32 = 0xE5B980;
    pub const SIDEBAR_SEARCH_TEXT: u32 = 0xAEB4BE;
    pub const SIDEBAR_SEARCH_SHORTCUT: u32 = 0x858A93;
    pub const SIDEBAR_RING: u32 = 0x858A91;
    pub const SIDEBAR_CODEX_ICON: u32 = 0xD5E4DD;
    pub const SIDEBAR_ANTIGRAVITY_ICON: u32 = 0xA8C7FA;
    pub const SIDEBAR_FOOTER_TEXT: u32 = 0xA6AAB2;
    pub const CLAUDE_ACCENT: u32 = 0xD97757;
    pub const BRANCH_ICON: u32 = 0x8FB3D9;
    // Files inspector and search observed in screens 01, 03 and 09.
    pub const FILES_PANEL_BG: u32 = 0x18191C;
    pub const FILES_NAV_BG: u32 = 0x151619;
    pub const FILES_NAV_ACTIVE: u32 = 0x30343A;
    pub const FILES_NAV_ICON: u32 = 0xAEB6C2;
    pub const FILES_NAV_ICON_ACTIVE: u32 = 0xDCE0E3;
    pub const FILES_TITLE: u32 = 0xDCE0E3;
    pub const FILES_TREE_TEXT: u32 = 0xC3C7CD;
    pub const FILES_TREE_IGNORED: u32 = 0x6E737B;
    pub const FILES_TREE_CHEVRON: u32 = 0x898F98;
    pub const FILES_TREE_FOLDER: u32 = 0x88A2B0;
    pub const FILES_TREE_MUTED: u32 = 0x8B9099;
    pub const FILES_ROW_HOVER: u32 = 0x202227;
    pub const FILES_RUST: u32 = 0xFF7043;
    pub const FILES_TOML: u32 = 0xE68E81;
    pub const FILES_GITIGNORE: u32 = 0xE67648;
    pub const FILES_LOCK: u32 = 0xC9A57C;
    pub const FILES_MARKDOWN: u32 = 0x71B5E5;
    pub const FILES_JSON: u32 = 0xE5C07B;
    pub const FILES_CODE: u32 = 0xC3A6E8;
    pub const FILES_WEB: u32 = 0xE5B65B;
    pub const FILES_SHELL: u32 = 0xA6BD91;
    pub const FILES_GIT_ADDED: u32 = 0xA7C9A6;
    pub const FILES_GIT_MODIFIED: u32 = 0xD8BE87;
    pub const FILES_GIT_DELETED: u32 = 0xDC8C95;
    pub const FILES_GIT_RENAMED: u32 = 0x96B2D7;
    pub const FILES_GIT_UNTRACKED: u32 = 0xA2A6AD;
    pub const SEARCH_TITLE: u32 = 0xCBD2DD;
    pub const SEARCH_INPUT_BG: u32 = 0x23262D;
    pub const SEARCH_INPUT_BORDER: u32 = 0x7186A2;
    pub const SEARCH_INPUT_TEXT: u32 = 0xE3E7ED;
    pub const SEARCH_MUTED: u32 = 0x9EA8B6;
    pub const SEARCH_OPTION: u32 = 0xAEB8C6;
    pub const SEARCH_META: u32 = 0xAAB5C3;
    pub const SEARCH_RESULT_TITLE: u32 = 0xDCE0E7;
    pub const SEARCH_SNIPPET: u32 = 0xAAB4C2;
    pub const SEARCH_LINE_NUMBER: u32 = 0x7F8794;
    pub const FILES_ERROR: u32 = 0xFF9B9B;
    pub const FILES_EDITOR_BG: u32 = 0x18191C;
    pub const FILES_GUTTER_BG: u32 = 0x151619;
    pub const FILES_ACTIVE_LINE: u32 = 0x1E2024;
    pub const FILES_SAVED: u32 = 0x55BC8E;
    pub const FILES_WARNING: u32 = 0xE5B980;
    /// Highlight for sidebar and split drag handles while hovered or dragged.
    pub const RESIZE_HANDLE: u32 = 0x4A4D52;
    // Changes inspector and split diff observed in screens 02, 04 and 10-13.
    pub const CHANGES_SECTION_BG: u32 = 0x1A1C20;
    pub const CHANGES_CARD_BG: u32 = 0x16171A;
    pub const CHANGES_ROW_SELECTED: u32 = 0x24262B;
    pub const CHANGES_FILE_HEADER_BG: u32 = 0x1D1F23;
    pub const CHANGES_HUNK_BG: u32 = 0x1A1D21;
    pub const CHANGES_ADDED: u32 = 0x55BC8E;
    pub const CHANGES_DELETED: u32 = 0xFF9B9B;
    pub const CHANGES_DIFF_ADDED_BG: u32 = 0x1F3329;
    pub const CHANGES_DIFF_DELETED_BG: u32 = 0x3A2228;
    pub const CHANGES_DIFF_ADDED_TEXT: u32 = 0xD4E8D8;
    pub const CHANGES_DIFF_DELETED_TEXT: u32 = 0xF2D5D9;
    pub const CHANGES_GUTTER_TEXT: u32 = 0x7F8794;
    pub const CHANGES_AI_ACCENT: u32 = 0xC3A6E8;
    // Syntax tokens for the native code editor, aligned with the dark palette.
    pub const SYNTAX_COMMENT: u32 = 0x707883;
    pub const SYNTAX_STRING: u32 = 0xA6BD91;
    pub const SYNTAX_ESCAPE: u32 = 0xD8BE87;
    pub const SYNTAX_NUMBER: u32 = 0xE5B65B;
    pub const SYNTAX_KEYWORD: u32 = 0xC3A6E8;
    pub const SYNTAX_FUNCTION: u32 = 0x71B5E5;
    pub const SYNTAX_TYPE: u32 = 0xE5C07B;
    pub const SYNTAX_CONSTANT: u32 = 0xE68E81;
    pub const SYNTAX_VARIABLE: u32 = 0xC3C7CD;
    pub const SYNTAX_OPERATOR: u32 = 0xA3A8B1;
    pub const SYNTAX_PUNCTUATION: u32 = 0x8B9099;
    pub const SYNTAX_ATTRIBUTE: u32 = 0xE5B980;
    pub const SYNTAX_TAG: u32 = 0xE67648;
    pub const SYNTAX_HEADING: u32 = 0x71B5E5;
    pub const SYNTAX_INVALID: u32 = 0xFF9B9B;
}

/// The row height of lists in the sidebar, as in screen 01.
#[allow(dead_code)]
pub const ROW_HEIGHT: f32 = 40.0;
pub const HEADER_HEIGHT: f32 = 34.0;
pub const STATUS_HEIGHT: f32 = 26.0;
/// Bundled JetBrains Mono is the default UI and terminal face.
pub const UI_FONT: &str = "JetBrains Mono";
pub const UI_SIZE: f32 = 14.0;
pub const UI_LINE_HEIGHT: f32 = 1.4;
