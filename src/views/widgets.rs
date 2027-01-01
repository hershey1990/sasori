//! Small drawing helpers shared by the shell's parts.

use crate::theme::{UI_FONT, radius, role, type_scale};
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

/// The side of a control that stands alone, such as a button in a header.
pub const CONTROL_SIZE: f32 = 28.0;

/// A ring inside the element, so showing it never moves the layout.
fn focus_ring(tone: u32) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: color(tone),
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(0.0),
        spread_radius: px(1.5),
        inset: true,
    }]
}

/// What every clickable element shares: the pointer, a place in the Tab order
/// and a visible focus. A click leaves the keyboard where it was, so the
/// terminal or the field being typed in keeps it; Tab is what moves it.
pub trait Control: StatefulInteractiveElement + Styled + Sized {
    fn control(self) -> Self {
        self.cursor_pointer()
            .tab_index(0)
            .focus_visible(|style| style.shadow(focus_ring(role::ACCENT)))
            .active(|style| style.bg(color(role::SURFACE_SELECTED)))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
    }

    /// Name the control on hover, with the keys that do the same.
    fn hint(self, label: impl Into<SharedString>, keys: impl Into<SharedString>) -> Self {
        let (label, keys) = (label.into(), keys.into());
        self.tooltip(move |_, cx| cx.new(|_| Hint { label: label.clone(), keys: keys.clone() }).into())
    }
}

impl Control for Stateful<Div> {}

struct Hint {
    label: SharedString,
    keys: SharedString,
}

impl Render for Hint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(radius::CONTROL))
            .border_1()
            .border_color(color(role::BORDER))
            .bg(color(role::SURFACE_RAISED))
            .shadow_md()
            .font_family(UI_FONT)
            .text_size(px(type_scale::SM))
            .text_color(color(role::TEXT))
            .child(self.label.clone())
            .when(!self.keys.is_empty(), |hint| hint.child(div().text_color(color(role::TEXT_MUTED)).child(self.keys.clone())))
    }
}

fn button_base(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let id = id.into();
    div()
        .id(id.clone())
        .debug_selector(move || id.to_string())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(CONTROL_SIZE))
        .px(px(12.0))
        .rounded(px(radius::CONTROL))
        .border_1()
        .border_color(color(role::BORDER))
        .whitespace_nowrap()
        .when(enabled, |button| button.control().on_click(on_click))
        .when(!enabled, |button| button.text_color(color(role::TEXT_DISABLED)))
        .child(label.into())
}

/// The everyday button. A disabled one neither hovers, clicks nor takes focus.
pub fn button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    button_base(id, label, enabled, on_click).when(enabled, |button| {
        button
            .bg(color(role::SURFACE_HOVER))
            .text_color(color(role::TEXT))
            .hover(|style| style.bg(color(role::SURFACE_SELECTED)))
            .active(|style| style.bg(color(role::BORDER)))
    })
}

/// The one action a dialog or panel is for.
pub fn primary_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    button_base(id, label, enabled, on_click).font_weight(FontWeight::MEDIUM).when(enabled, |button| {
        button
            .border_color(color(role::ACCENT))
            .bg(color(role::ACCENT))
            .text_color(color(role::ACCENT_TEXT))
            .hover(|style| style.bg(color(role::ACCENT_HOVER)))
            .active(|style| style.bg(color(role::ACCENT_PRESSED)))
            // The usual ring is the button's own color.
            .focus_visible(|style| style.border_color(color(role::TEXT)).shadow(focus_ring(role::ACCENT_TEXT)))
    })
}

/// Confirms something that loses work or ends a process.
pub fn danger_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    button_base(id, label, enabled, on_click).when(enabled, |button| {
        button
            .border_color(color(role::DANGER_BORDER))
            .bg(color(role::ERROR_BG))
            .text_color(color(role::STATUS_ERROR))
            .hover(|style| style.bg(color(role::DANGER_HOVER)))
            .active(|style| style.bg(color(role::ERROR_BG)))
    })
}

/// A square button with only an icon; `hint` names it on hover.
pub fn icon_button(
    id: impl Into<SharedString>,
    icon: Svg,
    hint: impl Into<SharedString>,
    keys: impl Into<SharedString>,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let id = id.into();
    div()
        .id(id.clone())
        .debug_selector(move || id.to_string())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(CONTROL_SIZE))
        .rounded(px(radius::CONTROL))
        .hint(hint, keys)
        .when(enabled, |button| button.control().hover(|style| style.bg(color(role::SURFACE_HOVER))).on_click(on_click))
        .child(icon.text_color(color(if enabled { role::TEXT_SECONDARY } else { role::TEXT_DISABLED })))
}

/// An on/off setting. It is light, not lime: being on is a state, not an action.
pub fn switch(id: impl Into<SharedString>, on: bool, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Stateful<Div> {
    let id = id.into();
    div()
        .id(id.clone())
        .debug_selector(move || id.to_string())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(44.0))
        .h(px(CONTROL_SIZE))
        .rounded(px(radius::CONTROL))
        .control()
        .hover(|style| style.bg(color(role::SURFACE_HOVER)))
        .on_click(on_click)
        .child(
            div()
                .flex()
                .items_center()
                .w(px(32.0))
                .h(px(18.0))
                .p(px(2.0))
                .rounded_full()
                .border_1()
                .when(on, |track| track.justify_end().border_color(color(role::TEXT)).bg(color(role::TEXT)))
                .when(!on, |track| track.border_color(color(role::BORDER_STRONG)))
                .child(div().size(px(12.0)).rounded_full().bg(color(if on { role::SURFACE_APP } else { role::TEXT_MUTED }))),
        )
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
