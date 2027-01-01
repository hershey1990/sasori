//! Design tokens. Every surface draws from these scales, so a change here
//! reaches the whole app. docs/decisiones.md records where they depart from
//! the handoff in design/ (gaps G13, G14 and G15).

/// Colors by what they mean, never by the panel that uses them.
pub mod role {
    /// The window itself: title row, sidebar and the space between panels.
    pub const SURFACE_APP: u32 = 0x151619;
    /// Panels that sit on the window: inspector, editor, pane headers.
    pub const SURFACE_PANEL: u32 = 0x1A1B1F;
    /// Menus, dialogs and cards, one step above a panel.
    pub const SURFACE_RAISED: u32 = 0x212327;
    /// Terminals, and wells that content sits in.
    pub const SURFACE_TERMINAL: u32 = 0x0E0F11;
    pub const SURFACE_INPUT: u32 = 0x0F1012;
    pub const SURFACE_HOVER: u32 = 0x292B30;
    pub const SURFACE_SELECTED: u32 = 0x35373D;

    pub const BORDER: u32 = 0x2C2E33;
    /// Edges that must be found: drag handles, unchecked boxes, active panes.
    pub const BORDER_STRONG: u32 = 0x5D6169;

    pub const TEXT: u32 = 0xE6E8EB;
    pub const TEXT_SECONDARY: u32 = 0xBABEC5;
    pub const TEXT_MUTED: u32 = 0x9A9FA8;
    /// Only for what cannot be used or is ignored; below AA on purpose.
    pub const TEXT_DISABLED: u32 = 0x6E737B;

    /// The main action and keyboard focus, nothing else.
    pub const ACCENT: u32 = 0xD2F36B;
    pub const ACCENT_HOVER: u32 = 0xDDF78A;
    pub const ACCENT_PRESSED: u32 = 0xBBDB55;
    /// Text on the accent.
    pub const ACCENT_TEXT: u32 = 0x151619;

    pub const STATUS_WORKING: u32 = 0xE5B65B;
    /// Orange means one thing in Sasori: an agent is waiting for you.
    pub const STATUS_BLOCKED: u32 = 0xFF8F6B;
    pub const STATUS_DONE: u32 = 0x55BC8E;
    pub const STATUS_ERROR: u32 = 0xFF9B9B;
    pub const STATUS_IDLE: u32 = 0x7B8089;
    pub const WARNING_BG: u32 = 0x2A2520;
    pub const ERROR_BG: u32 = 0x2A2022;
    pub const DANGER_HOVER: u32 = 0x3D2529;
    pub const DANGER_BORDER: u32 = 0x5C3238;

    pub const DIFF_ADDED_BG: u32 = 0x1F3329;
    pub const DIFF_ADDED_TEXT: u32 = 0xD4E8D8;
    pub const DIFF_DELETED_BG: u32 = 0x3A2228;
    pub const DIFF_DELETED_TEXT: u32 = 0xF2D5D9;

    pub const AI: u32 = 0xC3A6E8;
    pub const WINDOW_CLOSE_HOVER: u32 = 0xE81123;
}

/// Identity colors: brands, file types, git states and syntax.
pub mod hue {
    pub const CLAUDE: u32 = 0xD97757;
    pub const CODEX: u32 = 0xD5E4DD;
    pub const ANTIGRAVITY: u32 = 0xA8C7FA;
    pub const BRANCH: u32 = 0x8FB3D9;
    pub const PULL_REQUEST: u32 = 0xB48CFF;
    pub const FOLDER: u32 = 0x88A2B0;

    pub const FILE_RUST: u32 = 0xFF7043;
    pub const FILE_TOML: u32 = 0xE68E81;
    pub const FILE_GITIGNORE: u32 = 0xE67648;
    pub const FILE_LOCK: u32 = 0xC9A57C;
    pub const FILE_MARKDOWN: u32 = 0x71B5E5;
    pub const FILE_JSON: u32 = 0xE5C07B;
    pub const FILE_CODE: u32 = 0xC3A6E8;
    pub const FILE_WEB: u32 = 0xE5B65B;
    pub const FILE_SHELL: u32 = 0xA6BD91;

    pub const GIT_ADDED: u32 = 0xA7C9A6;
    pub const GIT_MODIFIED: u32 = 0xD8BE87;
    pub const GIT_DELETED: u32 = 0xDC8C95;
    pub const GIT_RENAMED: u32 = 0x96B2D7;
    pub const GIT_UNTRACKED: u32 = 0xA2A6AD;

    pub const SYNTAX_COMMENT: u32 = 0x7F8792;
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

/// Four sizes; weight and color carry the rest of the hierarchy.
pub mod type_scale {
    /// Counters, badges and shortcuts.
    pub const XS: f32 = 11.0;
    /// Secondary text and dense controls.
    pub const SM: f32 = 12.0;
    /// Body: rows, tabs, buttons and inputs.
    pub const MD: f32 = 13.0;
    /// Dialog titles.
    pub const LG: f32 = 15.0;
}

pub mod radius {
    /// Badges, checkboxes and close marks inside a control.
    pub const MARK: f32 = 4.0;
    /// Buttons, inputs, rows and menu items.
    pub const CONTROL: f32 = 6.0;
    /// Panels, dialogs and cards.
    pub const PANEL: f32 = 10.0;
}

/// Space between panels, and between them and the window edge.
pub const PANEL_GAP: f32 = 6.0;
pub const HEADER_HEIGHT: f32 = 34.0;
pub const STATUS_HEIGHT: f32 = 26.0;
/// The interface face (OFL, bundled). Anything that came from a file, a diff
/// or a shell uses `CODE_FONT` instead.
pub const UI_FONT: &str = "Inter";
pub const CODE_FONT: &str = "JetBrains Mono";
pub const UI_LINE_HEIGHT: f32 = 1.4;

#[cfg(test)]
mod tests {
    use super::role::*;

    fn luminance(color: u32) -> f64 {
        let channel = |shift: u32| {
            let value = f64::from((color >> shift) & 0xFF) / 255.0;
            if value <= 0.03928 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
    }

    fn contrast(a: u32, b: u32) -> f64 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn readable_text_meets_aa_on_every_surface() {
        let surfaces = [SURFACE_APP, SURFACE_PANEL, SURFACE_RAISED, SURFACE_TERMINAL, SURFACE_INPUT, SURFACE_HOVER, SURFACE_SELECTED];
        for surface in surfaces {
            for text in [TEXT, TEXT_SECONDARY, TEXT_MUTED, STATUS_WORKING, STATUS_BLOCKED, STATUS_DONE, STATUS_ERROR] {
                let ratio = contrast(text, surface);
                // Selected rows brighten their text, so muted text only has to stay legible there.
                let floor = if surface == SURFACE_SELECTED { 4.0 } else { 4.5 };
                assert!(ratio >= floor, "{text:06X} on {surface:06X} is {ratio:.2}:1");
            }
        }
        for (text, surface) in [
            (ACCENT_TEXT, ACCENT),
            (ACCENT_TEXT, ACCENT_HOVER),
            (ACCENT_TEXT, ACCENT_PRESSED),
            (STATUS_ERROR, ERROR_BG),
            (STATUS_ERROR, DANGER_HOVER),
        ] {
            let ratio = contrast(text, surface);
            assert!(ratio >= 4.5, "{text:06X} on {surface:06X} is {ratio:.2}:1");
        }
    }
}
