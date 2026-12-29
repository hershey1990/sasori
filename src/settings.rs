//! What the inherited terminal reads: fonts, padding and colors. Replaces
//! herdr-app's settings, themes and layouts.

use crate::app_home;
use crate::theme::{declared, observed};
use crate::vt::Rgb;
use gpui::{Hsla, Rgba};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

/// Bundled (OFL), so the grid never falls back to a proportional font.
pub const DEFAULT_FONT: &str = "JetBrains Mono";
/// The design's terminal font (gap G14), used when the system has it.
/// Nerd Font icons for terminals, under any font (MIT, nerd-fonts).
pub const SYMBOLS_FONT: &str = "Symbols Nerd Font";
/// The symbols font itself: terminals read icons' glyphs from it directly.
pub const SYMBOLS_FONT_FILE: &[u8] = include_bytes!("../assets/fonts/SymbolsNerdFont-Regular.ttf");
pub const BUNDLED_FONTS: &[&[u8]] = &[
    include_bytes!("../assets/fonts/JetBrainsMono-Variable.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Italic-Variable.ttf"),
    SYMBOLS_FONT_FILE,
];

// The ANSI palette herdr-app's graphite theme shipped (Apache-2.0).
const ANSI: [u32; 16] = [
    0x45484f, 0xdc8c95, 0xa6bd91, 0xd8be87, 0x96b2d7, 0xb5a2ce, 0x8cbdc3, 0xd2d4d9, 0x818793, 0xf0a5ad, 0xbad5a2, 0xead2a1, 0xb0cbef,
    0xcbb7e6, 0xa4d5db, 0xf0f0f2,
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub font_family: String,
    pub font_size: f32,
    pub font_weight: u16,
    pub font_weight_bold: u16,
    pub font_ligatures: bool,
    pub terminal_rtl: bool,
    /// Cell height multiplier, 0.8..2.
    pub terminal_line_height: f32,
    /// Cell width multiplier, 0.8..2.
    pub terminal_cell_width: f32,
    /// Wheel and trackpad scroll multiplier, 0.1..5.
    pub terminal_scroll_speed: f32,
    pub zoom: f32,
    /// Color overrides by name, `#rrggbb` or `#rrggbbaa`.
    pub colors: BTreeMap<String, String>,
    pub pane_scrollbars: bool,
    /// Space between a terminal's edge and its text, in px: [x, y].
    pub terminal_padding: [f32; 2],
    pub terminal_opacity: f32,
    pub clipboard_write: bool,
    pub copy_on_select: bool,
    pub minimum_contrast: f32,
    /// Post agent attention and completion alerts as native OS notifications.
    pub desktop_notifications: bool,
    /// Also notify when an agent stops working (done/idle) while not focused.
    pub notify_on_done: bool,
    /// Withhold desktop toasts while the window is focused on that terminal.
    pub notify_only_when_unfocused: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            font_family: DEFAULT_FONT.into(),
            font_size: 14.0,
            font_weight: 400,
            font_weight_bold: 700,
            font_ligatures: false,
            terminal_rtl: false,
            terminal_line_height: 1.4,
            terminal_cell_width: 1.0,
            terminal_scroll_speed: 1.0,
            zoom: 1.0,
            colors: BTreeMap::new(),
            pane_scrollbars: true,
            terminal_padding: [12.0, 8.0],
            terminal_opacity: 1.0,
            clipboard_write: true,
            copy_on_select: true,
            minimum_contrast: 1.0,
            desktop_notifications: true,
            notify_on_done: true,
            notify_only_when_unfocused: true,
        }
    }
}

/// Resolved colors by name. Values are `#rrggbb` or `#rrggbbaa`.
pub type Theme = BTreeMap<String, String>;

fn resolve(overrides: &BTreeMap<String, String>) -> Theme {
    let hex = |c: u32| format!("#{c:06x}");
    let mut theme: Theme = [
        ("background", observed::SURFACE_TERMINAL),
        ("terminal_foreground", declared::TEXT_PRIMARY),
        ("cursor", declared::TEXT_PRIMARY),
        ("selection", observed::SURFACE_SELECTED),
        ("foreground", declared::TEXT_PRIMARY),
        ("muted", observed::TEXT_MUTED),
        ("accent", declared::ACCENT_ACTION),
        ("border", observed::BORDER),
        ("input", observed::SURFACE_HOVER),
        ("popover", observed::SURFACE_STATUS),
        ("raised", observed::SURFACE_HOVER),
        ("hover", observed::SURFACE_SELECTED),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), hex(v)))
    .collect();
    for (i, c) in ANSI.iter().enumerate() {
        theme.insert(format!("ansi{i}"), hex(*c));
    }
    theme.extend(overrides.iter().map(|(k, v)| (k.clone(), v.clone())));
    theme
}

pub fn parse_hex(s: &str) -> Option<Hsla> {
    let h = s.trim().trim_start_matches('#');
    let v = u32::from_str_radix(h, 16).ok()?;
    let (rgb, a) = match h.len() {
        6 => (v, 255),
        8 => (v >> 8, v & 255),
        _ => return None,
    };
    Some(
        Rgba {
            r: ((rgb >> 16) & 255) as f32 / 255.0,
            g: ((rgb >> 8) & 255) as f32 / 255.0,
            b: (rgb & 255) as f32 / 255.0,
            a: a as f32 / 255.0,
        }
        .into(),
    )
}

