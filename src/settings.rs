//! What the inherited terminal reads: fonts, padding and colors. Replaces
//! herdr-app's settings, themes and layouts.

use crate::theme::{declared, observed};
use crate::vt::Rgb;
use gpui::{Hsla, Rgba};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Mutex;

/// Bundled (OFL), so the grid never falls back to a proportional font.
pub const DEFAULT_FONT: &str = "JetBrains Mono";
/// The design's terminal font (gap G14), used when the system has it.
const DESIGN_FONT: &str = "Cascadia Code";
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

#[derive(Clone, Debug, PartialEq)]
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
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            font_family: DESIGN_FONT.into(),
            font_size: 13.0,
            font_weight: 400,
            font_weight_bold: 700,
            font_ligatures: false,
            terminal_rtl: false,
            terminal_line_height: 1.0,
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

/// Installs new settings; returns whether anything changed. Only tests change
/// them until preferences exist.
#[cfg(test)]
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
