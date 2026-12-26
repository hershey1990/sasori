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
    pub const SURFACE_HEADER: u32 = 0x191A1D;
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
    pub const SIDEBAR_CARD_BORDER: u32 = 0x393B40;
    pub const SIDEBAR_HOVER: u32 = 0x32343A;
    pub const SIDEBAR_MUTED: u32 = 0x969CA5;
    pub const SIDEBAR_WORKTREE_TEXT: u32 = 0xD5D8DC;
    pub const SIDEBAR_ICON: u32 = 0xAEB6C2;
    pub const SIDEBAR_FOOTER_TEXT: u32 = 0xA6AAB2;
    pub const SIDEBAR_BADGE_BORDER: u32 = 0x4A4D53;
    pub const FOLDER_ACCENT: u32 = 0xD6A94D;
    pub const CLAUDE_ACCENT: u32 = 0xD97757;
}

/// The row height of lists in the sidebar, as in screen 01.
#[allow(dead_code)]
pub const ROW_HEIGHT: f32 = 40.0;
pub const SIDEBAR_WIDTH: f32 = 228.0;
pub const HEADER_HEIGHT: f32 = 34.0;
pub const STATUS_HEIGHT: f32 = 26.0;
/// Segoe UI ships with Windows; other systems use their default UI font.
pub const UI_FONT: &str = "Segoe UI";
pub const UI_SIZE: f32 = 12.0;
pub const UI_SMALL: f32 = 11.0;
