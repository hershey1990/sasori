//! Small drawing helpers shared by the shell's parts.

use crate::theme::{radius, role};
use gpui::{prelude::FluentBuilder as _, *};
use sasori_domain::{AgentState, AgentStatus};
use std::time::Duration;

const SPINNER_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><path d="M8 2.5A5.5 5.5 0 1 1 2.5 8" fill="none" stroke="black" stroke-width="1.8" stroke-linecap="round"/></svg>"#;

pub fn color(value: u32) -> Hsla {
    rgb(value).into()
}

/// Dim the app behind a modal without hiding it. RGBA hex is RRGGBBAA.
pub fn scrim() -> Hsla {
    rgba(0x00000080).into()
}

fn status_color(state: &AgentState) -> u32 {
    match state {
        AgentState::Working => role::STATUS_WORKING,
        AgentState::Blocked => role::STATUS_BLOCKED,
        AgentState::Done => role::STATUS_DONE,
        AgentState::Failed => role::STATUS_ERROR,
        AgentState::Idle | AgentState::Other(_) => role::STATUS_IDLE,
    }
}

pub fn status_dot_sized(status: Option<&AgentStatus>, size: f32) -> AnyElement {
    if status.is_some_and(|status| matches!(status.state, AgentState::Working)) {
        let spinner = svg()
            .data(SPINNER_SVG)
            .size(px(size))
            .text_color(color(status_color(&AgentState::Working)))
            .with_timed_transformation(TimedTransformation::rotation(
                Duration::from_millis(900),
                Transformation::default(),
            ));
        return div()
            .flex_none()
            .size(px(size))
            .flex()
            .items_center()
            .justify_center()
            .child(spinner)
            .into_any_element();
    }
    let dot = div().flex_none().size(px(size)).rounded_full();
    match status {
        Some(status) => dot.bg(color(status_color(&status.state))),
        None => dot.border_1().border_color(color(role::BORDER_STRONG)),
    }
    .into_any_element()
}

/// A filled dot for a reporting program, a spinning ring while it works, and a
/// ring for one that never reported.
pub fn status_dot(status: Option<&AgentStatus>) -> AnyElement {
    status_dot_sized(status, 7.0)
}

/// The word shown beside a terminal that needs the person.
pub fn attention(status: Option<&AgentStatus>) -> Option<(&'static str, Hsla)> {
    match status.map(|s| &s.state)? {
        AgentState::Blocked => Some(("needs input", color(role::STATUS_BLOCKED))),
        AgentState::Failed => Some(("error", color(role::STATUS_ERROR))),
        _ => None,
    }
}

/// A text button; a disabled one neither hovers nor clicks.
pub fn button(
    id: &'static str,
    label: impl Into<gpui::SharedString>,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .flex_none()
        .px(px(12.0))
        .py(px(4.0))
        .rounded(px(radius::CONTROL))
        .border_1()
        .border_color(color(role::BORDER))
        .text_color(color(if enabled { role::TEXT } else { role::TEXT_MUTED }))
        .when(enabled, |d| {
            d.cursor_pointer().hover(|d| d.bg(color(role::SURFACE_HOVER))).on_click(on_click)
        })
        .child(label)
}

/// Corners for content that reaches the edge of a `panel`, inside its border.
pub const PANEL_INNER_RADIUS: f32 = radius::PANEL - 1.0;

/// A rounded surface on the window. GPUI clips to rectangles, so a child that
/// paints its own background must round its corners or stay clear of them.
pub fn panel() -> Div {
    div()
        .relative()
        .flex()
        .flex_col()
        .min_w_0()
        .min_h_0()
        .h_full()
        .rounded(px(radius::PANEL))
        .border_1()
        .border_color(color(role::BORDER))
        .bg(color(role::SURFACE_PANEL))
}
