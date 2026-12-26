//! Corte 2 workspace shell: project/machine sidebar, tabs, split panes, focus,
//! zoom, command palette, workspace document persistence and connection state.
//! Views only draw and send input; core calls and filesystem work run off the
//! UI thread through background tasks.

use super::widgets::{button, color, status_dot};
use crate::action::ShellAction;
use crate::services::GitInfo;
use crate::terminal::{TerminalEvent, TerminalView};
use crate::theme::{self, declared, observed};
use gpui::{prelude::FluentBuilder as _, *};
use gpui_base::input::{Input, InputEvent, InputState};
use sasori_domain::{
    Change, ConnectionState, PaneNode, SplitAxis, Tab, Terminal, TerminalId, TerminalStore, Workspace, WORKSPACE_DOC,
};
use sasori_protocol::{Core, Session, SessionEvent};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

const SIZE_HINT: (u16, u16) = (120, 40);
const SIDEBAR_ROW_HEIGHT: f32 = 32.0;
const TAB_BAR_HEIGHT: f32 = 38.0;
const FILES_PANEL_WIDTH: f32 = 240.0;
const NARROW_VIEWPORT: f32 = 1000.0;

struct Attached {
    view: Entity<TerminalView>,
    _events: Subscription,
}

struct PaletteState {
    input: Entity<InputState>,
    query: String,
    selected: usize,
}

struct ProjectPrompt {
    input: Entity<InputState>,
    error: Option<SharedString>,
}

#[derive(Clone)]
enum ConfirmClose {
    Pane {
        space_id: String,
        tab_id: String,
        pane_id: String,
        terminals: Vec<TerminalId>,
    },
    Tab {
        space_id: String,
        tab_id: String,
        terminals: Vec<TerminalId>,
    },
}

impl ConfirmClose {
    fn terminals(&self) -> &[TerminalId] {
        match self {
            Self::Pane { terminals, .. } | Self::Tab { terminals, .. } => terminals,
        }
    }
}

enum Prompt {
    AddProject(ProjectPrompt),
    Close(ConfirmClose),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MachineInfo {
    name: String,
    target: String,
    version: String,
}

#[derive(Clone, Debug)]
struct ProjectInfo {
    branch: Option<String>,
    worktree: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum SidebarRow {
    Machine { key: String, name: String, detail: String, projects: usize },
    Project { project_id: String, active: bool, agent_count: usize },
    Agent { terminal: TerminalId, depth: usize, has_children: bool },
    Empty { text: &'static str },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    NewTerminal,
    SplitRight,
    SplitDown,
    ClosePane,
    CloseTab,
    ToggleZoom,
    FocusNextPane,
    FocusPrevPane,
    NextTab,
    PrevTab,
    AddProject,
    ToggleFiles,
    Refresh,
}

impl Command {
    const ALL: &'static [Command] = &[
        Command::NewTerminal,
        Command::SplitRight,
        Command::SplitDown,
        Command::ClosePane,
        Command::CloseTab,
        Command::ToggleZoom,
        Command::FocusNextPane,
        Command::FocusPrevPane,
        Command::NextTab,
        Command::PrevTab,
        Command::AddProject,
        Command::ToggleFiles,
        Command::Refresh,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::NewTerminal => "New terminal",
            Self::SplitRight => "Split pane right",
            Self::SplitDown => "Split pane down",
            Self::ClosePane => "Close focused pane",
            Self::CloseTab => "Close current tab",
            Self::ToggleZoom => "Toggle pane zoom",
            Self::FocusNextPane => "Focus next pane",
            Self::FocusPrevPane => "Focus previous pane",
            Self::NextTab => "Next tab",
            Self::PrevTab => "Previous tab",
            Self::AddProject => "Add project folder",
            Self::ToggleFiles => "Toggle Files panel",
            Self::Refresh => "Refresh workspace",
        }
    }

    fn shortcut(self) -> &'static str {
        match self {
            Self::NewTerminal => "Ctrl+Shift+T",
            Self::SplitRight => "Ctrl+Shift+E",
            Self::SplitDown => "Ctrl+Shift+D",
            Self::ClosePane => "Ctrl+Shift+W",
            Self::CloseTab => "",
            Self::ToggleZoom => "Ctrl+Shift+Z",
            Self::FocusNextPane => "",
            Self::FocusPrevPane => "",
            Self::NextTab => "Ctrl+Tab",
            Self::PrevTab => "Ctrl+Shift+Tab",
            Self::AddProject => "",
            Self::ToggleFiles => "Ctrl+Shift+B",
            Self::Refresh => "",
        }
    }
}

struct PaneDrag {
    space_id: String,
    tab_id: String,
    split_id: String,
    index: usize,
    axis: SplitAxis,
    last: Point<Pixels>,
}

