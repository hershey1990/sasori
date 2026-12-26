//! The window of Corte 1: the terminals the core runs, one of them attached,
//! and where the connection stands. Views only draw and send input; the
//! session and the core calls run off the UI thread.

use super::widgets::{attention, button, color, status_dot};
use crate::action::ShellAction;
use crate::terminal::{TerminalEvent, TerminalView};
use crate::theme::{self, declared, observed};
use gpui::{prelude::FluentBuilder as _, *};
use sasori_domain::{Change, ConnectionState, Terminal, TerminalId, TerminalStore};
use sasori_protocol::{Core, Session, SessionEvent};
use serde_json::json;
use std::ops::Range;
use std::sync::Arc;

/// Only a hint: the view fits the terminal to its pane before attaching.
const SIZE_HINT: (u16, u16) = (120, 40);

struct Attached {
    id: TerminalId,
    view: Entity<TerminalView>,
    _events: Subscription,
}

pub struct Shell {
    session: Option<Session>,
    connection: ConnectionState,
    core: Option<Arc<Core>>,
    store: TerminalStore,
    selected: Option<TerminalId>,
    attached: Option<Attached>,
    notice: Option<SharedString>,
    creating: bool,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
}

impl Shell {
    pub fn new(session: Option<Session>, events: async_channel::Receiver<SessionEvent>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(first) = events.recv().await {
                // A burst of events is applied as one frame.
                let mut batch = vec![first];
                while let Ok(event) = events.try_recv() {
                    batch.push(event);
                }
                let applied = this.update_in(cx, |this, window, cx| {
                    for event in batch {
                        this.apply(event, window, cx);
                    }
                });
                if applied.is_err() {
                    break;
                }
            }
        })
        .detach();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Shell {
            session,
            connection: ConnectionState::Connecting,
            core: None,
            store: TerminalStore::default(),
            selected: None,
            attached: None,
            notice: None,
            creating: false,
            scroll: UniformListScrollHandle::new(),
            focus,
        }
    }

    pub fn apply(&mut self, event: SessionEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            SessionEvent::State(state) => self.connection = state,
            SessionEvent::Connected(core) => {
                self.core = Some(core.clone());
                if let Some(attached) = &self.attached {
                    attached.view.update(cx, |view, cx| view.reattach(core, cx));
                }
            }
            SessionEvent::Reset(terminals) => {
                self.store.reset(terminals);
                self.publish_live();
                let keep = self.selected.clone().filter(|id| self.store.contains(id));
                match keep.or_else(|| self.store.get(0).map(|t| t.id.clone())) {
                    Some(id) => self.select(id, window, cx),
                    None => self.deselect(cx),
                }
            }
            SessionEvent::Upsert(terminal) => {
                let id = terminal.id.clone();
                // A terminal restarted by the core may list the same fields as
                // before; its lost pane still has to attach to the new shell.
                self.retry_attach_if_needed(&id, cx);
                match self.store.upsert(terminal) {
                    Some(Change::Inserted(_)) => {
                        self.publish_live();
                        if self.selected.is_none() || (self.selected.as_ref() == Some(&id) && self.attached.is_none()) {
                            self.select(id, window, cx);
                        }
                    }
                    Some(_) => {}
                    None => return,
                }
            }
            SessionEvent::Removed(id) => {
                // The attached view stays, showing how its program ended.
                if self.store.remove(&id).is_none() {
                    return;
                }
                self.publish_live();
            }
        }
        cx.notify();
    }

    /// Lets `t7` in terminal output link to a live terminal.
    fn publish_live(&self) {
        let ids = (0..self.store.len()).filter_map(|i| self.store.get(i)).map(|t| t.id.as_str().to_owned()).collect();
        crate::terminal::set_live_terminals(ids);
    }

    fn deselect(&mut self, cx: &App) {
        self.selected = None;
        self.detach(cx);
    }

    /// Stops the core streaming a view that leaves the screen.
    fn detach(&mut self, cx: &App) {
        if let Some(old) = self.attached.take() {
            old.view.read(cx).detach();
        }
    }

    /// Shows `id`, attaching to it while there's a connection.
    pub fn select(&mut self, id: TerminalId, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = Some(id.clone());
        if let Some(row) = self.store.position(&id) {
            self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
        }
        cx.notify();
        if let Some(attached) = self.attached.as_ref().filter(|a| a.id == id) {
            if self.connection.can_act()
                && let Some(core) = self.core.clone()
            {
                attached.view.update(cx, |view, cx| view.reattach_if_needed(core, cx));
            }
            attached.view.read(cx).focus_handle().clone().focus(window, cx);
            return;
        }
        self.detach(cx);
        let Some(core) = self.core.clone().filter(|_| self.connection.can_act()) else { return };
        let address = id.as_str().to_owned();
        let view = cx.new(|cx| TerminalView::attach(core, address, SIZE_HINT, cx));
        let events = cx.subscribe_in(&view, window, |this, _, event: &TerminalEvent, window, cx| this.terminal_event(event, window, cx));
        view.read(cx).focus_handle().clone().focus(window, cx);
        self.attached = Some(Attached { id, view, _events: events });
    }

    fn terminal_event(&mut self, event: &TerminalEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            TerminalEvent::Notice { title, body } => {
                self.notice = Some(format!("{title}: {body}").into());
                cx.notify();
            }
            TerminalEvent::Link(click) => {
                if let Some(target) = &click.native {
                    crate::links::open(target);
                }
            }
            TerminalEvent::Peek(address) => {
                let id = TerminalId::new(address.clone());
                if self.store.contains(&id) {
                    self.select(id, window, cx);
                }
            }
            TerminalEvent::TitleChanged
            | TerminalEvent::SelectionChanged
            | TerminalEvent::ScrollChanged
            | TerminalEvent::Ended
            | TerminalEvent::ContextMenu(_) => {}
        }
    }

    /// Starts the machine's own shell in a new terminal and shows it.
    fn new_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone().filter(|_| self.can_create()) else { return };
        self.creating = true;
        self.notice = None;
        let display = crate::terminal::initial_display(window);
        let cwd = std::env::home_dir().map(|h| h.to_string_lossy().into_owned());
        let run = cx.background_executor().spawn(async move {
            core.run(Vec::new(), cwd, json!({"sasori.created": "true"}), None, Some(SIZE_HINT), display)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = run.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.creating = false;
                match result {
                    Ok(address) => this.select(TerminalId::new(address), window, cx),
                    Err(e) => this.notice = Some(format!("Couldn't start a terminal: {e:#}").into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn can_create(&self) -> bool {
        self.connection.can_act() && !self.creating
    }

    fn on_action(&mut self, action: &ShellAction, window: &mut Window, cx: &mut Context<Self>) {
        let view = self.attached.as_ref().map(|a| a.view.clone());
        match (action.id(), view) {
            ("terminal.new", _) => self.new_terminal(window, cx),
            // Without a selection, the keys go to the program.
            ("terminal.copy", Some(view)) => {
                if !view.update(cx, |view, cx| view.copy(cx)) {
                    cx.propagate();
                }
            }
            ("terminal.paste", Some(view)) => view.update(cx, |view, cx| view.paste(cx)),
            ("terminal.paste_image", Some(view)) => view.update(cx, |view, cx| view.paste_image(cx)),
            ("terminal.search", Some(view)) => view.update(cx, |view, cx| view.open_search(window, cx)),
            _ => cx.propagate(),
        }
    }

    fn retry(&mut self) {
        if let Some(session) = &self.session {
            session.retry_now();
        }
    }

    /// Retries a lost or ended attached terminal once the core has it again.
    fn retry_attach_if_needed(&mut self, id: &TerminalId, cx: &mut Context<Self>) {
        if !self.connection.can_act() {
            return;
        }
        let Some(core) = self.core.clone() else { return };
        if let Some(attached) = self.attached.as_ref().filter(|a| &a.id == id) {
            attached.view.update(cx, |view, cx| view.reattach_if_needed(core, cx));
        }
    }

    fn selected_terminal(&self) -> Option<&Terminal> {
        self.store.get(self.store.position(self.selected.as_ref()?)?)
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(theme::SIDEBAR_WIDTH))
            .h_full()
            .bg(color(observed::SURFACE_SHELL))
            .border_r_1()
            .border_color(color(observed::BORDER))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(theme::HEADER_HEIGHT))
                    .px(px(declared::SPACE_8 + declared::SPACE_4))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Sasori"))
                    .child(button("new-terminal", "+", self.can_create(), cx.listener(|this, _, window, cx| this.new_terminal(window, cx)))),
            )
            .child(
                div()
                    .px(px(declared::SPACE_8 + declared::SPACE_4))
                    .py(px(declared::SPACE_4))
                    .text_size(px(theme::UI_SMALL))
                    .text_color(color(observed::TEXT_MUTED))
                    .child("TERMINALS"),
            )
            .child(
                uniform_list("terminals", self.store.len(), cx.processor(|this, range: Range<usize>, _, cx| this.rows(range, cx)))
                    .track_scroll(&self.scroll)
                    .flex_1()
                    .min_h_0(),
            )
    }

    fn rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        range
            .filter_map(|row| self.store.get(row).map(|terminal| (row, terminal)))
            .map(|(row, terminal)| {
                let selected = self.selected.as_ref() == Some(&terminal.id);
                let id = terminal.id.clone();
                let detail = match terminal.id.machine() {
                    Some(machine) => format!("{machine} · {}", terminal.folder()),
                    None => terminal.folder().to_owned(),
                };
                div()
                    .id(("terminal-row", row))
                    .h(px(theme::ROW_HEIGHT))
                    .w_full()
                    .px(px(declared::SPACE_8))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| this.select(id.clone(), window, cx)))
                    .child(
                        div()
                            .size_full()
                            .flex()
                            .items_center()
                            .gap(px(declared::SPACE_8))
                            .px(px(declared::SPACE_8))
                            .rounded(px(declared::RADIUS_CONTROL))
                            .when(selected, |d| d.bg(color(observed::SURFACE_SELECTED)))
                            .when(!selected, |d| d.hover(|d| d.bg(color(observed::SURFACE_HOVER))))
                            .child(status_dot(terminal.status.as_ref()))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().truncate().child(terminal.label().to_owned()))
                                    .child(div().truncate().text_size(px(theme::UI_SMALL)).text_color(color(observed::TEXT_MUTED)).child(detail)),
                            )
                            .children(attention(terminal.status.as_ref()).map(|(word, tone)| {
                                div().flex_none().text_size(px(theme::UI_SMALL)).text_color(tone).child(word)
                            })),
                    )
            })
            .collect()
    }

    /// Nothing when connected.
    fn banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let (text, tone, retry) = match &self.connection {
            ConnectionState::Connected { .. } => return None,
            ConnectionState::Connecting => ("Connecting to herdr-core…".to_owned(), observed::TEXT_SECONDARY, None),
            ConnectionState::Reconnecting { reason, attempt, retry_secs } => {
                (format!("{reason} Retrying in {retry_secs}s (attempt {attempt})."), observed::STATUS_WORKING, Some("Retry now"))
            }
            ConnectionState::Stopped => ("herdr-core is stopped.".to_owned(), observed::STATUS_WORKING, Some("Start core")),
            ConnectionState::NoCore => (
                "herdr-core isn't installed. Install it from herdr.dev; Sasori connects on its own.".to_owned(),
                observed::STATUS_BLOCKED,
                Some("Retry now"),
            ),
            ConnectionState::UpdateRequired { message } => (message.clone(), declared::STATUS_ERROR, Some("Retry now")),
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(declared::SPACE_8))
                .px(px(declared::SPACE_16))
                .py(px(declared::SPACE_8))
                .bg(color(observed::SURFACE_STATUS))
                .border_b_1()
                .border_color(color(observed::BORDER))
                .child(div().flex_1().min_w_0().text_color(color(tone)).child(text))
                .when_some(retry, |d, label| d.child(button("retry", label, true, cx.listener(|this, _, _, _| this.retry())))),
        )
    }

    fn pane_header(&self) -> Option<Div> {
        let row = || {
            div()
                .flex()
                .items_center()
                .gap(px(declared::SPACE_8))
                .h(px(theme::HEADER_HEIGHT))
                .px(px(declared::SPACE_8 + declared::SPACE_4))
                .bg(color(observed::SURFACE_HEADER))
                .border_b_1()
                .border_color(color(observed::BORDER))
        };
        if let Some(t) = self.selected_terminal() {
            return Some(
                row()
                    .child(status_dot(t.status.as_ref()))
                    .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(t.label().to_owned()))
                    .child(div().min_w_0().truncate().text_color(color(observed::TEXT_MUTED)).child(t.cwd.clone()))
                    .children(t.status.as_ref().map(|s| {
                        div().flex_none().text_color(color(observed::TEXT_SECONDARY)).child(s.state.label().to_owned())
                    })),
            );
        }
        let attached = self.attached.as_ref()?;
        Some(row().text_color(color(observed::TEXT_MUTED)).child(attached.id.as_str().to_owned()).child("Not running"))
    }

    fn main_area(&self, cx: &mut Context<Self>) -> Div {
        let body = match &self.attached {
            Some(attached) => {
                attached.view.read(cx).mark_shown();
                div().flex_1().min_h_0().child(attached.view.clone().cached(StyleRefinement::default().size_full()))
            }
            None => {
                let text = if self.connection.can_act() && self.store.is_empty() {
                    "No terminals are running."
                } else {
                    "No terminal selected."
                };
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(declared::SPACE_8))
                    .child(div().text_color(color(observed::TEXT_MUTED)).child(text))
                    .child(button(
                        "empty-new-terminal",
                        "New terminal",
                        self.can_create(),
                        cx.listener(|this, _, window, cx| this.new_terminal(window, cx)),
                    ))
            }
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(color(observed::SURFACE_TERMINAL))
            .children(self.banner(cx))
            .children(self.pane_header())
            .child(body)
    }

    fn status_bar(&self, cx: &mut Context<Self>) -> Div {
        let summary = match self.store.len() {
            1 => "1 terminal".to_owned(),
            n => format!("{n} terminals"),
        };
        let connection = match &self.connection {
            ConnectionState::Connected { core_version } => format!("Local · herdr-core {core_version}"),
            ConnectionState::Connecting => "Connecting…".to_owned(),
            ConnectionState::Reconnecting { .. } => "Reconnecting…".to_owned(),
            ConnectionState::Stopped => "Core stopped".to_owned(),
            ConnectionState::NoCore => "No herdr-core".to_owned(),
            ConnectionState::UpdateRequired { .. } => "Update required".to_owned(),
        };
        div()
            .flex()
            .items_center()
            .gap(px(declared::SPACE_16))
            .h(px(theme::STATUS_HEIGHT))
            .px(px(declared::SPACE_8 + declared::SPACE_4))
            .bg(color(observed::SURFACE_STATUS))
            .border_t_1()
            .border_color(color(observed::BORDER))
            .text_size(px(theme::UI_SMALL))
            .text_color(color(observed::TEXT_SECONDARY))
            .child(summary)
            .child(div().flex_1().min_w_0().children(self.notice.clone().map(|notice| {
                div()
                    .id("notice")
                    .truncate()
                    .cursor_pointer()
                    .text_color(color(observed::STATUS_BLOCKED))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.notice = None;
                        cx.notify();
                    }))
                    .child(notice)
            })))
            .child(div().flex_none().child(connection))
    }
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::bench::count(&crate::bench::WINDOW);
        let _timed = crate::bench::timed(&crate::bench::WINDOW_US);
        crate::bench::frame_start();
        crate::terminal::next_frame();
        div()
            .key_context("Sasori")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::on_action))
            .size_full()
            .flex()
            .flex_col()
            .font_family(theme::UI_FONT)
            .text_size(px(theme::UI_SIZE))
            .text_color(color(declared::TEXT_PRIMARY))
            .child(div().flex().flex_1().min_h_0().child(self.sidebar(cx)).child(self.main_area(cx)))
            .child(self.status_bar(cx))
            .child(crate::bench::frame_end())
    }
}

