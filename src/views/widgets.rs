//! Small drawing helpers shared by the shell's parts.

use crate::theme::{declared, observed};
use gpui::{prelude::FluentBuilder as _, *};
use sasori_domain::{AgentState, AgentStatus};

pub fn color(value: u32) -> Hsla {
    rgb(value).into()
}

fn status_color(state: &AgentState) -> u32 {
    match state {
        AgentState::Working => observed::STATUS_WORKING,
        AgentState::Blocked => observed::STATUS_BLOCKED,
        AgentState::Done => observed::STATUS_DONE,
        AgentState::Failed => declared::STATUS_ERROR,
        AgentState::Idle | AgentState::Other(_) => observed::STATUS_IDLE,
    }
}

/// A filled dot for a reporting program, a ring for one that never reported.
pub fn status_dot(status: Option<&AgentStatus>) -> Div {
    let dot = div().flex_none().size(px(7.0)).rounded_full();
    match status {
        Some(status) => dot.bg(color(status_color(&status.state))),
        None => dot.border_1().border_color(color(observed::STATUS_IDLE)),
    }
}

/// The word shown beside a terminal that needs the person.
pub fn attention(status: Option<&AgentStatus>) -> Option<(&'static str, Hsla)> {
    match status.map(|s| &s.state)? {
        AgentState::Blocked => Some(("needs input", color(observed::STATUS_BLOCKED))),
        AgentState::Failed => Some(("error", color(declared::STATUS_ERROR))),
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
        .flex_none()
        .px(px(10.0))
        .py(px(3.0))
        .rounded(px(declared::RADIUS_CONTROL))
        .border_1()
        .border_color(color(observed::BORDER))
        .text_color(color(if enabled { declared::TEXT_PRIMARY } else { observed::TEXT_MUTED }))
        .when(enabled, |d| {
            d.cursor_pointer().hover(|d| d.bg(color(observed::SURFACE_HOVER))).on_click(on_click)
        })
        .child(label)
}
