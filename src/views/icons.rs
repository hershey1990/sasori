//! Small monochrome sidebar icons, painted from our own SVG masks so they are
//! tinted by the semantic theme colors in `theme.rs`.

use gpui::{prelude::*, *};
use std::sync::{Arc, OnceLock};

pub const SEARCH: &[u8] = include_bytes!("../../assets/icons/sidebar/search.svg");
pub const LIST: &[u8] = include_bytes!("../../assets/icons/sidebar/list.svg");
pub const PLUS: &[u8] = include_bytes!("../../assets/icons/sidebar/plus.svg");
pub const FOLDER_PLUS: &[u8] = include_bytes!("../../assets/icons/sidebar/folder-plus.svg");
pub const REFRESH: &[u8] = include_bytes!("../../assets/icons/sidebar/refresh.svg");
pub const CHECK: &[u8] = include_bytes!("../../assets/icons/sidebar/check.svg");
pub const CHEVRON_DOWN: &[u8] = include_bytes!("../../assets/icons/sidebar/chevron-down.svg");
pub const CHEVRON_RIGHT: &[u8] = include_bytes!("../../assets/icons/sidebar/chevron-right.svg");
pub const CODEX: &[u8] = include_bytes!("../../assets/icons/sidebar/codex.svg");
pub const ANTIGRAVITY: &[u8] = include_bytes!("../../assets/icons/sidebar/antigravity.svg");
pub const STAR: &[u8] = include_bytes!("../../assets/icons/sidebar/star.svg");
pub const PI: &[u8] = include_bytes!("../../assets/icons/sidebar/pi.svg");
pub const DOC: &[u8] = include_bytes!("../../assets/icons/sidebar/doc.svg");
pub const ROBOT: &[u8] = include_bytes!("../../assets/icons/sidebar/robot.svg");
pub const TERMINAL: &[u8] = include_bytes!("../../assets/icons/sidebar/terminal.svg");
pub const GEAR: &[u8] = include_bytes!("../../assets/icons/sidebar/gear.svg");
pub const PANE_SPLIT: &[u8] = include_bytes!("../../assets/icons/sidebar/pane-split.svg");
pub const PANE_MORE: &[u8] = include_bytes!("../../assets/icons/sidebar/pane-more.svg");
pub const PANEL_LEFT: &[u8] = include_bytes!("../../assets/icons/sidebar/panel-left.svg");
pub const BRANCH: &[u8] = include_bytes!("../../assets/icons/sidebar/branch.svg");
pub const WIN_MINIMIZE: &[u8] = include_bytes!("../../assets/icons/sidebar/win-minimize.svg");
pub const WIN_MAXIMIZE: &[u8] = include_bytes!("../../assets/icons/sidebar/win-maximize.svg");
pub const WIN_CLOSE: &[u8] = include_bytes!("../../assets/icons/sidebar/win-close.svg");
pub const FOLDER: &[u8] = include_bytes!("../../assets/icons/files/folder.svg");
pub const FILE: &[u8] = include_bytes!("../../assets/icons/files/file.svg");
pub const RUST: &[u8] = include_bytes!("../../assets/icons/files/rust.svg");
pub const EXTERNAL: &[u8] = include_bytes!("../../assets/icons/files/external.svg");

pub fn icon(data: &'static [u8], width: f32, height: f32, color: Hsla) -> Svg {
    svg().data(data).w(px(width)).h(px(height)).flex_none().text_color(color)
}

/// OpenCode's block mark is two-tone in the design, so it is a small colored
/// raster rather than a theme-tinted SVG mask. Decoded once for every row.
static OPENCODE_IMAGE: OnceLock<Arc<Image>> = OnceLock::new();

pub fn opencode_image() -> Arc<Image> {
    OPENCODE_IMAGE
        .get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Png, include_bytes!("../../assets/icons/sidebar/opencode.png").to_vec())))
        .clone()
}

static SASORI_MARK: OnceLock<Arc<Image>> = OnceLock::new();

/// The Sasori mark used in place of the old title text.
pub fn sasori_mark() -> Arc<Image> {
    SASORI_MARK
        .get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Png, include_bytes!("../../assets/icons/sasori-mark.png").to_vec())))
        .clone()
}