#[cfg(test)]
mod tests {
    use super::Shell;
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use sasori_domain::{ConnectionState, Terminal, TerminalId};
    use sasori_protocol::SessionEvent;

    fn terminal(id: &str, title: &str) -> Terminal {
        Terminal {
            id: TerminalId::new(id),
            name: None,
            title: title.into(),
            program: "pwsh".into(),
            cwd: r"C:\src\sasori".into(),
            status: None,
        }
    }

    fn apply(shell: &Entity<Shell>, cx: &mut VisualTestContext, event: SessionEvent) {
        cx.update(|window, app| {
            shell.update(app, |shell, cx| shell.apply(event, window, cx));
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn connection_states_gate_creating_and_keep_selection(cx: &mut TestAppContext) {
        cx.update(gpui_base::init);
        let (_tx, events) = async_channel::unbounded();
        let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(None, events, window, cx));
        let core = crate::hc::offline();

        for state in [
            ConnectionState::Connecting,
            ConnectionState::NoCore,
            ConnectionState::Stopped,
            ConnectionState::UpdateRequired { message: "update the core".into() },
            ConnectionState::Reconnecting { reason: "lost".into(), attempt: 2, retry_secs: 4 },
        ] {
            apply(&shell, cx, SessionEvent::State(state.clone()));
            shell.read_with(cx, |shell, _| {
                assert_eq!(shell.connection, state);
                assert!(!shell.can_create(), "{state:?} must not allow creating a terminal");
            });
        }

        apply(&shell, cx, SessionEvent::Connected(core.clone()));
        apply(&shell, cx, SessionEvent::State(ConnectionState::Connected { core_version: "0.1.23".into() }));
        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.connection, ConnectionState::Connected { core_version: "0.1.23".into() });
            assert!(shell.core.is_some());
            assert!(shell.can_create());
        });