pub fn rgb(s: &str) -> Rgb {
    let h = s.trim().trim_start_matches('#');
    let v = u32::from_str_radix(&h[..h.len().min(6)], 16).unwrap_or(0xff00ff);
    Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

thread_local! {
    static CURRENT: RefCell<(Rc<Settings>, Rc<Theme>)> = RefCell::new({
        let settings = Settings::default();
        let theme = resolve(&settings.colors);
        (Rc::new(settings), Rc::new(theme))
    });
}

pub fn get() -> Rc<Settings> {
    CURRENT.with(|c| c.borrow().0.clone())
}

pub fn theme() -> Rc<Theme> {
    CURRENT.with(|c| c.borrow().1.clone())
}

pub fn color(name: &str) -> Hsla {
    theme().get(name).and_then(|v| parse_hex(v)).unwrap_or_else(gpui::red)
}

/// Installs new settings; returns whether anything changed.
pub fn set(settings: Settings) -> bool {
    CURRENT.with(|c| {
        if *c.borrow().0 == settings {
            return false;
        }
        let theme = resolve(&settings.colors);
        *c.borrow_mut() = (Rc::new(settings), Rc::new(theme));
        true
    })
}

pub fn home_path() -> PathBuf {
    app_home::dir().join("settings.json")
}

pub fn load_from(path: &Path) -> Settings {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Settings>(&text).ok())
        .map(|settings| settings.sanitized())
        .unwrap_or_default()
}

pub fn save_to(path: &Path, settings: &Settings) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("Couldn't create the settings folder: {error}"))?;
    }
    let json = serde_json::to_string_pretty(settings).map_err(|error| format!("Couldn't encode settings: {error}"))?;
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("settings.json");
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let temp = parent.join(format!(".{name}.sasori-{}-{}.tmp", std::process::id(), TMP_COUNTER.fetch_add(1, Ordering::Relaxed)));
    std::fs::write(&temp, json).map_err(|error| format!("Couldn't write settings: {error}"))?;
    std::fs::rename(&temp, path).map_err(|error| {
        let _ = std::fs::remove_file(&temp);
        format!("Couldn't replace settings: {error}")
    })
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(1);

impl Settings {
    fn sanitized(mut self) -> Self {
        self.font_size = if self.font_size.is_finite() { self.font_size.clamp(8.0, 32.0) } else { Settings::default().font_size };
        self.zoom = if self.zoom.is_finite() { self.zoom.clamp(0.5, 2.5) } else { 1.0 };
        self.terminal_scroll_speed = if self.terminal_scroll_speed.is_finite() { self.terminal_scroll_speed.clamp(0.1, 5.0) } else { 1.0 };
        self.terminal_opacity = if self.terminal_opacity.is_finite() { self.terminal_opacity.clamp(0.3, 1.0) } else { 1.0 };
        self.minimum_contrast = if self.minimum_contrast.is_finite() { self.minimum_contrast.clamp(1.0, 21.0) } else { 1.0 };
        self.font_family = if self.font_family.trim().is_empty() { DEFAULT_FONT.into() } else { self.font_family.clone() };
        self
    }
}

/// Loads preferences from the app home, falling back to defaults.
pub fn load_home() {
    set(load_from(&home_path()));
}

pub fn save_home(settings: &Settings) -> Result<(), String> {
    let sanitized = settings.clone().sanitized();
    save_to(&home_path(), &sanitized)
}

pub fn zoom() -> f32 {
    get().zoom
}

pub fn font_size() -> f32 {
    get().font_size * zoom()
}

static FONTS: Mutex<Option<std::collections::HashSet<String>>> = Mutex::new(None);

pub fn note_fonts(names: Vec<String>) {
    *FONTS.lock().unwrap() = Some(names.into_iter().map(|n| n.to_lowercase()).collect());
}

/// Fonts added while running, which would reshape text; Sasori adds none yet.
pub fn fonts_added() -> u64 {
    0
}

/// The terminal font, or the bundled default when this machine lacks it:
/// the platform's own fallback is proportional and breaks the grid.
pub fn terminal_font() -> String {
    let family = get().font_family.clone();
    match FONTS.lock().unwrap().as_ref() {
        Some(have) if !have.contains(&family.to_lowercase()) => DEFAULT_FONT.into(),
        _ => family,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_round_trip_and_fill_missing_fields_with_defaults() {
        let dir = crate::test_tmp().join(format!("sasori-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("settings.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, r#"{"font_size": 99, "copy_on_select": false, "terminal_opacity": 0.8}"#).unwrap();
        let loaded = load_from(&path);
        assert_eq!(loaded.font_size, 32.0, "invalid sizes are clamped");
        assert!(!loaded.copy_on_select);
        assert_eq!(loaded.terminal_opacity, 0.8);
        assert_eq!(loaded.font_family, DEFAULT_FONT);
        assert!(loaded.desktop_notifications, "notification defaults apply to old settings files");
        assert!(loaded.notify_on_done);
        assert!(loaded.notify_only_when_unfocused);
        assert!(save_to(&path, &loaded).is_ok());
        assert_eq!(load_from(&path), loaded);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