pub struct Shell {
    session: Option<Session>,
    connection: ConnectionState,
    core: Option<Arc<Core>>,
    store: TerminalStore,
    workspace: Workspace,
    workspace_version: u64,
    workspace_loaded: bool,
    doc_generation: u64,
    workspace_dirty: bool,
    saving_workspace: bool,
    remote_doc_pending: bool,
    views: HashMap<String, Attached>,
    last_focused_terminal: Option<String>,
    machines: Vec<MachineInfo>,
    project_info: HashMap<String, ProjectInfo>,
    info_generation: u64,
    sidebar_rows: Vec<SidebarRow>,
    sidebar_scroll: UniformListScrollHandle,
    notice: Option<SharedString>,
    creating: bool,
    palette: Option<PaletteState>,
    prompt: Option<Prompt>,
    tab_menu_open: bool,
    pane_drag: Option<PaneDrag>,
    focus: FocusHandle,
    _window_observers: Vec<Subscription>,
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
        let mut shell = Shell {
            session,
            connection: ConnectionState::Connecting,
            core: None,
            store: TerminalStore::default(),
            workspace: Workspace::default(),
            workspace_version: 0,
            workspace_loaded: false,
            doc_generation: 0,
            workspace_dirty: false,
            saving_workspace: false,
            remote_doc_pending: false,
            views: HashMap::new(),
            last_focused_terminal: None,
            machines: Vec::new(),
            project_info: HashMap::new(),
            info_generation: 0,
            sidebar_rows: Vec::new(),
            sidebar_scroll: UniformListScrollHandle::new(),
            notice: None,
            creating: false,
            palette: None,
            prompt: None,
            tab_menu_open: false,
            pane_drag: None,
            focus,
            _window_observers: Vec::new(),
        };
        shell._window_observers.push(cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.refresh_after_activation(window, cx);
            }
        }));
        shell
    }

    pub fn apply(&mut self, event: SessionEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            SessionEvent::State(state) => {
                let became_connected = !self.connection.can_act() && state.can_act();
                self.connection = state;
                if !self.connection.can_act() {
                    self.last_focused_terminal = None;
                } else if became_connected {
                    self.load_workspace(window, cx);
                    self.load_machines(window, cx);
                    self.sync_views(window, cx);
                }
            }
            SessionEvent::Connected(core) => {
                self.core = Some(core.clone());
                for attached in self.views.values() {
                    attached.view.update(cx, |view, cx| view.reattach_if_needed(core.clone(), cx));
                }
            }
            SessionEvent::Reset(terminals) => {
                self.store.reset(terminals);
                self.publish_live();
                if self.workspace_loaded {
                    if self.workspace.reconcile(&self.live_terminals()) {
                        self.persist_workspace(window, cx);
                    }
                }
                self.rebuild_sidebar();
            }
            SessionEvent::DocChanged(name) => {
                if name.is_empty() || name == WORKSPACE_DOC {
                    if self.saving_workspace || self.workspace_dirty {
                        self.remote_doc_pending = true;
                    } else {
                        self.load_workspace(window, cx);
                    }
                }
            }
            SessionEvent::Upsert(terminal) => {
                let id = terminal.id.clone();
                let old = self.store.position(&id).and_then(|row| self.store.get(row)).cloned();
                let structural = old.as_ref().is_none_or(|previous| {
                    previous.parent != terminal.parent
                        || previous.cwd != terminal.cwd
                        || previous.name != terminal.name
                        || previous.title != terminal.title
                        || previous.program != terminal.program
                });
                self.retry_attach_if_needed(&id, cx);
                match self.store.upsert(terminal) {
                    Some(Change::Inserted(_)) => self.publish_live(),
                    Some(_) => {}
                    None => {
                        if structural {
                            self.rebuild_sidebar();
                        }
                        self.sync_views(window, cx);
                        cx.notify();
                        return;
                    }
                }
                if self.workspace_loaded && structural {
                    if self.workspace.reconcile(&self.live_terminals()) {
                        self.persist_workspace(window, cx);
                    }
                    self.rebuild_sidebar();
                } else if self.workspace_loaded && old.is_none() {
                    self.rebuild_sidebar();
                } else if structural {
                    self.rebuild_sidebar();
                }
                self.sync_views(window, cx);
            }
            SessionEvent::Removed(id) => {
                self.store.remove(&id);
                self.publish_live();
                self.views.remove(id.as_str());
                if self.workspace_loaded {
                    if self.workspace.reconcile(&self.live_terminals()) {
                        self.persist_workspace(window, cx);
                    }
                }
                self.rebuild_sidebar();
                self.sync_views(window, cx);
            }
        }
        self.sync_views(window, cx);
        cx.notify();
    }

    fn live_terminals(&self) -> Vec<Terminal> {
        (0..self.store.len()).filter_map(|row| self.store.get(row)).cloned().collect()
    }

    fn publish_live(&self) {
        let ids = (0..self.store.len()).filter_map(|row| self.store.get(row)).map(|terminal| terminal.id.as_str().to_owned()).collect();
        crate::terminal::set_live_terminals(ids);
    }

    fn can_create(&self) -> bool {
        self.connection.can_act() && !self.creating
    }

    fn active_terminal(&self) -> Option<String> {
        self.workspace.active_terminal()
    }

    fn view_for(&self, address: &str) -> Option<Entity<TerminalView>> {
        self.views.get(address).map(|attached| attached.view.clone())
    }

    fn retry_attach_if_needed(&mut self, id: &TerminalId, cx: &mut Context<Self>) {
        if !self.connection.can_act() {
            return;
        }
        let Some(core) = self.core.clone() else { return };
        if let Some(attached) = self.views.get(id.as_str()) {
            attached.view.update(cx, |view, cx| view.reattach_if_needed(core, cx));
        }
    }

    /// Visible terminal addresses for the active tab (only the zoomed pane
    /// when a tab is zoomed).
    fn visible_terminals(&self) -> Vec<String> {
        let Some((_, tab)) = self.workspace.active_tab() else { return Vec::new() };
        tab.shown_root().terminals()
    }

    /// Attaches only the views the active tab shows and detaches the rest.
    fn sync_views(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let visible = self.visible_terminals();
        let stale: Vec<String> = self.views.keys().filter(|address| !visible.contains(address)).cloned().collect();
        for address in stale {
            if let Some(attached) = self.views.remove(&address) {
                attached.view.read(cx).detach();
            }
        }
        let active = self.active_terminal();
        if let Some(core) = self.core.clone().filter(|_| self.connection.can_act()) {
            for address in &visible {
                if let Some(attached) = self.views.get(address) {
                    attached.view.update(cx, |view, cx| view.reattach_if_needed(core.clone(), cx));
                } else {
                    let view = cx.new(|cx| TerminalView::attach(core.clone(), address.clone(), SIZE_HINT, cx));
                    let events = cx.subscribe_in(&view, window, |this, _, event: &TerminalEvent, window, cx| this.terminal_event(event, window, cx));
                    self.views.insert(address.clone(), Attached { view, _events: events });
                }
            }
        }
        if self.palette.is_none() && self.prompt.is_none() && self.last_focused_terminal != active {
            self.focus_active_terminal(window, cx);
        }
    }

    fn focus_active_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() || self.prompt.is_some() {
            return;
        }
        let active = self.active_terminal();
        if let Some(address) = &active
            && let Some(view) = self.views.get(address)
        {
            view.view.read(cx).focus_handle().clone().focus(window, cx);
        }
        self.last_focused_terminal = active;
    }

    fn restore_root_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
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
                    self.open_terminal(id, window, cx);
                }
            }
            TerminalEvent::TitleChanged
            | TerminalEvent::SelectionChanged
            | TerminalEvent::ScrollChanged
            | TerminalEvent::Ended
            | TerminalEvent::ContextMenu(_) => {}
        }
    }

    fn open_terminal(&mut self, id: TerminalId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(terminal) = self.store.position(&id).and_then(|row| self.store.get(row)).cloned() else { return };
        if self.workspace_loaded {
            self.workspace.ensure_terminal_visible(&terminal);
            self.last_focused_terminal = None;
            self.rebuild_sidebar();
            self.persist_workspace(window, cx);
            self.sync_views(window, cx);
            cx.notify();
        }
    }

    fn select_space(&mut self, space_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.select_space(space_id) {
            self.last_focused_terminal = None;
            self.rebuild_sidebar();
            self.persist_workspace(window, cx);
            self.sync_views(window, cx);
            cx.notify();
        }
    }

    fn select_tab(&mut self, space_id: &str, tab_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.select_tab(space_id, tab_id) {
            self.tab_menu_open = false;
            self.last_focused_terminal = None;
            self.rebuild_sidebar();
            self.persist_workspace(window, cx);
            self.sync_views(window, cx);
            cx.notify();
        }
    }

    fn focus_pane(&mut self, space_id: &str, tab_id: &str, pane_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.focus_pane(space_id, tab_id, pane_id) {
            self.last_focused_terminal = None;
            self.persist_workspace(window, cx);
            self.sync_views(window, cx);
            cx.notify();
        }
    }

    fn toggle_project(&mut self, project_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.toggle_project_collapsed(project_id) {
            self.rebuild_sidebar();
            self.persist_workspace(window, cx);
            cx.notify();
        }
    }

    fn toggle_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace.toggle_files_visible();
        self.persist_workspace(window, cx);
        cx.notify();
    }

    fn toggle_zoom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.toggle_zoom() {
            self.last_focused_terminal = None;
            self.persist_workspace(window, cx);
            self.sync_views(window, cx);
            cx.notify();
        }
    }

    fn focus_adjacent(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.focus_adjacent(forward) {
            self.last_focused_terminal = None;
            self.persist_workspace(window, cx);
            self.sync_views(window, cx);
            cx.notify();
        }
    }

    fn cycle_tab(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(space_id) = self.workspace.active_space_id() else { return };
        let Some(space) = self.workspace.space(&space_id) else { return };
        if space.tabs.len() < 2 {
            return;
        }
        let active = space.active_tab.as_deref().and_then(|id| space.tabs.iter().position(|tab| tab.id == id)).unwrap_or(0);
        let next = if forward { (active + 1) % space.tabs.len() } else { (active + space.tabs.len() - 1) % space.tabs.len() };
        let tab_id = space.tabs[next].id.clone();
        self.select_tab(&space_id, &tab_id, window, cx);
    }

    fn resize_focused_pane(&mut self, delta: f32, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.resize_focused_pane(delta) {
            self.persist_workspace(window, cx);
            cx.notify();
        }
    }

    fn active_space_folder(&self) -> Option<String> {
        self.workspace.active_space_ref().map(|space| space.folder.clone())
    }

    /// Starts the machine's own shell in a new tab of the active space.
    fn new_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone().filter(|_| self.can_create()) else { return };
        self.creating = true;
        self.notice = None;
        let display = crate::terminal::initial_display(window);
        let cwd = self
            .active_space_folder()
            .filter(|folder| !folder.trim().is_empty())
            .or_else(|| self.active_terminal().and_then(|address| self.store.position(&TerminalId::new(address)).and_then(|row| self.store.get(row)).map(|t| t.cwd.clone())).filter(|cwd| !cwd.trim().is_empty()))
            .or_else(|| std::env::home_dir().map(|home| home.to_string_lossy().into_owned()));
        let cwd_for_run = cwd.clone();
        let run = cx.background_executor().spawn(async move {
            core.run(Vec::new(), cwd_for_run, json!({"sasori.created": "true"}), None, Some(SIZE_HINT), display)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = run.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.creating = false;
                match result {
                    Ok(address) => {
                        if this.workspace_loaded {
                            if let Some((space_id, tab_id)) = this.workspace.tab_for_terminal(&address).map(|(space, tab)| (space.id.clone(), tab.id.clone())) {
                                this.workspace.select_tab(&space_id, &tab_id);
                            } else {
                                let space_id = if let Some(space) = this.workspace.active_space_id() {
                                    space
                                } else {
                                    let folder = cwd.clone().unwrap_or_default();
                                    let name = folder.rsplit(['/', '\\']).next().unwrap_or("workspace").to_owned();
                                    let (_, space) = this.workspace.add_project(&name, &folder, None);
                                    space
                                };
                                this.workspace.add_tab(&space_id, "", &address);
                                this.workspace.select_space(&space_id);
                            }
                            this.rebuild_sidebar();
                            this.persist_workspace(window, cx);
                        }
                        this.last_focused_terminal = None;
                        this.sync_views(window, cx);
                    }
                    Err(error) => this.notice = Some(format!("Couldn't start a terminal: {error:#}").into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn split_active(&mut self, axis: SplitAxis, window: &mut Window, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone().filter(|_| self.can_create()) else { return };
        let Some((space, tab)) = self.workspace.active_tab().map(|(space, tab)| (space.clone(), tab.clone())) else { return };
        let Some(target_pane) = tab.focused_pane_id() else { return };
        self.creating = true;
        self.notice = None;
        let display = crate::terminal::initial_display(window);
        let cwd = if space.folder.trim().is_empty() { tab.focused_terminal().and_then(|address| self.store.get(self.store.position(&TerminalId::new(address))?).map(|t| t.cwd.clone())) } else { Some(space.folder.clone()) };
        let run = cx.background_executor().spawn(async move {
            core.run(Vec::new(), cwd, json!({"sasori.created": "true"}), None, Some(SIZE_HINT), display)
        });
        let space_id = space.id.clone();
        let tab_id = tab.id.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = run.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.creating = false;
                match result {
                    Ok(address) => {
                        if this.workspace_loaded {
                            if this.workspace.tab_for_terminal(&address).is_some() {
                                this.workspace.forget_terminal(&address);
                            }
                            if this.workspace.split_pane(&space_id, &tab_id, &target_pane, axis, &address).is_none() {
                                this.workspace.add_terminal_tab(
                                    &Terminal {
                                        id: TerminalId::new(address.clone()),
                                        name: None,
                                        title: address.clone(),
                                        program: String::new(),
                                        cwd: String::new(),
                                        status: None,
                                        parent: None,
                                    },
                                    true,
                                );
                                this.notice = Some("The pane closed before it could be split.".into());
                            }
                        }
                        this.last_focused_terminal = None;
                        this.rebuild_sidebar();
                        this.persist_workspace(window, cx);
                        this.sync_views(window, cx);
                    }
                    Err(error) => this.notice = Some(format!("Couldn't start a terminal: {error:#}").into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn request_close_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((space, tab)) = self.workspace.active_tab().map(|(space, tab)| (space.clone(), tab.clone())) else { return };
        let Some(pane_id) = tab.focused_pane_id() else { return };
        let Some(terminal) = tab.terminal_for_pane(&pane_id) else { return };
        self.prompt = Some(Prompt::Close(ConfirmClose::Pane {
            space_id: space.id,
            tab_id: tab.id,
            pane_id,
            terminals: vec![TerminalId::new(terminal)],
        }));
        self.restore_root_focus(window, cx);
        cx.notify();
    }

    fn request_close_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((space, tab)) = self.workspace.active_tab().map(|(space, tab)| (space.clone(), tab.clone())) else { return };
        let terminals: Vec<TerminalId> = tab.terminals().into_iter().map(TerminalId::new).collect();
        if terminals.is_empty() {
            return;
        }
        self.prompt = Some(Prompt::Close(ConfirmClose::Tab { space_id: space.id, tab_id: tab.id, terminals }));
        self.restore_root_focus(window, cx);
        cx.notify();
    }

    fn confirm_close(&mut self, close: ConfirmClose, window: &mut Window, cx: &mut Context<Self>) {
        let targets = match &close {
            ConfirmClose::Pane { space_id, tab_id, pane_id, .. } => self.workspace.close_pane(space_id, tab_id, pane_id),
            ConfirmClose::Tab { space_id, tab_id, .. } => self.workspace.close_tab(space_id, tab_id),
        };
        self.prompt = None;
        self.last_focused_terminal = None;
        self.rebuild_sidebar();
        self.persist_workspace(window, cx);
        self.sync_views(window, cx);
        self.restore_root_focus(window, cx);
        if let Some(core) = self.core.clone().filter(|_| self.connection.can_act()) {
            let run = cx.background_executor().spawn(async move {
                let mut errors = Vec::new();
                for terminal in targets {
                    if let Err(error) = core.kill(terminal.as_str()) {
                        errors.push(format!("{}: {error:#}", terminal.as_str()));
                    }
                }
                errors
            });
            cx.spawn_in(window, async move |this, cx| {
                let errors = run.await;
                let _ = this.update_in(cx, |this, _, cx| {
                    if !errors.is_empty() {
                        this.notice = Some(format!("Couldn't end terminal: {}", errors.join("; ")).into());
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn refresh_after_activation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.connection.can_act() && self.workspace_loaded {
            self.load_workspace(window, cx);
            self.load_machines(window, cx);
            self.refresh_project_info(window, cx);
            self.sync_views(window, cx);
        }
    }

    fn load_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone().filter(|_| self.connection.can_act()) else { return };
        self.doc_generation = self.doc_generation.wrapping_add(1);
        let generation = self.doc_generation;
        let task = cx.background_executor().spawn(async move { core.doc_get(WORKSPACE_DOC) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.doc_generation != generation {
                    return;
                }
                match result {
                    Ok((value, version)) => {
                        if version == this.workspace_version as u64 && this.workspace_loaded && value.is_null() {
                            return;
                        }
                        let parsed = if value.is_null() {
                            Workspace::default()
                        } else {
                            match serde_json::from_value::<Workspace>(value) {
                                Ok(workspace) => workspace,
                                Err(error) => {
                                    tracing::warn!("ignoring unreadable workspace document: {error}");
                                    this.notice = Some("The saved workspace document couldn't be read; starting fresh.".into());
                                    Workspace::default()
                                }
                            }
                        };
                        this.workspace = parsed;
                        this.workspace_version = version;
                        this.workspace_loaded = true;
                        let live = this.live_terminals();
                        if this.workspace.reconcile(&live) {
                            this.workspace_dirty = true;
                        }
                        this.rebuild_sidebar();
                        this.refresh_project_info(window, cx);
                        this.sync_views(window, cx);
                        if this.workspace_dirty {
                            this.save_workspace(window, cx);
                        }
                        cx.notify();
                    }
                    Err(error) => {
                        if this.notice.is_none() {
                            tracing::warn!("cannot load workspace document: {error:#}");
                        }
                        this.rebuild_sidebar();
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn persist_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace_dirty = true;
        self.save_workspace(window, cx);
    }

    fn save_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.workspace_loaded || !self.workspace_dirty || self.saving_workspace || !self.connection.can_act() {
            return;
        }
        let Some(core) = self.core.clone() else { return };
        let Ok(value) = serde_json::to_value(&self.workspace) else {
            self.notice = Some("Couldn't serialize the workspace document.".into());
            return;
        };
        let version = self.workspace_version;
        self.workspace_dirty = false;
        self.saving_workspace = true;
        let task = cx.background_executor().spawn(async move { core.doc_set(WORKSPACE_DOC, value, version) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.saving_workspace = false;
                match result {
                    Ok(new_version) => {
                        this.workspace_version = new_version;
                        if this.remote_doc_pending && !this.workspace_dirty {
                            this.remote_doc_pending = false;
                            this.load_workspace(window, cx);
                        } else if this.workspace_dirty {
                            this.save_workspace(window, cx);
                        }
                    }
                    Err(error) => {
                        if crate::hc::error_kind(&error) == Some("conflict") {
                            this.notice = Some("Workspace changed in another window; reloading.".into());
                            this.load_workspace(window, cx);
                        } else {
                            this.notice = Some(format!("Couldn't save the workspace: {error:#}").into());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_machines(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone().filter(|_| self.connection.can_act()) else { return };
        let task = cx.background_executor().spawn(async move { core.machine_list() });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, _, cx| {
                if let Ok(value) = result {
                    this.machines = parse_machines(&value);
                    this.rebuild_sidebar();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn refresh_project_info(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.info_generation = self.info_generation.wrapping_add(1);
        let generation = self.info_generation;
        let projects: Vec<(String, String)> = self
            .workspace
            .projects
            .iter()
            .filter(|project| project.machine.is_none() && !project.path.trim().is_empty())
            .map(|project| (project.id.clone(), project.path.clone()))
            .collect();
        if projects.is_empty() {
            self.project_info.clear();
            return;
        }
        let task = cx.background_executor().spawn(async move {
            let mut infos = Vec::new();
            for (id, path) in projects {
                if let Some(info) = crate::services::git_info(&path) {
                    infos.push((id, info));
                }
            }
            infos
        });
        cx.spawn_in(window, async move |this, cx| {
            let infos = task.await;
            let _ = this.update_in(cx, |this, _, cx| {
                if this.info_generation != generation {
                    return;
                }
                this.project_info = infos
                    .into_iter()
                    .map(|(id, GitInfo { branch, worktree })| (id, ProjectInfo { branch, worktree }))
                    .collect();
                this.rebuild_sidebar();
                cx.notify();
            });
        })
        .detach();
    }

    fn rebuild_sidebar(&mut self) {
        let live = self.live_terminals();
        let mut rows = Vec::new();
        let mut machine_keys: Vec<(Option<String>, String, String)> = vec![(None, "Local".to_owned(), "this computer".to_owned())];
        for machine in &self.machines {
            machine_keys.push((Some(machine.name.clone()), machine.name.clone(), format!("{} · {}", machine.target, machine.version)));
        }
        for project in &self.workspace.projects {
            if let Some(machine) = &project.machine
                && !machine_keys.iter().any(|(key, _, _)| key.as_deref() == Some(machine.as_str()))
            {
                machine_keys.push((Some(machine.clone()), machine.clone(), "remote".to_owned()));
            }
        }
        for (machine, name, detail) in machine_keys {
            let projects: Vec<&sasori_domain::Project> = self.workspace.projects.iter().filter(|project| project.machine == machine).collect();
            let inactive = projects.is_empty() && machine.is_some();
            if inactive {
                continue;
            }
            rows.push(SidebarRow::Machine {
                key: format!("machine-{}", machine.as_deref().unwrap_or("local")),
                name,
                detail,
                projects: projects.len(),
            });
            if projects.is_empty() {
                rows.push(SidebarRow::Empty { text: "No projects yet. Use + to add a folder." });
            }
            for project in projects {
                let active = self
                    .workspace
                    .spaces
                    .iter()
                    .find(|space| space.project_id.as_deref() == Some(project.id.as_str()))
                    .is_some_and(|space| self.workspace.active_space_id().as_deref() == Some(space.id.as_str()));
                let project_terminals: Vec<&Terminal> = live
                    .iter()
                    .filter(|terminal| self.workspace.project_for_terminal(terminal, &live).as_deref() == Some(project.id.as_str()))
                    .collect();
                rows.push(SidebarRow::Project { project_id: project.id.clone(), active, agent_count: project_terminals.len() });
                if project.collapsed {
                    continue;
                }
                let ids: Vec<&str> = project_terminals.iter().map(|terminal| terminal.id.as_str()).collect();
                let mut children: HashMap<&str, Vec<&Terminal>> = HashMap::new();
                let mut roots = Vec::new();
                for terminal in &project_terminals {
                    let parent = terminal.parent.as_ref().map(|parent| parent.as_str()).filter(|parent| ids.contains(parent) && *parent != terminal.id.as_str());
                    if let Some(parent) = parent {
                        children.entry(parent).or_default().push(terminal);
                    } else {
                        roots.push(*terminal);
                    }
                }
                fn push_agents(rows: &mut Vec<SidebarRow>, terminal: &Terminal, depth: usize, children: &HashMap<&str, Vec<&Terminal>>, seen: &mut Vec<String>) {
                    if !seen.iter().any(|id| id == terminal.id.as_str()) {
                        seen.push(terminal.id.as_str().to_owned());
                        let kids = children.get(terminal.id.as_str()).cloned().unwrap_or_default();
                        let has_children = !kids.is_empty();
                        rows.push(SidebarRow::Agent { terminal: terminal.id.clone(), depth, has_children });
                        for child in kids {
                            push_agents(rows, child, depth + 1, children, seen);
                        }
                    }
                }
                let mut seen = Vec::new();
                for terminal in roots {
                    push_agents(&mut rows, terminal, 0, &children, &mut seen);
                }
                for terminal in &project_terminals {
                    if !seen.iter().any(|id| id == terminal.id.as_str()) {
                        push_agents(&mut rows, terminal, 0, &children, &mut seen);
                    }
                }
            }
        }
        self.sidebar_rows = rows;
    }

    fn palette_commands(&self) -> Vec<Command> {
        let query = self.palette.as_ref().map(|palette| palette.query.trim().to_lowercase()).unwrap_or_default();
        Command::ALL
            .iter()
            .copied()
            .filter(|command| query.is_empty() || command.label().to_lowercase().contains(&query) || command.shortcut().to_lowercase().contains(&query))
            .collect()
    }

    fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            self.close_palette(window, cx);
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search or run a command"));
        cx.subscribe_in(&input, window, |this, input, event: &InputEvent, window, cx| match event {
            InputEvent::Change => {
                if let Some(palette) = this.palette.as_mut() {
                    palette.query = input.read(cx).value().to_string();
                    palette.selected = 0;
                    cx.notify();
                }
            }
            InputEvent::PressEnter { .. } => this.run_palette_selection(window, cx),
            _ => {}
        })
        .detach();
        input.update(cx, |state, cx| state.focus(window, cx));
        self.palette = Some(PaletteState { input, query: String::new(), selected: 0 });
        self.tab_menu_open = false;
        cx.notify();
    }

    fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        self.focus_active_terminal(window, cx);
        if self.workspace.active_terminal().is_none() {
            self.restore_root_focus(window, cx);
        }
        cx.notify();
    }

    fn run_palette_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let commands = self.palette_commands();
        if commands.is_empty() {
            return;
        }
        let selected = self.palette.as_ref().map(|palette| palette.selected).unwrap_or(0).min(commands.len() - 1);
        let command = commands[selected];
        self.palette = None;
        self.run_command(command, window, cx);
    }

    fn open_project_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.prompt.is_some() {
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Folder path"));
        cx.subscribe_in(&input, window, |this, _input, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => this.submit_project_prompt(window, cx),
            _ => {}
        })
        .detach();
        input.update(cx, |state, cx| {
            let default = std::env::current_dir().map(|path| path.to_string_lossy().into_owned()).unwrap_or_default();
            state.set_value(default, window, cx);
            state.focus(window, cx);
        });
        self.prompt = Some(Prompt::AddProject(ProjectPrompt { input, error: None }));
        self.tab_menu_open = false;
        cx.notify();
    }

    fn submit_project_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Prompt::AddProject(prompt)) = self.prompt.as_ref() else { return };
        let path = prompt.input.read(cx).value().trim().to_owned();
        if path.is_empty() {
            if let Some(Prompt::AddProject(prompt)) = self.prompt.as_mut() {
                prompt.error = Some("Enter a folder path.".into());
            }
            cx.notify();
            return;
        }
        let input = prompt.input.clone();
        let check_path = path.clone();
        let task = cx.background_executor().spawn(async move { std::path::Path::new(&check_path).is_dir() });
        cx.spawn_in(window, async move |this, cx| {
            let exists = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !exists {
                    if let Some(Prompt::AddProject(prompt)) = this.prompt.as_mut() {
                        prompt.error = Some("That folder doesn't exist.".into());
                    }
                    cx.notify();
                    return;
                }
                let (_, space_id) = this.workspace.add_project("", &path, None);
                this.workspace.select_space(&space_id);
                this.prompt = None;
                this.rebuild_sidebar();
                this.refresh_project_info(window, cx);
                this.persist_workspace(window, cx);
                this.sync_views(window, cx);
                this.focus_active_terminal(window, cx);
                if this.workspace.active_terminal().is_none() {
                    this.restore_root_focus(window, cx);
                }
                input.update(cx, |state, cx| state.blur(window, cx));
                cx.notify();
            });
        })
        .detach();
    }

    fn close_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt = None;
        self.focus_active_terminal(window, cx);
        if self.workspace.active_terminal().is_none() {
            self.restore_root_focus(window, cx);
        }
        cx.notify();
    }

    fn run_command(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            Command::NewTerminal => self.new_terminal(window, cx),
            Command::SplitRight => self.split_active(SplitAxis::Row, window, cx),
            Command::SplitDown => self.split_active(SplitAxis::Column, window, cx),
            Command::ClosePane => self.request_close_pane(window, cx),
            Command::CloseTab => self.request_close_tab(window, cx),
            Command::ToggleZoom => self.toggle_zoom(window, cx),
            Command::FocusNextPane => self.focus_adjacent(true, window, cx),
            Command::FocusPrevPane => self.focus_adjacent(false, window, cx),
            Command::NextTab => self.cycle_tab(true, window, cx),
            Command::PrevTab => self.cycle_tab(false, window, cx),
            Command::AddProject => self.open_project_prompt(window, cx),
            Command::ToggleFiles => self.toggle_files(window, cx),
            Command::Refresh => self.refresh_after_activation(window, cx),
        }
    }

    fn on_action(&mut self, action: &ShellAction, window: &mut Window, cx: &mut Context<Self>) {
        let active_view = self.active_terminal().and_then(|address| self.view_for(&address));
        match action.id() {
            "terminal.new" => self.new_terminal(window, cx),
            "palette.open" => self.open_palette(window, cx),
            "pane.close" => self.request_close_pane(window, cx),
            "pane.split_right" => self.split_active(SplitAxis::Row, window, cx),
            "pane.split_down" => self.split_active(SplitAxis::Column, window, cx),
            "pane.zoom" => self.toggle_zoom(window, cx),
            "pane.focus_next" => self.focus_adjacent(true, window, cx),
            "pane.focus_prev" => self.focus_adjacent(false, window, cx),
            "pane.files_toggle" => self.toggle_files(window, cx),
            "pane.resize_left" => self.resize_focused_pane(-0.05, window, cx),
            "pane.resize_right" => self.resize_focused_pane(0.05, window, cx),
            "tab.next" => self.cycle_tab(true, window, cx),
            "tab.prev" => self.cycle_tab(false, window, cx),
            "terminal.copy" => {
                if let Some(view) = active_view
                    && !view.update(cx, |view, cx| view.copy(cx))
                {
                    cx.propagate();
                }
            }
            "terminal.paste" => {
                if let Some(view) = active_view {
                    view.update(cx, |view, cx| view.paste(cx));
                }
            }
            "terminal.paste_image" => {
                if let Some(view) = active_view {
                    view.update(cx, |view, cx| view.paste_image(cx));
                }
            }
            "terminal.search" => {
                if let Some(view) = active_view {
                    view.update(cx, |view, cx| view.open_search(window, cx));
                }
            }
            _ => cx.propagate(),
        }
    }

    fn root_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let Some(drag) = self.pane_drag.as_mut() else { return };
        let delta = match drag.axis {
            SplitAxis::Row => f32::from(event.position.x - drag.last.x) / 400.0,
            SplitAxis::Column => f32::from(event.position.y - drag.last.y) / 300.0,
        };
        drag.last = event.position;
        let (space_id, tab_id, split_id, index) = (drag.space_id.clone(), drag.tab_id.clone(), drag.split_id.clone(), drag.index);
        if self.workspace.resize_split_child(&space_id, &tab_id, &split_id, index, delta) {
            cx.notify();
        }
    }

    fn root_mouse_up(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.button == MouseButton::Left && self.pane_drag.take().is_some() {
            self.persist_workspace(window, cx);
            cx.notify();
        }
    }

    fn root_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            if self.palette.is_some() {
                self.close_palette(window, cx);
                cx.stop_propagation();
            } else if self.prompt.is_some() {
                self.close_prompt(window, cx);
                cx.stop_propagation();
            } else if self.tab_menu_open {
                self.tab_menu_open = false;
                cx.notify();
                cx.stop_propagation();
            }
            return;
        }
        if self.palette.is_some() && matches!(event.keystroke.key.as_str(), "up" | "down") {
            let commands = self.palette_commands();
            if commands.is_empty() {
                return;
            }
            if let Some(palette) = self.palette.as_mut() {
                palette.selected = if event.keystroke.key == "up" {
                    palette.selected.checked_sub(1).unwrap_or(commands.len() - 1)
                } else {
                    (palette.selected + 1) % commands.len()
                };
                cx.notify();
            }
            cx.stop_propagation();
        }
    }

    fn retry(&mut self) {
        if let Some(session) = &self.session {
            session.retry_now();
        }
    }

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
                .flex_none()
                .items_center()
                .gap_2()
                .px_4()
                .py_2()
                .bg(color(observed::SURFACE_STATUS))
                .border_b_1()
                .border_color(color(observed::BORDER))
                .child(div().flex_1().min_w_0().text_color(color(tone)).child(text))
                .when_some(retry, |row, label| row.child(button("retry", label, true, cx.listener(|this, _, _, _| this.retry())))),
        )
    }

    fn files_panel(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.workspace.files_visible {
            return None;
        }
        let space = self.workspace.active_space_ref();
        let folder = space.map(|space| space.folder.clone()).unwrap_or_default();
        let name = self
            .workspace
            .active_space_ref()
            .and_then(|space| space.project_id.as_deref())
            .and_then(|id| self.workspace.project(id))
            .map(|project| project.name.clone())
            .or_else(|| folder.rsplit(['/', '\\']).next().map(str::to_owned))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "Files".to_owned());
        let branch = self
            .workspace
            .active_space_ref()
            .and_then(|space| space.project_id.as_deref())
            .and_then(|id| self.project_info.get(id))
            .and_then(|info| info.branch.clone());
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .w(px(FILES_PANEL_WIDTH))
                .h_full()
                .bg(color(observed::SURFACE_SHELL))
                .border_l_1()
                .border_color(color(observed::BORDER))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_2()
                        .h(px(theme::HEADER_HEIGHT))
                        .px_3()
                        .border_b_1()
                        .border_color(color(observed::BORDER))
                        .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(name))
                        .child(button("files-hide", "×", true, cx.listener(|this, _, window, cx| this.toggle_files(window, cx)))),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .p_3()
                        .text_size(px(theme::UI_SMALL))
                        .text_color(color(observed::TEXT_MUTED))
                        .children(branch.map(|branch| div().truncate().child(branch)))
                        .child(div().truncate().child(folder))
                        .child(div().mt_2().child("Files tree (Corte 3)"))
                        .child(div().child("The project folder is ready; the lazy tree and search arrive with Files.")),
                ),
        )
    }

    fn sidebar(&mut self, cx: &mut Context<Self>) -> Div {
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
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .h(px(theme::HEADER_HEIGHT))
                    .px_3()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Sasori"))
                    .child(button("add-project", "+", self.connection.can_act(), cx.listener(|this, _, window, cx| this.open_project_prompt(window, cx)))),
            )
            .child(
                div()
                    .id("palette-open")
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .h(px(30.0))
                    .mx_2()
                    .mb_2()
                    .px_2()
                    .rounded(px(declared::RADIUS_CONTROL))
                    .border_1()
                    .border_color(color(observed::BORDER))
                    .cursor_pointer()
                    .hover(|style| style.bg(color(observed::SURFACE_HOVER)))
                    .on_click(cx.listener(|this, _, window, cx| this.open_palette(window, cx)))
                    .child(div().text_color(color(observed::TEXT_MUTED)).child("Search or run"))
                    .child(div().text_size(px(theme::UI_SMALL)).text_color(color(observed::TEXT_MUTED)).child("Ctrl P")),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .py_1()
                    .text_size(px(theme::UI_SMALL))
                    .text_color(color(observed::TEXT_MUTED))
                    .child("PROJECTS"),
            )
            .child(
                uniform_list("sidebar-rows", self.sidebar_rows.len(), cx.processor(|this, range: Range<usize>, _, cx| this.sidebar_row_elements(range, cx)))
                    .track_scroll(&self.sidebar_scroll)
                    .flex_1()
                    .min_h_0(),
            )
    }

    fn sidebar_row_elements(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        range
            .filter_map(|row_index| self.sidebar_rows.get(row_index).cloned().map(|row| (row_index, row)))
            .map(|(row_index, row)| match row {
                SidebarRow::Machine { key, name, detail, projects } => div()
                    .id(SharedString::from(format!("machine-{row_index}-{key}")))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .h(px(SIDEBAR_ROW_HEIGHT))
                    .px_3()
                    .text_size(px(theme::UI_SMALL))
                    .text_color(color(observed::TEXT_MUTED))
                    .child(div().flex_none().child("●"))
                    .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(name))
                    .child(div().flex_none().truncate().max_w(px(86.0)).child(detail))
                    .child(div().flex_none().child(projects.to_string()))
                    .into_any_element(),
                SidebarRow::Empty { text } => div()
                    .id(SharedString::from(format!("empty-row-{row_index}")))
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(SIDEBAR_ROW_HEIGHT))
                    .px_4()
                    .text_size(px(theme::UI_SMALL))
                    .text_color(color(observed::TEXT_MUTED))
                    .child(text)
                    .into_any_element(),
                SidebarRow::Project { project_id, active, agent_count } => {
                    let Some(project) = self.workspace.project(&project_id).cloned() else { return div().into_any_element(); };
                    let branch = self.project_info.get(&project_id).and_then(|info| info.branch.clone());
                    let worktree = self.project_info.get(&project_id).is_some_and(|info| info.worktree);
                    let detail = match (branch, worktree) {
                        (Some(branch), true) => format!("worktree · {branch}"),
                        (Some(branch), false) => format!("folder · {branch}"),
                        (None, _) => project.path.clone(),
                    };
                    let chevron = if project.collapsed { "▸" } else { "▾" };
                    let toggle_project = project_id.clone();
                    let select_project = project_id.clone();
                    div()
                        .id(SharedString::from(format!("project-{project_id}")))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_2()
                        .h(px(SIDEBAR_ROW_HEIGHT))
                        .mx_2()
                        .px_2()
                        .rounded(px(declared::RADIUS_CONTROL))
                        .cursor_pointer()
                        .when(active, |row| row.bg(color(observed::SURFACE_SELECTED)))
                        .when(!active, |row| row.hover(|style| style.bg(color(observed::SURFACE_HOVER))))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(space_id) = this.workspace.spaces.iter().find(|space| space.project_id.as_deref() == Some(select_project.as_str())).map(|space| space.id.clone()) {
                                this.select_space(&space_id, window, cx);
                            }
                        }))
                        .child(
                            div()
                                .id(SharedString::from(format!("project-toggle-{project_id}")))
                                .flex_none()
                                .cursor_pointer()
                                .child(chevron)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.toggle_project(&toggle_project, window, cx);
                                })),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().truncate().child(project.name.clone()))
                                .child(div().truncate().text_size(px(theme::UI_SMALL)).text_color(color(observed::TEXT_MUTED)).child(detail))
                        )
                        .child(
                            div()
                                .flex_none()
                                .rounded_full()
                                .px_1()
                                .text_size(px(theme::UI_SMALL))
                                .text_color(color(observed::TEXT_SECONDARY))
                                .child(agent_count.to_string()),
                        )
                        .into_any_element()
                }
                SidebarRow::Agent { terminal, depth, has_children } => {
                    let address = terminal.as_str().to_owned();
                    let data = self.store.position(&terminal).and_then(|row| self.store.get(row)).cloned();
                    let selected = self.active_terminal().as_deref() == Some(address.as_str());
                    let label = data.as_ref().map(|t| t.label().to_owned()).unwrap_or_else(|| address.clone());
                    let detail = data
                        .as_ref()
                        .and_then(|t| t.status.as_ref())
                        .map(|status| status.state.label().to_owned())
                        .or_else(|| data.as_ref().map(|t| t.folder().to_owned()))
                        .unwrap_or_default();
                    let attention = data.as_ref().and_then(|t| crate::views::widgets::attention(t.status.as_ref()));
                    let dot_source = data.as_ref().and_then(|t| t.status.clone());
                    div()
                        .id(SharedString::from(format!("agent-{address}")))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_2()
                        .h(px(SIDEBAR_ROW_HEIGHT))
                        .pl(px(12.0 + depth as f32 * 12.0))
                        .pr_2()
                        .mx_2()
                        .rounded(px(declared::RADIUS_CONTROL))
                        .cursor_pointer()
                        .when(selected, |row| row.bg(color(observed::SURFACE_HOVER)))
                        .hover(|style| style.bg(color(observed::SURFACE_SELECTED)))
                        .on_click(cx.listener(move |this, _, window, cx| this.open_terminal(TerminalId::new(address.clone()), window, cx)))
                        .child(status_dot(dot_source.as_ref()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().truncate().child(label))
                                .child(div().truncate().text_size(px(theme::UI_SMALL)).text_color(color(observed::TEXT_MUTED)).child(detail))
                        )
                        .when(has_children, |row| row.child(div().flex_none().text_size(px(theme::UI_SMALL)).text_color(color(observed::TEXT_MUTED)).child("▾")))
                        .when_some(attention, |row, (word, tone)| row.child(div().flex_none().text_size(px(theme::UI_SMALL)).text_color(tone).child(word)))
                        .into_any_element()
                }
            })
            .collect()
    }

    fn tab_label(&self, tab: &Tab) -> String {
        if !tab.name.trim().is_empty() {
            return tab.name.clone();
        }
        if let Some(terminal) = tab.focused_terminal()
            && let Some(row) = self.store.position(&TerminalId::new(terminal.clone()))
            && let Some(terminal) = self.store.get(row)
        {
            return terminal.label().to_owned();
        }
        tab.focused_terminal().unwrap_or_else(|| tab.pane_ids().first().cloned().unwrap_or_default())
    }

    fn tab_attention(&self, tab: &Tab) -> Option<sasori_domain::AgentStatus> {
        tab.terminals().into_iter().find_map(|address| self.store.position(&TerminalId::new(address)).and_then(|row| self.store.get(row)).and_then(|terminal| terminal.status.clone()))
    }

    fn tab_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Some(space) = self.workspace.active_space_ref().cloned() else {
            return div().flex().flex_none().items_center().h(px(TAB_BAR_HEIGHT)).bg(color(observed::SURFACE_SHELL)).border_b_1().border_color(color(observed::BORDER));
        };
        let tabs: Vec<(usize, String, bool, Option<sasori_domain::AgentStatus>)> = space
            .tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| (index, self.tab_label(tab), space.active_tab.as_deref() == Some(tab.id.as_str()), self.tab_attention(tab)))
            .collect();
        if tabs.is_empty() {
            return div()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .h(px(TAB_BAR_HEIGHT))
                .px_2()
                .bg(color(observed::SURFACE_SHELL))
                .border_b_1()
                .border_color(color(observed::BORDER))
                .child(div().flex_1().text_color(color(observed::TEXT_MUTED)).child("No tabs in this space"))
                .child(button("new-tab", "+", self.can_create(), cx.listener(|this, _, window, cx| this.new_terminal(window, cx))));
        }
        let files_width = if self.workspace.files_visible && window.viewport_size().width.as_f32() >= NARROW_VIEWPORT { FILES_PANEL_WIDTH } else { 0.0 };
        let available = (window.viewport_size().width.as_f32() - theme::SIDEBAR_WIDTH - files_width - 96.0).max(160.0);
        let capacity = ((available / 148.0).floor() as usize).max(1);
        let active_index = tabs.iter().find(|(_, _, active, _)| *active).map(|(index, _, _, _)| *index);
        let (visible, overflow) = tab_overflow_window(tabs.len(), active_index, capacity);
        let visible_count = visible.len();
        let space_id = space.id.clone();
        let mut bar = div()
            .flex()
            .flex_none()
            .items_stretch()
            .h(px(TAB_BAR_HEIGHT))
            .bg(color(observed::SURFACE_SHELL))
            .border_b_1()
            .border_color(color(observed::BORDER));
        for index in visible {
            let Some((_, label, active, status)) = tabs.get(index).cloned() else { continue };
            let Some(tab) = space.tabs.get(index) else { continue };
            let tab_id = tab.id.clone();
            let space_for_select = space_id.clone();
            let space_for_close = space_id.clone();
            let tab_for_close = tab_id.clone();
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("tab-{tab_id}")))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .min_w(px(96.0))
                    .max_w(px(196.0))
                    .px_3()
                    .cursor_pointer()
                    .bg(color(if active { observed::SURFACE_HEADER } else { observed::SURFACE_SHELL }))
                    .border_b_2()
                    .border_color(color(if active { declared::ACCENT_ACTION } else { observed::SURFACE_SHELL }))
                    .hover(|style| style.bg(color(observed::SURFACE_HOVER)))
                    .on_click(cx.listener(move |this, _, window, cx| this.select_tab(&space_for_select, &tab_id, window, cx)))
                    .child(status_dot(status.as_ref()))
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .child(
                        div()
                            .id(SharedString::from(format!("tab-close-{tab_for_close}")))
                            .flex_none()
                            .px_1()
                            .rounded(px(4.0))
                            .text_color(color(observed::TEXT_MUTED))
                            .hover(|style| style.bg(color(observed::SURFACE_SELECTED)).text_color(color(declared::TEXT_PRIMARY)))
                            .cursor_pointer()
                            .child("×")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                if this.workspace.active_space_id().as_deref() != Some(space_for_close.as_str()) || this.workspace.active_tab().is_none_or(|(_, tab)| tab.id != tab_for_close) {
                                    if this.workspace.select_tab(&space_for_close, &tab_for_close) {
                                        this.sync_views(window, cx);
                                    }
                                }
                                this.request_close_tab(window, cx);
                            })),
                    ),
            );
        }
        bar = bar
            .child(button("new-tab", "+", self.can_create(), cx.listener(|this, _, window, cx| this.new_terminal(window, cx))))
            .child(div().flex_1().min_w_0())
            .when(overflow, |bar| {
                let hidden = tabs.len().saturating_sub(visible_count);
                bar.child(button(
                    "tabs-overflow",
                    format!("More ({hidden})"),
                    true,
                    cx.listener(|this, _, _, cx| {
                        this.tab_menu_open = !this.tab_menu_open;
                        cx.notify();
                    }),
                ))
            });
        bar
    }

    fn tab_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.tab_menu_open {
            return None;
        }
        let space = self.workspace.active_space_ref()?.clone();
        let mut menu = div()
            .id("tab-menu")
            .absolute()
            .top(px(TAB_BAR_HEIGHT + 2.0))
            .right(px(FILES_PANEL_WIDTH + 8.0))
            .w(px(230.0))
            .max_h(px(320.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .p_1()
            .rounded(px(declared::RADIUS_CONTROL))
            .border_1()
            .border_color(color(observed::BORDER))
            .bg(color(observed::SURFACE_STATUS))
            .shadow_md();
        for tab in &space.tabs {
            let tab_id = tab.id.clone();
            let space_id = space.id.clone();
            let label = self.tab_label(tab);
            let active = space.active_tab.as_deref() == Some(tab.id.as_str());
            menu = menu.child(
                div()
                    .id(SharedString::from(format!("tab-menu-{tab_id}")))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded(px(declared::RADIUS_CONTROL))
                    .cursor_pointer()
                    .when(active, |row| row.bg(color(observed::SURFACE_SELECTED)))
                    .hover(|style| style.bg(color(observed::SURFACE_HOVER)))
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .on_click(cx.listener(move |this, _, window, cx| this.select_tab(&space_id, &tab_id, window, cx))),
            );
        }
        Some(menu.into_any_element())
    }

    fn pane_view(&mut self, space_id: &str, tab_id: &str, pane_id: &str, terminal: &str, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let data = self.store.position(&TerminalId::new(terminal)).and_then(|row| self.store.get(row)).cloned();
        let label = data.as_ref().map(|t| t.label().to_owned()).unwrap_or_else(|| terminal.to_owned());
        let cwd = data.as_ref().map(|t| t.cwd.clone()).unwrap_or_default();
        let status = data.as_ref().and_then(|t| t.status.clone());
        let space_for_focus = space_id.to_owned();
        let tab_for_focus = tab_id.to_owned();
        let pane_for_focus = pane_id.to_owned();
        let space_r = space_id.to_owned();
        let tab_r = tab_id.to_owned();
        let pane_r = pane_id.to_owned();
        let space_d = space_id.to_owned();
        let tab_d = tab_id.to_owned();
        let pane_d = pane_id.to_owned();
        let space_c = space_id.to_owned();
        let tab_c = tab_id.to_owned();
        let pane_c = pane_id.to_owned();
        let view = self.view_for(terminal);
        let body = if let Some(entity) = view {
            entity.read(cx).mark_shown();
            div().flex_1().min_h_0().min_w_0().child(entity.clone().cached(StyleRefinement::default().size_full()))
        } else {
            div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .text_color(color(observed::TEXT_MUTED))
                .child(if self.connection.can_act() { "Connecting terminal…" } else { "Terminal not attached" })
        };
        div()
            .id(SharedString::from(format!("pane-{pane_id}")))
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .bg(color(observed::SURFACE_TERMINAL))
            .border_1()
            .border_color(color(if focused { declared::ACCENT_ACTION } else { observed::BORDER }))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| this.focus_pane(&space_for_focus, &tab_for_focus, &pane_for_focus, window, cx)))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .h(px(theme::HEADER_HEIGHT))
                    .px_3()
                    .bg(color(if focused { observed::SURFACE_HEADER } else { observed::SURFACE_SHELL }))
                    .border_b_1()
                    .border_color(color(if focused { declared::ACCENT_ACTION } else { observed::BORDER }))
                    .child(status_dot(status.as_ref()))
                    .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).text_color(color(if focused { declared::TEXT_PRIMARY } else { observed::TEXT_SECONDARY })).child(label))
                    .child(div().flex_1().min_w_0().truncate().text_color(color(observed::TEXT_MUTED)).child(cwd))
                    .children(status.as_ref().map(|status| div().flex_none().text_color(color(observed::TEXT_SECONDARY)).child(status.state.label().to_owned())))
                    .child(
                        div()
                            .id(SharedString::from(format!("pane-split-right-{pane_id}")))
                            .flex_none()
                            .px_1()
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .hover(|style| style.bg(color(observed::SURFACE_HOVER)))
                            .child("R")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.focus_pane(&space_r, &tab_r, &pane_r, window, cx);
                                this.split_active(SplitAxis::Row, window, cx);
                            })),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("pane-split-down-{pane_id}")))
                            .flex_none()
                            .px_1()
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .hover(|style| style.bg(color(observed::SURFACE_HOVER)))
                            .child("D")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.focus_pane(&space_d, &tab_d, &pane_d, window, cx);
                                this.split_active(SplitAxis::Column, window, cx);
                            })),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("pane-zoom-{pane_id}")))
                            .flex_none()
                            .px_1()
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .hover(|style| style.bg(color(observed::SURFACE_HOVER)))
                            .child("Z")
                            .on_click(cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.toggle_zoom(window, cx);
                            })),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("pane-close-{pane_id}")))
                            .flex_none()
                            .px_1()
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .hover(|style| style.bg(color(observed::SURFACE_HOVER)))
                            .child("×")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                if this.workspace.focus_pane(&space_c, &tab_c, &pane_c) {
                                    this.request_close_pane(window, cx);
                                }
                            })),
                    ),
            )
            .child(body)
            .into_any_element()
    }

    fn render_pane_node(&mut self, space_id: &str, tab_id: &str, node: &PaneNode, focused: Option<&str>, cx: &mut Context<Self>) -> AnyElement {
        match node {
            PaneNode::Pane { id, terminal } => self.pane_view(space_id, tab_id, id, terminal, focused == Some(id.as_str()), cx),
            PaneNode::Split { axis, children, weights, .. } => {
                let count = children.len();
                let mut normalized: Vec<f32> = (0..count)
                    .map(|index| weights.get(index).copied().filter(|weight| weight.is_finite() && *weight > 0.0).unwrap_or(1.0))
                    .collect();
                let sum: f32 = normalized.iter().sum();
                if sum > 0.0 {
                    normalized.iter_mut().for_each(|weight| *weight /= sum);
                } else {
                    normalized = vec![1.0 / count as f32; count];
                }
                let is_row = *axis == SplitAxis::Row;
                let mut container = div().flex().flex_1().min_w_0().min_h_0().when(is_row, |row| row.flex_row()).when(!is_row, |row| row.flex_col());
                for (index, child) in children.iter().enumerate() {
                    let weight = normalized.get(index).copied().unwrap_or(1.0 / count.max(1) as f32);
                    let pane = self.render_pane_node(space_id, tab_id, child, focused, cx);
                    container = container.child(div().flex_grow(weight).min_w_0().min_h_0().flex().child(pane));
                    if index + 1 < count {
                        let split_id = match node {
                            PaneNode::Split { id, .. } => id.clone(),
                            PaneNode::Pane { .. } => String::new(),
                        };
                        let space_for_drag = space_id.to_owned();
                        let tab_for_drag = tab_id.to_owned();
                        let mut divider = if is_row {
                            div().id(("split-divider", index)).flex_none().w(px(3.0)).h_full().bg(color(observed::BORDER)).cursor_col_resize()
                        } else {
                            div().id(("split-divider", index)).flex_none().h(px(3.0)).w_full().bg(color(observed::BORDER)).cursor_row_resize()
                        };
                        divider = divider.debug_selector(|| "split-divider".to_owned());
                        divider = divider.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.pane_drag = Some(PaneDrag {
                                    space_id: space_for_drag.clone(),
                                    tab_id: tab_for_drag.clone(),
                                    split_id: split_id.clone(),
                                    index,
                                    axis: if is_row { SplitAxis::Row } else { SplitAxis::Column },
                                    last: event.position,
                                });
                            }),
                        );
                        container = container.child(divider);
                    }
                }
                container.into_any_element()
            }
        }
    }

    fn main_area(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let banner = self.banner(cx);
        let tab_bar = self.tab_bar(window, cx);
        let active = self.workspace.active_tab().map(|(space, tab)| (space.clone(), tab.clone()));
        let center = if let Some((space, tab)) = active {
            let focused = tab.focused_pane_id();
            let shown = tab.shown_root().clone();
            div()
                .relative()
                .flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .h_full()
                .p(px(2.0))
                .child(self.render_pane_node(&space.id, &tab.id, &shown, focused.as_deref(), cx))
        } else {
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .text_color(color(observed::TEXT_MUTED))
                .child(if self.workspace.projects.is_empty() { "No projects yet." } else { "No terminal in this space." })
                .child(div().text_size(px(theme::UI_SMALL)).child("Add a project folder with + or start a terminal with Ctrl+Shift+T."))
                .child(button("empty-new-terminal", "New terminal", self.can_create(), cx.listener(|this, _, window, cx| this.new_terminal(window, cx))))
        };
        let wide = window.viewport_size().width.as_f32() >= NARROW_VIEWPORT;
        let files_visible = self.workspace.files_visible && wide;
        let mut body = div().flex().flex_1().min_h_0().min_w_0().relative().child(center);
        if files_visible {
            if let Some(panel) = self.files_panel(cx) {
                body = body.child(panel);
            }
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(color(observed::SURFACE_TERMINAL))
            .children(banner)
            .child(tab_bar)
            .child(body)
            .children(self.tab_menu(cx))
    }

    fn palette_overlay(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let palette = self.palette.as_ref()?;
        let input = palette.input.clone();
        let selected = palette.selected;
        let commands = self.palette_commands();
        let mut list = div().id("palette-list").flex().flex_col().gap_1().max_h(px(320.0)).overflow_y_scroll().mt_2();
        for (index, command) in commands.iter().enumerate() {
            let command = *command;
            list = list.child(
                div()
                    .id(SharedString::from(format!("palette-item-{index}")))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py(px(5.0))
                    .rounded(px(declared::RADIUS_CONTROL))
                    .cursor_pointer()
                    .when(index == selected.min(commands.len().saturating_sub(1)), |row| row.bg(color(observed::SURFACE_SELECTED)))
                    .hover(|style| style.bg(color(observed::SURFACE_HOVER)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.palette = None;
                        this.run_command(command, window, cx);
                    }))
                    .child(div().flex_1().min_w_0().truncate().child(command.label()))
                    .child(div().flex_none().text_size(px(theme::UI_SMALL)).text_color(color(observed::TEXT_MUTED)).child(command.shortcut())),
            );
        }
        if commands.is_empty() {
            list = list.child(div().px_2().py_2().text_color(color(observed::TEXT_MUTED)).child("No matching commands"));
        }
        Some(
            div()
                .id("palette-overlay")
                .absolute()
                .size_full()
                .top_0()
                .left_0()
                .flex()
                .flex_col()
                .items_center()
                .pt(px(76.0))
                .bg(color(0x88000000))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close_palette(window, cx)))
                .child(
                    div()
                        .id("palette-panel")
                        .w(px(480.0))
                        .max_h(px(420.0))
                        .flex()
                        .flex_col()
                        .p_3()
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(color(observed::BORDER))
                        .bg(color(observed::SURFACE_STATUS))
                        .shadow_lg()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(div().flex().items_center().px_2().py_1().rounded(px(declared::RADIUS_CONTROL)).border_1().border_color(color(declared::ACCENT_ACTION)).bg(color(observed::SURFACE_TERMINAL)).child(Input::new(&input)))
                        .child(list),
                )
                .into_any_element(),
        )
    }

    fn prompt_overlay(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let prompt = self.prompt.as_ref()?;
        match prompt {
            Prompt::AddProject(project_prompt) => {
                let input = project_prompt.input.clone();
                let error = project_prompt.error.clone();
                Some(
                    div()
                        .id("project-prompt-overlay")
                        .absolute()
                        .size_full()
                        .top_0()
                        .left_0()
                        .flex()
                        .flex_col()
                        .items_center()
                        .pt(px(96.0))
                        .bg(color(0x88000000))
                        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close_prompt(window, cx)))
                        .child(
                            div()
                                .id("project-prompt")
                                .w(px(460.0))
                                .flex()
                                .flex_col()
                                .gap_2()
                                .p_4()
                                .rounded(px(8.0))
                                .border_1()
                                .border_color(color(observed::BORDER))
                                .bg(color(observed::SURFACE_STATUS))
                                .shadow_lg()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(div().font_weight(FontWeight::SEMIBOLD).child("Add project folder"))
                                .child(div().text_size(px(theme::UI_SMALL)).text_color(color(observed::TEXT_MUTED)).child("Sasori groups terminals and tabs under this folder. Local folders only."))
                                .child(div().flex().items_center().px_2().py_1().rounded(px(declared::RADIUS_CONTROL)).border_1().border_color(color(observed::BORDER)).bg(color(observed::SURFACE_TERMINAL)).child(Input::new(&input)))
                                .children(error.map(|error| div().text_color(color(declared::STATUS_ERROR)).text_size(px(theme::UI_SMALL)).child(error)))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_end()
                                        .gap_2()
                                        .child(button("project-cancel", "Cancel", true, cx.listener(|this, _, window, cx| this.close_prompt(window, cx))))
                                        .child(button("project-add", "Add project", true, cx.listener(|this, _, window, cx| this.submit_project_prompt(window, cx)))),
                                ),
                        )
                        .into_any_element(),
                )
            }
            Prompt::Close(close) => {
                let targets = close.terminals().to_vec();
                let labels: Vec<String> = targets
                    .iter()
                    .map(|id| {
                        self.store
                            .position(id)
                            .and_then(|row| self.store.get(row))
                            .map(|terminal| terminal.label().to_owned())
                            .unwrap_or_else(|| id.as_str().to_owned())
                    })
                    .collect();
                let close = match prompt {
                    Prompt::Close(close) => match close {
                        ConfirmClose::Pane { space_id, tab_id, pane_id, terminals } => ConfirmClose::Pane {
                            space_id: space_id.clone(),
                            tab_id: tab_id.clone(),
                            pane_id: pane_id.clone(),
                            terminals: terminals.clone(),
                        },
                        ConfirmClose::Tab { space_id, tab_id, terminals } => ConfirmClose::Tab { space_id: space_id.clone(), tab_id: tab_id.clone(), terminals: terminals.clone() },
                    },
                    _ => unreachable!(),
                };
                Some(
                    div()
                        .id("close-prompt-overlay")
                        .absolute()
                        .size_full()
                        .top_0()
                        .left_0()
                        .flex()
                        .flex_col()
                        .items_center()
                        .pt(px(120.0))
                        .bg(color(0x88000000))
                        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close_prompt(window, cx)))
                        .child(
                            div()
                                .id("close-prompt")
                                .w(px(420.0))
                                .flex()
                                .flex_col()
                                .gap_3()
                                .p_4()
                                .rounded(px(8.0))
                                .border_1()
                                .border_color(color(observed::BORDER))
                                .bg(color(observed::SURFACE_STATUS))
                                .shadow_lg()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(div().font_weight(FontWeight::SEMIBOLD).child("Close terminal?"))
                                .child(
                                    div()
                                        .text_size(px(theme::UI_SMALL))
                                        .text_color(color(observed::TEXT_SECONDARY))
                                        .child("This ends the terminal and its program in herdr-core:"),
                                )
                                .child(div().flex().flex_col().gap_1().children(labels.into_iter().map(|label| div().text_color(color(declared::TEXT_PRIMARY)).child(format!("• {label}")))))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_end()
                                        .gap_2()
                                        .child(button("close-cancel", "Cancel", true, cx.listener(|this, _, window, cx| this.close_prompt(window, cx))))
                                        .child(button("close-confirm", "Close", true, cx.listener(move |this, _, window, cx| this.confirm_close(close.clone(), window, cx)))),
                                ),
                        )
                        .into_any_element(),
                )
            }
        }
    }

    fn status_bar(&self, cx: &mut Context<Self>) -> Div {
        let terminals = match self.store.len() {
            1 => "1 terminal".to_owned(),
            count => format!("{count} terminals"),
        };
        let project = self
            .workspace
            .active_space_ref()
            .and_then(|space| space.project_id.as_deref())
            .and_then(|id| self.workspace.project(id))
            .map(|project| project.name.clone());
        let branch = self
            .workspace
            .active_space_ref()
            .and_then(|space| space.project_id.as_deref())
            .and_then(|id| self.project_info.get(id))
            .and_then(|info| info.branch.clone());
        let connection = match &self.connection {
            ConnectionState::Connected { core_version } => format!("Local · herdr-core {core_version}"),
            ConnectionState::Connecting => "Connecting…".to_owned(),
            ConnectionState::Reconnecting { .. } => "Reconnecting…".to_owned(),
            ConnectionState::Stopped => "Core stopped".to_owned(),
            ConnectionState::NoCore => "No herdr-core".to_owned(),
            ConnectionState::UpdateRequired { .. } => "Update required".to_owned(),
        };
        let save_state = if !self.workspace_loaded {
            "".to_owned()
        } else if self.saving_workspace {
            "saving…".to_owned()
        } else if self.workspace_dirty {
            "unsaved".to_owned()
        } else {
            String::new()
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(px(theme::STATUS_HEIGHT))
            .px_3()
            .bg(color(observed::SURFACE_STATUS))
            .border_t_1()
            .border_color(color(observed::BORDER))
            .text_size(px(theme::UI_SMALL))
            .text_color(color(observed::TEXT_SECONDARY))
            .child(terminals)
            .children(project.map(|project| div().min_w_0().truncate().child(format!("· {project}"))))
            .children(branch.map(|branch| div().min_w_0().truncate().text_color(color(observed::TEXT_MUTED)).child(format!("· {branch}"))))
            .children((!save_state.is_empty()).then(|| div().text_color(color(observed::TEXT_MUTED)).child(save_state)))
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::bench::count(&crate::bench::WINDOW);
        let _timed = crate::bench::timed(&crate::bench::WINDOW_US);
        crate::bench::frame_start();
        crate::terminal::next_frame();
        let sidebar = self.sidebar(cx);
        let main = self.main_area(window, cx);
        let status = self.status_bar(cx);
        let palette = self.palette_overlay(cx);
        let prompt = self.prompt_overlay(cx);
        div()
            .key_context("Sasori")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::on_action))
            .on_key_down(cx.listener(Self::root_key_down))
            .on_mouse_move(cx.listener(Self::root_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::root_mouse_up))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .font_family(theme::UI_FONT)
            .text_size(px(theme::UI_SIZE))
            .text_color(color(declared::TEXT_PRIMARY))
            .child(div().flex().flex_1().min_h_0().child(sidebar).child(main))
            .child(status)
            .children(palette)
            .children(prompt)
            .child(crate::bench::frame_end())
    }
}

