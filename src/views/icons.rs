//! Small monochrome sidebar icons, painted from our own SVG masks so they are
//! tinted by the semantic theme colors in `theme.rs`.

use gpui::{prelude::*, *};

pub const SEARCH: &[u8] = include_bytes!("../../assets/icons/sidebar/search.svg");
pub const LIST: &[u8] = include_bytes!("../../assets/icons/sidebar/list.svg");
pub const PLUS: &[u8] = include_bytes!("../../assets/icons/sidebar/plus.svg");
pub const CARET_DOWN: &[u8] = include_bytes!("../../assets/icons/sidebar/caret-down.svg");
pub const CARET_RIGHT: &[u8] = include_bytes!("../../assets/icons/sidebar/caret-right.svg");
pub const DIAMOND: &[u8] = include_bytes!("../../assets/icons/sidebar/diamond.svg");
pub const FOLDER: &[u8] = include_bytes!("../../assets/icons/sidebar/folder.svg");
pub const STAR: &[u8] = include_bytes!("../../assets/icons/sidebar/star.svg");
pub const OPENCODE: &[u8] = include_bytes!("../../assets/icons/sidebar/opencode.svg");
pub const PI: &[u8] = include_bytes!("../../assets/icons/sidebar/pi.svg");
pub const DOC: &[u8] = include_bytes!("../../assets/icons/sidebar/doc.svg");
pub const ROBOT: &[u8] = include_bytes!("../../assets/icons/sidebar/robot.svg");
pub const TERMINAL: &[u8] = include_bytes!("../../assets/icons/sidebar/terminal.svg");
pub const GEAR: &[u8] = include_bytes!("../../assets/icons/sidebar/gear.svg");

pub fn icon(data: &'static [u8], width: f32, height: f32, color: Hsla) -> Svg {
    svg().data(data).w(px(width)).h(px(height)).flex_none().text_color(color)
}