        apply(&shell, cx, SessionEvent::Reset(vec![terminal("t1", "one"), terminal("t2", "two")]));
        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.store.len(), 2);
            assert_eq!(shell.selected.as_ref().map(TerminalId::as_str), Some("t1"));
            assert_eq!(shell.attached.as_ref().map(|a| a.id.as_str()), Some("t1"));
        });

        apply(&shell, cx, SessionEvent::State(ConnectionState::Stopped));
        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.connection, ConnectionState::Stopped);
            assert!(!shell.can_create());
            // The pane stays visible while the core is stopped.
            assert_eq!(shell.selected.as_ref().map(TerminalId::as_str), Some("t1"));
            assert_eq!(shell.attached.as_ref().map(|a| a.id.as_str()), Some("t1"));
        });
    }

    #[gpui::test]
    fn reset_and_upsert_keep_or_advance_the_selection(cx: &mut TestAppContext) {
        cx.update(gpui_base::init);
        let (_tx, events) = async_channel::unbounded();
        let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(None, events, window, cx));
        let core = crate::hc::offline();
        apply(&shell, cx, SessionEvent::Connected(core));
        apply(&shell, cx, SessionEvent::State(ConnectionState::Connected { core_version: "0.1.23".into() }));

        apply(&shell, cx, SessionEvent::Reset(vec![terminal("t1", "one"), terminal("t2", "two")]));
        apply(&shell, cx, SessionEvent::Upsert(terminal("t2", "two updated")));
        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.selected.as_ref().map(TerminalId::as_str), Some("t1"));
            assert_eq!(shell.store.get(1).map(Terminal::label), Some("two updated"));
        });

        // A new terminal does not steal the selection.
        apply(&shell, cx, SessionEvent::Upsert(terminal("t3", "three")));
        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.store.len(), 3);
            assert_eq!(shell.selected.as_ref().map(TerminalId::as_str), Some("t1"));
        });

        // When the selected terminal disappears, the first remaining one wins.
        apply(&shell, cx, SessionEvent::Reset(vec![terminal("t2", "two"), terminal("t3", "three")]));
        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.selected.as_ref().map(TerminalId::as_str), Some("t2"));
            assert_eq!(shell.attached.as_ref().map(|a| a.id.as_str()), Some("t2"));
        });

        // An empty snapshot deselects and detaches.
        apply(&shell, cx, SessionEvent::Reset(Vec::new()));
        shell.read_with(cx, |shell, _| {
            assert!(shell.store.is_empty());
            assert!(shell.selected.is_none());
            assert!(shell.attached.is_none());
        });

        // The first terminal inserted into an empty store is selected.
        apply(&shell, cx, SessionEvent::Upsert(terminal("t4", "four")));
        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.selected.as_ref().map(TerminalId::as_str), Some("t4"));
            assert_eq!(shell.attached.as_ref().map(|a| a.id.as_str()), Some("t4"));
        });

        // Removing the selected terminal keeps its view showing the end.
        apply(&shell, cx, SessionEvent::Removed(TerminalId::new("t4")));
        shell.read_with(cx, |shell, _| {
            assert!(!shell.store.contains(&TerminalId::new("t4")));
            assert_eq!(shell.selected.as_ref().map(TerminalId::as_str), Some("t4"));
            assert_eq!(shell.attached.as_ref().map(|a| a.id.as_str()), Some("t4"));
        });
    }

    #[gpui::test]
    fn an_upsert_retries_an_attached_terminal_the_core_lost(cx: &mut TestAppContext) {
        cx.update(gpui_base::init);
        let (_tx, events) = async_channel::unbounded();
        let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(None, events, window, cx));
        let core = crate::hc::offline();
        apply(&shell, cx, SessionEvent::Connected(core));
        apply(&shell, cx, SessionEvent::State(ConnectionState::Connected { core_version: "0.1.23".into() }));
        apply(&shell, cx, SessionEvent::Reset(vec![terminal("t1", "one")]));
        shell.update(cx, |shell, cx| {
            let attached = shell.attached.as_ref().expect("t1 attached");
            attached.view.update(cx, |view, _| view.lost = true);
        });
        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                shell.apply(SessionEvent::Upsert(terminal("t1", "one")), window, cx);
                assert!(
                    !shell.attached.as_ref().expect("t1 still attached").view.read(cx).lost,
                    "an upsert for a lost terminal must retry its attach"
                );
            });
        });
    }

    #[gpui::test]
    fn a_snapshot_without_connection_selects_but_does_not_attach(cx: &mut TestAppContext) {
        cx.update(gpui_base::init);
        let (_tx, events) = async_channel::unbounded();
        let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(None, events, window, cx));
        apply(&shell, cx, SessionEvent::State(ConnectionState::Stopped));
        apply(&shell, cx, SessionEvent::Reset(vec![terminal("t1", "one"), terminal("t2", "two")]));
        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.selected.as_ref().map(TerminalId::as_str), Some("t1"));
            assert!(shell.attached.is_none());
            assert!(!shell.can_create());
        });
        shell.update(cx, |shell, cx| {
            assert!(shell.store.contains(&TerminalId::new("t1")));
            assert!(shell.store.contains(&TerminalId::new("t2")));
            cx.notify();
        });
    }
}