fn tab_overflow_window(total: usize, active: Option<usize>, capacity: usize) -> (Vec<usize>, bool) {
    let overflow = total > capacity;
    let visible_count = if overflow { capacity.saturating_sub(1).max(1) } else { total };
    let mut visible: Vec<usize> = (0..total).take(visible_count).collect();
    if let Some(active_index) = active
        && !visible.contains(&active_index)
    {
        if let Some(last) = visible.last_mut() {
            *last = active_index;
        } else {
            visible.push(active_index);
        }
    }
    (visible, overflow)
}

fn parse_machines(value: &Value) -> Vec<MachineInfo> {
    value["machines"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|machine| {
            let name = machine["name"].as_str()?.trim().to_owned();
            if name.is_empty() {
                return None;
            }
            let target = machine["target"].as_str().unwrap_or_default().to_owned();
            let version = machine["version"].as_str().unwrap_or_default().to_owned();
            Some(MachineInfo { name, target, version })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Command, Prompt, Shell, SidebarRow, WORKSPACE_DOC, tab_overflow_window};
    use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px};
    use sasori_domain::{AgentState, AgentStatus, ConnectionState, SplitAxis, Terminal, TerminalId, Workspace};
    use sasori_protocol::SessionEvent;

    fn terminal(id: &str, title: &str, cwd: &str, parent: Option<&str>) -> Terminal {
        Terminal {
            id: TerminalId::new(id),
            name: None,
            title: title.into(),
            program: "pwsh".into(),
            cwd: cwd.into(),
            status: None,
            parent: parent.map(TerminalId::new),
        }
    }

    fn statused(mut terminal: Terminal, state: AgentState) -> Terminal {
        terminal.status = Some(AgentStatus { state, app: Some("codex".into()), message: None });
        terminal
    }

    fn apply(shell: &Entity<Shell>, cx: &mut VisualTestContext, event: SessionEvent) {
        cx.update(|window, app| {
            shell.update(app, |shell, cx| shell.apply(event, window, cx));
        });
        cx.run_until_parked();
    }

    fn loaded_shell(cx: &mut TestAppContext) -> (Entity<Shell>, &mut VisualTestContext) {
        cx.update(gpui_base::init);
        let (_tx, events) = async_channel::unbounded();
        let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(None, events, window, cx));
        let core = crate::hc::offline();
        apply(&shell, cx, SessionEvent::Connected(core));
        apply(&shell, cx, SessionEvent::State(ConnectionState::Connected { core_version: "0.1.23".into() }));
        shell.update(cx, |shell, _| {
            shell.workspace = Workspace::default();
            shell.workspace_loaded = true;
            shell.workspace_version = 0;
        });
        (shell, cx)
    }

    #[gpui::test]
    fn connection_states_gate_creating_and_keep_session(cx: &mut TestAppContext) {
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

        apply(&shell, cx, SessionEvent::Connected(core));
        apply(&shell, cx, SessionEvent::State(ConnectionState::Connected { core_version: "0.1.23".into() }));
        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.connection, ConnectionState::Connected { core_version: "0.1.23".into() });
            assert!(shell.core.is_some());
            assert!(shell.can_create());
        });
        apply(&shell, cx, SessionEvent::DocChanged("unrelated".into()));
        apply(&shell, cx, SessionEvent::DocChanged(WORKSPACE_DOC.into()));
    }

    #[gpui::test]
    fn reset_reconciles_workspace_tabs_and_subagent_rows(cx: &mut TestAppContext) {
        let (shell, cx) = loaded_shell(cx);
        let parent = terminal("t1", "one", r"C:\src\sasori", None);
        let child = terminal("t2", "child", r"C:\src\sasori", Some("t1"));
        let other = terminal("t3", "three", r"C:\other", None);
        apply(&shell, cx, SessionEvent::Reset(vec![parent.clone(), child.clone(), other.clone()]));
        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.workspace.spaces.iter().map(|space| space.tabs.len()).sum::<usize>(), 2);
            assert!(shell.workspace.tab_for_terminal("t1").is_some());
            assert!(shell.workspace.tab_for_terminal("t2").is_none(), "a subagent does not get its own tab");
            assert!(shell.workspace.tab_for_terminal("t3").is_some());
            assert!(shell.sidebar_rows.iter().any(|row| matches!(row, SidebarRow::Agent { terminal, depth: 1, .. } if terminal.as_str() == "t2")));
            assert!(shell.sidebar_rows.iter().any(|row| matches!(row, SidebarRow::Machine { .. })));
            assert!(shell.sidebar_rows.iter().any(|row| matches!(row, SidebarRow::Project { agent_count: 2, .. })));
        });
    }

    #[gpui::test]
    fn status_tick_does_not_rebuild_workspace_or_sidebar_rows(cx: &mut TestAppContext) {
        let (shell, cx) = loaded_shell(cx);
        let parent = terminal("t1", "one", r"C:\src\sasori", None);
        apply(&shell, cx, SessionEvent::Reset(vec![parent.clone()]));
        let (workspace, rows) = shell.read_with(cx, |shell, _| (shell.workspace.clone(), shell.sidebar_rows.clone()));
        apply(&shell, cx, SessionEvent::Upsert(statused(parent, AgentState::Blocked)));
        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.workspace, workspace, "a status tick is not a layout change");
            assert_eq!(shell.sidebar_rows, rows, "sidebar row descriptors stay cached");
            let stored = shell.store.get(0).unwrap();
            assert_eq!(stored.status.as_ref().map(|status| &status.state), Some(&AgentState::Blocked));
        });
    }

    #[gpui::test]
    fn divider_drag_resizes_the_split(cx: &mut TestAppContext) {
        let (shell, cx) = loaded_shell(cx);
        let mut workspace = Workspace::default();
        let (_, space_id) = workspace.add_project("repo", r"C:\repo", None);
        let (tab_id, pane_id) = workspace.add_tab(&space_id, "work", "t1").unwrap();
        workspace.split_pane(&space_id, &tab_id, &pane_id, SplitAxis::Row, "t2").unwrap();
        shell.update(cx, |shell, _| {
            shell.workspace = workspace;
            shell.workspace_loaded = true;
        });
        apply(&shell, cx, SessionEvent::Reset(vec![terminal("t1", "one", r"C:\repo", None), terminal("t2", "two", r"C:\repo", None)]));
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        let bounds = cx.debug_bounds("split-divider").expect("split divider is laid out");
        let start = bounds.center();
        let end = point(start.x + px(60.0), start.y);
        cx.simulate_mouse_move(start, None::<MouseButton>, Modifiers::default());
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        shell.read_with(cx, |shell, _| assert!(shell.pane_drag.is_some(), "mouse down on the divider starts a drag"));
        cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        shell.read_with(cx, |shell, _| {
            assert!(shell.pane_drag.is_none(), "mouse up ends the drag");
            match shell.workspace.active_tab().unwrap().1.shown_root() {
                sasori_domain::PaneNode::Split { weights, .. } => {
                    assert!(weights[0] > 0.6, "dragging right grows the first pane: {weights:?}");
                    assert!(weights[0] + weights[1] > 0.99);
                }
                other => panic!("expected a split, got {other:?}"),
            }
        });
    }

    #[gpui::test]
    fn request_close_pane_confirms_and_removes_the_focused_pane(cx: &mut TestAppContext) {
        let (shell, cx) = loaded_shell(cx);
        let mut workspace = Workspace::default();
        let (_, space_id) = workspace.add_project("repo", r"C:\repo", None);
        let (tab_id, pane_id) = workspace.add_tab(&space_id, "work", "t1").unwrap();
        workspace.split_pane(&space_id, &tab_id, &pane_id, SplitAxis::Row, "t2").unwrap();
        assert_eq!(workspace.active_terminal().as_deref(), Some("t2"));
        shell.update(cx, |shell, _| {
            shell.workspace = workspace;
            shell.workspace_loaded = true;
        });
        apply(&shell, cx, SessionEvent::Reset(vec![terminal("t1", "one", r"C:\repo", None), terminal("t2", "two", r"C:\repo", None)]));
        cx.update(|window, app| shell.update(app, |shell, cx| shell.request_close_pane(window, cx)));
        let close = shell.read_with(cx, |shell, _| match shell.prompt.as_ref() {
            Some(Prompt::Close(close)) => close.clone(),
            _ => panic!("closing a pane must ask for confirmation"),
        });
        assert_eq!(close.terminals(), [TerminalId::new("t2")]);
        cx.update(|window, app| shell.update(app, |shell, cx| shell.confirm_close(close, window, cx)));
        shell.read_with(cx, |shell, _| {
            assert!(shell.prompt.is_none());
            let active = shell.workspace.active_tab().unwrap().1;
            assert_eq!(active.terminals(), ["t1"]);
            assert_eq!(active.pane_count(), 1);
            assert_eq!(shell.workspace.active_terminal().as_deref(), Some("t1"));
        });
    }

    #[gpui::test]
    fn palette_filters_commands_and_escape_closes_the_prompt(cx: &mut TestAppContext) {
        let (shell, cx) = loaded_shell(cx);
        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                shell.open_palette(window, cx);
                shell.palette.as_mut().expect("palette open").query = "zoom".into();
                assert_eq!(shell.palette_commands(), vec![Command::ToggleZoom]);
                shell.palette.as_mut().expect("palette open").query = "add project".into();
                assert_eq!(shell.palette_commands(), vec![Command::AddProject]);
                shell.close_palette(window, cx);
            });
        });
        shell.read_with(cx, |shell, _| assert!(shell.palette.is_none()));

        cx.update(|window, app| shell.update(app, |shell, cx| shell.open_project_prompt(window, cx)));
        shell.read_with(cx, |shell, _| assert!(matches!(shell.prompt, Some(Prompt::AddProject(_)))));
        cx.update(|window, app| shell.update(app, |shell, cx| shell.close_prompt(window, cx)));
        shell.read_with(cx, |shell, _| assert!(shell.prompt.is_none()));
    }

    #[gpui::test]
    fn add_project_prompt_adds_an_existing_folder(cx: &mut TestAppContext) {
        let dir = crate::test_tmp().join(format!("corte2-shell-project-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (shell, cx) = loaded_shell(cx);
        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                shell.open_project_prompt(window, cx);
                if let Some(Prompt::AddProject(prompt)) = shell.prompt.as_ref() {
                    prompt.input.update(cx, |state, cx| state.set_value(dir.to_string_lossy().as_ref(), window, cx));
                }
            });
        });
        cx.update(|window, app| shell.update(app, |shell, cx| shell.submit_project_prompt(window, cx)));
        cx.run_until_parked();
        shell.read_with(cx, |shell, _| {
            assert!(shell.workspace.projects.iter().any(|project| project.name == "corte2-shell-project" || std::path::Path::new(&project.path) == dir));
            assert!(std::path::Path::new(&shell.workspace.active_space_ref().unwrap().folder) == dir);
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn an_upsert_retries_an_attached_terminal_the_core_lost(cx: &mut TestAppContext) {
        let (shell, cx) = loaded_shell(cx);
        apply(&shell, cx, SessionEvent::Reset(vec![terminal("t1", "one", r"C:\repo", None)]));
        shell.update(cx, |shell, cx| {
            let address = shell.workspace.active_terminal().expect("active terminal");
            let attached = shell.views.get(&address).expect("view created for active terminal");
            attached.view.update(cx, |view, _| view.lost = true);
        });
        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                let address = shell.workspace.active_terminal().unwrap();
                shell.apply(SessionEvent::Upsert(terminal("t1", "one", r"C:\repo", None)), window, cx);
                assert!(!shell.views.get(&address).unwrap().view.read(cx).lost);
            });
        });
    }

    #[test]
    fn tab_overflow_keeps_the_active_tab_visible() {
        let (visible, overflow) = tab_overflow_window(12, Some(10), 5);
        assert!(overflow);
        assert_eq!(visible.len(), 4, "one slot is kept for the More button");
        assert!(visible.contains(&10));
        assert_eq!(visible[0], 0);
        let (visible, overflow) = tab_overflow_window(3, Some(1), 5);
        assert!(!overflow);
        assert_eq!(visible, vec![0, 1, 2]);
        let (visible, overflow) = tab_overflow_window(4, Some(1), 1);
        assert!(overflow);
        assert_eq!(visible, vec![1]);
    }

}
