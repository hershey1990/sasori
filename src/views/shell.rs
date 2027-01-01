//! Corte 2 workspace shell: project/machine sidebar, tabs, split panes, focus,
//! zoom, command palette, workspace document persistence and connection state.
//! Views only draw and send input; core calls and filesystem work run off the
//! UI thread through background tasks.

use super::icons;
use super::widgets::{attention, button, color, scrim, status_dot, status_dot_sized};
use crate::action::ShellAction;
use crate::agents::AgentInfo;
use crate::editors::EditorInfo;
use crate::files::{self, FsWatcher, LoadedFile, RepoStatus, SaveError, SearchOptions, SearchOutcome, TreeEntry};
use crate::git::{self, CommitAiProvider, DiffCell, DiffFile, DiffKind, DiffRow, HistoryEntry, RepoChanges};
use crate::github::{GithubItem, GithubLinks};
use crate::insights::PortInfo;
use crate::notes::Note;
use crate::syntax;
use crate::terminal::{TerminalEvent, TerminalView};
use crate::theme::{self, declared, observed};
use crate::worktrees::{WorktreeRequest, WorktreeSource};
use gpui::{prelude::FluentBuilder as _, *};
use gpui_base::input::{
    Editor, EditorState, Input, InputEditorStyle, InputEvent, InputState, Position, RopeExt as _, Textarea, TextareaState,
};
use gpui_base::{HoverCard, Scrollbar, ScrollbarMode};
use sasori_domain::{
    AgentState, AgentStatus, Change, ConnectionState, DEFAULT_CHANGES_WIDTH, DEFAULT_EDITOR_WIDTH, DEFAULT_FILES_WIDTH,
    DEFAULT_SEARCH_WIDTH, DEFAULT_SIDEBAR_WIDTH, PaneNode, SplitAxis, Tab, Terminal, TerminalId, TerminalStore, Workspace,
    WORKSPACE_DOC,
};
use sasori_protocol::{Core, Session, SessionEvent};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const SIZE_HINT: (u16, u16) = (120, 40);
const SIDEBAR_PROJECT_HEIGHT: f32 = 33.0;
const SIDEBAR_INACTIVE_PROJECT_HEIGHT: f32 = 36.0;
const SIDEBAR_PROJECT_AGENT_HEIGHT: f32 = 28.0;
const SIDEBAR_ROW_PADDING: f32 = 8.0;
const SIDEBAR_FOLDER_CHILD_INDENT: f32 = 16.0;
const SIDEBAR_CARD_TOP_HEIGHT: f32 = 70.0;
const SIDEBAR_CARD_AGENT_HEIGHT: f32 = 26.0;
const SIDEBAR_CARD_BOTTOM_HEIGHT: f32 = 11.0;
const SIDEBAR_WORKTREE_HEIGHT: f32 = 48.0;
const SIDEBAR_MACHINE_HEIGHT: f32 = 30.0;
const TAB_BAR_HEIGHT: f32 = 34.0;
const FILES_HEADER_HEIGHT: f32 = 32.0;
const FILES_ROW_HEIGHT: f32 = 22.0;
const FILES_NAV_HEIGHT: f32 = 34.0;
const FILES_REOPEN_RESERVED_RIGHT: f32 = 88.0;
const NARROW_VIEWPORT: f32 = 1000.0;
const SIDEBAR_MIN_WIDTH: f32 = 180.0;
const SIDEBAR_MAX_WIDTH: f32 = 420.0;
const INSPECTOR_MIN_WIDTH: f32 = 200.0;
const INSPECTOR_MAX_WIDTH: f32 = 720.0;
const EDITOR_MIN_WIDTH: f32 = 360.0;
const EDITOR_MAX_WIDTH: f32 = 800.0;
/// Below this viewport width the editor takes the inspector slot instead of
/// sitting side by side with Files/Search.
const EDITOR_SPLIT_VIEWPORT: f32 = 1180.0;
const CENTER_MIN_WIDTH: f32 = 320.0;

struct Attached {
    view: Entity<TerminalView>,
    _events: Subscription,
}

struct PaletteState {
    input: Entity<InputState>,
    query: String,
    selected: usize,
}

#[derive(Clone, Debug)]
struct FolderMenu {
    folder_id: String,
    folder_name: String,
    x: Pixels,
    y: Pixels,
}

#[derive(Clone, Debug)]
struct ProjectDrag {
    project_id: String,
    label: String,
}

#[derive(Clone, Debug)]
struct FolderDrag {
    folder_id: String,
    label: String,
}

struct SidebarDragPreview {
    label: String,
    offset: Point<Pixels>,
    folder: bool,
}

impl Render for SidebarDragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let icon = if self.folder { icons::FOLDER } else { icons::DOC };
        div()
            .pl(self.offset.x - px(92.0))
            .pt(self.offset.y - px(13.0))
            .child(
                div()
                    .w(px(184.0))
                    .h(px(26.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(8.0))
                    .rounded(px(5.0))
                    .bg(color(observed::SIDEBAR_CARD))
                    .border_1()
                    .border_color(color(observed::TAB_ACTIVE_INDICATOR))
                    .shadow_md()
                    .text_size(px(12.0))
                    .text_color(color(observed::TITLEBAR_TEXT))
                    .child(icons::icon(icon, 13.0, 13.0, color(observed::SIDEBAR_ICON)))
                    .child(div().flex_1().min_w_0().truncate().child(self.label.clone())),
            )
    }
}

#[derive(Clone, Debug)]
struct ProjectMenu {
    project_id: String,
    x: Pixels,
    y: Pixels,
}

#[derive(Clone, Debug)]
struct FilesMenu {
    x: Pixels,
    y: Pixels,
    rel: String,
    name: String,
    is_dir: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FilesMenuAction {
    Open,
    NewFile,
    NewFolder,
    NewScratch,
    Rename,
    Delete,
    Cut,
    Copy,
    Paste,
    CopyPath,
    Reveal,
    OpenTerminal,
}

impl FilesMenuAction {
    fn id(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::NewFile => "new-file",
            Self::NewFolder => "new-folder",
            Self::NewScratch => "new-scratch",
            Self::Rename => "rename",
            Self::Delete => "delete",
            Self::Cut => "cut",
            Self::Copy => "copy",
            Self::Paste => "paste",
            Self::CopyPath => "copy-path",
            Self::Reveal => "reveal",
            Self::OpenTerminal => "open-terminal",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::NewFile => "New file",
            Self::NewFolder => "New folder",
            Self::NewScratch => "New scratch file",
            Self::Rename => "Rename",
            Self::Delete => "Delete",
            Self::Cut => "Cut",
            Self::Copy => "Copy",
            Self::Paste => "Paste",
            Self::CopyPath => "Copy path",
            Self::Reveal => "Reveal in Explorer",
            Self::OpenTerminal => "Open in terminal",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FilesClipMode {
    Copy,
    Cut,
}

#[derive(Clone, Debug)]
struct FileClipboard {
    root: String,
    rel: String,
    #[allow(dead_code)]
    name: String,
    #[allow(dead_code)]
    is_dir: bool,
    mode: FilesClipMode,
}

#[derive(Clone, Debug)]
enum FilesNameKind {
    NewFile { dir: String },
    NewFolder { dir: String },
    Rename { rel: String },
}

#[derive(Clone, Debug)]
struct FilesNamePrompt {
    kind: FilesNameKind,
    input: Entity<InputState>,
    error: Option<SharedString>,
}

enum FilesOpDone {
    NewFile(String),
    NewFolder(String),
    Renamed { old_rel: String, new_rel: String },
}

fn rel_parent(rel: &str) -> String {
    rel.rsplit_once('/').map(|(parent, _)| parent.to_owned()).unwrap_or_default()
}

fn replace_rel_prefix(rel: &str, old: &str, new: &str) -> Option<String> {
    if rel == old {
        Some(new.to_owned())
    } else {
        rel.strip_prefix(&format!("{old}/")).map(|rest| format!("{new}/{rest}"))
    }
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

#[derive(Clone, Debug, PartialEq, Eq)]
enum FileAction {
    Close,
    Open { rel: String, line: Option<usize> },
    Reload { rel: String, line: Option<usize> },
}

enum OpenFileView {
    Loading { rel: String, name: String },
    Error { rel: String, name: String, message: String },
    Ready(OpenFile),
}

struct OpenFile {
    rel: String,
    name: String,
    path: PathBuf,
    editor: Entity<EditorState>,
    disk_bytes: Vec<u8>,
    saved_text: String,
    crlf: bool,
    bom: bool,
    dirty: bool,
    saving: bool,
    save_error: Option<String>,
    external: Option<String>,
    saved: bool,
    language: &'static str,
    _subscription: Subscription,
    _observer: Subscription,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditorBarMode {
    Find,
    GoToLine,
}

struct EditorBar {
    mode: EditorBarMode,
    input: Entity<InputState>,
    error: Option<SharedString>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InspectorMode {
    Files,
    Changes,
    Search,
}

#[derive(Clone, Debug, Default)]
struct TreeNode {
    loaded: bool,
    loading: bool,
    error: Option<String>,
    entries: Vec<TreeEntry>,
}

#[derive(Clone, Debug)]
enum TreeRowKind {
    Dir { expanded: bool, linked: bool },
    File,
    Message { text: String, retry: Option<String>, error: bool },
}

#[derive(Clone, Debug)]
struct TreeRow {
    depth: usize,
    name: String,
    rel: String,
    kind: TreeRowKind,
    status: Option<char>,
    ignored: bool,
}

#[derive(Clone, Debug)]
enum SearchStatus {
    Idle,
    Loading,
    Ready(SearchOutcome),
    Error(String),
}

#[derive(Clone, Debug)]
enum SearchRow {
    File { index: usize, collapsed: bool },
    Match { file: usize, match_index: usize },
}

struct FilesState {
    root: Option<String>,
    generation: u64,
    refresh_generation: u64,
    nodes: HashMap<String, TreeNode>,
    expanded: HashSet<String>,
    rows: Vec<TreeRow>,
    tree_list: ListState,
    git: RepoStatus,
    git_generation: u64,
    mode: InspectorMode,
    search_input: Option<Entity<InputState>>,
    search_include_input: Option<Entity<InputState>>,
    search_exclude_input: Option<Entity<InputState>>,
    query: String,
    case_sensitive: bool,
    regex: bool,
    include: String,
    exclude: String,
    filters_open: bool,
    search_status: SearchStatus,
    search_collapsed: HashSet<String>,
    search_rows: Vec<SearchRow>,
    search_list: ListState,
    search_generation: u64,
    open_file: Option<OpenFileView>,
    save_generation: u64,
    watcher: Option<FsWatcher>,
    watched_dirs: HashSet<PathBuf>,
    watch_task: Option<Task<()>>,
}

impl FilesState {
    fn new() -> Self {
        Self {
            root: None,
            generation: 0,
            refresh_generation: 0,
            nodes: HashMap::new(),
            expanded: HashSet::new(),
            rows: Vec::new(),
            tree_list: ListState::new(0, ListAlignment::Top, px(400.0)).with_uniform_item_height(px(FILES_ROW_HEIGHT)),
            git: RepoStatus::default(),
            git_generation: 0,
            mode: InspectorMode::Files,
            search_input: None,
            search_include_input: None,
            search_exclude_input: None,
            query: String::new(),
            case_sensitive: false,
            regex: false,
            include: String::new(),
            exclude: String::new(),
            filters_open: false,
            search_status: SearchStatus::Idle,
            search_collapsed: HashSet::new(),
            search_rows: Vec::new(),
            search_list: ListState::new(0, ListAlignment::Top, px(400.0)),
            search_generation: 0,
            open_file: None,
            save_generation: 0,
            watcher: None,
            watched_dirs: HashSet::new(),
            watch_task: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ChangeSelection {
    rel: String,
    staged: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChangesTab {
    Changes,
    History,
}

enum DiffState {
    Empty,
    Loading,
    Ready(DiffFile),
    Error(String),
    Cancelled,
}

enum HistoryState {
    Idle,
    Loading,
    Ready(Vec<HistoryEntry>),
    Error(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChangeOp {
    Stage,
    Unstage,
    StageAll,
    UnstageAll,
    Commit,
    CommitPush,
    Push,
}

impl ChangeOp {
    fn busy_label(self) -> &'static str {
        match self {
            Self::Stage | Self::Unstage => "Staging.",
            Self::StageAll | Self::UnstageAll => "Staging all.",
            Self::Commit => "Committing.",
            Self::CommitPush => "Committing and pushing.",
            Self::Push => "Pushing.",
        }
    }
}

enum ChangeOpOutcome {
    Ok,
    Message(String),
    Err(String),
    CommitPush(git::CommitPushResult),
}

enum AiState {
    Idle,
    Working,
    Ready,
    Error,
}

struct ChangesState {
    root: Option<String>,
    status_generation: u64,
    status: Option<RepoChanges>,
    status_loaded: bool,
    absent: bool,
    tab: ChangesTab,
    selected: Option<ChangeSelection>,
    center_open: bool,
    diff_generation: u64,
    diff: DiffState,
    history_generation: u64,
    history: HistoryState,
    message_input: Option<Entity<TextareaState>>,
    message: String,
    provider: CommitAiProvider,
    provider_menu_open: bool,
    ai_generation: u64,
    ai_cancel: Option<Arc<AtomicBool>>,
    ai: AiState,
    op: Option<ChangeOp>,
    op_generation: u64,
    error: Option<String>,
    success: Option<String>,
    commit_menu_open: bool,
}

impl ChangesState {
    fn new() -> Self {
        Self {
            root: None,
            status_generation: 0,
            status: None,
            status_loaded: false,
            absent: false,
            tab: ChangesTab::Changes,
            selected: None,
            center_open: false,
            diff_generation: 0,
            diff: DiffState::Empty,
            history_generation: 0,
            history: HistoryState::Idle,
            message_input: None,
            message: String::new(),
            provider: CommitAiProvider::Local,
            provider_menu_open: false,
            ai_generation: 0,
            ai_cancel: None,
            ai: AiState::Idle,
            op: None,
            op_generation: 0,
            error: None,
            success: None,
            commit_menu_open: false,
        }
    }

    fn busy(&self) -> bool {
        self.op.is_some() || matches!(self.ai, AiState::Working)
    }
}

enum Prompt {
    FilesName(FilesNamePrompt),
    Text(TextPrompt),
    DeleteFile { rel: String, name: String, is_dir: bool },
    Close(ConfirmClose),
    CloseFolder(ConfirmCloseFolder),
    DiscardFile { name: String, action: FileAction },
}

#[derive(Clone, Debug)]
struct ConfirmCloseFolder {
    folder_id: String,
    folder_name: String,
    project_ids: Vec<String>,
    project_names: Vec<String>,
}

struct TextPrompt {
    title: &'static str,
    description: String,
    input: Entity<InputState>,
    error: Option<SharedString>,
    action: TextPromptAction,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum TextPromptAction {
    NewFolder,
    RenameFolder(String),
    RenameMachine(String),
}

#[derive(Clone, Debug)]
struct BranchSelectorState {
    input: Entity<InputState>,
    query: String,
    selected: usize,
    path: String,
    branches: Vec<String>,
    current: Option<String>,
    pending: Option<String>,
    confirm: Option<String>,
    error: Option<String>,
}

#[derive(Clone)]
enum ToolOverlay {
    Worktree(WorktreeDialog),
    Notes(NotesDialog),
    Github(GithubDialog),
    Machines(MachinesDialog),
    Organize,
    Settings(SettingsDialog),
    Insights(InsightsDialog),
    Notifications,
    Help,
}

#[derive(Clone)]
struct WorktreeDialog {
    project_id: Option<String>,
    source: WorktreeSource,
    input: Entity<InputState>,
    value: String,
    error: Option<String>,
    busy: bool,
}

#[derive(Clone)]
struct NotesDialog {
    title_input: Entity<InputState>,
    body_input: Entity<TextareaState>,
    selected: Option<String>,
    error: Option<String>,
    busy: bool,
}

#[derive(Clone)]
struct GithubDialog {
    folder: Option<String>,
    filter_input: Entity<InputState>,
    query: String,
    items: Vec<GithubItem>,
    loading: bool,
    error: Option<String>,
}

#[derive(Clone)]
struct MachinesDialog {
    name_input: Entity<InputState>,
    target_input: Entity<InputState>,
    error: Option<String>,
    busy: bool,
}

#[derive(Clone)]
struct SettingsDialog {
    font_size_input: Entity<InputState>,
    scroll_input: Entity<InputState>,
    opacity_input: Entity<InputState>,
    copy_on_select: bool,
    clipboard_write: bool,
    pane_scrollbars: bool,
    desktop_notifications: bool,
    notify_on_done: bool,
    notify_only_when_unfocused: bool,
    integrations: Vec<crate::agent_integrations::IntegrationInfo>,
    error: Option<String>,
}

#[derive(Clone)]
struct InsightsDialog {
    loading: bool,
    ports: Vec<PortInfo>,
    error: Option<String>,
}

#[derive(Clone, Debug)]
struct NotificationItem {
    id: u64,
    title: String,
    body: String,
    terminal: Option<String>,
    time_ms: u64,
    unread: bool,
    tag: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MachineAction {
    Connect,
    Remove,
}

#[derive(Clone, Debug)]
enum FolderPickTarget {
    Project,
    Space { project_id: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MachineInfo {
    name: String,
    target: String,
    version: String,
    state: String,
    host: String,
    why: Option<String>,
}

impl MachineInfo {
    fn detail(&self) -> String {
        let mut detail = self.target.clone();
        if !self.version.trim().is_empty() {
            detail.push_str(&format!(" \u{b7} {}", self.version));
        }
        detail
    }

    fn state_tone(&self) -> u32 {
        match self.state.as_str() {
            "connected" => observed::STATUS_DONE,
            "connecting" => observed::STATUS_WORKING,
            "needs_login" => observed::STATUS_BLOCKED,
            "unreachable" => declared::STATUS_ERROR,
            _ => observed::SIDEBAR_MUTED,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct GitChangeSummary {
    files: usize,
    added: u32,
    deleted: u32,
    ahead: u32,
    behind: u32,
}

#[derive(Clone, Debug)]
struct ProjectInfo {
    branch: Option<String>,
    worktree: bool,
    branches: Vec<String>,
    favicon: Option<Arc<Image>>,
    changes: Option<GitChangeSummary>,
    github: bool,
}

#[derive(Clone, Debug)]
enum ProjectLinksState {
    Loading,
    Ready(GithubLinks),
    Error(String),
}

#[derive(Clone, Debug)]
struct ProjectLinksEntry {
    state: ProjectLinksState,
    generation: u64,
    fetched_at: Option<std::time::Instant>,
}

impl ProjectLinksEntry {
    fn fresh(&self) -> bool {
        match &self.state {
            ProjectLinksState::Loading => true,
            ProjectLinksState::Ready(_) => self.fetched_at.is_some_and(|at| at.elapsed() < Duration::from_secs(60)),
            ProjectLinksState::Error(_) => self.fetched_at.is_some_and(|at| at.elapsed() < Duration::from_secs(5)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum SidebarRow {
    Machine { key: String, name: String, detail: String, projects: usize, state: String },
    Folder { folder_id: String, name: String, collapsed: bool, projects: usize },
    Project { project_id: String, active: bool, agent_count: usize, sleeping: bool, agents: Vec<TerminalId> },
    CardTop { space_id: String, project_id: String, terminals: Vec<TerminalId> },
    Agent { terminal: TerminalId, depth: usize, in_card: bool },
    CardBottom,
    Worktree { space_id: String, project_id: String, terminals: Vec<TerminalId> },
    Gap { height: u16 },
    Empty { text: &'static str },
}

fn push_agent_rows(rows: &mut Vec<SidebarRow>, terminals: &[&Terminal], in_card: bool) {
    let ids: Vec<&str> = terminals.iter().map(|terminal| terminal.id.as_str()).collect();
    let mut children: HashMap<&str, Vec<&Terminal>> = HashMap::new();
    let mut roots = Vec::new();
    for terminal in terminals {
        let parent = terminal
            .parent
            .as_ref()
            .map(|parent| parent.as_str())
            .filter(|parent| ids.contains(parent) && *parent != terminal.id.as_str());
        if let Some(parent) = parent {
            children.entry(parent).or_default().push(*terminal);
        } else {
            roots.push(*terminal);
        }
    }
    fn push_rec(rows: &mut Vec<SidebarRow>, terminal: &Terminal, depth: usize, children: &HashMap<&str, Vec<&Terminal>>, seen: &mut Vec<String>, in_card: bool) {
        if seen.iter().any(|id| id == terminal.id.as_str()) {
            return;
        }
        seen.push(terminal.id.as_str().to_owned());
        rows.push(SidebarRow::Agent { terminal: terminal.id.clone(), depth, in_card });
        if let Some(kids) = children.get(terminal.id.as_str()) {
            for child in kids {
                push_rec(rows, child, depth + 1, children, seen, in_card);
            }
        }
    }
    let mut seen = Vec::new();
    for terminal in roots {
        push_rec(rows, terminal, 0, &children, &mut seen, in_card);
    }
    for terminal in terminals {
        if !seen.iter().any(|id| id == terminal.id.as_str()) {
            push_rec(rows, terminal, 0, &children, &mut seen, in_card);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AgentIconKind {
    Claude,
    OpenCode,
    Copilot,
    Pi,
    Codex,
    Antigravity,
    Doc,
    Generic,
    Terminal,
}

fn agent_icon_kind(terminal: Option<&Terminal>, status: Option<&AgentStatus>) -> AgentIconKind {
    let mut key = String::new();
    if let Some(terminal) = terminal {
        if let Some(name) = terminal.name.as_deref() {
            key.push_str(name);
            key.push(' ');
        }
        key.push_str(&terminal.program);
        key.push(' ');
        key.push_str(&terminal.title);
        key.push(' ');
    }
    if let Some(app) = status.and_then(|status| status.app.as_deref()) {
        key.push_str(app);
        key.push(' ');
    }
    let key = key.to_lowercase();
    let tokens: Vec<&str> = key.split(|c: char| !c.is_ascii_alphanumeric()).filter(|token| !token.is_empty()).collect();
    let has = |needle: &str| tokens.iter().any(|token| *token == needle);
    if key.contains("claude") {
        AgentIconKind::Claude
    } else if key.contains("opencode") || key.contains("open-code") || key.contains("open code") {
        AgentIconKind::OpenCode
    } else if key.contains("copilot") {
        AgentIconKind::Copilot
    } else if key.contains("antigravity") || has("agy") {
        AgentIconKind::Antigravity
    } else if has("pi") || has("omp") || key.contains("oh-my-pi") || key.contains("oh my pi") || key.contains("ohmy") {
        AgentIconKind::Pi
    } else if key.contains("codex") {
        AgentIconKind::Codex
    } else if key.contains("review") {
        AgentIconKind::Doc
    } else if status.is_some() {
        AgentIconKind::Generic
    } else {
        AgentIconKind::Terminal
    }
}

fn agent_icon_kind_for_id(id: &str) -> AgentIconKind {
    match id {
        "claude" => AgentIconKind::Claude,
        "codex" => AgentIconKind::Codex,
        "opencode" => AgentIconKind::OpenCode,
        "copilot" => AgentIconKind::Copilot,
        "pi" => AgentIconKind::Pi,
        "antigravity" => AgentIconKind::Antigravity,
        _ => AgentIconKind::Generic,
    }
}

fn agent_icon_element(kind: AgentIconKind) -> AnyElement {
    match kind {
        AgentIconKind::Claude => icons::icon(icons::STAR, 14.0, 14.0, color(observed::CLAUDE_ACCENT)).into_any_element(),
        AgentIconKind::OpenCode => img(icons::opencode_image()).w(px(11.0)).h(px(14.0)).into_any_element(),
        AgentIconKind::Copilot => icons::icon(icons::ROBOT, 16.0, 15.0, color(declared::TEXT_PRIMARY)).into_any_element(),
        AgentIconKind::Pi => icons::icon(icons::PI, 15.0, 15.0, color(declared::TEXT_PRIMARY)).into_any_element(),
        AgentIconKind::Codex => icons::icon(icons::CODEX, 15.0, 15.0, color(observed::SIDEBAR_CODEX_ICON)).into_any_element(),
        AgentIconKind::Antigravity => icons::icon(icons::ANTIGRAVITY, 15.0, 15.0, color(observed::SIDEBAR_ANTIGRAVITY_ICON)).into_any_element(),
        AgentIconKind::Doc => icons::icon(icons::DOC, 13.0, 15.0, color(declared::TEXT_PRIMARY)).into_any_element(),
        AgentIconKind::Generic => icons::icon(icons::ROBOT, 16.0, 15.0, color(declared::TEXT_PRIMARY)).into_any_element(),
        AgentIconKind::Terminal => icons::icon(icons::TERMINAL, 15.0, 15.0, color(observed::SIDEBAR_ICON)).into_any_element(),
    }
}

fn relative_activity(activity_ms: Option<u64>, now_ms: u64) -> Option<String> {
    let activity_ms = activity_ms.filter(|&ms| ms > 0)?;
    let elapsed = now_ms.saturating_sub(activity_ms) / 1000;
    if elapsed < 60 {
        Some("now".to_owned())
    } else if elapsed < 3600 {
        Some(format!("{}m", elapsed / 60))
    } else if elapsed < 86_400 {
        Some(format!("{}h", elapsed / 3600))
    } else {
        Some(format!("{}d", elapsed / 86_400))
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn path_basename(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['/', '\\']);
    trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed)
}

fn space_title(space: Option<&sasori_domain::Space>, project: Option<&sasori_domain::Project>, info: Option<&ProjectInfo>) -> String {
    if info.is_some_and(|info| info.worktree) {
        let path = space.map(|space| space.folder.as_str()).filter(|folder| !folder.trim().is_empty()).or_else(|| project.map(|project| project.path.as_str()));
        if let Some(path) = path {
            let name = path_basename(path);
            if !name.is_empty() {
                return name.to_owned();
            }
        }
    }
    if let Some(branch) = info.and_then(|info| info.branch.as_deref()).map(str::trim).filter(|branch| !branch.is_empty()) {
        let tail = branch.rsplit(['/', '\\']).next().unwrap_or(branch);
        if !tail.is_empty() {
            return tail.to_owned();
        }
    }
    space
        .map(|space| space.name.trim())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .or_else(|| project.map(|project| project.name.clone()))
        .unwrap_or_else(|| "space".to_owned())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    NewTerminal,
    SplitRight,
    SplitDown,
    SplitLeft,
    SplitUp,
    ClosePane,
    CloseTab,
    ToggleZoom,
    FocusNextPane,
    FocusPrevPane,
    NextTab,
    PrevTab,
    AddProject,
    AddSpace,
    ToggleFiles,
    SearchFiles,
    SaveFile,
    OpenFile,
    EditorFind,
    EditorGoToLine,
    EditorReload,
    CloseEditor,
    NewScratchFile,
    ShowChanges,
    SwitchBranch,
    NewWorktree,
    ShowNotes,
    ShowGithub,
    ManageMachines,
    OrganizeSidebar,
    ToggleSleepProject,
    OpenSettings,
    ShowInsights,
    ShowNotifications,
    ShowHelp,
    Refresh,
}

impl Command {
    const ALL: &'static [Command] = &[
        Command::NewTerminal,
        Command::SplitRight,
        Command::SplitDown,
        Command::SplitLeft,
        Command::SplitUp,
        Command::ClosePane,
        Command::CloseTab,
        Command::ToggleZoom,
        Command::FocusNextPane,
        Command::FocusPrevPane,
        Command::NextTab,
        Command::PrevTab,
        Command::AddProject,
        Command::AddSpace,
        Command::ToggleFiles,
        Command::SearchFiles,
        Command::SaveFile,
        Command::OpenFile,
        Command::EditorFind,
        Command::EditorGoToLine,
        Command::EditorReload,
        Command::CloseEditor,
        Command::NewScratchFile,
        Command::ShowChanges,
        Command::SwitchBranch,
        Command::NewWorktree,
        Command::ShowNotes,
        Command::ShowGithub,
        Command::ManageMachines,
        Command::OrganizeSidebar,
        Command::ToggleSleepProject,
        Command::OpenSettings,
        Command::ShowInsights,
        Command::ShowNotifications,
        Command::ShowHelp,
        Command::Refresh,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::NewTerminal => "New terminal tab",
            Self::SplitRight => "Split terminal right (same tab)",
            Self::SplitDown => "Split terminal down (same tab)",
            Self::SplitLeft => "Split terminal left (same tab)",
            Self::SplitUp => "Split terminal up (same tab)",
            Self::ClosePane => "Close focused pane",
            Self::CloseTab => "Close current tab",
            Self::ToggleZoom => "Toggle pane zoom",
            Self::FocusNextPane => "Focus next pane",
            Self::FocusPrevPane => "Focus previous pane",
            Self::NextTab => "Next tab",
            Self::PrevTab => "Previous tab",
            Self::AddProject => "Add project folder",
            Self::AddSpace => "Add space from folder",
            Self::ToggleFiles => "Toggle Files panel",
            Self::SearchFiles => "Search in files",
            Self::SaveFile => "Save file",
            Self::OpenFile => "Open file in editor",
            Self::EditorFind => "Find in file",
            Self::EditorGoToLine => "Go to line",
            Self::EditorReload => "Reload open file",
            Self::CloseEditor => "Close editor",
            Self::NewScratchFile => "New scratch file",
            Self::ShowChanges => "Show changes (git)",
            Self::SwitchBranch => "Switch branch",
            Self::NewWorktree => "New worktree",
            Self::ShowNotes => "Show notes",
            Self::ShowGithub => "Show issues & pull requests",
            Self::ManageMachines => "Manage machines",
            Self::OrganizeSidebar => "Organize sidebar (folders & order)",
            Self::ToggleSleepProject => "Sleep / wake active project",
            Self::OpenSettings => "Open settings",
            Self::ShowInsights => "Resources, ports & limits",
            Self::ShowNotifications => "Show notifications",
            Self::ShowHelp => "Help & shortcuts",
            Self::Refresh => "Refresh workspace",
        }
    }

    fn shortcut(self) -> &'static str {
        match self {
            Self::NewTerminal => "Ctrl+Shift+T",
            Self::SplitRight => "Ctrl+Shift+E",
            Self::SplitDown => "Ctrl+Shift+D",
            Self::SplitLeft => "",
            Self::SplitUp => "",
            Self::ClosePane => "Ctrl+Shift+W",
            Self::CloseTab => "",
            Self::ToggleZoom => "Ctrl+Shift+Z",
            Self::FocusNextPane => "",
            Self::FocusPrevPane => "",
            Self::NextTab => "Ctrl+Tab",
            Self::PrevTab => "Ctrl+Shift+Tab",
            Self::AddProject => "",
            Self::AddSpace => "",
            Self::ToggleFiles => "Ctrl+Shift+B",
            Self::SearchFiles => "Ctrl+Alt+F",
            Self::SaveFile => "Ctrl+S",
            Self::OpenFile => "",
            Self::EditorFind => "Ctrl+F",
            Self::EditorGoToLine => "Ctrl+G",
            Self::EditorReload => "",
            Self::CloseEditor => "",
            Self::NewScratchFile => "",
            Self::ShowChanges => "",
            Self::SwitchBranch => "",
            Self::NewWorktree => "",
            Self::ShowNotes => "",
            Self::ShowGithub => "",
            Self::ManageMachines => "",
            Self::OrganizeSidebar => "",
            Self::ToggleSleepProject => "",
            Self::OpenSettings => "",
            Self::ShowInsights => "",
            Self::ShowNotifications => "",
            Self::ShowHelp => "",
            Self::Refresh => "",
        }
    }

    fn keywords(self) -> &'static str {
        match self {
            Self::NewTerminal => "new terminal tab create shell",
            Self::SplitRight => "split right split terminal pane tab vertical right side",
            Self::SplitDown => "split down split terminal pane tab horizontal down below",
            Self::SplitLeft => "split left split terminal pane tab vertical left side",
            Self::SplitUp => "split up split terminal pane tab horizontal up above",
            Self::ClosePane => "close kill remove terminal pane",
            Self::CloseTab => "close kill remove tab terminals",
            Self::ToggleZoom => "zoom maximize focus terminal pane",
            Self::FocusNextPane => "focus next terminal pane split",
            Self::FocusPrevPane => "focus previous terminal pane split",
            Self::NextTab => "next tab terminal",
            Self::PrevTab => "previous tab terminal",
            Self::AddProject => "add project folder workspace",
            Self::AddSpace => "add space folder workspace",
            Self::ToggleFiles => "toggle hide show files sidebar",
            Self::SearchFiles => "search find in files",
            Self::SaveFile => "save write file editor",
            Self::OpenFile => "open file editor files tree choose",
            Self::EditorFind => "find search in file editor current",
            Self::EditorGoToLine => "go to line goto editor current",
            Self::EditorReload => "reload refresh open file editor",
            Self::CloseEditor => "close editor file panel",
            Self::NewScratchFile => "new scratch file note editor tmp",
            Self::ShowChanges => "changes git diff stage commit history changes",
            Self::SwitchBranch => "switch branch checkout",
            Self::NewWorktree => "worktree branch issue pr create",
            Self::ShowNotes => "notes note markdown project",
            Self::ShowGithub => "issues pull requests github pr",
            Self::ManageMachines => "machines remote ssh connect",
            Self::OrganizeSidebar => "organize folders folder order sidebar sleep wake",
            Self::ToggleSleepProject => "sleep wake project",
            Self::OpenSettings => "settings preferences options",
            Self::ShowInsights => "resources ports usage limits system",
            Self::ShowNotifications => "notifications alerts",
            Self::ShowHelp => "help shortcuts about",
            Self::Refresh => "refresh reload workspace",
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SidebarEdge {
    Left,
    Right,
    Editor,
}

#[derive(Clone, Copy, Debug)]
struct SidebarDrag {
    edge: SidebarEdge,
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
    space_info: HashMap<String, ProjectInfo>,
    info_generation: u64,
    project_links: HashMap<String, ProjectLinksEntry>,
    project_links_generation: u64,
    project_links_expanded: HashMap<String, bool>,
    project_links_show_all: HashSet<String>,
    sidebar_rows: Vec<SidebarRow>,
    sidebar_list: ListState,
    notice: Option<SharedString>,
    notifications: Vec<NotificationItem>,
    notification_seq: u64,
    notes: Vec<Note>,
    creating: bool,
    picking_folder: Option<FolderPickTarget>,
    editors: Vec<EditorInfo>,
    agents: Vec<AgentInfo>,
    editor_menu_open: bool,
    palette: Option<PaletteState>,
    prompt: Option<Prompt>,
    project_menu: Option<ProjectMenu>,
    folder_menu: Option<FolderMenu>,
    tab_menu_open: bool,
    selector_open: bool,
    branch_selector: Option<BranchSelectorState>,
    tool: Option<ToolOverlay>,
    sidebar_collapsed: bool,
    sidebar_drag: Option<SidebarDrag>,
    pane_drag: Option<PaneDrag>,
    editor_bar: Option<EditorBar>,
    files_menu: Option<FilesMenu>,
    files_clipboard: Option<FileClipboard>,
    files: FilesState,
    changes: ChangesState,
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
            space_info: HashMap::new(),
            info_generation: 0,
            project_links: HashMap::new(),
            project_links_generation: 0,
            project_links_expanded: HashMap::new(),
            project_links_show_all: HashSet::new(),
            sidebar_rows: Vec::new(),
            sidebar_list: ListState::new(0, ListAlignment::Top, px(400.0)),
            notice: None,
            notifications: Vec::new(),
            notification_seq: 0,
            notes: Vec::new(),
            creating: false,
            picking_folder: None,
            editors: Vec::new(),
            agents: Vec::new(),
            editor_menu_open: false,
            palette: None,
            prompt: None,
            project_menu: None,
            folder_menu: None,
            tab_menu_open: false,
            selector_open: false,
            branch_selector: None,
            tool: None,
            sidebar_collapsed: false,
            sidebar_drag: None,
            pane_drag: None,
            editor_bar: None,
            files_menu: None,
            files_clipboard: None,
            files: FilesState::new(),
            changes: ChangesState::new(),
            focus,
            _window_observers: Vec::new(),
        };
        shell._window_observers.push(cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.refresh_after_activation(window, cx);
            }
        }));
        let detect = cx.background_executor().spawn(async { crate::editors::detect() });
        cx.spawn_in(window, async move |this, cx| {
            let editors = detect.await;
            let _ = this.update_in(cx, |this, _, cx| {
                this.editors = editors;
                cx.notify();
            });
        })
        .detach();
        let detect_agents = cx.background_executor().spawn(async { crate::agents::detect() });
        cx.spawn_in(window, async move |this, cx| {
            let agents = detect_agents.await;
            let _ = this.update_in(cx, |this, _, cx| {
                this.agents = agents;
                cx.notify();
            });
        })
        .detach();
        let notes_path = crate::notes::home_path();
        let load_notes = cx.background_executor().spawn(async move { crate::notes::load(&notes_path) });
        cx.spawn_in(window, async move |this, cx| {
            let notes = load_notes.await;
            let _ = this.update_in(cx, |this, _, cx| {
                for note in notes {
                    if !this.notes.iter().any(|existing| existing.id == note.id) {
                        this.notes.push(note);
                    }
                }
                this.notes.sort_by(|a, b| b.updated_ms.cmp(&a.updated_ms));
                cx.notify();
            });
        })
        .detach();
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
                if terminal.parent.is_none() {
                    let previous_state = old.as_ref().and_then(|previous| previous.status.as_ref()).map(|status| &status.state);
                    let next_state = terminal.status.as_ref().map(|status| &status.state);
                    let looking = window.is_window_active()
                        && self.visible_terminals().iter().any(|address| address == id.as_str());
                    let settings = crate::settings::get();
                    if let Some(kind) =
                        crate::notifications::alert_for(previous_state, next_state, looking, settings.notify_on_done)
                    {
                        let label = terminal.label().to_owned();
                        let message = terminal
                            .status
                            .as_ref()
                            .and_then(|status| status.message.clone())
                            .filter(|message| !message.trim().is_empty());
                        let (title, body) = match kind {
                            crate::notifications::AlertKind::Done => (
                                format!("{label} finished"),
                                message.unwrap_or_else(|| "The agent finished its turn.".to_owned()),
                            ),
                            crate::notifications::AlertKind::Blocked | crate::notifications::AlertKind::Failed => {
                                let state = terminal.status.as_ref().map(|status| status.state.label().to_lowercase()).unwrap_or_else(|| "blocked".into());
                                (format!("{label} {state}"), message.unwrap_or_else(|| format!("{label} needs attention.")))
                            }
                        };
                        let tag = crate::notifications::notification_tag(id.as_str(), kind);
                        let post_os = settings.desktop_notifications
                            && (!settings.notify_only_when_unfocused || !looking);
                        self.add_notification_with_tag(title, body, Some(id.as_str().to_owned()), Some(tag), post_os, cx);
                    }
                }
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
        if self.active_project_sleeping() {
            return Vec::new();
        }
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
        if self.palette.is_none()
            && self.prompt.is_none()
            && self.tool.is_none()
            && !self.selector_open
            && !self.active_project_sleeping()
            && self.last_focused_terminal != active
        {
            self.focus_active_terminal(window, cx);
        }
    }

    fn focus_active_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() || self.prompt.is_some() || self.tool.is_some() || self.selector_open || self.active_project_sleeping() {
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
                self.add_notification(title.clone(), body.clone(), None, cx);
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
        self.selector_open = false;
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
        self.selector_open = false;
        self.changes.center_open = false;
        if self.workspace.select_space(space_id) {
            self.last_focused_terminal = None;
            self.rebuild_sidebar();
            self.persist_workspace(window, cx);
            self.sync_views(window, cx);
            cx.notify();
        }
    }

    fn select_tab(&mut self, space_id: &str, tab_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.changes.center_open = false;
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
        self.spawn_terminal(None, window, cx);
    }

    fn spawn_terminal(&mut self, cwd_override: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.spawn_terminal_in(None, cwd_override, Vec::new(), window, cx);
    }

    fn spawn_agent_session(&mut self, project_id: &str, agent: &AgentInfo, window: &mut Window, cx: &mut Context<Self>) {
        let argv = crate::agents::command_argv(agent);
        self.spawn_terminal_in(Some(project_id.to_owned()), None, argv, window, cx);
    }

    fn spawn_terminal_in(
        &mut self,
        project_id: Option<String>,
        cwd_override: Option<String>,
        argv: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.core.clone().filter(|_| self.can_create()) else { return };
        self.creating = true;
        self.notice = None;
        let display = crate::terminal::initial_display(window);
        let target_space_id = if let Some(project_id) = project_id.as_deref() {
            self.workspace
                .spaces
                .iter()
                .find(|space| space.project_id.as_deref() == Some(project_id))
                .map(|space| space.id.clone())
        } else {
            self.workspace.active_space_id()
        };
        let project = project_id.as_deref().and_then(|id| self.workspace.project(id)).cloned();
        let cwd = cwd_override
            .filter(|folder| !folder.trim().is_empty())
            .or_else(|| target_space_id.as_deref().and_then(|id| self.workspace.space(id)).map(|space| space.folder.clone()).filter(|folder| !folder.trim().is_empty()))
            .or_else(|| project.as_ref().map(|project| project.path.clone()).filter(|folder| !folder.trim().is_empty()))
            .or_else(|| self.active_space_folder().filter(|folder| !folder.trim().is_empty()))
            .or_else(|| {
                self.active_terminal()
                    .and_then(|address| self.store.position(&TerminalId::new(address)).and_then(|row| self.store.get(row)).map(|t| t.cwd.clone()))
                    .filter(|cwd| !cwd.trim().is_empty())
            })
            .or_else(|| std::env::home_dir().map(|home| home.to_string_lossy().into_owned()));
        let cwd_for_run = cwd.clone();
        let machine = project.as_ref().and_then(|project| project.machine.clone());
        let run = cx.background_executor().spawn(async move {
            core.run(argv, cwd_for_run, json!({"sasori.created": "true"}), machine.as_deref(), Some(SIZE_HINT), display)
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
                                let space_id = if let Some(space_id) = target_space_id.clone() {
                                    this.workspace.add_tab(&space_id, "", &address);
                                    space_id
                                } else if let Some(space) = this.workspace.active_space_id() {
                                    this.workspace.add_tab(&space, "", &address);
                                    space
                                } else {
                                    let folder = cwd.clone().unwrap_or_default();
                                    let name = folder.rsplit(['/', '\\']).next().unwrap_or("workspace").to_owned();
                                    let (_, space) = this.workspace.add_project(&name, &folder, None);
                                    this.workspace.add_tab(&space, "", &address);
                                    space
                                };
                                this.workspace.select_space(&space_id);
                            }
                            this.rebuild_sidebar();
                            this.persist_workspace(window, cx);
                        }
                        if let Some(project_id) = project_id.clone().or_else(|| this.active_project_id()) {
                            this.workspace.set_project_sleeping(&project_id, false);
                        }
                        this.last_focused_terminal = None;
                        this.sync_views(window, cx);
                        cx.notify();
                    }
                    Err(error) => {
                        this.notice = Some(format!("Couldn't start a terminal: {error:#}").into());
                        cx.notify();
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn split_active(&mut self, axis: SplitAxis, before: bool, window: &mut Window, cx: &mut Context<Self>) {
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
                            let split = if before {
                                this.workspace.split_pane_before(&space_id, &tab_id, &target_pane, axis, &address)
                            } else {
                                this.workspace.split_pane(&space_id, &tab_id, &target_pane, axis, &address)
                            };
                            if let Some(pane_id) = split {
                                // Keep the split inside the tab the person started from,
                                // even if adopting the new terminal briefly touched tabs.
                                this.workspace.focus_pane(&space_id, &tab_id, &pane_id);
                            } else {
                                this.workspace.add_terminal_tab(
                                    &Terminal {
                                        id: TerminalId::new(address.clone()),
                                        name: None,
                                        title: address.clone(),
                                        program: String::new(),
                                        cwd: String::new(),
                                        status: None,
                                        parent: None,
                                        activity_ms: None,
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
        let spaces: Vec<(String, String)> = self
            .workspace
            .spaces
            .iter()
            .filter(|space| space.machine.is_none() && !space.folder.trim().is_empty())
            .map(|space| (space.id.clone(), space.folder.clone()))
            .collect();
        if projects.is_empty() && spaces.is_empty() {
            self.project_info.clear();
            self.space_info.clear();
            return;
        }
        let task = cx.background_executor().spawn(async move {
            let mut project_infos = Vec::new();
            for (id, path) in projects {
                let git = crate::services::git_info(&path);
                let branches = if git.is_some() { crate::services::git_branches(&path) } else { Vec::new() };
                let changes = if git.is_some() {
                    crate::git::status(&path).as_ref().map(summary_from_repo)
                } else {
                    None
                };
                let github = git.is_some() && crate::github::has_github_remote(&path);
                let favicon = crate::services::project_favicon(&path);
                if git.is_some() || favicon.is_some() {
                    project_infos.push((id, git, branches, favicon, changes, github));
                }
            }
            let mut space_infos = Vec::new();
            for (id, path) in spaces {
                let git = crate::services::git_info(&path);
                let branches = if git.is_some() { crate::services::git_branches(&path) } else { Vec::new() };
                if git.is_some() {
                    space_infos.push((id, git, branches));
                }
            }
            (project_infos, space_infos)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (project_infos, space_infos) = task.await;
            let _ = this.update_in(cx, |this, _, cx| {
                if this.info_generation != generation {
                    return;
                }
                this.project_info = project_infos
                    .into_iter()
                    .map(|(id, git, branches, favicon, changes, github)| {
                        let (branch, worktree) = git.map(|info| (info.branch, info.worktree)).unwrap_or((None, false));
                        let favicon = favicon.map(|favicon| {
                            let format = match favicon.kind {
                                crate::services::FaviconKind::Ico => ImageFormat::Ico,
                                crate::services::FaviconKind::Png => ImageFormat::Png,
                                crate::services::FaviconKind::Svg => ImageFormat::Svg,
                            };
                            Arc::new(Image::from_bytes(format, favicon.bytes))
                        });
                        (id, ProjectInfo { branch, worktree, branches, favicon, changes, github })
                    })
                    .collect();
                this.space_info = space_infos
                    .into_iter()
                    .map(|(id, git, branches)| {
                        let (branch, worktree) = git.map(|info| (info.branch, info.worktree)).unwrap_or((None, false));
                        (id, ProjectInfo { branch, worktree, branches, favicon: None, changes: None, github: false })
                    })
                    .collect();
                this.rebuild_sidebar();
                cx.notify();
            });
        })
        .detach();
    }

    fn active_branch(&self) -> Option<String> {
        let space = self.workspace.active_space_ref()?;
        self.space_info
            .get(&space.id)
            .and_then(|info| info.branch.clone())
            .or_else(|| space.branch.clone())
            .or_else(|| {
                space
                    .project_id
                    .as_deref()
                    .and_then(|id| self.project_info.get(id))
                    .and_then(|info| info.branch.clone())
            })
    }

    fn active_project_sleeping(&self) -> bool {
        self.workspace
            .active_space_ref()
            .and_then(|space| space.project_id.as_deref())
            .and_then(|id| self.workspace.project(id))
            .is_some_and(|project| project.sleeping)
    }

    fn active_project_id(&self) -> Option<String> {
        self.workspace
            .active_space_ref()
            .and_then(|space| space.project_id.clone())
    }

    fn terminal_space_id(&self, terminal: &Terminal, live: &[Terminal]) -> Option<String> {
        if let Some((space, _)) = self.workspace.tab_for_terminal(terminal.id.as_str()) {
            return Some(space.id.clone());
        }
        if let Some(parent) = &terminal.parent {
            let mut current = parent.clone();
            for _ in 0..32 {
                let Some(parent_terminal) = live.iter().find(|candidate| candidate.id == current) else { break };
                if let Some((space, _)) = self.workspace.tab_for_terminal(parent_terminal.id.as_str()) {
                    return Some(space.id.clone());
                }
                let Some(next) = parent_terminal.parent.clone() else { break };
                current = next;
            }
        }
        let project_id = self.workspace.project_for_terminal(terminal, live)?;
        self.workspace
            .spaces
            .iter()
            .find(|space| space.project_id.as_deref() == Some(project_id.as_str()))
            .map(|space| space.id.clone())
    }

    fn rebuild_sidebar(&mut self) {
        let live = self.live_terminals();
        let active_space_id = self.workspace.active_space_id();
        let mut rows = Vec::new();
        let mut machine_keys: Vec<(Option<String>, String, String, String)> =
            vec![(None, "Local".to_owned(), "this computer".to_owned(), "connected".to_owned())];
        for machine in &self.machines {
            machine_keys.push((Some(machine.name.clone()), machine.name.clone(), machine.detail(), machine.state.clone()));
        }
        for project in &self.workspace.projects {
            if let Some(machine) = &project.machine
                && !machine_keys.iter().any(|(key, _, _, _)| key.as_deref() == Some(machine.as_str()))
            {
                machine_keys.push((Some(machine.clone()), machine.clone(), "remote".to_owned(), "connecting".to_owned()));
            }
        }
        let push_project = |rows: &mut Vec<SidebarRow>, project: &sasori_domain::Project| {
            if !rows.is_empty()
                && !matches!(
                    rows.last(),
                    Some(SidebarRow::Machine { .. } | SidebarRow::Folder { .. } | SidebarRow::Gap { .. })
                )
            {
                rows.push(SidebarRow::Gap { height: 8 });
            }
            let project_terminals: Vec<&Terminal> = live
                .iter()
                .filter(|terminal| self.workspace.project_for_terminal(terminal, &live).as_deref() == Some(project.id.as_str()))
                .collect();
            let active = self.workspace.spaces.iter().any(|space| {
                space.project_id.as_deref() == Some(project.id.as_str()) && active_space_id.as_deref() == Some(space.id.as_str())
            });
            let agents: Vec<TerminalId> = project_terminals
                .iter()
                .copied()
                .filter(|terminal| agent_icon_kind(Some(terminal), terminal.status.as_ref()) != AgentIconKind::Terminal)
                .map(|terminal| terminal.id.clone())
                .collect();
            rows.push(SidebarRow::Project {
                project_id: project.id.clone(),
                active,
                agent_count: project_terminals.len(),
                sleeping: project.sleeping,
                agents,
            });
            if project.collapsed || project.sleeping {
                return;
            }
            if active {
                let active_space = active_space_id
                    .as_deref()
                    .and_then(|id| self.workspace.space(id))
                    .filter(|space| space.project_id.as_deref() == Some(project.id.as_str()))
                    .or_else(|| self.workspace.spaces.iter().find(|space| space.project_id.as_deref() == Some(project.id.as_str())));
                let Some(active_space) = active_space else { return };
                let card_terminals: Vec<&Terminal> = project_terminals
                    .iter()
                    .copied()
                    .filter(|terminal| self.terminal_space_id(terminal, &live).as_deref() == Some(active_space.id.as_str()))
                    .collect();
                let card_ids: Vec<TerminalId> = card_terminals.iter().map(|terminal| terminal.id.clone()).collect();
                rows.push(SidebarRow::CardTop {
                    space_id: active_space.id.clone(),
                    project_id: project.id.clone(),
                    terminals: card_ids,
                });
                push_agent_rows(rows, &card_terminals, true);
                rows.push(SidebarRow::CardBottom);
                let others: Vec<&sasori_domain::Space> = self
                    .workspace
                    .spaces
                    .iter()
                    .filter(|space| space.project_id.as_deref() == Some(project.id.as_str()) && space.id != active_space.id)
                    .collect();
                if !others.is_empty() {
                    rows.push(SidebarRow::Gap { height: 7 });
                    for space in others {
                        let terminals: Vec<TerminalId> = project_terminals
                            .iter()
                            .copied()
                            .filter(|terminal| self.terminal_space_id(terminal, &live).as_deref() == Some(space.id.as_str()))
                            .map(|terminal| terminal.id.clone())
                            .collect();
                        rows.push(SidebarRow::Worktree { space_id: space.id.clone(), project_id: project.id.clone(), terminals });
                    }
                }
            } else {
                push_agent_rows(rows, &project_terminals, false);
            }
        };
        for (machine, name, detail, state) in machine_keys {
            let projects: Vec<&sasori_domain::Project> = self.workspace.projects.iter().filter(|project| project.machine == machine).collect();
            if machine.is_some() {
                if projects.is_empty() {
                    continue;
                }
                rows.push(SidebarRow::Machine {
                    key: format!("machine-{}", machine.as_deref().unwrap_or("local")),
                    name,
                    detail,
                    projects: projects.len(),
                    state,
                });
            } else if projects.is_empty() && !self.workspace.projects.is_empty() {
                continue;
            }
            if machine.is_none() && !self.workspace.folders.is_empty() {
                for folder in self.workspace.folders.clone() {
                    let grouped: Vec<&sasori_domain::Project> = projects
                        .iter()
                        .copied()
                        .filter(|project| project.folder_id.as_deref() == Some(folder.id.as_str()))
                        .collect();
                    rows.push(SidebarRow::Folder {
                        folder_id: folder.id.clone(),
                        name: folder.name.clone(),
                        collapsed: folder.collapsed,
                        projects: grouped.len(),
                    });
                    if !folder.collapsed {
                        for project in grouped {
                            push_project(&mut rows, project);
                        }
                    }
                }
                let ungrouped: Vec<&sasori_domain::Project> = projects
                    .iter()
                    .copied()
                    .filter(|project| project.folder_id.is_none())
                    .collect();
                if !ungrouped.is_empty() && !self.workspace.folders.is_empty() {
                    rows.push(SidebarRow::Gap { height: 10 });
                }
                for project in ungrouped {
                    push_project(&mut rows, project);
                }
            } else {
                for project in projects {
                    push_project(&mut rows, project);
                }
            }
        }
        if rows.is_empty() {
            rows.push(SidebarRow::Empty { text: "No projects yet. Use + to add a folder." });
        }
        self.sidebar_rows = rows;
        self.sidebar_list.reset(self.sidebar_rows.len());
    }

    fn palette_commands(&self) -> Vec<Command> {
        let query = self.palette.as_ref().map(|palette| palette.query.trim().to_lowercase()).unwrap_or_default();
        Command::ALL
            .iter()
            .copied()
            .filter(|command| {
                query.is_empty()
                    || command.label().to_lowercase().contains(&query)
                    || command.shortcut().to_lowercase().contains(&query)
                    || command.keywords().contains(&query)
            })
            .collect()
    }

    fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.selector_open = false;
        self.branch_selector = None;
        self.project_menu = None;
        self.folder_menu = None;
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

    /// Opens the OS folder picker, then adds the chosen folder as a project.
    /// The picker runs on its own STA thread so the UI stays responsive and
    /// Windows never re-enters GPUI while the dialog is open.
    fn open_project_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_folder_picker(FolderPickTarget::Project, window, cx);
    }

    fn open_space_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project_id) = self
            .workspace
            .active_space_ref()
            .and_then(|space| space.project_id.clone())
        else {
            self.notice = Some("Select a project before adding a space.".into());
            cx.notify();
            return;
        };
        self.open_folder_picker(FolderPickTarget::Space { project_id }, window, cx);
    }

    fn open_folder_picker(&mut self, target: FolderPickTarget, window: &mut Window, cx: &mut Context<Self>) {
        if self.picking_folder.is_some() || self.prompt.is_some() {
            return;
        }
        self.selector_open = false;
        self.branch_selector = None;
        self.tab_menu_open = false;
        self.tool = None;
        self.picking_folder = Some(target.clone());
        let owner = crate::folder_picker::owner_window();
        let (sender, receiver) = async_channel::bounded(1);
        if let Err(error) = std::thread::Builder::new().name("sasori-folder-picker".to_owned()).spawn(move || {
            let _ = sender.send_blocking(crate::folder_picker::pick_folder(owner));
        }) {
            self.picking_folder = None;
            self.notice = Some(format!("Couldn't start the folder picker: {error}").into());
            cx.notify();
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let result = receiver.recv().await.unwrap_or_else(|_| Err("The folder picker closed unexpectedly.".to_owned()));
            let _ = this.update_in(cx, |this, window, cx| {
                this.picking_folder = None;
                match result {
                    Ok(Some(path)) => {
                        let path = path.to_string_lossy().into_owned();
                        match target {
                            FolderPickTarget::Project => this.add_project_path(path, window, cx),
                            FolderPickTarget::Space { project_id } => this.add_space_path(&project_id, path, window, cx),
                        }
                    }
                    Ok(None) => {
                        this.focus_active_terminal(window, cx);
                        if this.workspace.active_terminal().is_none() {
                            this.restore_root_focus(window, cx);
                        }
                    }
                    Err(error) => this.notice = Some(format!("Couldn't open the folder picker: {error}").into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn add_space_path(&mut self, project_id: &str, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let path = path.trim().to_owned();
        if path.is_empty() {
            self.notice = Some("Choose a folder for the space.".into());
            cx.notify();
            return;
        }
        let project_id = project_id.to_owned();
        let check_path = path.clone();
        let task = cx.background_executor().spawn(async move { std::path::Path::new(&check_path).is_dir() });
        cx.spawn_in(window, async move |this, cx| {
            let exists = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !exists {
                    this.notice = Some("That folder doesn't exist.".into());
                    cx.notify();
                    return;
                }
                let machine = this
                    .workspace
                    .project(&project_id)
                    .and_then(|project| project.machine.clone());
                let Some(space_id) = this.workspace.add_space(&project_id, "", &path, machine.as_deref(), None) else {
                    this.notice = Some("Couldn't add the space to this project.".into());
                    cx.notify();
                    return;
                };
                this.workspace.select_space(&space_id);
                this.last_focused_terminal = None;
                this.rebuild_sidebar();
                this.refresh_project_info(window, cx);
                this.persist_workspace(window, cx);
                this.sync_views(window, cx);
                this.notice = Some(format!("Added space {}", path_basename(&path).to_owned()).into());
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn open_project_in_editor(&mut self, editor: EditorInfo, window: &mut Window, cx: &mut Context<Self>) {
        self.editor_menu_open = false;
        let Some(folder) = self.files_root_for_active() else {
            self.notice = Some("No project folder in this space.".into());
            cx.notify();
            return;
        };
        let label = editor.label.clone();
        let task = cx.background_executor().spawn(async move { crate::editors::open(&editor, &PathBuf::from(folder)) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, _, cx| {
                if let Err(error) = result {
                    this.notice = Some(format!("Couldn't open {label}: {error}").into());
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn open_with_selector(&mut self, cx: &mut Context<Self>) -> Div {
        let open = self.editor_menu_open;
        let has_folder = self.files_root_for_active().is_some();
        let button = div()
            .id("open-with")
            .debug_selector(|| "open-with".to_owned())
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.0))
            .h(px(24.0))
            .px(px(7.0))
            .rounded(px(4.0))
            .text_size(px(11.0))
            .line_height(relative(1.0))
            .text_color(color(if has_folder { observed::TAB_TEXT } else { observed::TEXT_MUTED }))
            .when(open, |button| button.bg(color(observed::SURFACE_HOVER)))
            .when(has_folder, |button| {
                button
                    .cursor_pointer()
                    .hover(|style| style.bg(color(observed::SURFACE_HOVER)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.editor_menu_open = !this.editor_menu_open;
                        this.tab_menu_open = false;
                        this.selector_open = false;
                        cx.notify();
                    }))
            })
            .child("Open with")
            .child(div().flex_none().text_size(px(9.0)).child("▾"));
        div().relative().flex_none().h_full().flex().items_center().child(button)
    }

    fn open_with_menu_overlay(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.editor_menu_open || self.files_root_for_active().is_none() {
            return None;
        }
        let vscode = self.editors.iter().find(|editor| editor.id == "vscode").cloned();
        let zed = self.editors.iter().find(|editor| editor.id == "zed").cloned();
        let mut menu = div()
            .id("open-with-menu")
            .debug_selector(|| "open-with-menu".to_owned())
            .absolute()
            .top(px(TAB_BAR_HEIGHT + 2.0))
            // Window controls (3 * 46) and the new-tab button (28) sit to the right.
            .right(px(166.0))
            .w(px(210.0))
            .occlude()
            .flex()
            .flex_col()
            .gap(px(1.0))
            .p(px(4.0))
            .rounded(px(declared::RADIUS_CONTROL))
            .border_1()
            .border_color(color(observed::BORDER))
            .bg(color(observed::SURFACE_STATUS))
            .shadow_md()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());
        let item = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .h(px(26.0))
                .px(px(8.0))
                .rounded(px(4.0))
                .cursor_pointer()
                .hover(|style| style.bg(color(observed::SURFACE_SELECTED)))
                .text_size(px(11.0))
                .text_color(color(observed::FILES_TITLE))
                .child(label)
                .child(div().flex_none().text_size(px(9.0)).text_color(color(observed::FILES_TREE_MUTED)).child("↗"))
        };
        let vscode_for_click = vscode;
        menu = menu.child(item("open-with-vscode", "Open with VS Code").on_click(cx.listener(move |this, _, window, cx| {
            this.editor_menu_open = false;
            match vscode_for_click.clone() {
                Some(editor) => this.open_project_in_editor(editor, window, cx),
                None => {
                    this.notice = Some("VS Code isn't installed.".into());
                    cx.notify();
                }
            }
        })));
        let zed_for_click = zed;
        menu = menu.child(item("open-with-zed", "Open with Zed").on_click(cx.listener(move |this, _, window, cx| {
            this.editor_menu_open = false;
            match zed_for_click.clone() {
                Some(editor) => this.open_project_in_editor(editor, window, cx),
                None => {
                    this.notice = Some("Zed isn't installed.".into());
                    cx.notify();
                }
            }
        })));
        menu = menu.child(
            item("open-with-explorer", "Open in Explorer").on_click(cx.listener(|this, _, _, cx| {
                this.editor_menu_open = false;
                match this.files_root_for_active() {
                    Some(folder) => files::open_in_explorer(std::path::Path::new(&folder)),
                    None => this.notice = Some("No project folder in this space.".into()),
                }
                cx.notify();
            })),
        );
        Some(
            div()
                .id("open-with-overlay")
                .absolute()
                .size_full()
                .top_0()
                .left_0()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.editor_menu_open = false;
                    cx.notify();
                }))
                .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| {
                    this.editor_menu_open = false;
                    cx.notify();
                }))
                .child(menu)
                .into_any_element(),
        )
    }

    fn add_project_path(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let path = path.trim().to_owned();
        if path.is_empty() {
            self.notice = Some("Choose a project folder.".into());
            cx.notify();
            return;
        }
        let check_path = path.clone();
        let task = cx.background_executor().spawn(async move { std::path::Path::new(&check_path).is_dir() });
        cx.spawn_in(window, async move |this, cx| {
            let exists = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !exists {
                    this.notice = Some("That folder doesn't exist.".into());
                    cx.notify();
                    return;
                }
                let (_, space_id) = this.workspace.add_project("", &path, None);
                this.workspace.select_space(&space_id);
                this.rebuild_sidebar();
                this.refresh_project_info(window, cx);
                this.persist_workspace(window, cx);
                this.sync_views(window, cx);
                this.focus_active_terminal(window, cx);
                if this.workspace.active_terminal().is_none() {
                    this.restore_root_focus(window, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn set_tool(&mut self, tool: ToolOverlay) {
        self.tool = Some(tool);
        self.palette = None;
        self.prompt = None;
        self.project_menu = None;
        self.folder_menu = None;
        self.selector_open = false;
        self.branch_selector = None;
        self.tab_menu_open = false;
        self.editor_menu_open = false;
        self.files_menu = None;
    }

    fn close_tool(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tool = None;
        self.focus_active_terminal(window, cx);
        if self.workspace.active_terminal().is_none() {
            self.restore_root_focus(window, cx);
        }
        cx.notify();
    }

    fn open_worktree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project_id) = self.active_project_id() else {
            self.notice = Some("Select a project first.".into());
            cx.notify();
            return;
        };
        self.open_worktree_for_project(&project_id, WorktreeSource::Name, "", window, cx);
    }

    fn open_worktree_prefilled(&mut self, source: WorktreeSource, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project_id) = self.active_project_id() else {
            self.notice = Some("Select a project first.".into());
            cx.notify();
            return;
        };
        self.open_worktree_for_project(&project_id, source, value, window, cx);
    }

    fn open_worktree_for_project(&mut self, project_id: &str, source: WorktreeSource, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        let initial = value.to_owned();
        let placeholder = source.placeholder();
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(placeholder);
            state.set_editor_style(search_input_style());
            if !initial.is_empty() {
                state.set_value(initial.clone(), window, cx);
            }
            state
        });
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.submit_worktree(window, cx);
            }
        })
        .detach();
        input.update(cx, |state, cx| {
            state.focus(window, cx);
            if !initial.is_empty() {
                state.select_all(window, cx);
            }
        });
        self.project_menu = None;
        self.set_tool(ToolOverlay::Worktree(WorktreeDialog {
            project_id: Some(project_id.to_owned()),
            source,
            input,
            value: initial,
            error: None,
            busy: false,
        }));
        cx.notify();
    }

    fn submit_worktree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ToolOverlay::Worktree(dialog)) = self.tool.as_ref() else { return };
        if dialog.busy {
            return;
        }
        let source = dialog.source;
        let value = dialog.input.read(cx).value().trim().to_owned();
        let validation = match source {
            WorktreeSource::Name | WorktreeSource::Branch => crate::worktrees::validate_branch_name(&value).map(|_| ()),
            WorktreeSource::Issue => crate::worktrees::parse_issue_number(&value).map(|_| ()),
            WorktreeSource::Pr => crate::worktrees::parse_pr_number(&value).map(|_| ()),
        };
        if let Err(error) = validation {
            if let Some(ToolOverlay::Worktree(dialog)) = self.tool.as_mut() {
                dialog.error = Some(error);
            }
            cx.notify();
            return;
        }
        let project_id = dialog.project_id.clone().or_else(|| self.active_project_id());
        let Some(project_id) = project_id else {
            if let Some(ToolOverlay::Worktree(dialog)) = self.tool.as_mut() {
                dialog.error = Some("Select a project first.".to_owned());
            }
            cx.notify();
            return;
        };
        let Some(project) = self.workspace.project(&project_id).cloned() else { return };
        if project.machine.is_some() {
            if let Some(ToolOverlay::Worktree(dialog)) = self.tool.as_mut() {
                dialog.error = Some("Worktrees are only supported for local projects.".to_owned());
            }
            cx.notify();
            return;
        }
        if let Some(ToolOverlay::Worktree(dialog)) = self.tool.as_mut() {
            dialog.busy = true;
            dialog.error = None;
            dialog.value = value.clone();
        }
        cx.notify();
        let root = project.path.clone();
        let request = WorktreeRequest { source, value };
        let task = cx
            .background_executor()
            .spawn(async move { crate::worktrees::create_worktree(&root, &request) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(created) => {
                        let name = created.branch.rsplit('/').next().unwrap_or(&created.branch).to_owned();
                        let space_id = this
                            .workspace
                            .add_space(&project_id, &name, &created.path, None, Some(&created.branch));
                        if let Some(space_id) = space_id {
                            this.workspace.select_space(&space_id);
                        }
                        this.tool = None;
                        this.last_focused_terminal = None;
                        this.rebuild_sidebar();
                        this.refresh_project_info(window, cx);
                        this.persist_workspace(window, cx);
                        this.sync_views(window, cx);
                        this.notice = Some(format!("Created worktree {}", created.branch).into());
                    }
                    Err(error) => {
                        if let Some(ToolOverlay::Worktree(dialog)) = this.tool.as_mut() {
                            dialog.busy = false;
                            dialog.error = Some(error);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let project_id = self.active_project_id();
        let note = self
            .notes
            .iter()
            .filter(|note| note.project_id == project_id)
            .max_by_key(|note| note.updated_ms)
            .cloned();
        let title = note.as_ref().map(|note| note.title.clone()).unwrap_or_default();
        let body = note.as_ref().map(|note| note.body.clone()).unwrap_or_default();
        let title_for_input = title.clone();
        let title_input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("Note title");
            state.set_editor_style(search_input_style());
            if !title_for_input.is_empty() {
                state.set_value(title_for_input, window, cx);
            }
            state
        });
        let body_for_input = body.clone();
        let body_input = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).placeholder("Write a note\u{2026}");
            state.set_auto_grow(3, 12, cx);
            state.set_editor_style(search_input_style());
            if !body_for_input.is_empty() {
                state.set_value(body_for_input, window, cx);
            }
            state
        });
        title_input.update(cx, |state, cx| state.focus(window, cx));
        self.set_tool(ToolOverlay::Notes(NotesDialog {
            title_input,
            body_input,
            selected: note.map(|note| note.id),
            error: None,
            busy: false,
        }));
        cx.notify();
    }

    fn active_notes(&self) -> Vec<Note> {
        let project_id = self.active_project_id();
        let mut notes: Vec<Note> = self
            .notes
            .iter()
            .filter(|note| note.project_id == project_id)
            .cloned()
            .collect();
        notes.sort_by(|a, b| b.updated_ms.cmp(&a.updated_ms));
        notes
    }

    fn select_note(&mut self, note_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(note) = self.notes.iter().find(|note| note.id == note_id).cloned() else { return };
        if let Some(ToolOverlay::Notes(dialog)) = self.tool.as_mut() {
            dialog.selected = Some(note.id.clone());
            dialog.error = None;
            let title = note.title.clone();
            let body = note.body.clone();
            dialog.title_input.update(cx, |state, cx| {
                state.set_value(title, window, cx);
                state.focus(window, cx);
            });
            dialog.body_input.update(cx, |state, cx| state.set_value(body, window, cx));
        }
        cx.notify();
    }

    fn new_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ToolOverlay::Notes(dialog)) = self.tool.as_mut() {
            dialog.selected = None;
            dialog.error = None;
            dialog.title_input.update(cx, |state, cx| {
                state.set_value("", window, cx);
                state.focus(window, cx);
            });
            dialog.body_input.update(cx, |state, cx| state.set_value("", window, cx));
        }
        cx.notify();
    }

    fn save_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ToolOverlay::Notes(dialog)) = self.tool.as_ref() else { return };
        let title = dialog.title_input.read(cx).value().trim().to_owned();
        let body = dialog.body_input.read(cx).value().to_string();
        let selected = dialog.selected.clone();
        if title.is_empty() && body.trim().is_empty() {
            if let Some(ToolOverlay::Notes(dialog)) = self.tool.as_mut() {
                dialog.error = Some("Write a title or some note content first.".to_owned());
            }
            cx.notify();
            return;
        }
        let project_id = self.active_project_id();
        let note = if let Some(selected) = selected.as_deref().and_then(|id| self.notes.iter().position(|note| note.id == id)) {
            let note = &mut self.notes[selected];
            note.title = title;
            note.body = body;
            note.updated_ms = now_ms();
            note.clone()
        } else {
            let note = Note::new(project_id, title, body);
            self.notes.push(note.clone());
            note
        };
        if let Some(ToolOverlay::Notes(dialog)) = self.tool.as_mut() {
            dialog.selected = Some(note.id.clone());
            dialog.error = None;
            dialog.busy = true;
        }
        let notes = self.notes.clone();
        let path = crate::notes::home_path();
        let task = cx.background_executor().spawn(async move { crate::notes::save(&path, &notes) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, _, cx| {
                match result {
                    Ok(()) => {
                        if let Some(ToolOverlay::Notes(dialog)) = this.tool.as_mut() {
                            dialog.busy = false;
                        }
                        this.notice = Some("Note saved.".into());
                    }
                    Err(error) => {
                        if let Some(ToolOverlay::Notes(dialog)) = this.tool.as_mut() {
                            dialog.busy = false;
                            dialog.error = Some(error);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn delete_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ToolOverlay::Notes(dialog)) = self.tool.as_mut() else { return };
        let Some(selected) = dialog.selected.clone() else {
            dialog.error = Some("Select a note to delete.".to_owned());
            cx.notify();
            return;
        };
        self.notes.retain(|note| note.id != selected);
        if let Some(ToolOverlay::Notes(dialog)) = self.tool.as_mut() {
            dialog.selected = None;
            dialog.error = None;
            dialog.title_input.update(cx, |state, cx| state.set_value("", window, cx));
            dialog.body_input.update(cx, |state, cx| state.set_value("", window, cx));
        }
        let notes = self.notes.clone();
        let path = crate::notes::home_path();
        let task = cx.background_executor().spawn(async move { crate::notes::save(&path, &notes) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, _, cx| {
                match result {
                    Ok(()) => this.notice = Some("Note deleted.".into()),
                    Err(error) => this.notice = Some(format!("Couldn't save notes: {error}").into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn open_github(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_github_for(None, window, cx);
    }

    fn open_github_for(&mut self, folder: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("Filter issues and pull requests");
            state.set_editor_style(search_input_style());
            state.focus(window, cx);
            state
        });
        cx.subscribe_in(&input, window, |this, input, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(ToolOverlay::Github(dialog)) = this.tool.as_mut()
            {
                dialog.query = input.read(cx).value().to_string();
                cx.notify();
            }
        })
        .detach();
        self.set_tool(ToolOverlay::Github(GithubDialog {
            folder,
            filter_input: input,
            query: String::new(),
            items: Vec::new(),
            loading: false,
            error: None,
        }));
        self.refresh_github(window, cx);
        cx.notify();
    }

    fn refresh_github(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let folder = self
            .tool
            .as_ref()
            .and_then(|tool| match tool {
                ToolOverlay::Github(dialog) => dialog.folder.clone(),
                _ => None,
            })
            .or_else(|| self.files_root_for_active());
        let Some(folder) = folder else {
            if let Some(ToolOverlay::Github(dialog)) = self.tool.as_mut() {
                dialog.loading = false;
                dialog.error = Some("Open a local project folder to list issues and PRs.".to_owned());
            }
            cx.notify();
            return;
        };
        if let Some(ToolOverlay::Github(dialog)) = self.tool.as_mut() {
            dialog.loading = true;
            dialog.error = None;
        }
        cx.notify();
        let task = cx.background_executor().spawn(async move { crate::github::list_items(&folder) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, _, cx| {
                if let Some(ToolOverlay::Github(dialog)) = this.tool.as_mut() {
                    dialog.loading = false;
                    match result {
                        Ok(items) => {
                            dialog.items = items;
                            dialog.error = None;
                        }
                        Err(error) => dialog.error = Some(error),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn ensure_project_links(&mut self, project_id: &str, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.project_links.get(project_id).is_some_and(ProjectLinksEntry::fresh) {
            return;
        }
        self.project_links_generation = self.project_links_generation.wrapping_add(1);
        let generation = self.project_links_generation;
        self.project_links.insert(
            project_id.to_owned(),
            ProjectLinksEntry {
                state: ProjectLinksState::Loading,
                generation,
                fetched_at: None,
            },
        );
        let project_key = project_id.to_owned();
        let path = path.to_owned();
        let task = cx.background_executor().spawn(async move { crate::github::list_links(&path) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, _, cx| {
                let current = this.project_links.get(&project_key).is_some_and(|entry| entry.generation == generation);
                if !current {
                    return;
                }
                let state = match result {
                    Ok(links) => ProjectLinksState::Ready(links),
                    Err(error) => ProjectLinksState::Error(error),
                };
                this.project_links.insert(
                    project_key,
                    ProjectLinksEntry {
                        state,
                        generation,
                        fetched_at: Some(std::time::Instant::now()),
                    },
                );
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn reload_project_links(&mut self, project_id: &str, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.project_links.remove(project_id);
        self.ensure_project_links(project_id, path, window, cx);
    }

    fn open_machines(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name_input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("Name (optional)");
            state.set_editor_style(search_input_style());
            state.focus(window, cx);
            state
        });
        let target_input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("SSH target, for example user@host");
            state.set_editor_style(search_input_style());
            state
        });
        cx.subscribe_in(&target_input, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.submit_add_machine(window, cx);
            }
        })
        .detach();
        self.set_tool(ToolOverlay::Machines(MachinesDialog { name_input, target_input, error: None, busy: false }));
        cx.notify();
    }

    fn submit_add_machine(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ToolOverlay::Machines(dialog)) = self.tool.as_ref() else { return };
        if dialog.busy {
            return;
        }
        let target = dialog.target_input.read(cx).value().trim().to_owned();
        let name = dialog.name_input.read(cx).value().trim().to_owned();
        if target.is_empty() {
            if let Some(ToolOverlay::Machines(dialog)) = self.tool.as_mut() {
                dialog.error = Some("Enter an SSH target.".to_owned());
            }
            cx.notify();
            return;
        }
        let Some(core) = self.core.clone().filter(|_| self.connection.can_act()) else {
            if let Some(ToolOverlay::Machines(dialog)) = self.tool.as_mut() {
                dialog.error = Some("herdr-core isn't connected.".to_owned());
            }
            cx.notify();
            return;
        };
        if let Some(ToolOverlay::Machines(dialog)) = self.tool.as_mut() {
            dialog.busy = true;
            dialog.error = None;
        }
        cx.notify();
        let name_opt = (!name.is_empty()).then_some(name);
        let task = cx.background_executor().spawn(async move {
            core.machine_add(name_opt.as_deref(), &target, false)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(_) => {
                        if let Some(ToolOverlay::Machines(dialog)) = this.tool.as_mut() {
                            dialog.busy = false;
                            dialog.error = None;
                            dialog.name_input.update(cx, |state, cx| state.set_value("", window, cx));
                            dialog.target_input.update(cx, |state, cx| state.set_value("", window, cx));
                        }
                        this.load_machines(window, cx);
                        this.notice = Some("Machine added.".into());
                    }
                    Err(error) => {
                        if let Some(ToolOverlay::Machines(dialog)) = this.tool.as_mut() {
                            dialog.busy = false;
                            dialog.error = Some(format!("{error:#}"));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn machine_action(&mut self, machine: &str, action: MachineAction, window: &mut Window, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone().filter(|_| self.connection.can_act()) else {
            if let Some(ToolOverlay::Machines(dialog)) = self.tool.as_mut() {
                dialog.error = Some("herdr-core isn't connected.".to_owned());
            }
            cx.notify();
            return;
        };
        if let Some(ToolOverlay::Machines(dialog)) = self.tool.as_mut() {
            dialog.busy = true;
            dialog.error = None;
        }
        cx.notify();
        let machine = machine.to_owned();
        let task = cx.background_executor().spawn(async move {
            match action {
                MachineAction::Connect => core.machine_connect(&machine),
                MachineAction::Remove => core.machine_rm(&machine),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(ToolOverlay::Machines(dialog)) = this.tool.as_mut() {
                    dialog.busy = false;
                    if let Err(error) = result {
                        dialog.error = Some(format!("{error:#}"));
                    }
                }
                this.load_machines(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn open_organize(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.set_tool(ToolOverlay::Organize);
        cx.notify();
    }

    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = crate::settings::get();
        let make_input = |window: &mut Window, cx: &mut Context<Self>, value: String, placeholder: &'static str| {
            cx.new(|cx| {
                let mut state = InputState::new(window, cx).placeholder(placeholder);
                state.set_editor_style(search_input_style());
                state.set_value(value, window, cx);
                state
            })
        };
        let font_size_input = make_input(window, cx, format!("{}", settings.font_size), "14");
        let scroll_input = make_input(window, cx, format!("{}", settings.terminal_scroll_speed), "1.0");
        let opacity_input = make_input(window, cx, format!("{}", settings.terminal_opacity), "1.0");
        font_size_input.update(cx, |state, cx| state.focus(window, cx));
        self.set_tool(ToolOverlay::Settings(SettingsDialog {
            font_size_input,
            scroll_input,
            opacity_input,
            copy_on_select: settings.copy_on_select,
            clipboard_write: settings.clipboard_write,
            pane_scrollbars: settings.pane_scrollbars,
            desktop_notifications: settings.desktop_notifications,
            notify_on_done: settings.notify_on_done,
            notify_only_when_unfocused: settings.notify_only_when_unfocused,
            integrations: Vec::new(),
            error: None,
        }));
        self.refresh_integrations(window, cx);
        cx.notify();
    }

    fn refresh_integrations(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let task = cx.background_executor().spawn(async { crate::agent_integrations::statuses() });
        cx.spawn_in(window, async move |this, cx| {
            let integrations = task.await;
            let _ = this.update_in(cx, |this, _, cx| {
                if let Some(ToolOverlay::Settings(dialog)) = this.tool.as_mut() {
                    dialog.integrations = integrations;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn integration_action(&mut self, agent_id: &'static str, install_action: bool, window: &mut Window, cx: &mut Context<Self>) {
        let paths = crate::agent_integrations::IntegrationPaths::current();
        let task = cx.background_executor().spawn(async move {
            if install_action {
                crate::agent_integrations::install(agent_id, &paths)
            } else {
                crate::agent_integrations::uninstall(agent_id, &paths)
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(message) => this.notice = Some(message.into()),
                    Err(error) => {
                        if let Some(ToolOverlay::Settings(dialog)) = this.tool.as_mut() {
                            dialog.error = Some(error);
                        }
                    }
                }
                this.refresh_integrations(window, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn save_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ToolOverlay::Settings(dialog)) = self.tool.as_ref() else { return };
        let parse = |input: &Entity<InputState>, cx: &App| input.read(cx).value().trim().parse::<f32>();
        let (font_size, scroll_speed, opacity) = match (
            parse(&dialog.font_size_input, cx),
            parse(&dialog.scroll_input, cx),
            parse(&dialog.opacity_input, cx),
        ) {
            (Ok(font_size), Ok(scroll_speed), Ok(opacity)) => (font_size, scroll_speed, opacity),
            _ => {
                if let Some(ToolOverlay::Settings(dialog)) = self.tool.as_mut() {
                    dialog.error = Some("Font size, scroll speed and opacity must be numbers.".to_owned());
                }
                cx.notify();
                return;
            }
        };
        if !(8.0..=32.0).contains(&font_size) {
            if let Some(ToolOverlay::Settings(dialog)) = self.tool.as_mut() {
                dialog.error = Some("Font size must be between 8 and 32.".to_owned());
            }
            cx.notify();
            return;
        }
        if !(0.1..=5.0).contains(&scroll_speed) {
            if let Some(ToolOverlay::Settings(dialog)) = self.tool.as_mut() {
                dialog.error = Some("Scroll speed must be between 0.1 and 5.0.".to_owned());
            }
            cx.notify();
            return;
        }
        if !(0.3..=1.0).contains(&opacity) {
            if let Some(ToolOverlay::Settings(dialog)) = self.tool.as_mut() {
                dialog.error = Some("Terminal opacity must be between 0.3 and 1.0.".to_owned());
            }
            cx.notify();
            return;
        }
        let (copy_on_select, clipboard_write, pane_scrollbars) = (dialog.copy_on_select, dialog.clipboard_write, dialog.pane_scrollbars);
        let (desktop_notifications, notify_on_done, notify_only_when_unfocused) =
            (dialog.desktop_notifications, dialog.notify_on_done, dialog.notify_only_when_unfocused);
        let mut next = (*crate::settings::get()).clone();
        next.font_size = font_size;
        next.terminal_scroll_speed = scroll_speed;
        next.terminal_opacity = opacity;
        next.copy_on_select = copy_on_select;
        next.clipboard_write = clipboard_write;
        next.pane_scrollbars = pane_scrollbars;
        next.desktop_notifications = desktop_notifications;
        next.notify_on_done = notify_on_done;
        next.notify_only_when_unfocused = notify_only_when_unfocused;
        crate::settings::set(next.clone());
        for attached in self.views.values() {
            attached.view.update(cx, |_, cx| cx.notify());
        }
        let task = cx.background_executor().spawn(async move { crate::settings::save_home(&next) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, _, cx| {
                match result {
                    Ok(()) => {
                        this.tool = None;
                        this.notice = Some("Settings saved.".into());
                    }
                    Err(error) => {
                        if let Some(ToolOverlay::Settings(dialog)) = this.tool.as_mut() {
                            dialog.error = Some(error);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn open_insights(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_tool(ToolOverlay::Insights(InsightsDialog { loading: true, ports: Vec::new(), error: None }));
        self.refresh_insights(window, cx);
        cx.notify();
    }

    fn refresh_insights(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ToolOverlay::Insights(dialog)) = self.tool.as_mut() {
            dialog.loading = true;
            dialog.error = None;
        }
        cx.notify();
        let task = cx.background_executor().spawn(async move { crate::insights::listening_ports() });
        cx.spawn_in(window, async move |this, cx| {
            let ports = task.await;
            let _ = this.update_in(cx, |this, _, cx| {
                if let Some(ToolOverlay::Insights(dialog)) = this.tool.as_mut() {
                    dialog.loading = false;
                    dialog.ports = ports;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_notifications(&mut self, cx: &mut Context<Self>) {
        for notification in &mut self.notifications {
            notification.unread = false;
        }
        self.dismiss_notification_toasts(cx);
        self.set_tool(ToolOverlay::Notifications);
        cx.notify();
    }

    fn open_help(&mut self, cx: &mut Context<Self>) {
        self.set_tool(ToolOverlay::Help);
        cx.notify();
    }

    fn open_text_prompt(&mut self, action: TextPromptAction, title: &'static str, description: String, initial: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.prompt.is_some() {
            return;
        }
        let initial_value = initial.to_owned();
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(title);
            state.set_editor_style(search_input_style());
            if !initial_value.is_empty() {
                state.set_value(initial_value.clone(), window, cx);
            }
            state
        });
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.submit_text_prompt(window, cx);
            }
        })
        .detach();
        input.update(cx, |state, cx| {
            state.focus(window, cx);
            if !initial.is_empty() {
                state.select_all(window, cx);
            }
        });
        self.prompt = Some(Prompt::Text(TextPrompt { title, description, input, error: None, action }));
        self.palette = None;
        cx.notify();
    }

    fn submit_text_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Prompt::Text(prompt)) = self.prompt.as_ref() else { return };
        let action = prompt.action.clone();
        let value = prompt.input.read(cx).value().trim().to_owned();
        if value.is_empty() {
            if let Some(Prompt::Text(prompt)) = self.prompt.as_mut() {
                prompt.error = Some("Enter a name.".into());
            }
            cx.notify();
            return;
        }
        match action {
            TextPromptAction::NewFolder => {
                self.workspace.add_folder(&value);
                self.prompt = None;
                self.rebuild_sidebar();
                self.persist_workspace(window, cx);
                self.notice = Some(format!("Added folder {value}").into());
                cx.notify();
            }
            TextPromptAction::RenameFolder(folder_id) => {
                if self.workspace.rename_folder(&folder_id, &value) {
                    self.prompt = None;
                    self.rebuild_sidebar();
                    self.persist_workspace(window, cx);
                }
                cx.notify();
            }
            TextPromptAction::RenameMachine(old) => {
                let Some(core) = self.core.clone().filter(|_| self.connection.can_act()) else {
                    if let Some(Prompt::Text(prompt)) = self.prompt.as_mut() {
                        prompt.error = Some("herdr-core isn't connected.".into());
                    }
                    cx.notify();
                    return;
                };
                let new_name = value.clone();
                let task = cx.background_executor().spawn(async move { core.machine_rename(&old, &new_name) });
                cx.spawn_in(window, async move |this, cx| {
                    let result = task.await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        match result {
                            Ok(_) => {
                                this.prompt = None;
                                this.notice = Some(format!("Renamed machine to {value}").into());
                                this.load_machines(window, cx);
                            }
                            Err(error) => {
                                if let Some(Prompt::Text(prompt)) = this.prompt.as_mut() {
                                    prompt.error = Some(format!("{error:#}").into());
                                }
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
                cx.notify();
            }
        }
    }

    fn toggle_sleep_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project_id) = self.active_project_id() else {
            self.notice = Some("Select a project first.".into());
            cx.notify();
            return;
        };
        let Some(project) = self.workspace.project(&project_id) else { return };
        let next = !project.sleeping;
        self.workspace.set_project_sleeping(&project_id, next);
        self.last_focused_terminal = None;
        self.rebuild_sidebar();
        self.persist_workspace(window, cx);
        self.sync_views(window, cx);
        if next {
            self.restore_root_focus(window, cx);
        } else {
            self.focus_active_terminal(window, cx);
        }
        self.notice = Some(if next { "Project sleeping.".into() } else { "Project awake.".into() });
        cx.notify();
    }

    fn add_notification(&mut self, title: impl Into<String>, body: impl Into<String>, terminal: Option<String>, cx: &mut Context<Self>) {
        self.add_notification_with_tag(title, body, terminal, None, false, cx);
    }

    fn add_notification_with_tag(
        &mut self,
        title: impl Into<String>,
        body: impl Into<String>,
        terminal: Option<String>,
        tag: Option<String>,
        post_os: bool,
        cx: &mut Context<Self>,
    ) {
        let title = title.into();
        let body = body.into();
        self.notification_seq = self.notification_seq.wrapping_add(1);
        self.notifications.insert(
            0,
            NotificationItem {
                id: self.notification_seq,
                title: title.clone(),
                body: body.clone(),
                terminal,
                time_ms: now_ms(),
                unread: true,
                tag: tag.clone(),
            },
        );
        self.notifications.truncate(60);
        if post_os && let Some(tag) = tag {
            cx.show_system_notification(SystemNotification {
                tag: tag.into(),
                title: title.into(),
                body: body.into(),
                actions: Vec::new(),
            });
        }
    }

    fn dismiss_notification_toasts(&self, cx: &mut Context<Self>) {
        for tag in self.notifications.iter().filter_map(|notification| notification.tag.as_deref()) {
            cx.dismiss_system_notification(tag).detach();
        }
    }

    pub fn handle_system_notification_response(&mut self, tag: &str, window: &mut Window, cx: &mut Context<Self>) {
        if tag == crate::notifications::TEST_NOTIFICATION_TAG {
            return;
        }
        cx.dismiss_system_notification(tag).detach();
        let Some((_kind, terminal)) = crate::notifications::parse_notification_tag(tag) else { return };
        for notification in &mut self.notifications {
            if notification.tag.as_deref() == Some(tag) || notification.terminal.as_deref() == Some(terminal) {
                notification.unread = false;
            }
        }
        if matches!(self.tool, Some(ToolOverlay::Notifications)) {
            self.tool = None;
        }
        let id = TerminalId::new(terminal.to_owned());
        if self.store.contains(&id) {
            self.open_terminal(id, window, cx);
        }
        cx.notify();
    }

    fn send_test_notification(&mut self, cx: &mut Context<Self>) {
        if !crate::settings::get().desktop_notifications {
            self.notice = Some("Desktop notifications are turned off in Settings.".into());
            cx.notify();
            return;
        }
        cx.show_system_notification(SystemNotification {
            tag: crate::notifications::TEST_NOTIFICATION_TAG.into(),
            title: "Sasori test notification".into(),
            body: "Native desktop notifications are ready.".into(),
            actions: Vec::new(),
        });
        self.notice = Some("Test notification sent.".into());
        cx.notify();
    }

    fn close_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let discard_open = matches!(self.prompt, Some(Prompt::DiscardFile { .. }));
        self.prompt = None;
        if discard_open
            && let Some(OpenFileView::Ready(file)) = &self.files.open_file
        {
            file.editor.update(cx, |state, cx| state.focus(window, cx));
            cx.notify();
            return;
        }
        if self.tool.is_some() {
            cx.notify();
            return;
        }
        self.focus_active_terminal(window, cx);
        if self.workspace.active_terminal().is_none() {
            self.restore_root_focus(window, cx);
        }
        cx.notify();
    }

    fn run_command(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            Command::NewTerminal => self.new_terminal(window, cx),
            Command::SplitRight => self.split_active(SplitAxis::Row, false, window, cx),
            Command::SplitDown => self.split_active(SplitAxis::Column, false, window, cx),
            Command::SplitLeft => self.split_active(SplitAxis::Row, true, window, cx),
            Command::SplitUp => self.split_active(SplitAxis::Column, true, window, cx),
            Command::ClosePane => self.request_close_pane(window, cx),
            Command::CloseTab => self.request_close_tab(window, cx),
            Command::ToggleZoom => self.toggle_zoom(window, cx),
            Command::FocusNextPane => self.focus_adjacent(true, window, cx),
            Command::FocusPrevPane => self.focus_adjacent(false, window, cx),
            Command::NextTab => self.cycle_tab(true, window, cx),
            Command::PrevTab => self.cycle_tab(false, window, cx),
            Command::AddProject => self.open_project_prompt(window, cx),
            Command::AddSpace => self.open_space_prompt(window, cx),
            Command::ToggleFiles => self.toggle_files(window, cx),
            Command::SearchFiles => self.open_search(window, cx),
            Command::SaveFile => self.save_open_file(window, cx),
            Command::OpenFile => self.choose_file_in_editor(window, cx),
            Command::EditorFind => self.open_editor_find(window, cx),
            Command::EditorGoToLine => self.open_editor_go_to_line(window, cx),
            Command::EditorReload => self.request_reload_open_file(window, cx),
            Command::CloseEditor => self.close_open_file(window, cx),
            Command::NewScratchFile => self.create_scratch_file(window, cx),
            Command::ShowChanges => self.open_changes(window, cx),
            Command::SwitchBranch => {
                if !self.selector_open {
                    self.toggle_selector(window, cx);
                }
            }
            Command::NewWorktree => self.open_worktree(window, cx),
            Command::ShowNotes => self.open_notes(window, cx),
            Command::ShowGithub => self.open_github(window, cx),
            Command::ManageMachines => self.open_machines(window, cx),
            Command::OrganizeSidebar => self.open_organize(window, cx),
            Command::ToggleSleepProject => self.toggle_sleep_active(window, cx),
            Command::OpenSettings => self.open_settings(window, cx),
            Command::ShowInsights => self.open_insights(window, cx),
            Command::ShowNotifications => self.open_notifications(cx),
            Command::ShowHelp => self.open_help(cx),
            Command::Refresh => self.refresh_after_activation(window, cx),
        }
    }

    fn on_action(&mut self, action: &ShellAction, window: &mut Window, cx: &mut Context<Self>) {
        let active_view = self.active_terminal().and_then(|address| self.view_for(&address));
        match action.id() {
            "terminal.new" => self.new_terminal(window, cx),
            "palette.open" => self.open_palette(window, cx),
            "pane.close" => self.request_close_pane(window, cx),
            "pane.split_right" => self.split_active(SplitAxis::Row, false, window, cx),
            "pane.split_down" => self.split_active(SplitAxis::Column, false, window, cx),
            "pane.split_left" => self.split_active(SplitAxis::Row, true, window, cx),
            "pane.split_up" => self.split_active(SplitAxis::Column, true, window, cx),
            "pane.zoom" => self.toggle_zoom(window, cx),
            "pane.focus_next" => self.focus_adjacent(true, window, cx),
            "pane.focus_prev" => self.focus_adjacent(false, window, cx),
            "pane.files_toggle" => self.toggle_files(window, cx),
            "files.search" => self.open_search(window, cx),
            "files.save" => self.save_open_file(window, cx),
            "editor.find" => self.open_editor_find(window, cx),
            "editor.go_to_line" => self.open_editor_go_to_line(window, cx),
            "editor.reload" => self.request_reload_open_file(window, cx),
            "editor.close" => self.close_open_file(window, cx),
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

    fn root_mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        if let Some(SidebarDrag { edge, last }) = self.sidebar_drag {
            let delta = f32::from(event.position.x - last.x);
            if let Some(drag) = self.sidebar_drag.as_mut() {
                drag.last = event.position;
            }
            let viewport = window.viewport_size().width.as_f32();
            match edge {
                SidebarEdge::Left => {
                    let next = clamp_sidebar_width(self.sidebar_width(viewport) + delta, viewport);
                    self.workspace.sidebar_width = next;
                }
                SidebarEdge::Right => {
                    let sidebar = if self.sidebar_collapsed { 0.0 } else { self.sidebar_width(viewport) };
                    let next = clamp_inspector_width(self.inspector_width(viewport) - delta, viewport, sidebar);
                    self.set_inspector_width(next);
                }
                SidebarEdge::Editor => {
                    let sidebar = if self.sidebar_collapsed { 0.0 } else { self.sidebar_width(viewport) };
                    let inspector = if self.files_panel_visible(viewport) { self.inspector_width(viewport) } else { 0.0 };
                    let next = clamp_editor_width(self.editor_panel_width(viewport) - delta, viewport, sidebar, inspector);
                    self.workspace.editor_width = next;
                }
            }
            cx.notify();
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
        let sidebar_drag = self.sidebar_drag.take().is_some();
        let pane_drag = event.button == MouseButton::Left && self.pane_drag.take().is_some();
        if sidebar_drag || pane_drag {
            self.persist_workspace(window, cx);
            cx.notify();
        }
    }

    fn root_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            if self.editor_menu_open {
                self.editor_menu_open = false;
                cx.notify();
                cx.stop_propagation();
            } else if self.changes.provider_menu_open || self.changes.commit_menu_open {
                self.changes.provider_menu_open = false;
                self.changes.commit_menu_open = false;
                cx.notify();
                cx.stop_propagation();
            } else if self.palette.is_some() {
                self.close_palette(window, cx);
                cx.stop_propagation();
            } else if self.prompt.is_some() {
                self.close_prompt(window, cx);
                cx.stop_propagation();
            } else if self.selector_open {
                self.close_selector(window, cx);
                cx.stop_propagation();
            } else if self.tool.is_some() && self.prompt.is_none() {
                self.close_tool(window, cx);
                cx.stop_propagation();
            } else if self.tab_menu_open {
                self.tab_menu_open = false;
                cx.notify();
                cx.stop_propagation();
            } else if self.editor_bar.is_some() {
                self.close_editor_bar(window, cx);
                cx.stop_propagation();
            } else if self.files_menu.is_some() {
                self.files_menu = None;
                cx.notify();
                cx.stop_propagation();
            } else if self.project_menu.is_some() {
                self.close_project_menu(cx);
                cx.stop_propagation();
            } else if self.folder_menu.is_some() {
                self.close_folder_menu(cx);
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
        } else if self.selector_open && matches!(event.keystroke.key.as_str(), "up" | "down" | "enter") {
            if event.keystroke.key == "enter" {
                self.activate_selected_branch(window, cx);
            } else {
                self.move_branch_selection(event.keystroke.key == "down");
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

    fn sidebar_width(&self, viewport: f32) -> f32 {
        let stored = self.workspace.sidebar_width;
        let stored = if stored.is_finite() && stored > 0.0 { stored } else { DEFAULT_SIDEBAR_WIDTH };
        clamp_sidebar_width(stored, viewport)
    }

    fn files_panel_visible(&self, viewport: f32) -> bool {
        self.workspace.files_visible
            && viewport >= NARROW_VIEWPORT
            && (self.files.open_file.is_none() || viewport >= EDITOR_SPLIT_VIEWPORT)
    }

    fn editor_panel_visible(&self, viewport: f32) -> bool {
        self.files.open_file.is_some() && viewport >= NARROW_VIEWPORT
    }

    fn inspector_width(&self, viewport: f32) -> f32 {
        let (stored, default) = match self.files.mode {
            InspectorMode::Search => (self.workspace.search_width, DEFAULT_SEARCH_WIDTH),
            InspectorMode::Changes => (self.workspace.changes_width, DEFAULT_CHANGES_WIDTH),
            InspectorMode::Files => (self.workspace.files_width, DEFAULT_FILES_WIDTH),
        };
        let stored = if stored.is_finite() && stored > 0.0 { stored } else { default };
        let sidebar = if self.sidebar_collapsed { 0.0 } else { self.sidebar_width(viewport) };
        clamp_inspector_width(stored, viewport, sidebar)
    }

    fn set_inspector_width(&mut self, width: f32) {
        match self.files.mode {
            InspectorMode::Search => self.workspace.search_width = width,
            InspectorMode::Changes => self.workspace.changes_width = width,
            InspectorMode::Files => self.workspace.files_width = width,
        }
    }

    fn files_panel_width(&self) -> f32 {
        match self.files.mode {
            InspectorMode::Search => {
                let stored = self.workspace.search_width;
                if stored.is_finite() && stored > 0.0 { stored } else { DEFAULT_SEARCH_WIDTH }
            }
            InspectorMode::Changes => {
                let stored = self.workspace.changes_width;
                if stored.is_finite() && stored > 0.0 { stored } else { DEFAULT_CHANGES_WIDTH }
            }
            InspectorMode::Files => {
                let stored = self.workspace.files_width;
                if stored.is_finite() && stored > 0.0 { stored } else { DEFAULT_FILES_WIDTH }
            }
        }
    }

    fn editor_panel_width(&self, viewport: f32) -> f32 {
        let stored = self.workspace.editor_width;
        let stored = if stored.is_finite() && stored > 0.0 { stored } else { DEFAULT_EDITOR_WIDTH };
        let sidebar = if self.sidebar_collapsed { 0.0 } else { self.sidebar_width(viewport) };
        let inspector = if self.files_panel_visible(viewport) { self.inspector_width(viewport) } else { 0.0 };
        clamp_editor_width(stored, viewport, sidebar, inspector)
    }

    fn resize_handle(&mut self, edge: SidebarEdge, cx: &mut Context<Self>) -> Stateful<Div> {
        let active = self.sidebar_drag.is_some_and(|drag| drag.edge == edge);
        let (id, selector) = match edge {
            SidebarEdge::Left => ("sidebar-resize", "sidebar-resize"),
            SidebarEdge::Right => ("inspector-resize", "inspector-resize"),
            SidebarEdge::Editor => ("editor-resize", "editor-resize"),
        };
        let mut handle = div()
            .id(id)
            .debug_selector(move || selector.to_owned())
            .absolute()
            .top_0()
            .bottom_0()
            .w(px(7.0))
            .cursor_col_resize()
            .hover(|style| style.bg(color(observed::RESIZE_HANDLE)))
            .when(active, |style| style.bg(color(observed::RESIZE_HANDLE)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.pane_drag = None;
                    this.sidebar_drag = Some(SidebarDrag { edge, last: event.position });
                    cx.notify();
                }),
            );
        handle = match edge {
            SidebarEdge::Left => handle.right(px(-3.0)),
            SidebarEdge::Right | SidebarEdge::Editor => handle.left(px(-3.0)),
        };
        handle
    }

    fn files_root_for_active(&self) -> Option<String> {
        let space = self.workspace.active_space_ref()?;
        if !space.folder.trim().is_empty() {
            return Some(space.folder.clone());
        }
        space
            .project_id
            .as_deref()
            .and_then(|id| self.workspace.project(id))
            .map(|project| project.path.clone())
            .filter(|path| !path.trim().is_empty())
    }

    fn files_project_name(&self) -> String {
        let project = self
            .workspace
            .active_space_ref()
            .and_then(|space| space.project_id.as_deref())
            .and_then(|id| self.workspace.project(id))
            .map(|project| project.name.clone())
            .filter(|name| !name.trim().is_empty());
        project
            .or_else(|| self.files.root.as_deref().map(path_basename).filter(|name| !name.is_empty()).map(str::to_owned))
            .unwrap_or_else(|| "Files".to_owned())
    }

    fn sync_files_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.files_root_for_active();
        if self.files.root != root {
            self.reset_files_root(root, window, cx);
        }
        if self.files.mode == InspectorMode::Search && self.files.search_input.is_none() {
            self.ensure_search_inputs(window, cx);
        }
        if self.files.mode == InspectorMode::Changes {
            self.ensure_changes_message_input(window, cx);
        }
    }

    fn reset_files_root(&mut self, root: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.files.generation = self.files.generation.wrapping_add(1);
        self.files.refresh_generation = self.files.refresh_generation.wrapping_add(1);
        self.files.git_generation = self.files.git_generation.wrapping_add(1);
        self.files.search_generation = self.files.search_generation.wrapping_add(1);
        self.files.root = root.clone();
        self.files.nodes.clear();
        self.files.expanded.clear();
        self.files.rows.clear();
        self.files.tree_list.reset(0);
        self.files.git = RepoStatus::default();
        self.reset_changes_root(root, window, cx);
        self.files.search_status = SearchStatus::Idle;
        self.files.search_rows.clear();
        self.files.search_list.reset(0);
        self.files.search_collapsed.clear();
        self.files.watcher = None;
        self.files.watched_dirs.clear();
        self.files.watch_task = None;
        let keep_dirty = matches!(self.files.open_file.as_ref(), Some(OpenFileView::Ready(file)) if file.dirty);
        if !keep_dirty {
            self.files.open_file = None;
            self.dismiss_editor_bar(cx);
        }
        if self.files.root.is_some() {
            self.files.nodes.insert(String::new(), TreeNode { loading: true, ..Default::default() });
            self.refresh_files_tree(window, cx);
            self.load_git_status(window, cx);
            self.sync_file_watches(window, cx);
            if !self.files.query.trim().is_empty() {
                self.start_search(0, window, cx);
            }
        }
        cx.notify();
    }

    fn rebuild_tree_rows(&mut self) {
        let anchor = self.files.tree_list.logical_scroll_top();
        let anchor_rel = self.files.rows.get(anchor.item_ix).map(|row| row.rel.clone());
        let anchor_offset = anchor.offset_in_item;
        let mut rows = Vec::new();
        if self.files.root.is_some() {
            let mut budget = 20_000usize;
            collect_tree_rows(&mut rows, &self.files.nodes, &self.files.expanded, &self.files.git, "", 0, &mut budget);
        }
        self.files.rows = rows;
        self.files.tree_list.reset_with_uniform_height(self.files.rows.len(), px(FILES_ROW_HEIGHT));
        if !self.files.rows.is_empty() && (anchor.item_ix > 0 || anchor_offset > px(0.)) {
            let item_ix = anchor_rel
                .and_then(|rel| self.files.rows.iter().position(|row| row.rel == rel))
                .unwrap_or(anchor.item_ix)
                .min(self.files.rows.len() - 1);
            self.files.tree_list.scroll_to(ListOffset { item_ix, offset_in_item: anchor_offset });
        }
    }

    fn activate_tree_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.files.rows.get(index).cloned() else { return };
        match row.kind {
            TreeRowKind::Dir { linked, .. } => {
                if linked {
                    self.notice = Some("Linked folders are shown but not expanded to avoid loops.".into());
                    cx.notify();
                } else {
                    self.toggle_dir(&row.rel, window, cx);
                }
            }
            TreeRowKind::File => self.request_open_file(row.rel, None, window, cx),
            TreeRowKind::Message { retry: Some(_), .. } => self.refresh_files_tree(window, cx),
            TreeRowKind::Message { retry: None, .. } => {}
        }
    }

    fn toggle_dir(&mut self, rel: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.files.expanded.remove(rel) {
            self.rebuild_tree_rows();
            self.sync_file_watches(window, cx);
            cx.notify();
            return;
        }
        self.files.expanded.insert(rel.to_owned());
        self.rebuild_tree_rows();
        self.refresh_files_tree(window, cx);
        self.sync_file_watches(window, cx);
        cx.notify();
    }

    fn ensure_watcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.files.watcher.is_some() {
            return;
        }
        match FsWatcher::new() {
            Ok(watcher) => {
                self.files.watcher = Some(watcher);
                let timer = cx.background_executor().clone();
                let task = cx.spawn_in(window, async move |this, cx| {
                    loop {
                        timer.timer(Duration::from_millis(100)).await;
                        let alive = this.update_in(cx, |this, window, cx| {
                            if this
                                .files
                                .watcher
                                .as_ref()
                                .is_some_and(|watcher| watcher.take_event_after(Duration::from_millis(150)))
                            {
                                this.on_files_changed(window, cx);
                            }
                        });
                        if alive.is_err() {
                            break;
                        }
                    }
                });
                self.files.watch_task = Some(task);
            }
            Err(error) => tracing::warn!("file watcher unavailable: {error}"),
        }
    }

    fn sync_file_watches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.files.root.clone() else {
            self.files.watcher = None;
            self.files.watched_dirs.clear();
            self.files.watch_task = None;
            return;
        };
        let root_path = PathBuf::from(root);
        let mut desired = HashSet::new();
        desired.insert(root_path.clone());
        for rel in &self.files.expanded {
            if let Some(path) = files::safe_join(&root_path, rel) {
                desired.insert(path);
            }
        }
        if let Some(OpenFileView::Ready(file)) = &self.files.open_file
            && let Some(parent) = file.path.parent()
        {
            desired.insert(parent.to_path_buf());
        }
        if self.files.watcher.is_none() {
            self.ensure_watcher(window, cx);
        }
        let Some(watcher) = self.files.watcher.as_mut() else { return };
        for path in self.files.watched_dirs.difference(&desired) {
            watcher.unwatch_dir(path);
        }
        for path in desired.difference(&self.files.watched_dirs) {
            watcher.watch_dir(path);
        }
        self.files.watched_dirs = desired;
    }

    fn on_files_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_files_tree(window, cx);
        self.load_git_status(window, cx);
        self.check_open_file_disk(window, cx);
    }

    /// Reloads the root and every expanded folder in one coalesced pass. The
    /// previous rows stay visible until the new listings arrive; stale results
    /// are discarded by generation, and collapsed folders are dropped from the
    /// cache so expanding them always reads fresh entries.
    fn refresh_files_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.files.root.clone() else { return };
        self.files.refresh_generation = self.files.refresh_generation.wrapping_add(1);
        let refresh_generation = self.files.refresh_generation;
        let tree_generation = self.files.generation;
        let mut rels = vec![String::new()];
        let mut extra: Vec<String> = self.files.expanded.iter().cloned().collect();
        extra.sort();
        rels.extend(extra);
        let root_path = PathBuf::from(&root);
        let task = cx.background_executor().spawn(async move {
            rels.into_iter()
                .map(|rel| {
                    let exists = files::safe_join(&root_path, &rel).is_some_and(|path| path.is_dir());
                    let result = files::list_dir(&root, &rel);
                    (rel, result, exists)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let results = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.files.generation != tree_generation || this.files.refresh_generation != refresh_generation {
                    return;
                }
                for (rel, result, exists) in results {
                    if rel.is_empty() {
                        let node = this.files.nodes.entry(rel).or_default();
                        node.loading = false;
                        match result {
                            Ok(entries) => {
                                node.loaded = true;
                                node.error = None;
                                node.entries = entries;
                            }
                            Err(error) => {
                                node.loaded = false;
                                node.error = Some(error);
                            }
                        }
                        continue;
                    }
                    if !this.files.expanded.contains(&rel) {
                        continue;
                    }
                    if !exists {
                        this.files.expanded.remove(&rel);
                        this.files.nodes.remove(&rel);
                        continue;
                    }
                    let node = this.files.nodes.entry(rel).or_default();
                    node.loading = false;
                    match result {
                        Ok(entries) => {
                            node.loaded = true;
                            node.error = None;
                            node.entries = entries;
                        }
                        Err(error) => {
                            node.loaded = false;
                            node.error = Some(error);
                        }
                    }
                }
                let stale: Vec<String> = this
                    .files
                    .nodes
                    .keys()
                    .filter(|rel| !rel.is_empty() && !this.files.expanded.contains(*rel))
                    .cloned()
                    .collect();
                for rel in stale {
                    this.files.nodes.remove(&rel);
                }
                this.rebuild_tree_rows();
                this.sync_file_watches(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn load_git_status(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.load_changes_status(window, cx);
        self.files.git_generation = self.files.git_generation.wrapping_add(1);
        let generation = self.files.git_generation;
        let Some(root) = self.files.root.clone() else {
            self.files.git = RepoStatus::default();
            self.rebuild_tree_rows();
            return;
        };
        let task = cx.background_executor().spawn(async move { files::git_status(&root) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, _, cx| {
                if this.files.git_generation != generation {
                    return;
                }
                this.files.git = result.unwrap_or_default();
                this.rebuild_tree_rows();
                cx.notify();
            });
        })
        .detach();
    }

    fn reset_changes_root(&mut self, root: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.changes.status_generation = self.changes.status_generation.wrapping_add(1);
        self.changes.diff_generation = self.changes.diff_generation.wrapping_add(1);
        self.changes.history_generation = self.changes.history_generation.wrapping_add(1);
        self.changes.op_generation = self.changes.op_generation.wrapping_add(1);
        self.changes.ai_generation = self.changes.ai_generation.wrapping_add(1);
        if let Some(cancel) = self.changes.ai_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.changes.root = root;
        self.changes.status = None;
        self.changes.status_loaded = false;
        self.changes.absent = false;
        self.changes.selected = None;
        self.changes.center_open = false;
        self.changes.diff = DiffState::Empty;
        self.changes.history = HistoryState::Idle;
        self.changes.ai = AiState::Idle;
        self.changes.op = None;
        self.changes.error = None;
        self.changes.success = None;
        self.changes.provider_menu_open = false;
        self.changes.commit_menu_open = false;
        self.changes.message.clear();
        if let Some(input) = self.changes.message_input.clone() {
            input.update(cx, |state, cx| state.set_value("", window, cx));
        }
    }

    fn open_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.selector_open = false;
        self.tab_menu_open = false;
        if !self.workspace.files_visible {
            self.workspace.files_visible = true;
            self.persist_workspace(window, cx);
        }
        self.files.mode = InspectorMode::Changes;
        self.ensure_changes_message_input(window, cx);
        self.sync_files_panel(window, cx);
        if !self.changes.status_loaded && self.changes.root.is_some() {
            self.load_changes_status(window, cx);
        }
        cx.notify();
    }

    fn show_changes_tab(&mut self, tab: ChangesTab, window: &mut Window, cx: &mut Context<Self>) {
        self.changes.tab = tab;
        if tab == ChangesTab::History {
            self.load_changes_history(window, cx);
        }
        cx.notify();
    }

    fn ensure_changes_message_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.changes.message_input.is_some() {
            return;
        }
        let input = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).placeholder("Enter commit message");
            state.set_auto_grow(2, 6, cx);
            state.set_editor_style(search_input_style());
            state
        });
        cx.subscribe_in(&input, window, |this, input, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.changes.message = input.read(cx).value().to_string();
                cx.notify();
            }
        })
        .detach();
        if !self.changes.message.is_empty() {
            let value = self.changes.message.clone();
            input.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        self.changes.message_input = Some(input);
    }

    fn changes_message(&self, cx: &mut Context<Self>) -> String {
        self.changes
            .message_input
            .as_ref()
            .map(|input| input.read(cx).value().to_string())
            .unwrap_or_else(|| self.changes.message.clone())
    }

    fn load_changes_status(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.changes.status_generation = self.changes.status_generation.wrapping_add(1);
        let generation = self.changes.status_generation;
        let Some(root) = self.changes.root.clone() else {
            self.changes.status = None;
            self.changes.status_loaded = true;
            self.changes.absent = true;
            self.changes.selected = None;
            self.changes.center_open = false;
            self.changes.diff = DiffState::Empty;
            return;
        };
        let task = cx.background_executor().spawn(async move { git::status(&root) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.changes.status_generation != generation {
                    return;
                }
                this.changes.status_loaded = true;
                this.changes.absent = result.is_none();
                this.changes.status = result;
                let summary = this.changes.status.as_ref().map(summary_from_repo);
                if let Some(project_id) = this.active_project_id()
                    && let Some(project_path) = this.workspace.project(&project_id).map(|project| project.path.clone())
                    && this.changes.root.as_deref().is_some_and(|root| same_path(root, &project_path))
                {
                    let changed = match this.project_info.get_mut(&project_id) {
                        Some(info) if info.changes != summary => {
                            info.changes = summary;
                            true
                        }
                        Some(_) => false,
                        None => match summary {
                            Some(changes) => {
                                this.project_info.insert(
                                    project_id,
                                    ProjectInfo {
                                        branch: None,
                                        worktree: false,
                                        branches: Vec::new(),
                                        favicon: None,
                                        changes: Some(changes),
                                        github: false,
                                    },
                                );
                                true
                            }
                            None => false,
                        },
                    };
                    if changed {
                        this.rebuild_sidebar();
                    }
                }
                let mut reload_diff = false;
                if let Some(selection) = this.changes.selected.clone() {
                    let present = this
                        .changes
                        .status
                        .as_ref()
                        .is_some_and(|repo| repo.entry(&selection.rel, selection.staged).is_some());
                    if !present {
                        this.changes.selected = None;
                        this.changes.center_open = false;
                        this.changes.diff = DiffState::Empty;
                    } else if this.changes.center_open {
                        reload_diff = true;
                    }
                }
                if reload_diff {
                    this.load_change_diff(window, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn load_changes_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.changes.history_generation = self.changes.history_generation.wrapping_add(1);
        let generation = self.changes.history_generation;
        let Some(root) = self.changes.root.clone() else {
            self.changes.history = HistoryState::Ready(Vec::new());
            return;
        };
        self.changes.history = HistoryState::Loading;
        let task = cx.background_executor().spawn(async move { git::history(&root) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, _, cx| {
                if this.changes.history_generation != generation {
                    return;
                }
                this.changes.history = match result {
                    Ok(entries) => HistoryState::Ready(entries),
                    Err(error) => HistoryState::Error(error),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn select_change(&mut self, rel: String, staged: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.changes.selected = Some(ChangeSelection { rel, staged });
        self.changes.center_open = true;
        self.changes.error = None;
        self.load_change_diff(window, cx);
    }

    fn load_change_diff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.changes.diff_generation = self.changes.diff_generation.wrapping_add(1);
        let generation = self.changes.diff_generation;
        let Some(root) = self.changes.root.clone() else { return };
        let Some(selection) = self.changes.selected.clone() else {
            self.changes.diff = DiffState::Empty;
            cx.notify();
            return;
        };
        self.changes.diff = DiffState::Loading;
        let rel = selection.rel.clone();
        let staged = selection.staged;
        let task = cx.background_executor().spawn(async move { git::diff(&root, &rel, staged) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, _, cx| {
                if this.changes.diff_generation != generation {
                    return;
                }
                this.changes.diff = match result {
                    Ok(file) => DiffState::Ready(file),
                    Err(message) => DiffState::Error(message),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn cancel_change_diff(&mut self, cx: &mut Context<Self>) {
        self.changes.diff_generation = self.changes.diff_generation.wrapping_add(1);
        if self.changes.selected.is_some() {
            self.changes.diff = DiffState::Cancelled;
            cx.notify();
        }
    }

    fn start_stage_toggle(&mut self, rel: String, staged: bool, window: &mut Window, cx: &mut Context<Self>) {
        if staged {
            self.start_change_op(ChangeOp::Unstage, Some(rel), window, cx);
        } else {
            self.start_change_op(ChangeOp::Stage, Some(rel), window, cx);
        }
    }

    fn start_stage_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let has_unstaged = self.changes.status.as_ref().is_some_and(|repo| repo.unstaged_count() > 0);
        let op = if has_unstaged { ChangeOp::StageAll } else { ChangeOp::UnstageAll };
        self.start_change_op(op, None, window, cx);
    }

    fn start_change_op(&mut self, op: ChangeOp, rel: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.changes.busy() {
            return;
        }
        let Some(root) = self.changes.root.clone() else {
            self.changes.error = Some("No project folder in this space.".to_owned());
            cx.notify();
            return;
        };
        let message = self.changes_message(cx);
        if matches!(op, ChangeOp::Commit | ChangeOp::CommitPush) {
            if message.trim().is_empty() {
                self.changes.error = Some("Enter a commit message.".to_owned());
                cx.notify();
                return;
            }
            let has_staged = self.changes.status.as_ref().is_some_and(|repo| repo.staged_count() > 0);
            if !has_staged {
                self.changes.error = Some("Stage files before committing.".to_owned());
                cx.notify();
                return;
            }
        }
        let branch = self.changes.status.as_ref().and_then(|repo| repo.branch.clone());
        let publish = self.changes.status.as_ref().is_some_and(|repo| repo.upstream.is_none());
        self.changes.op_generation = self.changes.op_generation.wrapping_add(1);
        let generation = self.changes.op_generation;
        self.changes.op = Some(op);
        self.changes.error = None;
        self.changes.success = None;
        self.changes.commit_menu_open = false;
        self.changes.provider_menu_open = false;
        let background_op = op;
        let background_rel = rel.clone();
        let background_message = message;
        let background_branch = branch;
        let task = cx.background_executor().spawn(async move {
            match background_op {
                ChangeOp::Stage => match background_rel.as_deref().map(|rel| (rel, git::stage(&root, rel))) {
                    Some((_, Ok(()))) => ChangeOpOutcome::Ok,
                    Some((_, Err(error))) => ChangeOpOutcome::Err(error),
                    None => ChangeOpOutcome::Err("No file selected.".to_owned()),
                },
                ChangeOp::Unstage => match background_rel.as_deref().map(|rel| (rel, git::unstage(&root, rel))) {
                    Some((_, Ok(()))) => ChangeOpOutcome::Ok,
                    Some((_, Err(error))) => ChangeOpOutcome::Err(error),
                    None => ChangeOpOutcome::Err("No file selected.".to_owned()),
                },
                ChangeOp::StageAll => git::stage_all(&root).map(|()| ChangeOpOutcome::Ok).unwrap_or_else(ChangeOpOutcome::Err),
                ChangeOp::UnstageAll => git::unstage_all(&root).map(|()| ChangeOpOutcome::Ok).unwrap_or_else(ChangeOpOutcome::Err),
                ChangeOp::Commit => match git::commit(&root, &background_message) {
                    Ok(hash) => ChangeOpOutcome::Message(format!("Committed {hash}.")),
                    Err(error) => ChangeOpOutcome::Err(error),
                },
                ChangeOp::CommitPush => ChangeOpOutcome::CommitPush(git::commit_and_push(
                    &root,
                    &background_message,
                    background_branch.as_deref(),
                    publish,
                )),
                ChangeOp::Push => git::push(&root, background_branch.as_deref(), publish)
                    .map(|()| ChangeOpOutcome::Ok)
                    .unwrap_or_else(ChangeOpOutcome::Err),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.changes.op_generation != generation {
                    return;
                }
                this.changes.op = None;
                let mut committed = false;
                match outcome {
                    ChangeOpOutcome::Ok => {
                        this.changes.success = Some(match op {
                            ChangeOp::Push => "Pushed.".to_owned(),
                            _ => "Updated staging area.".to_owned(),
                        });
                    }
                    ChangeOpOutcome::Message(message) => {
                        committed = true;
                        this.changes.success = Some(message);
                    }
                    ChangeOpOutcome::Err(error) => {
                        this.changes.error = Some(error);
                    }
                    ChangeOpOutcome::CommitPush(result) => {
                        if let Some(hash) = result.committed.clone() {
                            committed = true;
                            if result.pushed {
                                this.changes.success = Some(format!("Committed {hash} and pushed."));
                            } else {
                                this.changes.error = Some(format!(
                                    "Committed {hash}, but push failed: {}. The commit is kept; try Publish again.",
                                    result.error.unwrap_or_else(|| "unknown push error".to_owned())
                                ));
                            }
                        } else {
                            this.changes.error = Some(result.error.unwrap_or_else(|| "Commit failed.".to_owned()));
                        }
                    }
                }
                if committed {
                    this.changes.message.clear();
                    if let Some(input) = this.changes.message_input.clone() {
                        input.update(cx, |state, cx| state.set_value("", window, cx));
                    }
                    this.changes.ai = AiState::Idle;
                    this.changes.selected = None;
                    this.changes.center_open = false;
                    this.changes.diff = DiffState::Empty;
                }
                this.load_changes_status(window, cx);
                this.load_changes_history(window, cx);
                if let Some(success) = this.changes.success.clone() {
                    this.notice = Some(success.into());
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn request_ai_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.changes.busy() {
            return;
        }
        let Some(root) = self.changes.root.clone() else {
            self.changes.error = Some("No project folder in this space.".to_owned());
            cx.notify();
            return;
        };
        let has_staged = self.changes.status.as_ref().is_some_and(|repo| repo.staged_count() > 0);
        if !has_staged {
            self.changes.error = Some("Stage files before generating a commit message.".to_owned());
            cx.notify();
            return;
        }
        let provider = self.changes.provider;
        let cancel = Arc::new(AtomicBool::new(false));
        self.changes.ai_generation = self.changes.ai_generation.wrapping_add(1);
        let generation = self.changes.ai_generation;
        self.changes.ai_cancel = Some(cancel.clone());
        self.changes.ai = AiState::Working;
        self.changes.error = None;
        self.changes.provider_menu_open = false;
        let task = cx.background_executor().spawn(async move { git::generate_commit_message(&root, provider, cancel) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.changes.ai_generation != generation {
                    return;
                }
                this.changes.ai_cancel = None;
                match result {
                    Ok(message) => {
                        this.changes.ai = AiState::Ready;
                        this.changes.message = message.clone();
                        if let Some(input) = this.changes.message_input.clone() {
                            input.update(cx, |state, cx| state.set_value(message, window, cx));
                        }
                    }
                    Err(error) if error == "Generation cancelled." => {
                        this.changes.ai = AiState::Idle;
                    }
                    Err(error) => {
                        this.changes.ai = AiState::Error;
                        this.changes.error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn cancel_ai_message(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = self.changes.ai_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
        self.changes.ai_generation = self.changes.ai_generation.wrapping_add(1);
        self.changes.ai = AiState::Idle;
        cx.notify();
    }

    fn ensure_search_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.files.search_input.is_none() {
            let input = cx.new(|cx| {
                let mut state = InputState::new(window, cx).placeholder("Search in files");
                state.set_editor_style(search_input_style());
                state
            });
            cx.subscribe_in(&input, window, |this, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.files.query = input.read(cx).value().to_string();
                    this.start_search(200, window, cx);
                }
                InputEvent::PressEnter { .. } => this.start_search(0, window, cx),
                _ => {}
            })
            .detach();
            if !self.files.query.is_empty() {
                let value = self.files.query.clone();
                input.update(cx, |state, cx| state.set_value(value, window, cx));
            }
            self.files.search_input = Some(input);
        }
        if self.files.search_include_input.is_none() {
            let input = cx.new(|cx| {
                let mut state = InputState::new(window, cx).placeholder("Include folder or glob");
                state.set_editor_style(search_input_style());
                state
            });
            cx.subscribe_in(&input, window, |this, input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.files.include = input.read(cx).value().to_string();
                    this.start_search(200, window, cx);
                }
            })
            .detach();
            if !self.files.include.is_empty() {
                let value = self.files.include.clone();
                input.update(cx, |state, cx| state.set_value(value, window, cx));
            }
            self.files.search_include_input = Some(input);
        }
        if self.files.search_exclude_input.is_none() {
            let input = cx.new(|cx| {
                let mut state = InputState::new(window, cx).placeholder("Exclude globs, comma separated");
                state.set_editor_style(search_input_style());
                state
            });
            cx.subscribe_in(&input, window, |this, input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.files.exclude = input.read(cx).value().to_string();
                    this.start_search(200, window, cx);
                }
            })
            .detach();
            if !self.files.exclude.is_empty() {
                let value = self.files.exclude.clone();
                input.update(cx, |state, cx| state.set_value(value, window, cx));
            }
            self.files.search_exclude_input = Some(input);
        }
    }

    fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.selector_open = false;
        if !self.workspace.files_visible {
            self.workspace.files_visible = true;
            self.persist_workspace(window, cx);
        }
        self.files.mode = InspectorMode::Search;
        self.ensure_search_inputs(window, cx);
        if let Some(input) = self.files.search_input.clone() {
            input.update(cx, |state, cx| state.focus(window, cx));
        }
        if self.files.search_input.is_some()
            && !self.files.query.trim().is_empty()
            && matches!(self.files.search_status, SearchStatus::Idle)
        {
            self.start_search(0, window, cx);
        }
        cx.notify();
    }

    fn search_options(&self) -> SearchOptions {
        SearchOptions {
            query: self.files.query.clone(),
            case_sensitive: self.files.case_sensitive,
            regex: self.files.regex,
            include: self.files.include.clone(),
            exclude: self.files.exclude.clone(),
        }
    }

    fn start_search(&mut self, delay_ms: u64, window: &mut Window, cx: &mut Context<Self>) {
        let options = self.search_options();
        self.files.search_generation = self.files.search_generation.wrapping_add(1);
        let generation = self.files.search_generation;
        if options.query.trim().is_empty() {
            self.files.search_status = SearchStatus::Idle;
            self.rebuild_search_rows();
            cx.notify();
            return;
        }
        let Some(root) = self.files.root.clone() else {
            self.files.search_status = SearchStatus::Error("No project folder in this space.".to_owned());
            self.rebuild_search_rows();
            cx.notify();
            return;
        };
        self.files.search_status = SearchStatus::Loading;
        self.rebuild_search_rows();
        let executor = cx.background_executor().clone();
        let timer = executor.clone();
        let task = executor.spawn(async move {
            if delay_ms > 0 {
                timer.timer(Duration::from_millis(delay_ms)).await;
            }
            files::search_files(&root, &options)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, _, cx| {
                if this.files.search_generation != generation {
                    return;
                }
                match result {
                    Ok(outcome) => this.files.search_status = SearchStatus::Ready(outcome),
                    Err(error) => this.files.search_status = SearchStatus::Error(error),
                }
                this.rebuild_search_rows();
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn rebuild_search_rows(&mut self) {
        let mut rows = Vec::new();
        if let SearchStatus::Ready(outcome) = &self.files.search_status {
            for (file_index, file) in outcome.files.iter().enumerate() {
                let collapsed = self.files.search_collapsed.contains(&file.rel);
                rows.push(SearchRow::File { index: file_index, collapsed });
                if !collapsed {
                    for match_index in 0..file.matches.len() {
                        rows.push(SearchRow::Match { file: file_index, match_index });
                    }
                }
            }
        }
        self.files.search_rows = rows;
        self.files.search_list.reset(self.files.search_rows.len());
    }

    fn toggle_search_collapsed(&mut self, rel: &str, cx: &mut Context<Self>) {
        if !self.files.search_collapsed.remove(rel) {
            self.files.search_collapsed.insert(rel.to_owned());
        }
        self.rebuild_search_rows();
        cx.notify();
    }

    fn toggle_search_case(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.files.case_sensitive = !self.files.case_sensitive;
        self.start_search(0, window, cx);
    }

    fn toggle_search_regex(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.files.regex = !self.files.regex;
        self.start_search(0, window, cx);
    }

    fn toggle_search_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.files.filters_open = !self.files.filters_open;
        if self.files.filters_open {
            self.ensure_search_inputs(window, cx);
        }
        cx.notify();
    }

    fn request_open_file(&mut self, rel: String, line: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(OpenFileView::Ready(file)) = self.files.open_file.as_ref()
            && file.rel == rel
        {
            let editor = file.editor.clone();
            if let Some(line) = line
                && line > 0
            {
                editor.update(cx, |state, cx| {
                    state.set_cursor_position(
                        gpui_base::input::Position::new(line.saturating_sub(1).min(u32::MAX as usize) as u32, 0),
                        window,
                        cx,
                    );
                });
            }
            editor.update(cx, |state, cx| state.focus(window, cx));
            cx.notify();
            return;
        }
        if let Some(OpenFileView::Ready(file)) = self.files.open_file.as_ref()
            && file.dirty
        {
            self.prompt = Some(Prompt::DiscardFile { name: file.name.clone(), action: FileAction::Open { rel, line } });
            self.restore_root_focus(window, cx);
            cx.notify();
            return;
        }
        self.open_file_now(rel, line, window, cx);
    }

    fn open_file_now(&mut self, rel: String, line: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.files.root.clone() else { return };
        self.dismiss_editor_bar(cx);
        let name = rel.rsplit('/').next().unwrap_or(&rel).to_owned();
        self.files.open_file = Some(OpenFileView::Loading { rel: rel.clone(), name: name.clone() });
        let generation = self.files.generation;
        let root_path = PathBuf::from(root);
        let background_rel = rel.clone();
        let task = cx.background_executor().spawn(async move { files::read_file(&root_path, &background_rel) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.files.generation != generation {
                    return;
                }
                match result {
                    Ok(loaded) => this.install_open_file(loaded, name, line, window, cx),
                    Err(message) => {
                        this.files.open_file = Some(OpenFileView::Error { rel, name, message });
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        self.sync_file_watches(window, cx);
        cx.notify();
    }

    fn install_open_file(&mut self, loaded: LoadedFile, name: String, line: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let language = syntax::language_for_file(&name);
        let text = loaded.text.clone();
        let editor = cx.new(|cx| {
            let mut state = EditorState::new(window, cx).language(language).default_value(text).folding(false).soft_wrap(false);
            state.set_highlighter_factory(syntax::highlighter_factory(), cx);
            state.set_editor_style(file_editor_style());
            state
        });
        let subscription = cx.subscribe_in(&editor, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Change) {
                this.on_editor_changed(window, cx);
            }
        });
        let observer = cx.observe(&editor, |_, _, cx| cx.notify());
        if let Some(line) = line
            && line > 0
        {
            editor.update(cx, |state, cx| {
                state.set_cursor_position(Position::new(line.saturating_sub(1).min(u32::MAX as usize) as u32, 0), window, cx);
            });
        }
        editor.update(cx, |state, cx| state.focus(window, cx));
        let rel = loaded.rel;
        self.files.open_file = Some(OpenFileView::Ready(OpenFile {
            rel: rel.clone(),
            name,
            path: loaded.path,
            editor,
            disk_bytes: loaded.disk_bytes,
            saved_text: loaded.text,
            crlf: loaded.crlf,
            bom: loaded.bom,
            dirty: false,
            saving: false,
            save_error: None,
            external: None,
            saved: false,
            language,
            _subscription: subscription,
            _observer: observer,
        }));
        self.sync_file_watches(window, cx);
        if let Some(line) = line
            && line > 0
        {
            let target_rel = rel.clone();
            cx.on_next_frame(window, move |this, window, cx| {
                if let Some(OpenFileView::Ready(file)) = this.files.open_file.as_ref()
                    && file.rel == target_rel
                {
                    file.editor.update(cx, |state, cx| {
                        state.set_cursor_position(Position::new(line.saturating_sub(1).min(u32::MAX as usize) as u32, 0), window, cx);
                    });
                }
            });
        }
        cx.notify();
    }

    fn on_editor_changed(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(OpenFileView::Ready(file)) = self.files.open_file.as_mut() {
            let value = file.editor.read(cx).value().to_string();
            file.dirty = value != file.saved_text;
            file.saved = false;
        }
        cx.notify();
    }

    fn save_open_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (path, expected, text, crlf, bom, rel, saved_text) = {
            let Some(OpenFileView::Ready(file)) = self.files.open_file.as_mut() else { return };
            if file.saving {
                return;
            }
            let text = file.editor.read(cx).value().to_string();
            file.saving = true;
            file.save_error = None;
            file.saved = false;
            (
                file.path.clone(),
                file.disk_bytes.clone(),
                text.clone(),
                file.crlf,
                file.bom,
                file.rel.clone(),
                text,
            )
        };
        self.files.save_generation = self.files.save_generation.wrapping_add(1);
        let generation = self.files.save_generation;
        let task = cx.background_executor().spawn(async move { files::save_file(&path, &expected, &text, crlf, bom) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.files.save_generation != generation {
                    return;
                }
                let mut saved_ok = false;
                if let Some(OpenFileView::Ready(file)) = this.files.open_file.as_mut() {
                    if file.rel != rel {
                        return;
                    }
                    file.saving = false;
                    match result {
                        Ok(bytes) => {
                            file.disk_bytes = bytes;
                            file.saved_text = saved_text;
                            let current = file.editor.read(cx).value().to_string();
                            file.dirty = current != file.saved_text;
                            file.saved = true;
                            file.external = None;
                            file.save_error = None;
                            saved_ok = true;
                        }
                        Err(error) => {
                            if matches!(error, SaveError::ExternalChange | SaveError::Deleted) {
                                file.external = Some(error.to_string());
                            }
                            file.save_error = Some(error.to_string());
                        }
                    }
                }
                if saved_ok {
                    this.load_git_status(window, cx);
                    this.refresh_files_tree(window, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn request_reload_open_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(OpenFileView::Ready(file)) = self.files.open_file.as_ref() {
            let line = Some(file.editor.read(cx).cursor_position().line as usize + 1);
            if file.dirty {
                self.prompt = Some(Prompt::DiscardFile {
                    name: file.name.clone(),
                    action: FileAction::Reload { rel: file.rel.clone(), line },
                });
                self.restore_root_focus(window, cx);
                cx.notify();
                return;
            }
            let rel = file.rel.clone();
            self.open_rel_or_absolute_now(rel, line, window, cx);
        } else {
            self.reload_open_file(window, cx);
        }
    }

    fn choose_file_in_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.files.root.is_none() {
            self.notice = Some("Add a project folder to open files.".into());
            cx.notify();
            return;
        }
        self.files.mode = InspectorMode::Files;
        if !self.workspace.files_visible {
            self.workspace.files_visible = true;
            self.persist_workspace(window, cx);
        }
        self.selector_open = false;
        self.tab_menu_open = false;
        cx.notify();
    }

    fn reload_open_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (rel, line) = match self.files.open_file.as_ref() {
            Some(OpenFileView::Loading { rel, .. }) | Some(OpenFileView::Error { rel, .. }) => (Some(rel.clone()), None),
            Some(OpenFileView::Ready(file)) => {
                let line = Some(file.editor.read(cx).cursor_position().line as usize + 1);
                (Some(file.rel.clone()), line)
            }
            None => (None, None),
        };
        if let Some(rel) = rel {
            self.open_rel_or_absolute_now(rel, line, window, cx);
        }
    }

    fn close_open_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(OpenFileView::Ready(file)) = self.files.open_file.as_ref()
            && file.dirty
        {
            self.prompt = Some(Prompt::DiscardFile { name: file.name.clone(), action: FileAction::Close });
            self.restore_root_focus(window, cx);
            cx.notify();
            return;
        }
        self.close_open_file_now(window, cx);
    }

    fn close_open_file_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_editor_bar(cx);
        self.files.open_file = None;
        self.sync_file_watches(window, cx);
        self.focus_active_terminal(window, cx);
        if self.workspace.active_terminal().is_none() {
            self.restore_root_focus(window, cx);
        }
        cx.notify();
    }

    fn confirm_discard_file(&mut self, action: FileAction, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt = None;
        match action {
            FileAction::Close => self.close_open_file_now(window, cx),
            FileAction::Open { rel, line } | FileAction::Reload { rel, line } => self.open_rel_or_absolute_now(rel, line, window, cx),
        }
    }

    fn check_open_file_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(OpenFileView::Ready(file)) = self.files.open_file.as_ref() else { return };
        if file.saving {
            return;
        }
        let path = file.path.clone();
        let rel = file.rel.clone();
        let expected = file.disk_bytes.clone();
        let generation = self.files.generation;
        let task = cx.background_executor().spawn(async move { std::fs::read(&path) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, _, cx| {
                if this.files.generation != generation {
                    return;
                }
                let Some(OpenFileView::Ready(file)) = this.files.open_file.as_mut() else { return };
                if file.rel != rel {
                    return;
                }
                let status = match result {
                    Ok(bytes) if bytes != expected => Some("File changed on disk. Reload before saving.".to_owned()),
                    Ok(_) => None,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some("File was deleted on disk.".to_owned()),
                    Err(_) => None,
                };
                if file.external != status {
                    file.external = status;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn open_external_file(&mut self) {
        if let Some(OpenFileView::Ready(file)) = self.files.open_file.as_ref() {
            files::open_externally(&file.path);
        }
    }

    fn open_files_menu(&mut self, x: Pixels, y: Pixels, rel: String, name: String, is_dir: bool, cx: &mut Context<Self>) {
        self.files_menu = Some(FilesMenu { x, y, rel, name, is_dir });
        self.project_menu = None;
        self.folder_menu = None;
        self.tab_menu_open = false;
        self.selector_open = false;
        self.branch_selector = None;
        cx.notify();
    }

    fn close_files_menu(&mut self, cx: &mut Context<Self>) {
        if self.files_menu.take().is_some() {
            cx.notify();
        }
    }

    fn open_project_menu(&mut self, project_id: &str, x: Pixels, y: Pixels, cx: &mut Context<Self>) {
        self.project_menu = Some(ProjectMenu { project_id: project_id.to_owned(), x, y });
        self.folder_menu = None;
        self.files_menu = None;
        self.tab_menu_open = false;
        self.selector_open = false;
        self.branch_selector = None;
        self.palette = None;
        self.editor_menu_open = false;
        cx.notify();
    }

    fn close_project_menu(&mut self, cx: &mut Context<Self>) {
        if self.project_menu.take().is_some() {
            cx.notify();
        }
    }

    fn open_folder_menu(&mut self, folder_id: &str, folder_name: &str, x: Pixels, y: Pixels, cx: &mut Context<Self>) {
        self.folder_menu = Some(FolderMenu {
            folder_id: folder_id.to_owned(),
            folder_name: folder_name.to_owned(),
            x,
            y,
        });
        self.project_menu = None;
        self.files_menu = None;
        self.tab_menu_open = false;
        self.selector_open = false;
        self.branch_selector = None;
        self.palette = None;
        self.editor_menu_open = false;
        cx.notify();
    }

    fn close_folder_menu(&mut self, cx: &mut Context<Self>) {
        if self.folder_menu.take().is_some() {
            cx.notify();
        }
    }

    fn assign_project_folder(&mut self, project_id: &str, folder_id: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project_name) = self.workspace.project(project_id).map(|project| project.name.clone()) else { return };
        let folder_name = folder_id.and_then(|id| self.workspace.folders.iter().find(|folder| folder.id == id).map(|folder| folder.name.clone()));
        if self.workspace.set_project_folder(project_id, folder_id) {
            if let Some(folder_id) = folder_id
                && let Some(folder) = self.workspace.folders.iter_mut().find(|folder| folder.id == folder_id)
            {
                folder.collapsed = false;
            }
            self.project_menu = None;
            self.rebuild_sidebar();
            self.persist_workspace(window, cx);
            self.notice = Some(match folder_name {
                Some(folder) => format!("Added {project_name} to folder {folder}"),
                None => format!("Removed {project_name} from its folder"),
            }.into());
            cx.notify();
        }
    }

    fn drag_project_into_folder(&mut self, project_id: &str, folder_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder_name) = self.workspace.folders.iter().find(|folder| folder.id == folder_id).map(|folder| folder.name.clone()) else { return };
        let Some(project_name) = self.workspace.project(project_id).map(|project| project.name.clone()) else { return };
        if self.workspace.move_project_into_folder(project_id, Some(folder_id)) {
            if let Some(folder) = self.workspace.folders.iter_mut().find(|folder| folder.id == folder_id) {
                folder.collapsed = false;
            }
            self.rebuild_sidebar();
            self.persist_workspace(window, cx);
            self.notice = Some(format!("Added {project_name} to folder {folder_name}").into());
            cx.notify();
        }
    }

    fn drag_project_onto_project(&mut self, project_id: &str, target_project_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.move_project_to(project_id, target_project_id) {
            self.rebuild_sidebar();
            self.persist_workspace(window, cx);
            cx.notify();
        }
    }

    fn drag_folder_onto_folder(&mut self, folder_id: &str, target_folder_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.move_folder_to(folder_id, target_folder_id) {
            self.rebuild_sidebar();
            self.persist_workspace(window, cx);
            cx.notify();
        }
    }

    fn end_terminals_in_background(&mut self, terminals: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        if terminals.is_empty() {
            return;
        }
        let Some(core) = self.core.clone().filter(|_| self.connection.can_act()) else { return };
        let run = cx.background_executor().spawn(async move {
            let mut errors = Vec::new();
            for terminal in terminals {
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

    fn close_projects(&mut self, project_ids: &[String], window: &mut Window, cx: &mut Context<Self>) -> usize {
        let mut terminals = Vec::new();
        let mut closed = 0usize;
        for project_id in project_ids {
            if let Some(ids) = self.workspace.remove_project(project_id) {
                closed += 1;
                self.project_info.remove(project_id);
                for terminal in ids {
                    if !terminals.contains(&terminal) {
                        terminals.push(terminal);
                    }
                }
            }
        }
        if closed > 0 {
            let spaces: HashSet<String> = self.workspace.spaces.iter().map(|space| space.id.clone()).collect();
            self.space_info.retain(|id, _| spaces.contains(id));
            self.last_focused_terminal = None;
            self.rebuild_sidebar();
            self.persist_workspace(window, cx);
            self.sync_views(window, cx);
            self.restore_root_focus(window, cx);
            self.end_terminals_in_background(terminals, window, cx);
        }
        closed
    }

    fn close_project(&mut self, project_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.project_menu = None;
        self.folder_menu = None;
        let ids = [project_id.to_owned()];
        if self.close_projects(&ids, window, cx) > 0 {
            self.notice = Some("Closed project.".into());
            cx.notify();
        }
    }

    fn begin_close_folder(&mut self, menu: FolderMenu, window: &mut Window, cx: &mut Context<Self>) {
        self.folder_menu = None;
        let projects: Vec<&sasori_domain::Project> = self
            .workspace
            .projects
            .iter()
            .filter(|project| project.folder_id.as_deref() == Some(menu.folder_id.as_str()))
            .collect();
        let project_ids = projects.iter().map(|project| project.id.clone()).collect();
        let project_names = projects.iter().map(|project| project.name.clone()).collect();
        self.prompt = Some(Prompt::CloseFolder(ConfirmCloseFolder {
            folder_id: menu.folder_id,
            folder_name: menu.folder_name,
            project_ids,
            project_names,
        }));
        self.restore_root_focus(window, cx);
        cx.notify();
    }

    fn confirm_close_folder(&mut self, confirm: ConfirmCloseFolder, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt = None;
        let closed = self.close_projects(&confirm.project_ids, window, cx);
        if self.workspace.delete_folder(&confirm.folder_id) {
            self.rebuild_sidebar();
            self.persist_workspace(window, cx);
        }
        self.restore_root_focus(window, cx);
        let projects = match closed {
            0 => String::new(),
            1 => " and 1 project".to_owned(),
            count => format!(" and {count} projects"),
        };
        self.notice = Some(format!("Closed folder {}{projects}.", confirm.folder_name).into());
        cx.notify();
    }

    fn folder_menu_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.folder_menu.clone()?;
        if !self.workspace.folders.iter().any(|folder| folder.id == menu.folder_id) {
            return None;
        }
        let viewport = window.viewport_size();
        let menu_width = 220.0f32;
        let menu_height = 34.0f32;
        let left = f32::from(menu.x).min((viewport.width.as_f32() - menu_width - 6.0).max(4.0)).max(4.0);
        let top = f32::from(menu.y).min((viewport.height.as_f32() - menu_height - 6.0).max(4.0)).max(4.0);
        let menu_for_click = menu.clone();
        let panel = div()
            .id("folder-context-menu")
            .debug_selector(|| "folder-menu".to_owned())
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(menu_width))
            .flex()
            .flex_col()
            .p(px(4.0))
            .rounded(px(declared::RADIUS_CONTROL))
            .border_1()
            .border_color(color(observed::BORDER))
            .bg(color(observed::SURFACE_STATUS))
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("folder-menu-close")
                    .debug_selector(|| "folder-menu-close".to_owned())
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .h(px(26.0))
                    .px(px(8.0))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(color(observed::SURFACE_SELECTED)))
                    .text_size(px(12.0))
                    .text_color(color(declared::STATUS_ERROR))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.begin_close_folder(menu_for_click.clone(), window, cx);
                    }))
                    .child(div().flex_none().w(px(13.0)).text_align(TextAlign::Center).child("x"))
                    .child("Close folder"),
            );
        Some(
            div()
                .id("folder-context-overlay")
                .absolute()
                .size_full()
                .top_0()
                .left_0()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_folder_menu(cx)))
                .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| this.close_folder_menu(cx)))
                .child(panel)
                .into_any_element(),
        )
    }

    fn project_menu_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.project_menu.clone()?;
        let project = self.workspace.project(&menu.project_id).cloned()?;
        let agents = self.agents.clone();
        let folders = self.workspace.folders.clone();
        let folder_entries = folders.len() + usize::from(project.folder_id.is_some());
        let viewport = window.viewport_size();
        let menu_width = 236.0f32;
        let row_height = 26.0f32;
        let agent_block = if agents.is_empty() { row_height + 4.0 } else { 20.0 + agents.len() as f32 * row_height };
        let folder_block = if folder_entries > 0 { 9.0 + 20.0 + folder_entries as f32 * row_height } else { 0.0 };
        let menu_height = 8.0 + row_height + agent_block + folder_block + 9.0 + row_height + row_height;
        let left = f32::from(menu.x).min((viewport.width.as_f32() - menu_width - 6.0).max(4.0)).max(4.0);
        let top = f32::from(menu.y).min((viewport.height.as_f32() - menu_height - 6.0).max(4.0)).max(4.0);
        let project_for_worktree = menu.project_id.clone();
        let project_for_terminal = menu.project_id.clone();
        let project_for_close = menu.project_id.clone();
        let mut panel = div()
            .id("project-context-menu")
            .debug_selector(|| "project-menu".to_owned())
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(menu_width))
            .flex()
            .flex_col()
            .p(px(4.0))
            .rounded(px(declared::RADIUS_CONTROL))
            .border_1()
            .border_color(color(observed::BORDER))
            .bg(color(observed::SURFACE_STATUS))
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("project-menu-new-worktree")
                    .debug_selector(|| "project-menu-new-worktree".to_owned())
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .h(px(row_height))
                    .px(px(8.0))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(color(observed::SURFACE_SELECTED)))
                    .text_size(px(12.0))
                    .text_color(color(observed::FILES_TITLE))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_worktree_for_project(&project_for_worktree, WorktreeSource::Name, "", window, cx);
                    }))
                    .child(icons::icon(icons::BRANCH, 12.0, 12.0, color(observed::BRANCH_ICON)))
                    .child("New worktree"),
            );
        if agents.is_empty() {
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .h(px(row_height))
                    .px(px(8.0))
                    .text_size(px(11.0))
                    .text_color(color(observed::TEXT_MUTED))
                    .child("No agent CLIs found on PATH"),
            );
        } else {
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .h(px(20.0))
                    .px(px(8.0))
                    .text_size(px(9.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(observed::TEXT_MUTED))
                    .child("NEW AGENT SESSION"),
            );
            for agent in agents {
                let project_id = menu.project_id.clone();
                let agent_for_click = agent.clone();
                let selector = format!("project-menu-agent-{}", agent.id);
                let id = SharedString::from(format!("project-menu-agent-{}", agent.id));
                panel = panel.child(
                    div()
                        .id(id)
                        .debug_selector(move || selector.clone())
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .h(px(row_height))
                        .px(px(8.0))
                        .rounded(px(4.0))
                        .cursor_pointer()
                        .hover(|style| style.bg(color(observed::SURFACE_SELECTED)))
                        .text_size(px(12.0))
                        .text_color(color(observed::FILES_TITLE))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.project_menu = None;
                            this.spawn_agent_session(&project_id, &agent_for_click, window, cx);
                        }))
                        .child(
                            div()
                                .flex_none()
                                .w(px(16.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(agent_icon_element(agent_icon_kind_for_id(&agent.id))),
                        )
                        .child(format!("New {} session", agent.label)),
                );
            }
        }
        if folder_entries > 0 {
            panel = panel.child(div().flex_none().h(px(1.0)).mx(px(4.0)).my(px(4.0)).bg(color(observed::BORDER)));
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .h(px(20.0))
                    .px(px(8.0))
                    .text_size(px(9.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(observed::TEXT_MUTED))
                    .child("ADD TO FOLDER"),
            );
            for folder in &folders {
                let current = project.folder_id.as_deref() == Some(folder.id.as_str());
                let project_id = menu.project_id.clone();
                let folder_id = folder.id.clone();
                let selector = format!("project-menu-folder-{}", folder.id);
                let id = SharedString::from(selector.clone());
                let mut row = div()
                    .id(id)
                    .debug_selector(move || selector.clone())
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .h(px(row_height))
                    .px(px(8.0))
                    .rounded(px(4.0))
                    .text_size(px(12.0))
                    .text_color(color(if current { observed::TEXT_MUTED } else { observed::FILES_TITLE }))
                    .child(icons::icon(icons::FOLDER, 12.0, 12.0, color(observed::SIDEBAR_ICON)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(format!("Add to folder ({})", folder.name)),
                    );
                if current {
                    row = row.child(div().flex_none().text_color(color(observed::STATUS_DONE)).child("\u{2713}"));
                } else {
                    row = row
                        .cursor_pointer()
                        .hover(|style| style.bg(color(observed::SURFACE_SELECTED)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.assign_project_folder(&project_id, Some(&folder_id), window, cx);
                        }));
                }
                panel = panel.child(row);
            }
            if let Some(current_folder) = project.folder_id.as_deref().and_then(|id| folders.iter().find(|folder| folder.id == id)) {
                let project_id = menu.project_id.clone();
                let label = format!("Remove from folder ({})", current_folder.name);
                panel = panel.child(
                    div()
                        .id("project-menu-ungroup")
                        .debug_selector(|| "project-menu-ungroup".to_owned())
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .h(px(row_height))
                        .px(px(8.0))
                        .rounded(px(4.0))
                        .cursor_pointer()
                        .hover(|style| style.bg(color(observed::SURFACE_SELECTED)))
                        .text_size(px(12.0))
                        .text_color(color(observed::FILES_TITLE))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.assign_project_folder(&project_id, None, window, cx);
                        }))
                        .child(div().flex_none().w(px(12.0)).text_align(TextAlign::Center).child("\u{2212}"))
                        .child(div().flex_1().min_w_0().truncate().child(label)),
                );
            }
        }
        panel = panel
            .child(div().flex_none().h(px(1.0)).mx(px(4.0)).my(px(4.0)).bg(color(observed::BORDER)))
            .child(
                div()
                    .id("project-menu-new-terminal")
                    .debug_selector(|| "project-menu-new-terminal".to_owned())
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .h(px(row_height))
                    .px(px(8.0))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(color(observed::SURFACE_SELECTED)))
                    .text_size(px(12.0))
                    .text_color(color(observed::FILES_TITLE))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.project_menu = None;
                        this.spawn_terminal_in(Some(project_for_terminal.clone()), None, Vec::new(), window, cx);
                    }))
                    .child(icons::icon(icons::TERMINAL, 13.0, 13.0, color(observed::SIDEBAR_ICON)))
                    .child("New terminal"),
            )
            .child(
                div()
                    .id("project-menu-close")
                    .debug_selector(|| "project-menu-close".to_owned())
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .h(px(row_height))
                    .px(px(8.0))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(color(observed::SURFACE_SELECTED)))
                    .text_size(px(12.0))
                    .text_color(color(declared::STATUS_ERROR))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.close_project(&project_for_close, window, cx);
                    }))
                    .child(div().flex_none().w(px(13.0)).text_align(TextAlign::Center).child("x"))
                    .child("Close project"),
            );
        Some(
            div()
                .id("project-context-overlay")
                .absolute()
                .size_full()
                .top_0()
                .left_0()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_project_menu(cx)))
                .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| this.close_project_menu(cx)))
                .child(panel)
                .into_any_element(),
        )
    }

    fn files_menu_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.files_menu.clone()?;
        let root = self.files.root.clone()?;
        let has_paste = self.files_clipboard.as_ref().is_some_and(|clip| clip.root == root);
        let items: Vec<(FilesMenuAction, bool)> = if menu.rel.is_empty() {
            vec![
                (FilesMenuAction::NewFile, true),
                (FilesMenuAction::NewFolder, true),
                (FilesMenuAction::NewScratch, true),
                (FilesMenuAction::Paste, has_paste),
            ]
        } else if menu.is_dir {
            vec![
                (FilesMenuAction::NewFile, true),
                (FilesMenuAction::NewFolder, true),
                (FilesMenuAction::NewScratch, true),
                (FilesMenuAction::Paste, has_paste),
                (FilesMenuAction::Rename, true),
                (FilesMenuAction::Delete, true),
                (FilesMenuAction::Cut, true),
                (FilesMenuAction::Copy, true),
                (FilesMenuAction::CopyPath, true),
                (FilesMenuAction::Reveal, true),
                (FilesMenuAction::OpenTerminal, true),
            ]
        } else {
            vec![
                (FilesMenuAction::Open, true),
                (FilesMenuAction::Rename, true),
                (FilesMenuAction::Delete, true),
                (FilesMenuAction::Cut, true),
                (FilesMenuAction::Copy, true),
                (FilesMenuAction::CopyPath, true),
                (FilesMenuAction::Reveal, true),
                (FilesMenuAction::OpenTerminal, true),
            ]
        };
        let viewport = window.viewport_size();
        let menu_width = 210.0f32;
        let menu_height = 8.0 + items.len() as f32 * 26.0;
        let left = f32::from(menu.x).min((viewport.width.as_f32() - menu_width - 6.0).max(4.0)).max(4.0);
        let top = f32::from(menu.y).min((viewport.height.as_f32() - menu_height - 6.0).max(4.0)).max(4.0);
        let mut panel = div()
            .id("files-context-menu")
            .debug_selector(|| "files-context-menu".to_owned())
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(menu_width))
            .flex()
            .flex_col()
            .p(px(4.0))
            .rounded(px(declared::RADIUS_CONTROL))
            .border_1()
            .border_color(color(observed::BORDER))
            .bg(color(observed::SURFACE_STATUS))
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());
        for (action, enabled) in items {
            let debug = format!("files-menu-{}", action.id());
            let selector = debug.clone();
            let mut row = div()
                .id(SharedString::from(debug))
                .debug_selector(move || selector.clone())
                .flex()
                .items_center()
                .h(px(26.0))
                .px(px(8.0))
                .rounded(px(4.0))
                .text_size(px(12.0))
                .text_color(color(if enabled { observed::FILES_TITLE } else { observed::TEXT_MUTED }))
                .child(action.label());
            if enabled {
                row = row
                    .cursor_pointer()
                    .hover(|style| style.bg(color(observed::SURFACE_SELECTED)))
                    .on_click(cx.listener(move |this, _, window, cx| this.run_files_menu_action(action, window, cx)));
            }
            panel = panel.child(row);
        }
        Some(
            div()
                .id("files-context-overlay")
                .absolute()
                .size_full()
                .top_0()
                .left_0()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_files_menu(cx)))
                .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| this.close_files_menu(cx)))
                .child(panel)
                .into_any_element(),
        )
    }

    fn run_files_menu_action(&mut self, action: FilesMenuAction, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.files_menu.take() else { return };
        let Some(root) = self.files.root.clone() else {
            self.notice = Some("No project folder in this space.".into());
            cx.notify();
            return;
        };
        let root_path = PathBuf::from(&root);
        let target_dir = if menu.is_dir { menu.rel.clone() } else { rel_parent(&menu.rel) };
        match action {
            FilesMenuAction::Open => {
                self.request_open_file(menu.rel, None, window, cx);
            }
            FilesMenuAction::NewFile => {
                self.open_files_name_prompt(FilesNameKind::NewFile { dir: target_dir }, "", window, cx);
                return;
            }
            FilesMenuAction::NewFolder => {
                self.open_files_name_prompt(FilesNameKind::NewFolder { dir: target_dir }, "", window, cx);
                return;
            }
            FilesMenuAction::NewScratch => {
                self.create_scratch_file(window, cx);
                return;
            }
            FilesMenuAction::Rename => {
                if menu.rel.is_empty() {
                    self.notice = Some("The project folder can't be renamed here.".into());
                    cx.notify();
                    return;
                }
                self.open_files_name_prompt(FilesNameKind::Rename { rel: menu.rel }, &menu.name, window, cx);
                return;
            }
            FilesMenuAction::Delete => {
                if menu.rel.is_empty() {
                    self.notice = Some("The project folder can't be deleted here.".into());
                    cx.notify();
                    return;
                }
                self.prompt = Some(Prompt::DeleteFile { rel: menu.rel, name: menu.name, is_dir: menu.is_dir });
                self.restore_root_focus(window, cx);
                cx.notify();
                return;
            }
            FilesMenuAction::Cut | FilesMenuAction::Copy => {
                if menu.rel.is_empty() {
                    self.notice = Some("The project folder can't be cut or copied here.".into());
                    cx.notify();
                    return;
                }
                let cut = action == FilesMenuAction::Cut;
                self.files_clipboard = Some(FileClipboard {
                    root,
                    rel: menu.rel.clone(),
                    name: menu.name.clone(),
                    is_dir: menu.is_dir,
                    mode: if cut { FilesClipMode::Cut } else { FilesClipMode::Copy },
                });
                self.notice = Some(format!("{} {}", if cut { "Cut" } else { "Copied" }, menu.name).into());
                self.focus_active_terminal(window, cx);
                if self.workspace.active_terminal().is_none() {
                    self.restore_root_focus(window, cx);
                }
                cx.notify();
                return;
            }
            FilesMenuAction::Paste => {
                let Some(clip) = self.files_clipboard.clone().filter(|clip| clip.root == root) else {
                    self.notice = Some("Nothing to paste in this project.".into());
                    cx.notify();
                    return;
                };
                let cut = clip.mode == FilesClipMode::Cut;
                let generation = self.files.generation;
                let background_root = root_path.clone();
                let background_source = clip.rel.clone();
                let background_dir = target_dir.clone();
                let source_for_update = clip.rel.clone();
                let dir_for_update = target_dir.clone();
                let task = cx.background_executor().spawn(async move {
                    files::paste_entry(&background_root, &background_source, &background_dir, cut)
                });
                cx.spawn_in(window, async move |this, cx| {
                    let result = task.await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        if this.files.generation != generation {
                            return;
                        }
                        match result {
                            Ok(new_rel) => {
                                if cut {
                                    this.files_clipboard = None;
                                    this.remap_paths_after_move(&source_for_update, &new_rel);
                                }
                                this.expand_ancestors(&dir_for_update);
                                this.refresh_files_tree(window, cx);
                                this.load_git_status(window, cx);
                                this.notice = Some(format!("Pasted {}", new_rel).into());
                            }
                            Err(error) => this.notice = Some(format!("Couldn't paste: {error}").into()),
                        }
                        cx.notify();
                    });
                })
                .detach();
                cx.notify();
            }
            FilesMenuAction::CopyPath => {
                let path = files::safe_join(&root_path, &menu.rel).unwrap_or(root_path.clone());
                let text = path.to_string_lossy().into_owned();
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.notice = Some("Copied path".into());
                cx.notify();
            }
            FilesMenuAction::Reveal => {
                let path = files::safe_join(&root_path, &menu.rel).unwrap_or(root_path.clone());
                files::reveal_in_explorer(&path);
                cx.notify();
            }
            FilesMenuAction::OpenTerminal => {
                let path = files::safe_join(&root_path, &menu.rel).unwrap_or(root_path.clone());
                let directory = if menu.is_dir { path.clone() } else { path.parent().map(std::path::Path::to_path_buf).unwrap_or(path) };
                self.open_in_terminal(directory, window, cx);
            }
        }
    }

    fn open_files_name_prompt(&mut self, kind: FilesNameKind, initial: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.prompt.is_some() {
            return;
        }
        let placeholder = match &kind {
            FilesNameKind::NewFile { .. } => "File name",
            FilesNameKind::NewFolder { .. } => "Folder name",
            FilesNameKind::Rename { .. } => "New name",
        };
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(placeholder);
            state.set_editor_style(search_input_style());
            if !initial.is_empty() {
                state.set_value(initial.to_owned(), window, cx);
            }
            state
        });
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.submit_files_name_prompt(window, cx);
            }
        })
        .detach();
        input.update(cx, |state, cx| {
            state.focus(window, cx);
            if !initial.is_empty() {
                state.select_all(window, cx);
            }
        });
        self.prompt = Some(Prompt::FilesName(FilesNamePrompt { kind, input, error: None }));
        self.files_menu = None;
        self.tab_menu_open = false;
        self.selector_open = false;
        cx.notify();
    }

    fn submit_files_name_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Prompt::FilesName(prompt)) = self.prompt.as_ref() else { return };
        let kind = prompt.kind.clone();
        let value = prompt.input.read(cx).value().to_string();
        let name = match files::validate_name(&value) {
            Ok(name) => name,
            Err(error) => {
                if let Some(Prompt::FilesName(prompt)) = self.prompt.as_mut() {
                    prompt.error = Some(error.into());
                }
                cx.notify();
                return;
            }
        };
        let Some(root) = self.files.root.clone() else {
            self.prompt = None;
            self.notice = Some("No project folder in this space.".into());
            cx.notify();
            return;
        };
        self.prompt = None;
        let generation = self.files.generation;
        let root_path = PathBuf::from(root);
        let task = cx.background_executor().spawn(async move {
            match kind {
                FilesNameKind::NewFile { dir } => files::create_file(&root_path, &dir, &name).map(FilesOpDone::NewFile),
                FilesNameKind::NewFolder { dir } => files::create_folder(&root_path, &dir, &name).map(FilesOpDone::NewFolder),
                FilesNameKind::Rename { rel } => {
                    let old_rel = rel.clone();
                    files::rename_entry(&root_path, &rel, &name).map(|new_rel| FilesOpDone::Renamed { old_rel, new_rel })
                }
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.files.generation != generation {
                    return;
                }
                match result {
                    Ok(FilesOpDone::NewFile(rel)) => {
                        this.expand_ancestors(&rel_parent(&rel));
                        this.refresh_files_tree(window, cx);
                        this.load_git_status(window, cx);
                        this.request_open_file(rel, None, window, cx);
                    }
                    Ok(FilesOpDone::NewFolder(rel)) => {
                        this.expand_ancestors(&rel);
                        this.refresh_files_tree(window, cx);
                        this.load_git_status(window, cx);
                    }
                    Ok(FilesOpDone::Renamed { old_rel, new_rel }) => {
                        this.remap_paths_after_move(&old_rel, &new_rel);
                        this.refresh_files_tree(window, cx);
                        this.load_git_status(window, cx);
                    }
                    Err(error) => this.notice = Some(format!("Couldn't complete file operation: {error}").into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn confirm_delete_file(&mut self, rel: String, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt = None;
        let Some(root) = self.files.root.clone() else { return };
        let generation = self.files.generation;
        let root_path = PathBuf::from(root);
        let rel_for_update = rel.clone();
        let name_for_update = name.clone();
        let task = cx.background_executor().spawn(async move { files::delete_entry(&root_path, &rel) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.files.generation != generation {
                    return;
                }
                match result {
                    Ok(()) => {
                        this.close_open_file_if_under(&rel_for_update, window, cx);
                        let removed: Vec<String> = this
                            .files
                            .expanded
                            .iter()
                            .filter(|expanded| *expanded == &rel_for_update || expanded.starts_with(&format!("{rel_for_update}/")))
                            .cloned()
                            .collect();
                        for expanded in removed {
                            this.files.expanded.remove(&expanded);
                        }
                        this.refresh_files_tree(window, cx);
                        this.load_git_status(window, cx);
                        this.notice = Some(format!("Deleted {name_for_update}").into());
                    }
                    Err(error) => this.notice = Some(format!("Couldn't delete {name_for_update}: {error}").into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn close_open_file_if_under(&mut self, rel: &str, window: &mut Window, cx: &mut Context<Self>) {
        let matches = match self.files.open_file.as_ref() {
            Some(OpenFileView::Ready(file)) => file.rel == rel || file.rel.starts_with(&format!("{rel}/")),
            Some(OpenFileView::Loading { rel: open_rel, .. }) | Some(OpenFileView::Error { rel: open_rel, .. }) => {
                open_rel == rel || open_rel.starts_with(&format!("{rel}/"))
            }
            None => false,
        };
        if matches {
            self.close_open_file_now(window, cx);
        }
    }

    fn expand_ancestors(&mut self, rel: &str) {
        let mut current = rel.trim_matches('/').to_owned();
        while !current.is_empty() {
            self.files.expanded.insert(current.clone());
            current = rel_parent(&current);
        }
    }

    fn remap_paths_after_move(&mut self, old_rel: &str, new_rel: &str) {
        let expanded: Vec<String> = self
            .files
            .expanded
            .iter()
            .filter_map(|rel| replace_rel_prefix(rel, old_rel, new_rel))
            .collect();
        self.files.expanded.retain(|rel| replace_rel_prefix(rel, old_rel, new_rel).is_none());
        self.files.expanded.extend(expanded);
        if let Some(clip) = self.files_clipboard.as_mut()
            && let Some(updated) = replace_rel_prefix(&clip.rel, old_rel, new_rel)
        {
            clip.rel = updated;
        }
        let root = self.files.root.as_ref().map(PathBuf::from);
        if let Some(OpenFileView::Ready(file)) = self.files.open_file.as_mut()
            && let Some(updated) = replace_rel_prefix(&file.rel, old_rel, new_rel)
        {
            file.rel = updated;
            if let Some(name) = file.rel.rsplit('/').next() {
                file.name = name.to_owned();
            }
            if let Some(root) = root
                && let Some(path) = files::safe_join(&root, &file.rel)
            {
                file.path = path;
            }
        }
        if let Some(view) = self.files.open_file.as_mut() {
            let updated = match view {
                OpenFileView::Loading { rel, name } | OpenFileView::Error { rel, name, .. } => replace_rel_prefix(rel, old_rel, new_rel).map(|updated| (updated, name)),
                OpenFileView::Ready(_) => None,
            };
            if let Some((updated, name)) = updated {
                if let Some(new_name) = updated.rsplit('/').next() {
                    *name = new_name.to_owned();
                }
                match view {
                    OpenFileView::Loading { rel, .. } => *rel = updated,
                    OpenFileView::Error { rel, .. } => *rel = updated,
                    OpenFileView::Ready(_) => {}
                }
            }
        }
    }

    fn open_rel_or_absolute_now(&mut self, rel: String, line: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if std::path::Path::new(&rel).is_absolute() {
            self.open_absolute_file_now(PathBuf::from(rel), line, window, cx);
        } else {
            self.open_file_now(rel, line, window, cx);
        }
    }

    fn open_absolute_file_now(&mut self, path: PathBuf, line: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_editor_bar(cx);
        let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "untitled".to_owned());
        let rel = path.to_string_lossy().replace('\\', "/");
        self.files.open_file = Some(OpenFileView::Loading { rel, name: name.clone() });
        let generation = self.files.generation;
        let task = cx.background_executor().spawn(async move { files::read_path(&path) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.files.generation != generation {
                    return;
                }
                match result {
                    Ok(loaded) => this.install_open_file(loaded, name, line, window, cx),
                    Err(message) => {
                        let rel = this
                            .files
                            .open_file
                            .as_ref()
                            .and_then(|view| match view {
                                OpenFileView::Loading { rel, .. } => Some(rel.clone()),
                                _ => None,
                            })
                            .unwrap_or_default();
                        this.files.open_file = Some(OpenFileView::Error { rel, name, message });
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        self.sync_file_watches(window, cx);
        cx.notify();
    }

    fn create_scratch_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.files_menu = None;
        let task = cx.background_executor().spawn(async move { files::create_scratch_file() });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(path) => this.open_absolute_file_now(path, None, window, cx),
                    Err(error) => this.notice = Some(format!("Couldn't create scratch file: {error}").into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn open_in_terminal(&mut self, directory: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(address) = self.active_terminal()
            && let Some(view) = self.view_for(&address)
        {
            self.focus_active_terminal(window, cx);
            view.update(cx, |view, cx| view.change_directory(&directory, window, cx));
            cx.notify();
            return;
        }
        self.spawn_terminal(Some(directory.to_string_lossy().into_owned()), window, cx);
    }

    fn dismiss_editor_bar(&mut self, cx: &mut Context<Self>) {
        if let Some(bar) = self.editor_bar.take()
            && bar.mode == EditorBarMode::Find
            && let Some(OpenFileView::Ready(file)) = &self.files.open_file
        {
            file.editor.update(cx, |state, cx| state.close_search(cx));
        }
    }

    fn close_editor_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_editor_bar(cx);
        if let Some(OpenFileView::Ready(file)) = &self.files.open_file {
            file.editor.update(cx, |state, cx| state.focus(window, cx));
        }
        cx.notify();
    }

    fn open_editor_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(OpenFileView::Ready(file)) = &self.files.open_file else {
            self.notice = Some("Open a file in the editor to search inside it.".into());
            cx.notify();
            return;
        };
        if let Some(bar) = &self.editor_bar
            && bar.mode == EditorBarMode::Find
        {
            bar.input.update(cx, |state, cx| state.focus(window, cx));
            cx.notify();
            return;
        }
        let previous = file.editor.read(cx).search_session().query.clone();
        let editor = file.editor.clone();
        self.dismiss_editor_bar(cx);
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("Find in file");
            state.set_editor_style(search_input_style());
            if !previous.is_empty() {
                state.set_value(previous.clone(), window, cx);
            }
            state
        });
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::Change => this.on_editor_find_changed(cx),
            InputEvent::PressEnter { shift, .. } => this.editor_find_step(if *shift { -1 } else { 1 }, window, cx),
            _ => {}
        })
        .detach();
        input.update(cx, |state, cx| state.focus(window, cx));
        self.editor_bar = Some(EditorBar { mode: EditorBarMode::Find, input, error: None });
        if !previous.is_empty() {
            editor.update(cx, |state, cx| state.set_search_query(previous, true, cx));
        }
        cx.notify();
    }

    fn on_editor_find_changed(&mut self, cx: &mut Context<Self>) {
        let query = self
            .editor_bar
            .as_ref()
            .filter(|bar| bar.mode == EditorBarMode::Find)
            .map(|bar| bar.input.read(cx).value().to_string())
            .unwrap_or_default();
        if let Some(OpenFileView::Ready(file)) = &self.files.open_file {
            file.editor.update(cx, |state, cx| {
                if query.is_empty() {
                    state.close_search(cx);
                } else {
                    state.set_search_query(query, true, cx);
                }
            });
        }
        cx.notify();
    }

    fn editor_find_step(&mut self, direction: i8, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(OpenFileView::Ready(file)) = &self.files.open_file {
            file.editor.update(cx, |state, cx| {
                let range = if direction >= 0 {
                    state.next_search_match(cx)
                } else {
                    state.previous_search_match(cx)
                };
                if let Some(range) = range {
                    state.set_selected_range(range, cx);
                }
            });
        }
        cx.notify();
    }

    fn open_editor_go_to_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.files.open_file, Some(OpenFileView::Ready(_))) {
            self.notice = Some("Open a file in the editor to go to a line.".into());
            cx.notify();
            return;
        }
        if let Some(bar) = &self.editor_bar
            && bar.mode == EditorBarMode::GoToLine
        {
            bar.input.update(cx, |state, cx| state.focus(window, cx));
            cx.notify();
            return;
        }
        self.dismiss_editor_bar(cx);
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("Go to line (1-based)");
            state.set_editor_style(search_input_style());
            state
        });
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::Change => {
                if let Some(bar) = this.editor_bar.as_mut() {
                    bar.error = None;
                }
                cx.notify();
            }
            InputEvent::PressEnter { .. } => this.submit_go_to_line(window, cx),
            _ => {}
        })
        .detach();
        input.update(cx, |state, cx| state.focus(window, cx));
        self.editor_bar = Some(EditorBar { mode: EditorBarMode::GoToLine, input, error: None });
        cx.notify();
    }

    fn submit_go_to_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self
            .editor_bar
            .as_ref()
            .filter(|bar| bar.mode == EditorBarMode::GoToLine)
            .map(|bar| bar.input.read(cx).value().trim().to_string())
            .unwrap_or_default();
        let Some(line) = value.parse::<usize>().ok().filter(|line| *line > 0) else {
            if let Some(bar) = self.editor_bar.as_mut() {
                bar.error = Some("Enter a positive line number".into());
            }
            cx.notify();
            return;
        };
        let total_lines = match &self.files.open_file {
            Some(OpenFileView::Ready(file)) => file.editor.read(cx).text().lines_len().max(1),
            _ => 1,
        };
        let line = line.min(total_lines);
        if let Some(OpenFileView::Ready(file)) = &self.files.open_file {
            file.editor.update(cx, |state, cx| {
                state.set_cursor_position(Position::new((line - 1) as u32, 0), window, cx);
            });
        }
        self.close_editor_bar(window, cx);
    }

    fn editor_bar_panel(&self, cx: &mut Context<Self>) -> Option<Div> {
        let bar = self.editor_bar.as_ref()?;
        let mode = bar.mode;
        let input = bar.input.clone();
        let error = bar.error.clone();
        let Some(OpenFileView::Ready(file)) = &self.files.open_file else { return None };
        let background = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .h(px(36.0))
            .px(px(8.0))
            .border_b_1()
            .border_color(color(observed::BORDER))
            .bg(color(observed::FILES_NAV_BG));
        let input_frame = |border: u32| {
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .h(px(26.0))
                .px(px(8.0))
                .rounded(px(4.0))
                .bg(color(observed::SEARCH_INPUT_BG))
                .border_1()
                .border_color(color(border))
                .child(Input::new(&input))
        };
        let close = div()
            .id("editor-bar-close")
            .debug_selector(|| "editor-bar-close".to_owned())
            .flex_none()
            .size(px(22.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.0))
            .cursor_pointer()
            .hover(|style| style.bg(color(observed::FILES_ROW_HOVER)))
            .text_size(px(14.0))
            .line_height(relative(1.0))
            .text_color(color(observed::FILES_NAV_ICON))
            .on_click(cx.listener(|this, _, window, cx| this.close_editor_bar(window, cx)))
            .child("×");
        match mode {
            EditorBarMode::Find => {
                let count = file.editor.read(cx).search_session().matcher.label();
                let nav = |id: &'static str, label: &'static str, direction: i8| {
                    div()
                        .id(id)
                        .debug_selector(move || id.to_owned())
                        .flex_none()
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .cursor_pointer()
                        .hover(|style| style.bg(color(observed::FILES_ROW_HOVER)))
                        .text_size(px(11.0))
                        .line_height(relative(1.2))
                        .text_color(color(observed::FILES_NAV_ICON))
                        .on_click(cx.listener(move |this, _, window, cx| this.editor_find_step(direction, window, cx)))
                        .child(label)
                };
                Some(
                    background
                        .child(input_frame(observed::SEARCH_INPUT_BORDER))
                        .child(
                            div()
                                .id("editor-find-count")
                                .debug_selector(|| "editor-find-count".to_owned())
                                .flex_none()
                                .min_w(px(30.0))
                                .text_size(px(11.0))
                                .text_color(color(observed::SEARCH_MUTED))
                                .child(count),
                        )
                        .child(nav("editor-find-prev", "Prev", -1))
                        .child(nav("editor-find-next", "Next", 1))
                        .child(close),
                )
            }
            EditorBarMode::GoToLine => {
                let border = if error.is_some() { observed::FILES_ERROR } else { observed::BORDER };
                Some(
                    background
                        .child(div().flex_none().text_size(px(11.0)).text_color(color(observed::SEARCH_MUTED)).child("Line"))
                        .child(input_frame(border))
                        .when(error.is_some(), |row| {
                            row.child(div().flex_none().truncate().max_w(px(130.0)).text_size(px(11.0)).text_color(color(observed::FILES_ERROR)).child(error.clone().unwrap_or_default()))
                        })
                        .child(
                            div()
                                .id("editor-goto-submit")
                                .debug_selector(|| "editor-goto-submit".to_owned())
                                .flex_none()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(4.0))
                                .cursor_pointer()
                                .hover(|style| style.bg(color(observed::FILES_ROW_HOVER)))
                                .text_size(px(11.0))
                                .line_height(relative(1.2))
                                .text_color(color(observed::FILES_NAV_ICON))
                                .on_click(cx.listener(|this, _, window, cx| this.submit_go_to_line(window, cx)))
                                .child("Go"),
                        )
                        .child(close),
                )
            }
        }
    }

    fn show_files_button(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("show-files")
            .debug_selector(|| "show-files".to_owned())
            .absolute()
            .top(px(4.0))
            // The Files panel is pinned to the right edge, so its reopen
            // button stays at the far right, after the pane/editor close control.
            .right(px(12.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .h(px(30.0))
            .px(px(10.0))
            .rounded(px(4.0))
            .bg(color(0x292B30))
            .hover(|style| style.bg(color(observed::SIDEBAR_CARD)))
            .cursor_pointer()
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(color(0xE1E3E7))
            .on_click(cx.listener(|this, _, window, cx| this.toggle_files(window, cx)))
            .child(icons::icon(icons::DOC, 12.0, 14.0, color(0xE1E3E7)))
            .child("Files")
            .into_any_element()
    }

    fn files_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        if !self.workspace.files_visible {
            return None;
        }
        if self.files.mode == InspectorMode::Search {
            self.ensure_search_inputs(window, cx);
        }
        let viewport = window.viewport_size().width.as_f32();
        let width = self.inspector_width(viewport);
        let content: AnyElement = match self.files.mode {
            InspectorMode::Search => self.search_panel(window, cx).into_any_element(),
            InspectorMode::Changes => self.changes_panel(window, cx).into_any_element(),
            InspectorMode::Files => self.files_tree_panel(cx).into_any_element(),
        };
        let handle = self.resize_handle(SidebarEdge::Right, cx);
        Some(
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_none()
                .w(px(width))
                .h_full()
                .bg(color(observed::FILES_PANEL_BG))
                .border_l_1()
                .border_color(color(observed::BORDER))
                .child(div().flex().flex_col().flex_1().min_h_0().child(content))
                .child(self.inspector_nav(cx))
                .child(handle),
        )
    }

    fn changes_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        self.ensure_changes_message_input(window, cx);
        let total = self.changes.status.as_ref().map(|repo| repo.entries.len()).unwrap_or(0);
        let tab = self.changes.tab;
        let mut tabs = div()
            .flex()
            .flex_none()
            .items_stretch()
            .h(px(FILES_HEADER_HEIGHT))
            .border_b_1()
            .border_color(color(observed::BORDER))
            .bg(color(observed::FILES_PANEL_BG));
        for (kind, label, id) in [
            (ChangesTab::Changes, format!("Changes ({total})"), "changes-tab-changes"),
            (ChangesTab::History, "History".to_owned(), "changes-tab-history"),
        ] {
            let selected = tab == kind;
            tabs = tabs.child(
                div()
                    .id(id)
                    .debug_selector(move || id.to_owned())
                    .flex()
                    .flex_1()
                    .h_full()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .when(selected, |item| {
                        item.bg(color(observed::FILES_NAV_ACTIVE)).border_b_2().border_color(color(observed::TAB_ACTIVE_INDICATOR))
                    })
                    .when(!selected, |item| {
                        item.hover(|style| style.bg(color(observed::FILES_ROW_HOVER)))
                    })
                    .text_size(px(12.0))
                    .font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                    .text_color(color(if selected { observed::FILES_TITLE } else { observed::FILES_NAV_ICON }))
                    .on_click(cx.listener(move |this, _, window, cx| this.show_changes_tab(kind, window, cx)))
                    .child(label),
            );
        }
        let body = match tab {
            ChangesTab::Changes => self.changes_tab_body(window, cx),
            ChangesTab::History => self.history_tab_body(window, cx),
        };
        div().flex().flex_col().flex_1().min_h_0().child(tabs).child(body)
    }

    fn changes_tab_body(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Div {
        if let Some(input) = self.changes.message_input.clone() {
            self.changes.message = input.read(cx).value().to_string();
        }
        if self.changes.root.is_none() {
            return inspector_message("No project folder in this space.", Some("Add a folder with + to see its changes."), observed::TEXT_MUTED);
        }
        if !self.changes.status_loaded {
            return inspector_message("Loading changes.", None, observed::FILES_TREE_MUTED);
        }
        let Some(repo) = self.changes.status.clone() else {
            return inspector_message("Not a git repository.", Some("Changes and commits need a git checkout."), observed::TEXT_MUTED);
        };
        let staged: Vec<_> = repo.staged().cloned().collect();
        let unstaged: Vec<_> = repo.unstaged().cloned().collect();
        let busy = self.changes.busy();
        let op = self.changes.op;
        let mut body = div().flex().flex_col().flex_1().min_h_0();
        if let Some(op) = op {
            body = body.child(
                div()
                    .id("changes-busy")
                    .debug_selector(|| "changes-busy".to_owned())
                    .flex_none()
                    .px(px(10.0))
                    .py(px(4.0))
                    .text_size(px(10.5))
                    .text_color(color(observed::STATUS_WORKING))
                    .child(op.busy_label()),
            );
        }
        body = body.child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .h(px(30.0))
                .px(px(10.0))
                .text_size(px(11.0))
                .child(div().text_color(color(observed::FILES_TITLE)).child("Uncommitted"))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(div().text_color(color(observed::CHANGES_ADDED)).child(format!("+{}", repo.total_added())))
                        .child(div().text_color(color(observed::CHANGES_DELETED)).child(format!("-{}", repo.total_deleted()))),
                ),
        );
        let has_unstaged = !unstaged.is_empty();
        let can_stage_all = !busy && (has_unstaged || !staged.is_empty());
        let stage_label = if has_unstaged { "Stage all" } else { "Unstage all" };
        body = body.child(
            div().flex().flex_none().items_center().h(px(30.0)).px(px(10.0)).child(
                div()
                    .id("changes-stage-all")
                    .debug_selector(|| "changes-stage-all".to_owned())
                    .flex()
                    .items_center()
                    .h(px(24.0))
                    .px(px(8.0))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(color(observed::BORDER))
                    .bg(color(observed::CHANGES_SECTION_BG))
                    .text_size(px(11.0))
                    .text_color(color(if can_stage_all { observed::FILES_TITLE } else { observed::TEXT_MUTED }))
                    .when(can_stage_all, |button| {
                        button
                            .cursor_pointer()
                            .hover(|style| style.bg(color(observed::SURFACE_SELECTED)))
                            .on_click(cx.listener(|this, _, window, cx| this.start_stage_all(window, cx)))
                    })
                    .child(stage_label),
            ),
        );

        let mut list = div().id("changes-lists").flex().flex_col().flex_1().min_h_0().overflow_y_scroll();
        if staged.is_empty() && unstaged.is_empty() {
            list = list.child(inspector_message("No uncommitted changes.", Some("The working tree is clean."), observed::FILES_TREE_MUTED));
        } else {
            for (label, is_staged, entries) in [("STAGED", true, staged), ("UNSTAGED", false, unstaged)] {
                let count = entries.len();
                list = list.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(6.0))
                        .h(px(24.0))
                        .px(px(10.0))
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color(observed::FILES_TREE_MUTED))
                        .child(label)
                        .child(div().text_color(color(observed::SEARCH_LINE_NUMBER)).child(count.to_string())),
                );
                for entry in entries {
                    let rel = entry.rel.clone();
                    let name = entry.name().to_owned();
                    let selected = self.changes.selected == Some(ChangeSelection { rel: rel.clone(), staged: is_staged });
                    let (added, deleted) = if is_staged {
                        (entry.staged_added, entry.staged_deleted)
                    } else {
                        (entry.unstaged_added, entry.unstaged_deleted)
                    };
                    let side = if is_staged { "staged" } else { "unstaged" };
                    let row_id = format!("change-row-{side}-{rel}");
                    let row_selector = row_id.clone();
                    let toggle_id = format!("change-toggle-{side}-{rel}");
                    let toggle_selector = toggle_id.clone();
                    let rel_for_select = rel.clone();
                    let rel_for_toggle = rel.clone();
                    let toggle = div()
                        .id(SharedString::from(toggle_id))
                        .debug_selector(move || toggle_selector.clone())
                        .flex_none()
                        .size(px(13.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(2.0))
                        .border_1()
                        .border_color(color(if is_staged { observed::FILES_NAV_ICON_ACTIVE } else { observed::FILES_TREE_MUTED }))
                        .when(is_staged, |check| check.bg(color(observed::FILES_NAV_ACTIVE)))
                        .when(!busy, |check| check.cursor_pointer())
                        .when(!busy, |check| {
                            check.on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.start_stage_toggle(rel_for_toggle.clone(), is_staged, window, cx);
                            }))
                        })
                        .when(is_staged, |check| {
                            check.child(
                                div()
                                    .text_size(px(9.0))
                                    .line_height(relative(1.0))
                                    .text_color(color(observed::FILES_TITLE))
                                    .child("✓"),
                            )
                        });
                    list = list.child(
                        div()
                            .id(SharedString::from(row_id))
                            .debug_selector(move || row_selector.clone())
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(6.0))
                            .h(px(26.0))
                            .pl(px(10.0))
                            .pr(px(8.0))
                            .cursor_pointer()
                            .when(selected, |row| row.bg(color(observed::CHANGES_ROW_SELECTED)))
                            .when(!selected, |row| row.hover(|style| style.bg(color(observed::FILES_ROW_HOVER))))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_change(rel_for_select.clone(), is_staged, window, cx);
                            }))
                            .child(file_icon(&name))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.0))
                                    .text_color(color(if selected { observed::FILES_TITLE } else { observed::FILES_TREE_TEXT }))
                                    .child(name),
                            )
                            .child(change_stats(added, deleted))
                            .child(toggle),
                    );
                }
            }
        }
        body = body.child(list);

        let branch = repo.branch.clone().unwrap_or_else(|| "detached HEAD".to_owned());
        let publish_label = if repo.upstream.is_none() { "Publish" } else { "Push" };
        let can_push = !busy && (repo.upstream.is_some() || repo.branch.is_some());
        let mut divergence = String::new();
        if repo.ahead > 0 {
            divergence.push_str(&format!("↑{} ", repo.ahead));
        }
        if repo.behind > 0 {
            divergence.push_str(&format!("↓{}", repo.behind));
        }
        let mut branch_bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .h(px(32.0))
            .px(px(10.0))
            .border_t_1()
            .border_b_1()
            .border_color(color(observed::BORDER))
            .bg(color(observed::CHANGES_SECTION_BG))
            .text_size(px(11.0))
            .child(icons::icon(icons::BRANCH, 11.0, 13.0, color(observed::FILES_NAV_ICON)))
            .child(div().flex_1().min_w_0().truncate().text_color(color(observed::FILES_TREE_TEXT)).child(branch));
        if !divergence.is_empty() {
            branch_bar = branch_bar.child(div().flex_none().text_color(color(observed::FILES_TREE_MUTED)).child(divergence));
        }
        branch_bar = branch_bar.child(
            div()
                .id("changes-publish")
                .debug_selector(|| "changes-publish".to_owned())
                .flex()
                .flex_none()
                .items_center()
                .h(px(22.0))
                .px(px(8.0))
                .rounded(px(4.0))
                .border_1()
                .border_color(color(observed::BORDER))
                .text_size(px(10.5))
                .text_color(color(if can_push { observed::FILES_TITLE } else { observed::TEXT_MUTED }))
                .when(can_push, |button| {
                    button
                        .cursor_pointer()
                        .hover(|style| style.bg(color(observed::SURFACE_SELECTED)))
                        .on_click(cx.listener(|this, _, window, cx| this.start_change_op(ChangeOp::Push, None, window, cx)))
                })
                .child(publish_label),
        );
        body = body.child(branch_bar);

        let message = self.changes_message(cx);
        let staged_count = repo.staged_count();
        let can_commit = !busy && staged_count > 0 && !message.trim().is_empty();
        let mut commit_section = div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(px(6.0))
            .px(px(8.0))
            .py(px(8.0))
            .bg(color(observed::CHANGES_CARD_BG));
        if let Some(error) = &self.changes.error {
            commit_section = commit_section.child(
                div()
                    .id("changes-error")
                    .debug_selector(|| "changes-error".to_owned())
                    .text_size(px(10.5))
                    .line_height(relative(1.35))
                    .text_color(color(observed::FILES_ERROR))
                    .child(error.clone()),
            );
        }
        if let Some(success) = &self.changes.success {
            commit_section = commit_section.child(
                div()
                    .id("changes-success")
                    .debug_selector(|| "changes-success".to_owned())
                    .text_size(px(10.5))
                    .line_height(relative(1.35))
                    .text_color(color(observed::CHANGES_ADDED))
                    .child(success.clone()),
            );
        }
        if matches!(self.changes.ai, AiState::Working) {
            commit_section = commit_section.child(
                div()
                    .id("changes-ai-status")
                    .debug_selector(|| "changes-ai-status".to_owned())
                    .text_size(px(10.5))
                    .text_color(color(observed::CHANGES_AI_ACCENT))
                    .child(format!("Generating commit message with {}…", self.changes.provider.label())),
            );
        } else if matches!(self.changes.ai, AiState::Ready) {
            commit_section = commit_section.child(
                div()
                    .text_size(px(10.5))
                    .text_color(color(observed::FILES_TREE_MUTED))
                    .child("Draft ready — review it before committing."),
            );
        }
        if let Some(input) = &self.changes.message_input {
            commit_section = commit_section.child(
                div()
                    .id("changes-message")
                    .debug_selector(|| "changes-message".to_owned())
                    .flex()
                    .w_full()
                    .min_h(px(64.0))
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(color(observed::BORDER))
                    .bg(color(observed::SEARCH_INPUT_BG))
                    .child(div().w_full().child(Textarea::new(input))),
            );
        }
        if self.changes.provider_menu_open {
            let mut menu = div()
                .id("changes-provider-menu")
                .debug_selector(|| "changes-provider-menu".to_owned())
                .flex()
                .flex_col()
                .rounded(px(4.0))
                .border_1()
                .border_color(color(observed::BORDER))
                .bg(color(observed::SURFACE_STATUS))
                .p(px(3.0));
            for provider in CommitAiProvider::ALL {
                let provider = *provider;
                let selected = self.changes.provider == provider;
                let id = format!("changes-provider-{}", provider.id());
                let selector = id.clone();
                menu = menu.child(
                    div()
                        .id(SharedString::from(id))
                        .debug_selector(move || selector.clone())
                        .flex()
                        .items_center()
                        .justify_between()
                        .h(px(24.0))
                        .px(px(6.0))
                        .rounded(px(3.0))
                        .cursor_pointer()
                        .when(selected, |row| row.bg(color(observed::SURFACE_SELECTED)))
                        .hover(|style| style.bg(color(observed::SURFACE_SELECTED)))
                        .text_size(px(11.0))
                        .text_color(color(observed::FILES_TITLE))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.changes.provider = provider;
                            this.changes.provider_menu_open = false;
                            cx.notify();
                        }))
                        .child(provider.label())
                        .child(div().text_color(color(observed::FILES_TREE_MUTED)).child(provider.model())),
                );
            }
            commit_section = commit_section.child(menu);
        }
        if self.changes.commit_menu_open {
            let mut menu = div()
                .id("changes-commit-menu-list")
                .debug_selector(|| "changes-commit-menu-list".to_owned())
                .flex()
                .flex_col()
                .rounded(px(4.0))
                .border_1()
                .border_color(color(observed::BORDER))
                .bg(color(observed::SURFACE_STATUS))
                .p(px(3.0));
            for (op, label, id) in [
                (ChangeOp::Commit, "Commit staged", "changes-commit-menu-commit"),
                (ChangeOp::CommitPush, "Commit & push", "changes-commit-menu-commit-push"),
                (ChangeOp::Push, "Push", "changes-commit-menu-push"),
            ] {
                let enabled = !busy && (op == ChangeOp::Push || can_commit);
                menu = menu.child(
                    div()
                        .id(id)
                        .debug_selector(move || id.to_owned())
                        .flex()
                        .items_center()
                        .h(px(24.0))
                        .px(px(6.0))
                        .rounded(px(3.0))
                        .text_size(px(11.0))
                        .text_color(color(if enabled { observed::FILES_TITLE } else { observed::TEXT_MUTED }))
                        .when(enabled, |row| {
                            row.cursor_pointer()
                                .hover(|style| style.bg(color(observed::SURFACE_SELECTED)))
                                .on_click(cx.listener(move |this, _, window, cx| this.start_change_op(op, None, window, cx)))
                        })
                        .child(label),
                );
            }
            commit_section = commit_section.child(menu);
        }
        let provider = self.changes.provider;
        let provider_enabled = !matches!(self.changes.ai, AiState::Working) && self.changes.op.is_none();
        let provider_button = div()
            .id("changes-provider")
            .debug_selector(|| "changes-provider".to_owned())
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .justify_between()
            .gap(px(4.0))
            .h(px(26.0))
            .px(px(6.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(color(observed::BORDER))
            .bg(color(observed::CHANGES_SECTION_BG))
            .text_size(px(10.5))
            .text_color(color(if provider_enabled { observed::FILES_TREE_TEXT } else { observed::TEXT_MUTED }))
            .when(provider_enabled, |button| {
                button.cursor_pointer().hover(|style| style.bg(color(observed::SURFACE_SELECTED))).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.changes.provider_menu_open = !this.changes.provider_menu_open;
                        this.changes.commit_menu_open = false;
                        cx.notify();
                    }),
                )
            })
            .child(div().min_w_0().truncate().child(format!("{} {}", provider.label(), provider.model())))
            .child(div().flex_none().child("▾"));
        let generate = if matches!(self.changes.ai, AiState::Working) {
            div()
                .id("changes-ai-cancel")
                .debug_selector(|| "changes-ai-cancel".to_owned())
                .flex()
                .flex_none()
                .items_center()
                .h(px(26.0))
                .px(px(7.0))
                .rounded(px(4.0))
                .border_1()
                .border_color(color(observed::BORDER))
                .cursor_pointer()
                .hover(|style| style.bg(color(observed::SURFACE_SELECTED)))
                .text_size(px(10.5))
                .text_color(color(observed::FILES_TITLE))
                .on_click(cx.listener(|this, _, _, cx| this.cancel_ai_message(cx)))
                .child("Cancel")
        } else {
            let enabled = !self.changes.op.is_some();
            div()
                .id("changes-ai-generate")
                .debug_selector(|| "changes-ai-generate".to_owned())
                .flex()
                .flex_none()
                .items_center()
                .h(px(26.0))
                .px(px(7.0))
                .rounded(px(4.0))
                .border_1()
                .border_color(color(observed::BORDER))
                .bg(color(observed::CHANGES_SECTION_BG))
                .text_size(px(10.5))
                .text_color(color(if enabled { observed::CHANGES_AI_ACCENT } else { observed::TEXT_MUTED }))
                .when(enabled, |button| {
                    button
                        .cursor_pointer()
                        .hover(|style| style.bg(color(observed::SURFACE_SELECTED)))
                        .on_click(cx.listener(|this, _, window, cx| this.request_ai_message(window, cx)))
                })
                .child("Generate")
        };
        let commit_label = if op == Some(ChangeOp::Commit) { "Committing." } else { "Commit staged" };
        let commit_button = div()
            .id("changes-commit")
            .debug_selector(|| "changes-commit".to_owned())
            .flex()
            .flex_none()
            .items_center()
            .h(px(26.0))
            .px(px(8.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(color(observed::BORDER))
            .bg(color(observed::CHANGES_SECTION_BG))
            .text_size(px(10.5))
            .text_color(color(if can_commit { observed::FILES_TITLE } else { observed::TEXT_MUTED }))
            .when(can_commit, |button| {
                button
                    .cursor_pointer()
                    .hover(|style| style.bg(color(observed::SURFACE_SELECTED)))
                    .on_click(cx.listener(|this, _, window, cx| this.start_change_op(ChangeOp::Commit, None, window, cx)))
            })
            .child(commit_label);
        let menu_enabled = !busy;
        let menu_button = div()
            .id("changes-commit-menu")
            .debug_selector(|| "changes-commit-menu".to_owned())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(22.0))
            .h(px(26.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(color(observed::BORDER))
            .bg(color(observed::CHANGES_SECTION_BG))
            .text_size(px(10.5))
            .text_color(color(if menu_enabled { observed::FILES_TREE_TEXT } else { observed::TEXT_MUTED }))
            .when(menu_enabled, |button| {
                button.cursor_pointer().hover(|style| style.bg(color(observed::SURFACE_SELECTED))).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.changes.commit_menu_open = !this.changes.commit_menu_open;
                        this.changes.provider_menu_open = false;
                        cx.notify();
                    }),
                )
            })
            .child("▾");
        commit_section = commit_section.child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(generate)
                .child(provider_button)
                .child(commit_button)
                .child(menu_button),
        );
        commit_section = commit_section.child(
            div()
                .text_size(px(10.0))
                .text_color(color(observed::FILES_TREE_MUTED))
                .child(format!(
                    "{staged_count} staged {} · review before committing",
                    if staged_count == 1 { "file" } else { "files" }
                )),
        );
        body = body.child(commit_section);
        body
    }

    fn history_tab_body(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Div {
        match &self.changes.history {
            HistoryState::Idle | HistoryState::Loading => inspector_message("Loading history.", None, observed::FILES_TREE_MUTED),
            HistoryState::Error(error) => {
                let message = error.clone();
                let mut panel = div().flex().flex_col().flex_1().min_h_0();
                panel = panel.child(inspector_message(message, None, observed::FILES_ERROR));
                panel.child(
                    div().flex().flex_none().justify_center().pb(px(12.0)).child(button(
                        "changes-history-retry",
                        "Retry",
                        true,
                        cx.listener(|this, _, window, cx| this.load_changes_history(window, cx)),
                    )),
                )
            }
            HistoryState::Ready(entries) if entries.is_empty() => {
                inspector_message("No commits yet.", Some("Commit staged files to start the history."), observed::FILES_TREE_MUTED)
            }
            HistoryState::Ready(entries) => {
                let now = now_ms();
                let mut list = div().id("changes-history-list").flex().flex_col().flex_1().min_h_0().overflow_y_scroll();
                for (index, entry) in entries.clone().into_iter().enumerate() {
                    let age = relative_activity(Some(entry.time_ms), now).unwrap_or_default();
                    let id = format!("history-row-{index}");
                    let selector = id.clone();
                    list = list.child(
                        div()
                            .id(SharedString::from(id))
                            .debug_selector(move || selector.clone())
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .px(px(10.0))
                            .py(px(6.0))
                            .border_b_1()
                            .border_color(color(observed::BORDER))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(div().flex_none().text_size(px(10.5)).text_color(color(observed::FILES_TREE_MUTED)).child(entry.hash))
                                    .child(div().flex_1().min_w_0().truncate().text_size(px(11.5)).text_color(color(observed::FILES_TITLE)).child(entry.subject)),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(color(observed::FILES_TREE_MUTED))
                                    .child(format!("{} · {}", entry.author, age)),
                            ),
                    );
                }
                div().flex().flex_col().flex_1().min_h_0().child(list)
            }
        }
    }

    fn changes_diff_view(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let repo = self.changes.status.clone();
        let total = repo.as_ref().map(|repo| repo.entries.len()).unwrap_or(0);
        let added = repo.as_ref().map(RepoChanges::total_added).unwrap_or(0);
        let deleted = repo.as_ref().map(RepoChanges::total_deleted).unwrap_or(0);
        let busy = self.changes.busy();
        let file_word = if total == 1 { "file" } else { "files" };
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .h(px(34.0))
            .px(px(12.0))
            .border_b_1()
            .border_color(color(observed::BORDER))
            .bg(color(observed::TAB_BAR_BG))
            .text_size(px(11.5))
            .child(icons::icon(icons::BRANCH, 12.0, 14.0, color(observed::FILES_NAV_ICON)))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(observed::FILES_TITLE))
                    .child(format!("Uncommitted changes · {total} {file_word}")),
            )
            .child(div().flex_1())
            .child(div().text_color(color(observed::CHANGES_ADDED)).child(format!("+{added}")))
            .child(div().text_color(color(observed::CHANGES_DELETED)).child(format!("-{deleted}")))
            .child(div().px(px(4.0)).text_color(color(observed::FILES_TREE_MUTED)).child("Split"))
            .child(
                div()
                    .id("changes-diff-stage-all")
                    .debug_selector(|| "changes-diff-stage-all".to_owned())
                    .flex()
                    .items_center()
                    .h(px(22.0))
                    .px(px(8.0))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(color(observed::BORDER))
                    .text_size(px(10.5))
                    .text_color(color(if busy || total == 0 { observed::TEXT_MUTED } else { observed::FILES_TITLE }))
                    .when(!busy && total > 0, |button| {
                        button
                            .cursor_pointer()
                            .hover(|style| style.bg(color(observed::SURFACE_SELECTED)))
                            .on_click(cx.listener(|this, _, window, cx| this.start_stage_all(window, cx)))
                    })
                    .child("Stage all"),
            );
        let Some(selection) = self.changes.selected.clone() else {
            let body = div().flex().flex_1().min_h_0().child(inspector_message(
                "Select a changed file to see its diff.",
                Some("Pick a staged or unstaged file in the Changes panel."),
                observed::FILES_TREE_MUTED,
            ));
            return div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .h_full()
                .bg(color(observed::SURFACE_TERMINAL))
                .child(header)
                .child(body)
                .into_any_element();
        };
        let entry = repo.as_ref().and_then(|repo| repo.entry(&selection.rel, selection.staged)).cloned();
        let (added, deleted) = entry
            .as_ref()
            .map(|entry| {
                if selection.staged {
                    (entry.staged_added, entry.staged_deleted)
                } else {
                    (entry.unstaged_added, entry.unstaged_deleted)
                }
            })
            .unwrap_or((0, 0));
        let (dir, name) = match selection.rel.rsplit_once('/') {
            Some((dir, name)) => (dir.to_owned(), name.to_owned()),
            None => (String::new(), selection.rel.clone()),
        };
        let rel_toggle = selection.rel.clone();
        let rel_open = selection.rel.clone();
        let staged = selection.staged;
        let toggle_label = if staged { "Unstage file" } else { "Stage file" };
        let file_header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .h(px(32.0))
            .px(px(12.0))
            .border_b_1()
            .border_color(color(observed::BORDER))
            .bg(color(observed::CHANGES_FILE_HEADER_BG))
            .text_size(px(11.5))
            .child(file_icon(&name))
            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(color(observed::FILES_TITLE)).child(name))
            .child(div().min_w_0().truncate().text_size(px(10.5)).text_color(color(observed::FILES_TREE_MUTED)).child(dir))
            .child(div().flex_1())
            .child(change_stats(added, deleted))
            .child(
                div()
                    .id("changes-diff-toggle-stage")
                    .debug_selector(|| "changes-diff-toggle-stage".to_owned())
                    .flex()
                    .items_center()
                    .h(px(22.0))
                    .px(px(7.0))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(color(observed::BORDER))
                    .text_size(px(10.5))
                    .text_color(color(if busy { observed::TEXT_MUTED } else { observed::FILES_TITLE }))
                    .when(!busy, |button| {
                        button
                            .cursor_pointer()
                            .hover(|style| style.bg(color(observed::SURFACE_SELECTED)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.start_stage_toggle(rel_toggle.clone(), staged, window, cx);
                            }))
                    })
                    .child(toggle_label),
            )
            .child(
                div()
                    .id("changes-diff-open-file")
                    .debug_selector(|| "changes-diff-open-file".to_owned())
                    .flex()
                    .items_center()
                    .h(px(22.0))
                    .px(px(7.0))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(color(observed::BORDER))
                    .cursor_pointer()
                    .hover(|style| style.bg(color(observed::SURFACE_SELECTED)))
                    .text_size(px(10.5))
                    .text_color(color(observed::FILES_TITLE))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.request_open_file(rel_open.clone(), None, window, cx);
                    }))
                    .child("Open file"),
            );
        let body = match &self.changes.diff {
            DiffState::Empty => div().flex().flex_1().min_h_0().child(inspector_message(
                "Select a changed file to see its diff.",
                None,
                observed::FILES_TREE_MUTED,
            )),
            DiffState::Loading => {
                let mut panel = div().flex().flex_col().flex_1().min_h_0();
                panel = panel.child(inspector_message("Loading diff.", None, observed::FILES_TREE_MUTED));
                panel = panel.child(
                    div().flex().flex_none().justify_center().pb(px(12.0)).child(button(
                        "changes-diff-cancel",
                        "Cancel",
                        true,
                        cx.listener(|this, _, _, cx| this.cancel_change_diff(cx)),
                    )),
                );
                panel
            }
            DiffState::Cancelled => {
                let mut panel = div().flex().flex_col().flex_1().min_h_0();
                panel = panel.child(inspector_message("Diff cancelled.", None, observed::FILES_TREE_MUTED));
                panel = panel.child(
                    div().flex().flex_none().justify_center().pb(px(12.0)).child(button(
                        "changes-diff-retry",
                        "Retry",
                        true,
                        cx.listener(|this, _, window, cx| this.load_change_diff(window, cx)),
                    )),
                );
                panel
            }
            DiffState::Error(message) => {
                let message = message.clone();
                let mut panel = div().flex().flex_col().flex_1().min_h_0();
                panel = panel.child(inspector_message(message, None, observed::FILES_ERROR));
                panel = panel.child(
                    div().flex().flex_none().justify_center().pb(px(12.0)).child(button(
                        "changes-diff-retry",
                        "Retry",
                        true,
                        cx.listener(|this, _, window, cx| this.load_change_diff(window, cx)),
                    )),
                );
                panel
            }
            DiffState::Ready(file) => {
                if file.is_empty() {
                    div().flex().flex_1().min_h_0().child(inspector_message("No changes in this view.", None, observed::FILES_TREE_MUTED))
                } else {
                    let rows = file.split_rows();
                    let mut list = div()
                        .id("changes-diff")
                        .debug_selector(|| "changes-diff".to_owned())
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .bg(color(0x111316));
                    let mut shown = 0usize;
                    for row in rows {
                        if shown >= 4000 {
                            list = list.child(
                                div()
                                    .flex_none()
                                    .px(px(12.0))
                                    .py(px(6.0))
                                    .text_size(px(10.5))
                                    .text_color(color(observed::FILES_TREE_MUTED))
                                    .child("Diff truncated after 4000 rows."),
                            );
                            break;
                        }
                        shown += 1;
                        match row {
                            DiffRow::Hunk(header) => {
                                list = list.child(
                                    div()
                                        .flex_none()
                                        .h(px(22.0))
                                        .flex()
                                        .items_center()
                                        .px(px(12.0))
                                        .bg(color(observed::CHANGES_HUNK_BG))
                                        .text_size(px(11.0))
                                        .text_color(color(observed::FILES_TREE_MUTED))
                                        .child(header),
                                );
                            }
                            DiffRow::Note(note) => {
                                list = list.child(
                                    div()
                                        .flex_none()
                                        .px(px(12.0))
                                        .py(px(8.0))
                                        .text_size(px(11.0))
                                        .text_color(color(observed::FILES_TREE_MUTED))
                                        .child(note),
                                );
                            }
                            DiffRow::Line { old, new } => {
                                list = list.child(
                                    div()
                                        .flex()
                                        .flex_none()
                                        .items_stretch()
                                        .min_w_0()
                                        .child(diff_cell(old, false))
                                        .child(diff_cell(new, true)),
                                );
                            }
                        }
                    }
                    div().flex().flex_col().flex_1().min_h_0().child(list)
                }
            }
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .bg(color(observed::SURFACE_TERMINAL))
            .child(header)
            .child(file_header)
            .child(body)
            .into_any_element()
    }

    fn files_tree_panel(&mut self, cx: &mut Context<Self>) -> Div {
        let title = self.files_project_name();
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .h(px(FILES_HEADER_HEIGHT))
            .pl(px(12.0))
            .pr(px(4.0))
            .child(icons::icon(icons::FOLDER, 15.0, 15.0, color(observed::FILES_TREE_FOLDER)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(observed::FILES_TITLE))
                    .child(title),
            )
            .child(
                div()
                    .id("files-close")
                    .debug_selector(|| "files-close".to_owned())
                    .flex_none()
                    .size(px(22.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(color(observed::FILES_ROW_HOVER)))
                    .text_size(px(15.0))
                    .line_height(relative(1.0))
                    .text_color(color(observed::FILES_NAV_ICON))
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_files(window, cx)))
                    .child("×"),
            );
        let mut panel = div().flex().flex_col().flex_1().min_h_0().child(header);
        if self.files.root.is_none() {
            panel = panel.child(inspector_message("No project folder in this space.", Some("Add a folder with + to browse its files."), observed::TEXT_MUTED));
            return panel;
        }
        let root_node = self.files.nodes.get("");
        let first_load = root_node.is_some_and(|node| node.loading && node.entries.is_empty());
        let root_error = root_node
            .and_then(|node| node.error.clone())
            .filter(|_| root_node.is_some_and(|node| node.entries.is_empty()));
        if first_load {
            panel = panel.child(inspector_message("Loading files…", None, observed::FILES_TREE_MUTED));
        } else if let Some(error) = root_error {
            panel = panel.child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(8.0))
                            .px(px(20.0))
                            .child(div().text_color(color(observed::FILES_ERROR)).child(error))
                            .child(button(
                                "files-retry",
                                "Retry",
                                true,
                                cx.listener(|this, _, window, cx| this.refresh_files_tree(window, cx)),
                            )),
                    ),
            );
        } else if self.files.rows.is_empty() && root_node.is_some_and(|node| node.loaded) {
            panel = panel.child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            let name = this.files_project_name();
                            this.open_files_menu(event.position.x, event.position.y, String::new(), name, true, cx);
                        }),
                    )
                    .child(inspector_message("No files in this folder.", None, observed::FILES_TREE_MUTED)),
            );
        } else {
            let tree_list = self.files.tree_list.clone();
            let scrollbar_list = tree_list.clone();
            panel = panel.child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            let name = this.files_project_name();
                            this.open_files_menu(event.position.x, event.position.y, String::new(), name, true, cx);
                        }),
                    )
                    .child(list(tree_list, cx.processor(|this, index, _, cx| this.tree_row_element(index, cx))).flex_1().min_h_0())
                    .child(
                        Scrollbar::vertical(&scrollbar_list)
                            .mode(ScrollbarMode::Hover)
                            .styles(|styles| {
                                styles
                                    .track(|track| track.width(px(10.0)))
                                    .track_hover(|track| track.width(px(10.0)).bg(color(observed::FILES_ROW_HOVER)))
                                    .thumb(|thumb| thumb.bg(color(observed::FILES_TREE_MUTED)).width(px(6.0)).inset(px(2.0)).radius(px(3.0)))
                                    .thumb_hover(|thumb| thumb.bg(color(observed::FILES_TREE_TEXT)).width(px(7.0)).inset(px(1.5)).radius(px(3.5)))
                                    .thumb_active(|thumb| thumb.bg(color(observed::FILES_TITLE)).width(px(7.0)).inset(px(1.5)).radius(px(3.5)))
                            }),
                    ),
            );
        }
        panel
    }

    fn tree_row_element(&mut self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.files.rows.get(index).cloned() else { return div().into_any_element() };
        let TreeRow { depth, name, rel, kind, status, ignored } = row;
        let indent = 12.0 + depth as f32 * 12.0;
        if let TreeRowKind::Message { text, retry, error } = kind {
            let mut message = div()
                .id(SharedString::from(format!("tree-message-{index}")))
                .w_full()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.0))
                .h(px(FILES_ROW_HEIGHT))
                .pl(px(indent + 14.0 + 2.0 + 14.0 + 6.0))
                .pr(px(8.0))
                .text_size(px(12.0))
                .text_color(color(if error { observed::FILES_ERROR } else { observed::FILES_TREE_MUTED }))
                .child(div().flex_1().min_w_0().truncate().child(text));
            if retry.is_some() {
                message = message.child(
                    div()
                        .id(SharedString::from(format!("tree-retry-{index}")))
                        .flex_none()
                        .px(px(5.0))
                        .py(px(1.0))
                        .rounded(px(4.0))
                        .cursor_pointer()
                        .hover(|style| style.bg(color(observed::FILES_ROW_HOVER)))
                        .text_color(color(observed::FILES_NAV_ICON))
                        .on_click(cx.listener(|this, _, window, cx| this.refresh_files_tree(window, cx)))
                        .child("Retry"),
                );
            }
            return message.into_any_element();
        }
        let is_dir = matches!(kind, TreeRowKind::Dir { .. });
        let expanded = matches!(kind, TreeRowKind::Dir { expanded: true, .. });
        let linked = matches!(kind, TreeRowKind::Dir { linked: true, .. });
        let dim = if ignored { 0.55 } else { 1.0 };
        let chevron_color = if ignored { observed::FILES_TREE_IGNORED } else { observed::FILES_TREE_CHEVRON };
        let chevron: AnyElement = if is_dir {
            if expanded {
                icons::icon(icons::CHEVRON_DOWN, 8.0, 5.0, color(chevron_color)).into_any_element()
            } else {
                icons::icon(icons::CHEVRON_RIGHT, 5.0, 8.0, color(chevron_color)).into_any_element()
            }
        } else {
            div().into_any_element()
        };
        let icon: AnyElement = if is_dir {
            let folder_color = if ignored { observed::FILES_TREE_IGNORED } else { observed::FILES_TREE_FOLDER };
            icons::icon(icons::FOLDER, 14.0, 14.0, color(folder_color)).into_any_element()
        } else {
            file_icon(&name)
        };
        let label = if is_dir && linked { format!("{name} ↗") } else { name.clone() };
        let text_color = if ignored { observed::FILES_TREE_IGNORED } else { observed::FILES_TREE_TEXT };
        let marker = status.map(git_marker);
        let active = match self.files.open_file.as_ref() {
            Some(OpenFileView::Ready(file)) => file.rel == rel,
            Some(OpenFileView::Loading { rel: active_rel, .. }) | Some(OpenFileView::Error { rel: active_rel, .. }) => *active_rel == rel,
            None => false,
        };
        let selector = format!("file-row-{rel}");
        let menu_rel = rel.clone();
        let menu_name = name.clone();
        let cut = self.files_clipboard.as_ref().is_some_and(|clip| clip.mode == FilesClipMode::Cut && clip.rel == rel);
        div()
            .id(SharedString::from(format!("tree-row-{rel}")))
            .debug_selector(move || selector.clone())
            .w_full()
            .flex()
            .flex_none()
            .items_center()
            .h(px(FILES_ROW_HEIGHT))
            .pl(px(indent))
            .pr(px(8.0))
            .cursor_pointer()
            .when(active, |row| row.bg(color(observed::FILES_NAV_ACTIVE)))
            .when(cut, |row| row.opacity(0.55))
            .hover(|style| style.bg(color(observed::FILES_ROW_HOVER)))
            .on_click(cx.listener(move |this, _, window, cx| this.activate_tree_row(index, window, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_files_menu(event.position.x, event.position.y, menu_rel.clone(), menu_name.clone(), is_dir, cx);
                }),
            )
            .child(div().size(px(14.0)).flex_none().flex().items_center().justify_center().child(chevron))
            .child(div().ml(px(2.0)).size(px(14.0)).flex_none().flex().items_center().justify_center().opacity(dim).child(icon))
            .child(
                div()
                    .ml(px(6.0))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(color(text_color))
                    .child(label),
            )
            .children(marker.map(|(label, tone)| {
                div()
                    .ml(px(6.0))
                    .flex_none()
                    .text_size(px(11.0))
                    .line_height(relative(1.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(color(tone))
                    .child(label)
            }))
            .into_any_element()
    }

    fn open_file_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        enum Snapshot {
            Loading {
                name: String,
            },
            Error {
                name: String,
                message: String,
            },
            Ready {
                name: String,
                rel: String,
                editor: Entity<EditorState>,
                dirty: bool,
                saving: bool,
                external: Option<String>,
                save_error: Option<String>,
                saved: bool,
                crlf: bool,
                language: &'static str,
                cursor_line: usize,
                cursor_col: usize,
            },
        }
        let snapshot = match self.files.open_file.as_ref() {
            Some(OpenFileView::Loading { name, .. }) => Snapshot::Loading { name: name.clone() },
            Some(OpenFileView::Error { name, message, .. }) => Snapshot::Error { name: name.clone(), message: message.clone() },
            Some(OpenFileView::Ready(file)) => {
                let position = file.editor.read(cx).cursor_position();
                Snapshot::Ready {
                    name: file.name.clone(),
                    rel: file.rel.clone(),
                    editor: file.editor.clone(),
                    dirty: file.dirty,
                    saving: file.saving,
                    external: file.external.clone(),
                    save_error: file.save_error.clone(),
                    saved: file.saved,
                    crlf: file.crlf,
                    language: file.language,
                    cursor_line: position.line as usize + 1,
                    cursor_col: position.character as usize + 1,
                }
            }
            None => return div().into_any_element(),
        };
        let name = match &snapshot {
            Snapshot::Loading { name } | Snapshot::Error { name, .. } | Snapshot::Ready { name, .. } => name.clone(),
        };
        let close = div()
            .id("file-close")
            .debug_selector(|| "file-close".to_owned())
            .flex_none()
            .size(px(22.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.0))
            .cursor_pointer()
            .hover(|style| style.bg(color(observed::FILES_ROW_HOVER)))
            .text_size(px(15.0))
            .line_height(relative(1.0))
            .text_color(color(observed::FILES_NAV_ICON))
            .on_click(cx.listener(|this, _, window, cx| this.close_open_file(window, cx)))
            .child("×");
        let mut header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .h(px(theme::HEADER_HEIGHT))
            .pl(px(10.0))
            .pr(px(if self.workspace.files_visible { 4.0 } else { 4.0 + FILES_REOPEN_RESERVED_RIGHT }))
            .border_b_1()
            .border_color(color(observed::BORDER))
            .bg(color(observed::FILES_PANEL_BG))
            .child(file_icon(&name))
            .child(
                div()
                    .flex_none()
                    .max_w(px(180.0))
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(observed::FILES_TITLE))
                    .child(name.clone()),
            );
        if let Snapshot::Ready { language, .. } = &snapshot {
            header = header.child(
                div()
                    .id("editor-language-header")
                    .debug_selector(|| "editor-language-header".to_owned())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.0))
                    .text_color(color(observed::FILES_TREE_MUTED))
                    .child(syntax::language_label(language)),
            );
        } else {
            header = header.child(div().flex_1());
        }
        if let Snapshot::Ready { dirty, saving, .. } = &snapshot {
            if *dirty {
                header = header.child(div().flex_none().text_color(color(observed::TAB_ACTIVE_INDICATOR)).child("●"));
            }
            let can_save = *dirty && !*saving;
            let save_label = if *saving { "Saving…" } else { "Save" };
            header = header.child(
                div()
                    .id("file-save")
                    .debug_selector(|| "file-save".to_owned())
                    .flex_none()
                    .px(px(7.0))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(color(observed::BORDER))
                    .text_size(px(11.0))
                    .line_height(relative(1.2))
                    .text_color(color(if can_save { observed::FILES_TITLE } else { observed::FILES_TREE_MUTED }))
                    .when(can_save, |button| {
                        button
                            .cursor_pointer()
                            .hover(|style| style.bg(color(observed::FILES_ROW_HOVER)))
                            .on_click(cx.listener(|this, _, window, cx| this.save_open_file(window, cx)))
                    })
                    .child(save_label),
            );
            header = header.child(
                div()
                    .id("file-reload-button")
                    .debug_selector(|| "file-reload-button".to_owned())
                    .flex_none()
                    .px(px(7.0))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(color(observed::BORDER))
                    .text_size(px(11.0))
                    .line_height(relative(1.2))
                    .text_color(color(observed::FILES_TITLE))
                    .cursor_pointer()
                    .hover(|style| style.bg(color(observed::FILES_ROW_HOVER)))
                    .on_click(cx.listener(|this, _, window, cx| this.request_reload_open_file(window, cx)))
                    .child("Reload"),
            );
            header = header.child(
                div()
                    .id("file-external")
                    .debug_selector(|| "file-external".to_owned())
                    .flex_none()
                    .size(px(22.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(color(observed::FILES_ROW_HOVER)))
                    .on_click(cx.listener(|this, _, _, _| this.open_external_file()))
                    .child(icons::icon(icons::EXTERNAL, 12.0, 12.0, color(observed::FILES_NAV_ICON))),
            );
        }
        header = header.child(close);
        let mut panel = div().flex().flex_col().flex_1().min_h_0().min_w_0().child(header);
        if let Some(bar) = self.editor_bar_panel(cx) {
            panel = panel.child(bar);
        }
        match snapshot {
            Snapshot::Loading { .. } => {
                panel = panel.child(inspector_message("Loading file…", None, observed::FILES_TREE_MUTED));
            }
            Snapshot::Error { message, .. } => {
                panel = panel.child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(8.0))
                                .w_full()
                                .min_w_0()
                                .px(px(20.0))
                                .child(div().w_full().min_w_0().text_center().text_color(color(observed::FILES_ERROR)).child(message))
                                .child(button(
                                    "file-retry",
                                    "Retry",
                                    true,
                                    cx.listener(|this, _, window, cx| this.reload_open_file(window, cx)),
                                )),
                        ),
                );
            }
            Snapshot::Ready {
                rel,
                editor,
                dirty,
                saving,
                external,
                save_error,
                saved,
                crlf,
                language,
                cursor_line,
                cursor_col,
                ..
            } => {
                let _ = saving;
                if let Some(text) = external.clone() {
                    panel = panel.child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(8.0))
                            .px(px(10.0))
                            .py(px(5.0))
                            .bg(color(0x2A2520))
                            .border_b_1()
                            .border_color(color(observed::BORDER))
                            .child(div().flex_1().min_w_0().text_size(px(11.0)).text_color(color(observed::FILES_WARNING)).child(text))
                            .child(
                                div()
                                    .id("file-reload")
                                    .debug_selector(|| "file-reload".to_owned())
                                    .flex_none()
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .border_1()
                                    .border_color(color(observed::BORDER))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(color(observed::FILES_ROW_HOVER)))
                                    .text_size(px(11.0))
                                    .text_color(color(observed::FILES_TITLE))
                                    .on_click(cx.listener(|this, _, window, cx| this.reload_open_file(window, cx)))
                                    .child("Reload"),
                            ),
                    );
                }
                if let Some(text) = save_error.clone()
                    && external.as_deref() != Some(text.as_str())
                {
                    panel = panel.child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .px(px(10.0))
                            .py(px(5.0))
                            .bg(color(0x2A2022))
                            .border_b_1()
                            .border_color(color(observed::BORDER))
                            .child(div().flex_1().min_w_0().text_size(px(11.0)).text_color(color(observed::FILES_ERROR)).child(text)),
                    );
                }
                panel = panel
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .overflow_hidden()
                            .bg(color(observed::FILES_EDITOR_BG))
                            .child(div().size_full().child(Editor::new(&editor))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(8.0))
                            .h(px(24.0))
                            .px(px(10.0))
                            .border_t_1()
                            .border_color(color(observed::BORDER))
                            .bg(color(observed::FILES_NAV_BG))
                            .text_size(px(11.0))
                            .text_color(color(observed::FILES_TREE_MUTED))
                            .child(div().flex_1().min_w_0().truncate().child(rel))
                            .child(
                                div()
                                    .id("editor-cursor")
                                    .debug_selector(|| "editor-cursor".to_owned())
                                    .flex_none()
                                    .child(format!("Ln {cursor_line}, Col {cursor_col}")),
                            )
                            .child(div().id("editor-language").debug_selector(|| "editor-language".to_owned()).flex_none().child(syntax::language_label(language)))
                            .child(div().flex_none().child("UTF-8"))
                            .child(div().flex_none().child(if crlf { "CRLF" } else { "LF" }))
                            .when(dirty, |footer| footer.child(div().flex_none().text_color(color(observed::TAB_ACTIVE_INDICATOR)).child("Modified")))
                            .when(!dirty && saved, |footer| footer.child(div().flex_none().text_color(color(observed::FILES_SAVED)).child("Saved"))),
                    );
            }
        }
        let viewport = window.viewport_size().width.as_f32();
        let width = self.editor_panel_width(viewport);
        let handle = self.resize_handle(SidebarEdge::Editor, cx);
        div()
            .id("editor-panel")
            .debug_selector(|| "editor-panel".to_owned())
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(width))
            .h_full()
            .bg(color(observed::FILES_EDITOR_BG))
            .border_l_1()
            .border_color(color(observed::BORDER))
            .child(panel)
            .child(handle)
            .into_any_element()
    }

    fn search_panel(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Some(query_input) = self.files.search_input.clone() else { return div() };
        let include_input = self.files.search_include_input.clone();
        let exclude_input = self.files.search_exclude_input.clone();
        let toggle_case = div()
            .id("search-case")
            .debug_selector(|| "search-case".to_owned())
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .h(px(22.0))
            .px(px(4.0))
            .rounded(px(3.0))
            .cursor_pointer()
            .text_size(px(11.0))
            .line_height(relative(1.0))
            .when(self.files.case_sensitive, |button| {
                button.bg(color(observed::FILES_NAV_ACTIVE)).text_color(color(observed::FILES_TITLE))
            })
            .when(!self.files.case_sensitive, |button| {
                button.text_color(color(observed::SEARCH_MUTED)).hover(|style| style.bg(color(observed::FILES_ROW_HOVER)))
            })
            .on_click(cx.listener(|this, _, window, cx| this.toggle_search_case(window, cx)))
            .child("Aa");
        let toggle_regex = div()
            .id("search-regex")
            .debug_selector(|| "search-regex".to_owned())
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .h(px(22.0))
            .px(px(4.0))
            .rounded(px(3.0))
            .cursor_pointer()
            .text_size(px(11.0))
            .line_height(relative(1.0))
            .when(self.files.regex, |button| {
                button.bg(color(observed::FILES_NAV_ACTIVE)).text_color(color(observed::FILES_TITLE))
            })
            .when(!self.files.regex, |button| {
                button.text_color(color(observed::SEARCH_MUTED)).hover(|style| style.bg(color(observed::FILES_ROW_HOVER)))
            })
            .on_click(cx.listener(|this, _, window, cx| this.toggle_search_regex(window, cx)))
            .child(".*");
        let query_row = div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .h(px(32.0))
            .px(px(8.0))
            .rounded(px(4.0))
            .bg(color(observed::SEARCH_INPUT_BG))
            .border_1()
            .border_color(color(observed::SEARCH_INPUT_BORDER))
            .child(div().flex_1().min_w_0().child(Input::new(&query_input)))
            .child(toggle_case)
            .child(toggle_regex);
        let scope = if self.files.include.trim().is_empty() { ".".to_owned() } else { self.files.include.trim().to_owned() };
        let options_chevron: AnyElement = icons::icon(icons::CHEVRON_DOWN, 8.0, 5.0, color(observed::FILES_TREE_CHEVRON)).into_any_element();
        let options_row = div()
            .id("search-options")
            .debug_selector(|| "search-options".to_owned())
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .h(px(30.0))
            .px(px(12.0))
            .cursor_pointer()
            .text_size(px(12.0))
            .text_color(color(observed::SEARCH_OPTION))
            .hover(|style| style.text_color(color(observed::FILES_TITLE)))
            .on_click(cx.listener(|this, _, window, cx| this.toggle_search_filters(window, cx)))
            .child(options_chevron)
            .child(div().flex_1().min_w_0().truncate().child(format!("Include: {scope}")));
        let mut panel = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .flex_col()
                    .pt(px(10.0))
                    .child(div().px(px(12.0)).font_weight(FontWeight::SEMIBOLD).text_color(color(observed::SEARCH_TITLE)).child("SEARCH IN FILES"))
                    .child(div().px(px(10.0)).pt(px(8.0)).child(query_row)),
            )
            .child(options_row);
        if self.files.filters_open {
            let mut filters = div().flex().flex_none().flex_col().gap(px(5.0)).px(px(12.0)).pb(px(6.0));
            for (label, input, id, debug) in [
                ("Include", include_input, "search-include-input", "search-include"),
                ("Exclude", exclude_input, "search-exclude-input", "search-exclude"),
            ] {
                if let Some(input) = input {
                    filters = filters.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(div().flex_none().w(px(52.0)).text_size(px(11.0)).text_color(color(observed::SEARCH_MUTED)).child(label))
                            .child(
                                div()
                                    .id(id)
                                    .debug_selector(move || debug.to_owned())
                                    .flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .h(px(28.0))
                                    .px(px(6.0))
                                    .rounded(px(4.0))
                                    .bg(color(observed::SEARCH_INPUT_BG))
                                    .border_1()
                                    .border_color(color(observed::BORDER))
                                    .child(Input::new(&input)),
                            ),
                    );
                }
            }
            panel = panel.child(filters);
        }
        let summary = match &self.files.search_status {
            SearchStatus::Idle => None,
            SearchStatus::Loading => Some("Searching…".to_owned()),
            SearchStatus::Ready(outcome) if !self.files.query.trim().is_empty() => Some(search_summary(outcome)),
            SearchStatus::Ready(_) => None,
            SearchStatus::Error(_) => Some("Search failed".to_owned()),
        };
        if let Some(summary) = summary {
            panel = panel.child(
                div()
                    .flex()
                    .flex_none()
                    .px(px(12.0))
                    .pt(px(10.0))
                    .pb(px(8.0))
                    .text_size(px(12.0))
                    .text_color(color(observed::SEARCH_META))
                    .child(summary),
            );
        }
        panel = panel.child(div().flex().flex_none().h(px(1.0)).bg(color(observed::BORDER)));
        let body: AnyElement = match &self.files.search_status {
            SearchStatus::Idle => inspector_message(
                "Search inside the workspace",
                Some("Type to search file contents. Use Aa for case and .* for regex."),
                observed::FILES_TREE_MUTED,
            )
            .into_any_element(),
            SearchStatus::Loading => inspector_message("Searching…", Some("Scanning files that match Include and Exclude."), observed::SEARCH_META).into_any_element(),
            SearchStatus::Error(error) => {
                let error = error.clone();
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .w_full()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(8.0))
                            .w_full()
                            .min_w_0()
                            .px(px(16.0))
                            .child(div().w_full().min_w_0().text_center().text_color(color(observed::FILES_ERROR)).child(error))
                            .child(button(
                                "search-retry",
                                "Retry",
                                true,
                                cx.listener(|this, _, window, cx| this.start_search(0, window, cx)),
                            )),
                    )
                    .into_any_element()
            }
            SearchStatus::Ready(outcome) if outcome.total == 0 => {
                let query = self.files.query.trim().to_owned();
                inspector_message(format!("No results for “{query}”"), Some("Try another query or adjust Include and Exclude."), observed::FILES_TREE_MUTED).into_any_element()
            }
            SearchStatus::Ready(_) => list(self.files.search_list.clone(), cx.processor(|this, index, _, cx| this.search_row_element(index, cx)))
                .flex_1()
                .min_h_0()
                .into_any_element(),
        };
        panel.child(body)
    }

    fn search_row_element(&mut self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.files.search_rows.get(index).cloned() else { return div().into_any_element() };
        let SearchStatus::Ready(outcome) = &self.files.search_status else { return div().into_any_element() };
        match row {
            SearchRow::File { index: file_index, collapsed } => {
                let Some(file) = outcome.files.get(file_index) else { return div().into_any_element() };
                let name = file.name.clone();
                let rel = file.rel.clone();
                let parent = rel.rsplit_once('/').map(|(parent, _)| parent.to_owned()).unwrap_or_default();
                let toggle_rel = rel.clone();
                let selector = format!("search-file-{rel}");
                let chevron: AnyElement = if collapsed {
                    icons::icon(icons::CHEVRON_RIGHT, 5.0, 8.0, color(observed::FILES_TREE_CHEVRON)).into_any_element()
                } else {
                    icons::icon(icons::CHEVRON_DOWN, 8.0, 5.0, color(observed::FILES_TREE_CHEVRON)).into_any_element()
                };
                div()
                    .id(SharedString::from(format!("search-file-row-{index}")))
                    .debug_selector(move || selector.clone())
                    .w_full()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.0))
                    .h(px(24.0))
                    .pl(px(10.0))
                    .pr(px(10.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(color(observed::FILES_ROW_HOVER)))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_search_collapsed(&toggle_rel, cx)))
                    .child(div().size(px(12.0)).flex_none().flex().items_center().justify_center().child(chevron))
                    .child(file_icon(&name))
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(150.0))
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color(observed::SEARCH_RESULT_TITLE))
                            .child(name),
                    )
                    .child(div().flex_1().min_w_0().truncate().text_size(px(11.0)).text_color(color(observed::SEARCH_MUTED)).child(parent))
                    .into_any_element()
            }
            SearchRow::Match { file: file_index, match_index } => {
                let Some(file) = outcome.files.get(file_index) else { return div().into_any_element() };
                let Some(found) = file.matches.get(match_index) else { return div().into_any_element() };
                let line = found.line;
                let snippet = found.text.clone();
                let rel = file.rel.clone();
                let selector = format!("search-match-{rel}-{line}");
                div()
                    .id(SharedString::from(format!("search-match-row-{index}")))
                    .debug_selector(move || selector.clone())
                    .w_full()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.0))
                    .h(px(FILES_ROW_HEIGHT))
                    .pl(px(28.0))
                    .pr(px(10.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(color(observed::FILES_ROW_HOVER)))
                    .on_click(cx.listener(move |this, _, window, cx| this.request_open_file(rel.clone(), Some(line), window, cx)))
                    .child(
                        div()
                            .flex_none()
                            .w(px(34.0))
                            .flex()
                            .justify_end()
                            .text_size(px(11.0))
                            .text_color(color(observed::SEARCH_LINE_NUMBER))
                            .child(line.to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.5))
                            .line_height(relative(1.35))
                            .text_color(color(observed::SEARCH_SNIPPET))
                            .child(snippet),
                    )
                    .into_any_element()
            }
        }
    }

    fn inspector_nav(&self, cx: &mut Context<Self>) -> Div {
        let files_selected = self.files.mode == InspectorMode::Files;
        let changes_selected = self.files.mode == InspectorMode::Changes;
        let search_selected = self.files.mode == InspectorMode::Search;
        let changes = self
            .changes
            .status
            .as_ref()
            .map(|repo| repo.entries.len())
            .unwrap_or(self.files.git.count);
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_end()
            .gap(px(5.0))
            .h(px(FILES_NAV_HEIGHT))
            .px(px(10.0))
            .bg(color(observed::FILES_NAV_BG))
            .border_t_1()
            .border_color(color(observed::BORDER))
            .child(
                div()
                    .id("files-nav-files")
                    .debug_selector(|| "files-nav-files".to_owned())
                    .w(px(36.0))
                    .h(px(28.0))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .when(files_selected, |button| button.bg(color(observed::FILES_NAV_ACTIVE)))
                    .when(!files_selected, |button| button.hover(|style| style.bg(color(observed::FILES_ROW_HOVER))))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.files.mode = InspectorMode::Files;
                        cx.notify();
                    }))
                    .child(icons::icon(
                        icons::DOC,
                        12.0,
                        14.0,
                        color(if files_selected { observed::FILES_NAV_ICON_ACTIVE } else { observed::FILES_NAV_ICON }),
                    )),
            )
            .child(
                div()
                    .id("files-nav-changes")
                    .debug_selector(|| "files-nav-changes".to_owned())
                    .h(px(28.0))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.0))
                    .px(px(4.0))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .when(changes_selected, |button| button.bg(color(observed::FILES_NAV_ACTIVE)))
                    .when(!changes_selected, |button| button.hover(|style| style.bg(color(observed::FILES_ROW_HOVER))))
                    .on_click(cx.listener(|this, _, window, cx| this.open_changes(window, cx)))
                    .child(icons::icon(
                        icons::BRANCH,
                        11.0,
                        13.0,
                        color(if changes_selected { observed::FILES_NAV_ICON_ACTIVE } else { observed::FILES_NAV_ICON }),
                    ))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .line_height(relative(1.0))
                            .text_color(color(if changes_selected { observed::FILES_NAV_ICON_ACTIVE } else { observed::FILES_NAV_ICON }))
                            .child(changes.to_string()),
                    ),
            )
            .child(
                div()
                    .id("files-nav-search")
                    .debug_selector(|| "files-nav-search".to_owned())
                    .w(px(34.0))
                    .h(px(28.0))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .when(search_selected, |button| button.bg(color(observed::FILES_NAV_ACTIVE)))
                    .when(!search_selected, |button| button.hover(|style| style.bg(color(observed::FILES_ROW_HOVER))))
                    .on_click(cx.listener(|this, _, window, cx| this.open_search(window, cx)))
                    .child(icons::icon(
                        icons::SEARCH,
                        12.0,
                        12.0,
                        color(if search_selected { observed::FILES_NAV_ICON_ACTIVE } else { observed::FILES_NAV_ICON }),
                    )),
            )
    }

    fn sidebar_toggle(&mut self, collapse: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("sidebar-toggle")
            .debug_selector(|| "sidebar-toggle".to_owned())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(20.0))
            .rounded(px(4.0))
            .cursor_pointer()
            .hover(|style| style.bg(color(observed::SURFACE_HOVER)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.sidebar_collapsed = collapse;
                cx.notify();
            }))
            .child(icons::icon(icons::PANEL_LEFT, 14.0, 12.0, color(observed::SIDEBAR_ICON)))
    }

    fn tab_bar_sidebar_toggle(&mut self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(36.0))
            .h_full()
            .child(self.sidebar_toggle(false, cx))
    }

    fn project_badge(&self, project_id: Option<&str>, title: &str, size: f32) -> AnyElement {
        let icon_size = size.min(14.0);
        if let Some(image) = project_id.and_then(|id| self.project_info.get(id)).and_then(|info| info.favicon.clone()) {
            return div()
                .flex_none()
                .size(px(size))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    img(image)
                        .w(px(icon_size))
                        .h(px(icon_size))
                        .rounded(px(if icon_size >= 14.0 { 3.0 } else { 2.0 })),
                )
                .into_any_element();
        }
        const BADGE_COLORS: [u32; 8] = [0x7B6CF6, 0x5B8DEF, 0x9B7CF7, 0xD97757, 0x55BC8E, 0xE5B65B, 0x4FB3D9, 0xC77DD6];
        let hash = title.bytes().fold(0u32, |hash, byte| hash.wrapping_mul(31).wrapping_add(u32::from(byte)));
        let background = BADGE_COLORS[(hash as usize) % BADGE_COLORS.len()];
        let letter = title
            .trim()
            .chars()
            .find(|character| character.is_alphanumeric())
            .map(|character| character.to_uppercase().to_string())
            .unwrap_or_else(|| "•".to_owned());
        let badge_selector = format!("project-badge-{}", project_id.unwrap_or(title));
        div()
            .flex_none()
            .size(px(size))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id(SharedString::from(badge_selector.clone()))
                    .debug_selector(move || badge_selector.clone())
                    .size(px(icon_size))
                    .rounded(px(if icon_size >= 14.0 { 3.0 } else { 2.0 }))
                    .bg(color(background))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(if icon_size >= 14.0 { 9.0 } else { 8.0 }))
                    .line_height(relative(1.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(0xFFFFFF))
                    .child(letter),
            )
            .into_any_element()
    }

    fn selector_label(&self) -> String {
        let Some(space) = self.workspace.active_space_ref() else {
            return "No workspace".to_owned();
        };
        let project = space.project_id.as_deref().and_then(|id| self.workspace.project(id));
        let name = if !space.name.trim().is_empty() {
            space.name.trim()
        } else {
            project.map(|project| project.name.as_str()).unwrap_or("space")
        };
        let branch = self.active_branch();
        match branch.as_deref().map(str::trim).filter(|branch| !branch.is_empty()) {
            Some(branch) => format!("{name} / {branch}"),
            None => name.to_owned(),
        }
    }

    fn toggle_selector(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selector_open {
            self.selector_open = false;
            self.branch_selector = None;
            cx.notify();
            return;
        }
        let Some(space) = self.workspace.active_space_ref().cloned() else { return };
        let info = self.space_info.get(&space.id).or_else(|| {
            space
                .project_id
                .as_deref()
                .and_then(|id| self.project_info.get(id))
        });
        let current = self.active_branch();
        let mut branches = info.map(|info| info.branches.clone()).unwrap_or_default();
        if let Some(current) = current.as_ref()
            && !branches.iter().any(|branch| branch == current)
        {
            branches.push(current.clone());
        }
        let path = if !space.folder.trim().is_empty() {
            space.folder.clone()
        } else {
            space
                .project_id
                .as_deref()
                .and_then(|id| self.workspace.project(id))
                .map(|project| project.path.clone())
                .unwrap_or_default()
        };
        let selected = current
            .as_deref()
            .and_then(|current| branches.iter().position(|branch| branch == current))
            .unwrap_or(0);
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("Search branches\u{2026}");
            state.set_editor_style(search_input_style());
            state
        });
        cx.subscribe_in(&input, window, |this, input, event: &InputEvent, window, cx| match event {
            InputEvent::Change => {
                if let Some(selector) = this.branch_selector.as_mut() {
                    selector.query = input.read(cx).value().to_string();
                    selector.selected = 0;
                    cx.notify();
                }
            }
            InputEvent::PressEnter { .. } => this.activate_selected_branch(window, cx),
            _ => {}
        })
        .detach();
        input.update(cx, |state, cx| state.focus(window, cx));
        self.branch_selector = Some(BranchSelectorState {
            input,
            query: String::new(),
            selected,
            path,
            branches,
            current,
            pending: None,
            confirm: None,
            error: None,
        });
        self.selector_open = true;
        self.palette = None;
        self.prompt = None;
        self.project_menu = None;
        self.folder_menu = None;
        self.tab_menu_open = false;
        self.tool = None;
        cx.notify();
    }

    fn close_selector(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.selector_open = false;
        self.branch_selector = None;
        self.focus_active_terminal(window, cx);
        if self.workspace.active_terminal().is_none() {
            self.restore_root_focus(window, cx);
        }
        cx.notify();
    }

    fn filtered_branches(&self) -> Vec<String> {
        let Some(selector) = self.branch_selector.as_ref() else { return Vec::new() };
        let query = selector.query.trim().to_lowercase();
        selector
            .branches
            .iter()
            .filter(|branch| query.is_empty() || branch.to_lowercase().contains(&query))
            .cloned()
            .collect()
    }

    fn move_branch_selection(&mut self, forward: bool) {
        let branches = self.filtered_branches();
        if branches.is_empty() {
            return;
        }
        if let Some(selector) = self.branch_selector.as_mut() {
            selector.selected = if forward {
                (selector.selected + 1) % branches.len()
            } else {
                selector.selected.checked_sub(1).unwrap_or(branches.len() - 1)
            };
        }
    }

    fn activate_selected_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let branches = self.filtered_branches();
        let Some(branch) = self
            .branch_selector
            .as_ref()
            .and_then(|selector| branches.get(selector.selected.min(branches.len().saturating_sub(1))).cloned())
        else {
            return;
        };
        self.choose_branch(branch, false, window, cx);
    }

    fn choose_branch(&mut self, branch: String, confirmed: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.branch_selector.as_ref() else { return };
        if state.pending.is_some() {
            return;
        }
        if state.current.as_deref() == Some(branch.as_str()) {
            self.close_selector(window, cx);
            return;
        }
        let path = state.path.clone();
        if confirmed {
            self.begin_branch_switch(branch, window, cx);
            return;
        }
        if let Some(state) = self.branch_selector.as_mut() {
            state.pending = Some(branch.clone());
            state.confirm = None;
            state.error = None;
        }
        cx.notify();
        let check = branch.clone();
        let task = cx
            .background_executor()
            .spawn(async move { crate::services::git_is_dirty(&path) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(true) => {
                        if let Some(state) = this.branch_selector.as_mut() {
                            state.pending = None;
                            state.confirm = Some(check);
                        }
                    }
                    Ok(false) => this.begin_branch_switch(check, window, cx),
                    Err(error) => {
                        if let Some(state) = this.branch_selector.as_mut() {
                            state.pending = None;
                            state.error = Some(error);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn begin_branch_switch(&mut self, branch: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.branch_selector.as_mut() else { return };
        if state.pending.is_some() && state.confirm.is_none() {
            return;
        }
        let path = state.path.clone();
        state.pending = Some(branch.clone());
        state.confirm = None;
        state.error = None;
        cx.notify();
        let notice_branch = branch.clone();
        let task = cx
            .background_executor()
            .spawn(async move { crate::services::git_switch_branch(&path, &branch) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(()) => {
                        this.selector_open = false;
                        this.branch_selector = None;
                        this.notice = Some(format!("Switched to {notice_branch}").into());
                        this.refresh_project_info(window, cx);
                        this.load_git_status(window, cx);
                    }
                    Err(error) => {
                        if let Some(state) = this.branch_selector.as_mut() {
                            state.pending = None;
                            state.error = Some(format!("Couldn't switch branch: {error}"));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn selector_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.selector_open {
            return None;
        }
        let selector = self.branch_selector.as_ref()?;
        let input = selector.input.clone();
        let current = selector.current.clone();
        let pending = selector.pending.clone();
        let confirm = selector.confirm.clone();
        let error = selector.error.clone();
        let selected = selector.selected;
        let branches = self.filtered_branches();
        let mut menu = div()
            .id("branch-selector")
            .debug_selector(|| "branch-selector".to_owned())
            .absolute()
            .top(px(theme::HEADER_HEIGHT + 4.0))
            .left(px(8.0))
            .w(px(276.0))
            .max_h(px(360.0))
            .occlude()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(10.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(color(observed::BORDER))
            .bg(color(observed::SURFACE_STATUS))
            .shadow_md()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(13.0)).text_color(color(observed::TITLEBAR_TEXT)).child("Switch branch"))
            .child(
                div()
                    .id("branch-search")
                    .debug_selector(|| "branch-search".to_owned())
                    .flex()
                    .items_center()
                    .h(px(28.0))
                    .px(px(8.0))
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(color(observed::TAB_ACTIVE_INDICATOR))
                    .bg(color(observed::SURFACE_TERMINAL))
                    .child(Input::new(&input)),
            )
            .child(
                div()
                    .text_size(px(9.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(observed::TEXT_MUTED))
                    .child("LOCAL BRANCHES"),
            );
        let mut list = div().id("branch-list").flex().flex_col().gap(px(2.0)).min_h_0().overflow_y_scroll();
        if branches.is_empty() {
            list = list.child(
                div()
                    .px(px(8.0))
                    .py(px(8.0))
                    .text_color(color(observed::SIDEBAR_MUTED))
                    .child("No matching branches"),
            );
        }
        for (index, branch) in branches.into_iter().enumerate() {
            let is_current = current.as_deref() == Some(branch.as_str());
            let click_branch = branch.clone();
            let blocked = pending.is_some();
            list = list.child(
                div()
                    .id(SharedString::from(format!("selector-branch-{branch}")))
                    .debug_selector(move || {
                        if is_current { "selector-branch-current".to_owned() } else { "selector-branch-other".to_owned() }
                    })
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.0))
                    .h(px(28.0))
                    .px(px(8.0))
                    .rounded(px(5.0))
                    .when(!blocked, |row| row.cursor_pointer())
                    .when(is_current || index == selected, |row| row.bg(color(observed::SURFACE_SELECTED)))
                    .when(!is_current && index != selected, |row| row.hover(|style| style.bg(color(observed::SIDEBAR_HOVER))))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.choose_branch(click_branch.clone(), false, window, cx);
                    }))
                    .child(icons::icon(
                        icons::BRANCH,
                        11.0,
                        11.0,
                        color(if is_current { observed::BRANCH_ICON } else { observed::SIDEBAR_WORKTREE_BRANCH }),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(if is_current { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                            .text_color(color(if is_current { observed::TITLEBAR_TEXT } else { observed::SIDEBAR_WORKTREE_TEXT }))
                            .child(branch),
                    )
                    .when(is_current, |row| {
                        row.child(div().flex_none().text_color(color(observed::STATUS_DONE)).child("\u{2713}"))
                    }),
            );
        }
        menu = menu.child(list);
        if let Some(pending) = pending {
            menu = menu.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(11.0))
                    .text_color(color(observed::STATUS_WORKING))
                    .child(format!("Switching to {pending}\u{2026}")),
            );
        }
        if let Some(branch) = confirm {
            let branch_for_switch = branch.clone();
            menu = menu.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .p(px(8.0))
                    .rounded(px(5.0))
                    .bg(color(observed::SURFACE_TERMINAL))
                    .border_1()
                    .border_color(color(observed::STATUS_WORKING))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(color(observed::FILES_WARNING))
                            .child("The working tree has local changes. Switch anyway?"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(6.0))
                            .child(button(
                                "branch-confirm-cancel",
                                "Cancel",
                                true,
                                cx.listener(|this, _, _, cx| {
                                    if let Some(state) = this.branch_selector.as_mut() {
                                        state.confirm = None;
                                    }
                                    cx.notify();
                                }),
                            ))
                            .child(button(
                                "branch-confirm-switch",
                                "Switch anyway",
                                true,
                                cx.listener(move |this, _, window, cx| {
                                    this.choose_branch(branch_for_switch.clone(), true, window, cx);
                                }),
                            )),
                    ),
            );
            let _ = branch;
        }
        if let Some(error) = error {
            menu = menu.child(div().text_size(px(11.0)).text_color(color(declared::STATUS_ERROR)).child(error));
        }
        Some(
            div()
                .id("branch-selector-overlay")
                .absolute()
                .size_full()
                .top_0()
                .left_0()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close_selector(window, cx)))
                .on_mouse_down(MouseButton::Right, cx.listener(|this, _, window, cx| this.close_selector(window, cx)))
                .child(menu)
                .into_any_element(),
        )
    }

    fn sidebar(&mut self, width: f32, cx: &mut Context<Self>) -> Div {
        let selector_label = self.selector_label();
        let titlebar = div()
            .id("workspace-selector")
            .debug_selector(|| "workspace-selector".to_owned())
            .w_full()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .h(px(theme::HEADER_HEIGHT))
            .pl(px(14.0))
            .pr(px(6.0))
            .bg(color(observed::TITLEBAR_BG))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, window, cx| this.toggle_selector(window, cx)))
            .child(
                div()
                    .flex_none()
                    .w(px(22.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(img(icons::sasori_mark()).w(px(20.0)).h(px(20.0)).rounded(px(4.0))),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(3.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            
                            .text_color(color(observed::TITLEBAR_MUTED))
                            .child(selector_label),
                    )
                    .child(icons::icon(icons::CHEVRON_DOWN, 8.0, 5.0, color(observed::TITLEBAR_MUTED))),
            );
        let search = div()
            .id("palette-open")
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(6.0))
            .h(px(30.0))
            .px(px(11.0))
            .rounded(px(5.0))
            .bg(color(observed::SURFACE_HOVER))
            .cursor_pointer()
            .hover(|style| style.bg(color(observed::SIDEBAR_CARD)))
            .on_click(cx.listener(|this, _, window, cx| this.open_palette(window, cx)))
            .child(icons::icon(icons::SEARCH, 12.0, 12.0, color(observed::SIDEBAR_SEARCH_TEXT)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    
                    .text_color(color(observed::SIDEBAR_SEARCH_TEXT))
                    .child("Search or run"),
            )
            .child(
                div()
                    .flex_none()
                    
                    .text_color(color(observed::SIDEBAR_SEARCH_SHORTCUT))
                    .child("Ctrl ⇧ P"),
            );

        let search_row = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .mt(px(10.0))
            .mx(px(10.0))
            .child(search)
            .child(self.sidebar_toggle(true, cx));

        let add_enabled = self.connection.can_act() && self.picking_folder.is_none();
        let projects_header = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .h(px(20.0))
            .mt(px(14.0))
            .pl(px(14.0))
            .pr(px(11.0))
            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(color(observed::TEXT_SECONDARY)).child("PROJECTS"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id("new-folder")
                            .debug_selector(|| "new-folder".to_owned())
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(22.0))
                            .h(px(20.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .hover(|style| style.bg(color(observed::SIDEBAR_CARD)))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_text_prompt(
                                    TextPromptAction::NewFolder,
                                    "New folder",
                                    "Group projects in the sidebar under a folder.".to_owned(),
                                    "",
                                    window,
                                    cx,
                                );
                            }))
                            .child(
                                div()
                                    .relative()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(16.0))
                                    .child(icons::icon(icons::FOLDER, 13.0, 13.0, color(observed::SIDEBAR_ICON)))
                                    .child(
                                        div()
                                            .absolute()
                                            .right(px(0.0))
                                            .bottom(px(-1.0))
                                            .text_size(px(10.0))
                                            .line_height(relative(1.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(color(observed::SIDEBAR_ICON))
                                            .child("+"),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("organize-projects")
                            .debug_selector(|| "organize-projects".to_owned())
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(22.0))
                            .h(px(20.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .hover(|style| style.bg(color(observed::SIDEBAR_CARD)))
                            .on_click(cx.listener(|this, _, window, cx| this.open_organize(window, cx)))
                            .child(icons::icon(icons::LIST, 9.0, 7.0, color(observed::SIDEBAR_ICON))),
                    )
                    .child(
                        div()
                            .id("add-project")
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(22.0))
                            .h(px(20.0))
                            .rounded(px(4.0))
                            .when(add_enabled, |button| {
                                button
                                    .cursor_pointer()
                                    .hover(|style| style.bg(color(observed::SIDEBAR_CARD)))
                                    .on_click(cx.listener(|this, _, window, cx| this.open_project_prompt(window, cx)))
                            })
                            .child(icons::icon(icons::PLUS, 9.0, 9.0, color(if add_enabled { observed::SIDEBAR_ICON } else { observed::STATUS_IDLE }))),
                    ),
            );

        let list = list(self.sidebar_list.clone(), cx.processor(|this, index: usize, _, cx| this.sidebar_row_element(index, cx)))
            .flex_1()
            .min_h_0();

        let footer = div()
            .id("sidebar-footer")
            .debug_selector(|| "sidebar-footer".to_owned())
            .flex()
            .flex_none()
            .flex_col()
            .h(px(67.0))
            .border_t_1()
            .border_color(color(observed::BORDER))
            .justify_end()
            .pb(px(10.0))
            .px(px(14.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(20.0))
                    .child(
                        div()
                            .id("open-settings")
                            .debug_selector(|| "open-settings".to_owned())
                            .flex()
                            .flex_1()
                            .items_center()
                            .gap(px(6.0))
                            .cursor_pointer()
                            .hover(|style| style.bg(color(observed::SIDEBAR_HOVER)))
                            .on_click(cx.listener(|this, _, window, cx| this.open_settings(window, cx)))
                            .child(icons::icon(icons::GEAR, 13.0, 13.0, color(observed::SIDEBAR_FOOTER_TEXT)))
                            .child(div().text_color(color(observed::SIDEBAR_FOOTER_TEXT)).child("Settings")),
                    )
                    .child(
                        div()
                            .id("open-help")
                            .debug_selector(|| "open-help".to_owned())
                            .flex()
                            .flex_1()
                            .justify_center()
                            .items_center()
                            .gap(px(6.0))
                            .cursor_pointer()
                            .hover(|style| style.bg(color(observed::SIDEBAR_HOVER)))
                            .on_click(cx.listener(|this, _, _, cx| this.open_help(cx)))
                            .text_color(color(observed::SIDEBAR_FOOTER_TEXT))
                            .child("Help")
                            .child(div().text_color(color(observed::SIDEBAR_ICON)).child("?")),
                    ),
            );

        div()
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(width))
            .h_full()
            .bg(color(observed::SURFACE_SHELL))
            .border_r_1()
            .border_color(color(observed::BORDER))
            .child(titlebar)
            .child(search_row)
            .child(projects_header)
            .child(list)
            .child(footer)
    }

    fn sidebar_row_element(&mut self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.sidebar_rows.get(index).cloned() else { return div().into_any_element() };
        match row {
            SidebarRow::Machine { key, name, detail, projects, state } => div()
                .id(SharedString::from(format!("machine-{index}-{key}")))
                .debug_selector(move || format!("side-machine-{key}"))
                .w_full()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.0))
                .h(px(SIDEBAR_MACHINE_HEIGHT))
                .pl(px(15.0))
                .pr(px(14.0))
                .cursor_pointer()
                .hover(|style| style.bg(color(observed::SIDEBAR_HOVER)))
                .on_click(cx.listener(|this, _, window, cx| this.open_machines(window, cx)))
                .text_color(color(observed::TEXT_MUTED))
                .child(div().flex_none().size(px(6.0)).rounded_full().bg(color(match state.as_str() {
                    "connected" => observed::STATUS_DONE,
                    "connecting" => observed::STATUS_WORKING,
                    "needs_login" => observed::STATUS_BLOCKED,
                    "unreachable" => declared::STATUS_ERROR,
                    _ => observed::SIDEBAR_MUTED,
                })))
                .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(name.to_uppercase()))
                .child(div().flex_none().truncate().max_w(px(78.0)).child(detail))
                .child(div().flex_none().child(projects.to_string()))
                .into_any_element(),
            SidebarRow::Folder { folder_id, name, collapsed, projects } => {
                let toggle = folder_id.clone();
                let menu_folder_id = folder_id.clone();
                let menu_folder_name = name.clone();
                let chevron = if collapsed { icons::CHEVRON_RIGHT } else { icons::CHEVRON_DOWN };
                let drag_folder_id = folder_id.clone();
                let drag_label = name.clone();
                let drop_folder_id = folder_id.clone();
                let can_drop_folder_id = folder_id.clone();
                let folder_drop_id = folder_id.clone();
                let chevron_selector = format!("folder-chevron-{folder_id}");
                div()
                    .id(SharedString::from(format!("folder-row-{folder_id}")))
                    .debug_selector(move || format!("folder-{folder_id}"))
                    .w_full()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(7.0))
                    .h(px(30.0))
                    .pl(px(SIDEBAR_ROW_PADDING))
                    .pr(px(14.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(color(observed::SIDEBAR_HOVER)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.workspace.toggle_folder_collapsed(&toggle) {
                            this.rebuild_sidebar();
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.open_folder_menu(&menu_folder_id, &menu_folder_name, event.position.x, event.position.y, cx);
                        }),
                    )
                    .on_drag(FolderDrag { folder_id: drag_folder_id, label: drag_label }, |drag: &FolderDrag, offset, _, cx| {
                        cx.new(|_| SidebarDragPreview {
                            label: drag.label.clone(),
                            offset,
                            folder: true,
                        })
                    })
                    .can_drop(move |drag, _, _| match drag.downcast_ref::<ProjectDrag>() {
                        Some(_) => true,
                        None => drag
                            .downcast_ref::<FolderDrag>()
                            .is_some_and(|folder| folder.folder_id != can_drop_folder_id),
                    })
                    .drag_over::<ProjectDrag>(|style, _, _, _| style.bg(color(observed::SURFACE_SELECTED)))
                    .drag_over::<FolderDrag>(|style, _, _, _| style.bg(color(observed::SURFACE_SELECTED)))
                    .on_drop::<ProjectDrag>({
                        let folder_id = drop_folder_id.clone();
                        cx.listener(move |this, drag: &ProjectDrag, window, cx| {
                            this.drag_project_into_folder(&drag.project_id, &folder_id, window, cx);
                        })
                    })
                    .on_drop::<FolderDrag>({
                        let folder_id = folder_drop_id.clone();
                        cx.listener(move |this, drag: &FolderDrag, window, cx| {
                            this.drag_folder_onto_folder(&drag.folder_id, &folder_id, window, cx);
                        })
                    })
                    .child(
                        div()
                            .debug_selector(move || chevron_selector.clone())
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(16.0))
                            .child(if collapsed {
                                icons::icon(chevron, 5.0, 8.0, color(observed::SIDEBAR_ICON)).into_any_element()
                            } else {
                                icons::icon(chevron, 8.0, 5.0, color(observed::SIDEBAR_ICON)).into_any_element()
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(18.0))
                            .child(icons::icon(icons::FOLDER, 13.0, 13.0, color(observed::SIDEBAR_ICON))),
                    )
                    .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).text_color(color(observed::SIDEBAR_WORKTREE_TEXT)).child(name))
                    .child(div().flex_none().text_color(color(observed::SIDEBAR_COUNT)).child(projects.to_string()))
                    .into_any_element()
            }
            SidebarRow::Empty { text } => div()
                .id(SharedString::from(format!("empty-row-{index}")))
                .w_full()
                .flex()
                .flex_none()
                .items_center()
                .h(px(32.0))
                .px(px(15.0))
                
                .text_color(color(observed::SIDEBAR_MUTED))
                .child(text)
                .into_any_element(),
            SidebarRow::Gap { height } => div().h(px(height as f32)).into_any_element(),
            SidebarRow::Project { project_id, active, agent_count, sleeping, agents } => {
                let Some(project) = self.workspace.project(&project_id).cloned() else { return div().into_any_element() };
                let select_space = self
                    .workspace
                    .spaces
                    .iter()
                    .find(|space| space.project_id.as_deref() == Some(project_id.as_str()))
                    .map(|space| space.id.clone());
                let on_select = cx.listener(move |this, _, window, cx| {
                    if let Some(space_id) = select_space.as_deref() {
                        this.select_space(space_id, window, cx);
                    }
                });
                let count = if sleeping {
                    div().flex_none().text_color(color(observed::SIDEBAR_MUTED)).child("z")
                } else {
                    div().flex_none().text_color(color(observed::SIDEBAR_COUNT)).child(agent_count.to_string())
                };
                let row_padding = SIDEBAR_ROW_PADDING
                    + if project.folder_id.is_some() { SIDEBAR_FOLDER_CHILD_INDENT } else { 0.0 };
                let header_height = if active { SIDEBAR_PROJECT_HEIGHT } else { SIDEBAR_INACTIVE_PROJECT_HEIGHT };
                let name_color = if sleeping {
                    observed::SIDEBAR_MUTED
                } else if active {
                    observed::SIDEBAR_PROJECT_ACTIVE
                } else {
                    observed::SIDEBAR_PROJECT_INACTIVE
                };
                let toggle_project = project_id.clone();
                let toggle_selector = format!("project-toggle-{project_id}");
                let chevron = if project.collapsed { icons::CHEVRON_RIGHT } else { icons::CHEVRON_DOWN };
                let info = self.project_info.get(&project_id).cloned();
                let header = div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .h(px(header_height))
                    .pl(px(row_padding))
                    .pr(px(15.0))
                    .child(
                        div()
                            .id(SharedString::from(format!("project-toggle-{project_id}")))
                            .debug_selector(move || toggle_selector.clone())
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(16.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .hover(|style| style.bg(color(observed::SURFACE_SELECTED)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.toggle_project(&toggle_project, window, cx);
                            }))
                            .child(if project.collapsed {
                                icons::icon(chevron, 5.0, 8.0, color(observed::SIDEBAR_ICON)).into_any_element()
                            } else {
                                icons::icon(chevron, 8.0, 5.0, color(observed::SIDEBAR_ICON)).into_any_element()
                            }),
                    )
                    .child(self.project_badge(Some(&project_id), &project.name, 18.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color(name_color))
                            .child(project.name.clone()),
                    )
                    .when_some(
                        info.as_ref()
                            .and_then(|info| info.changes.clone())
                            .filter(|changes| changes.files > 0 || changes.added > 0 || changes.deleted > 0),
                        |header, changes| header.child(project_git_changes(&project_id, &changes)),
                    )
                    .child(count);

                let collapsed_agents: Vec<(TerminalId, AgentIconKind, Option<AgentStatus>)> = if project.collapsed && !sleeping {
                    agents
                        .iter()
                        .filter_map(|id| {
                            let terminal = self.store.position(id).and_then(|row| self.store.get(row));
                            let kind = agent_icon_kind(terminal, terminal.and_then(|terminal| terminal.status.as_ref()));
                            if kind == AgentIconKind::Terminal {
                                return None;
                            }
                            Some((id.clone(), kind, terminal.and_then(|terminal| terminal.status.clone())))
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                let agent_strip = if collapsed_agents.is_empty() {
                    None
                } else {
                    let mut strip = div()
                        .w_full()
                        .h(px(SIDEBAR_PROJECT_AGENT_HEIGHT))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(8.0))
                        .pl(px(row_padding + 48.0))
                        .pr(px(15.0))
                        .overflow_hidden();
                    for (terminal_id, kind, status) in collapsed_agents {
                        let address = terminal_id.as_str().to_owned();
                        let selector = format!("project-agent-{project_id}-{address}");
                        let selector_for_debug = selector.clone();
                        let status_selector = format!("project-agent-status-{project_id}-{address}");
                        let status_selector_for_debug = status_selector.clone();
                        strip = strip.child(
                            div()
                                .id(SharedString::from(selector))
                                .debug_selector(move || selector_for_debug.clone())
                                .flex()
                                .flex_none()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap(px(2.0))
                                .w(px(18.0))
                                .rounded(px(4.0))
                                .cursor_pointer()
                                .hover(|style| style.bg(color(observed::SIDEBAR_HOVER)))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.open_terminal(TerminalId::new(address.clone()), window, cx);
                                }))
                                .child(div().h(px(16.0)).flex().items_center().justify_center().child(agent_icon_element(kind)))
                                .child(
                                    div()
                                        .debug_selector(move || status_selector_for_debug.clone())
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(status_dot_sized(status.as_ref(), 7.0)),
                                ),
                        );
                    }
                    Some(strip)
                };

                let hover_name = project.name.clone();
                let hover_path = project.path.clone();
                let hover_id = project.id.clone();
                let hover_sleeping = sleeping;
                let hover_is_github = info.as_ref().is_some_and(|info| info.github);
                let hover_links = self.project_links.get(&project_id).map(|entry| entry.state.clone());
                let hover_expanded = self.project_links_expanded.clone();
                let hover_show_all = self.project_links_show_all.clone();
                let hover_shell = cx.weak_entity();
                let menu_project = project_id.clone();
                let row_selector = format!("project-row-{project_id}");
                let drag_project_id = project.id.clone();
                let drag_label = project.name.clone();
                let can_drop_project_id = project.id.clone();
                let drop_target_id = project.id.clone();
                let row = div()
                    .id(SharedString::from(format!("project-{project_id}")))
                    .w_full()
                    .flex()
                    .flex_none()
                    .flex_col()
                    .cursor_pointer()
                    .hover(|style| style.bg(color(observed::SURFACE_HOVER)))
                    .on_click(on_select)
                    .child(header)
                    .when_some(agent_strip, |row, strip| row.child(strip))
                    .debug_selector(move || row_selector.clone())
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.open_project_menu(&menu_project, event.position.x, event.position.y, cx);
                        }),
                    )
                    .on_drag(ProjectDrag { project_id: drag_project_id, label: drag_label }, |drag: &ProjectDrag, offset, _, cx| {
                        cx.new(|_| SidebarDragPreview {
                            label: drag.label.clone(),
                            offset,
                            folder: false,
                        })
                    })
                    .can_drop(move |drag, _, _| drag
                        .downcast_ref::<ProjectDrag>()
                        .is_some_and(|project| project.project_id != can_drop_project_id))
                    .drag_over::<ProjectDrag>(|style, _, _, _| style.bg(color(observed::SURFACE_SELECTED)))
                    .on_drop::<ProjectDrag>(cx.listener(move |this, drag: &ProjectDrag, window, cx| {
                        this.drag_project_onto_project(&drag.project_id, &drop_target_id, window, cx);
                    }));
                if self.project_menu.is_some() || cx.has_active_drag() {
                    return row.into_any_element();
                }
                let content_id = hover_id.clone();
                let content_path = hover_path.clone();
                let content_shell = hover_shell.clone();
                let open_id = hover_id.clone();
                let open_path = hover_path.clone();
                let open_shell = hover_shell;
                HoverCard::new(SharedString::from(format!("project-hover-{project_id}")))
                    .trigger(row)
                    .anchor(Anchor::LeftCenter)
                    .open_delay(Duration::from_millis(350))
                    .on_open_change(move |open, window, cx| {
                        if *open && hover_is_github {
                            let project_id = open_id.clone();
                            let path = open_path.clone();
                            let _ = open_shell.update(cx, |shell, cx| shell.ensure_project_links(&project_id, &path, window, cx));
                        }
                    })
                    .content(move |_, _, _| {
                        let branch = info
                            .as_ref()
                            .and_then(|info| info.branch.clone())
                            .unwrap_or_else(|| "no git branch".to_owned());
                        let local_branches = info.as_ref().map(|info| info.branches.len()).unwrap_or(0);
                        let changes = info.as_ref().and_then(|info| info.changes.clone());
                        let card_selector = format!("project-hover-card-{content_id}");
                        let hover_debug = card_selector.clone();
                        let mut card = div()
                            .id(SharedString::from(card_selector))
                            .debug_selector(move || hover_debug.clone())
                            .w(px(330.0))
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .p(px(10.0))
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(color(observed::BORDER))
                            .bg(color(observed::SURFACE_STATUS))
                            .shadow_md()
                            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(color(observed::TITLEBAR_TEXT)).child(hover_name))
                            .child(div().text_size(px(11.0)).text_color(color(observed::FILES_TREE_MUTED)).child(content_path.clone()))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(color(observed::FILES_TREE_TEXT))
                                    .child(format!("branch: {branch} \u{b7} {local_branches} local branches")),
                            );
                        if let Some(changes) = changes {
                            let mut summary = div().flex().items_center().gap(px(8.0)).text_size(px(10.5));
                            if changes.files == 0 && changes.added == 0 && changes.deleted == 0 {
                                summary = summary.child(div().text_color(color(observed::FILES_TREE_MUTED)).child("Working tree clean"));
                            } else {
                                summary = summary.child(div().text_color(color(observed::FILES_TREE_TEXT)).child(format!(
                                    "{} changed {}",
                                    changes.files,
                                    if changes.files == 1 { "file" } else { "files" }
                                )));
                                if changes.added > 0 {
                                    summary = summary.child(div().text_color(color(observed::CHANGES_ADDED)).child(format!("+{}", format_diff_stat(changes.added))));
                                }
                                if changes.deleted > 0 {
                                    summary = summary.child(div().text_color(color(observed::CHANGES_DELETED)).child(format!("-{}", format_diff_stat(changes.deleted))));
                                }
                            }
                            if changes.ahead > 0 || changes.behind > 0 {
                                let mut divergence = String::new();
                                if changes.ahead > 0 {
                                    divergence.push_str(&format!("\u{2191}{} ", changes.ahead));
                                }
                                if changes.behind > 0 {
                                    divergence.push_str(&format!("\u{2193}{}", changes.behind));
                                }
                                summary = summary.child(div().text_color(color(observed::FILES_TREE_MUTED)).child(divergence.trim().to_owned()));
                            }
                            card = card.child(summary);
                        }
                        if hover_sleeping {
                            card = card.child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(color(observed::STATUS_WORKING))
                                    .child("Sleeping \u{2014} terminals keep running"),
                            );
                        }
                        if hover_is_github {
                            card = card.child(project_links_panel(
                                &content_id,
                                &content_path,
                                hover_links.clone(),
                                &hover_expanded,
                                &hover_show_all,
                                &content_shell,
                            ));
                        }
                        card
                    })
                    .into_any_element()
            }
            SidebarRow::CardTop { space_id, project_id, terminals } => self.sidebar_card_top(&space_id, &project_id, &terminals),
            SidebarRow::CardBottom => div()
                .w_full()
                .h(px(SIDEBAR_CARD_BOTTOM_HEIGHT))
                .px(px(8.0))
                .child(
                    div()
                        .size_full()
                        .bg(color(observed::SIDEBAR_CARD))
                        .border_l_1()
                        .border_r_1()
                        .border_b_1()
                        .border_color(color(observed::SIDEBAR_CARD_BORDER))
                        .rounded_bl(px(10.0))
                        .rounded_br(px(10.0)),
                )
                .into_any_element(),
            SidebarRow::Worktree { space_id, project_id, terminals } => self.sidebar_worktree(&space_id, &project_id, &terminals, cx),
            SidebarRow::Agent { terminal, depth, in_card } => {
                if in_card {
                    self.sidebar_card_agent(&terminal, depth, cx)
                } else {
                    self.sidebar_plain_agent(&terminal, depth, cx)
                }
            }
        }
    }

    fn sidebar_card_top(&self, space_id: &str, project_id: &str, terminals: &[TerminalId]) -> AnyElement {
        let space = self.workspace.space(space_id);
        let project = self.workspace.project(project_id);
        let info = self.space_info.get(space_id).or_else(|| self.project_info.get(project_id));
        let title = space_title(space, project, info);
        let branch = info
            .and_then(|info| info.branch.clone())
            .or_else(|| space.and_then(|space| space.branch.clone()))
            .filter(|branch| !branch.trim().is_empty())
            .or_else(|| space.map(|space| space.folder.clone()))
            .unwrap_or_default();
        let count = terminals.len();
        let agents = if count == 1 { "1 agent".to_owned() } else { format!("{count} agents") };
        let show_branch = !branch.trim().is_empty() && branch.trim() != title;
        let card_height = if show_branch { SIDEBAR_CARD_TOP_HEIGHT } else { SIDEBAR_CARD_TOP_HEIGHT - 20.0 };
        div()
            .w_full()
            .h(px(card_height))
            .px(px(8.0))
            .child(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .bg(color(observed::SIDEBAR_CARD))
                    .border_t_1()
                    .border_l_1()
                    .border_r_1()
                    .border_color(color(observed::SIDEBAR_CARD_BORDER))
                    .rounded_tl(px(10.0))
                    .rounded_tr(px(10.0))
                    .pt(px(5.0))
                    .child(
                        div()
                            .h(px(20.0))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .pl(px(8.0))
                            .pr(px(8.0))
                            .child(icons::icon(icons::BRANCH, 12.0, 12.0, color(observed::BRANCH_ICON)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(color(observed::SIDEBAR_CARD_TITLE))
                                    .child(title),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(48.0))
                                    .h(px(16.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(4.0))
                                    .bg(color(observed::SIDEBAR_CARD_BADGE_BG))
                                    .border_1()
                                    .border_color(color(observed::SIDEBAR_CARD_BADGE_BORDER))
                                    .text_size(px(10.0))
                                    .line_height(relative(1.0))
                                    .text_color(color(observed::SIDEBAR_CARD_BADGE_TEXT))
                                    .child("primary"),
                            ),
                    )
                    .when(show_branch, |card| {
                        card.child(
                            div()
                                .h(px(20.0))
                                .flex()
                                .items_center()
                                .pl(px(28.0))
                                .pr(px(9.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(12.5))
                                        .text_color(color(observed::SIDEBAR_MUTED))
                                        .child(branch),
                                ),
                        )
                    })
                    .child(
                        div()
                            .h(px(24.0))
                            .flex()
                            .items_center()
                            .pl(px(28.0))
                            .pr(px(10.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.5))
                                    .text_color(color(observed::SIDEBAR_SUMMARY))
                                    .child(agents),
                            )
                            .child(icons::icon(icons::CHEVRON_DOWN, 9.0, 5.7, color(observed::SIDEBAR_SUMMARY))),
                    ),
            )
            .into_any_element()
    }

    fn sidebar_card_agent(&mut self, terminal: &TerminalId, depth: usize, cx: &mut Context<Self>) -> AnyElement {
        let address = terminal.as_str().to_owned();
        let data = self.store.position(terminal).and_then(|row| self.store.get(row)).cloned();
        let selected = self.active_terminal().as_deref() == Some(address.as_str());
        let label = data.as_ref().map(|terminal| terminal.label().to_owned()).unwrap_or_else(|| address.clone());
        let status = data.as_ref().and_then(|terminal| terminal.status.clone());
        let kind = agent_icon_kind(data.as_ref(), status.as_ref());
        let right = if let Some((word, _)) = attention(status.as_ref()) {
            let tone = if matches!(status.as_ref().map(|status| &status.state), Some(AgentState::Failed)) {
                color(declared::STATUS_ERROR)
            } else {
                color(observed::SIDEBAR_ATTENTION)
            };
            Some((word.to_owned(), tone, 9.0))
        } else {
            relative_activity(data.as_ref().and_then(|terminal| terminal.activity_ms), now_ms())
                .map(|text| (text, color(observed::SIDEBAR_AGENT_ACTIVITY), 10.0))
        };
        let label_color = if selected {
            color(observed::SIDEBAR_AGENT_SELECTED_TEXT)
        } else {
            match status.as_ref().map(|status| &status.state) {
                Some(AgentState::Working | AgentState::Blocked | AgentState::Failed) => color(observed::SIDEBAR_AGENT_TEXT),
                _ => color(observed::SIDEBAR_AGENT_DONE_TEXT),
            }
        };
        let left = 9.0 + depth as f32 * 14.0;
        div()
            .w_full()
            .h(px(SIDEBAR_CARD_AGENT_HEIGHT))
            .px(px(8.0))
            .child(
                div()
                    .size_full()
                    .flex()
                    .items_start()
                    .bg(color(observed::SIDEBAR_CARD))
                    .border_l_1()
                    .border_r_1()
                    .border_color(color(observed::SIDEBAR_CARD_BORDER))
                    .px(px(5.0))
                    .child(
                        div()
                            .id(SharedString::from(format!("agent-{address}")))
                            .h(px(25.0))
                            .w_full()
                            .flex()
                            .items_center()
                            .rounded(px(4.0))
                            .pl(px(left))
                            .pr(px(9.0))
                            .cursor_pointer()
                            .when(selected, |row| row.bg(color(observed::SURFACE_SELECTED)))
                            .when(!selected, |row| row.hover(|style| style.bg(color(observed::SIDEBAR_HOVER))))
                            .on_click(cx.listener(move |this, _, window, cx| this.open_terminal(TerminalId::new(address.clone()), window, cx)))
                            .child(status_dot(status.as_ref()))
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(17.0))
                                    .ml(px(7.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(agent_icon_element(kind)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .ml(px(6.0))
                                    .truncate()
                                    
                                    .text_color(label_color)
                                    .child(label),
                            )
                            .when_some(right, |row, (text, tone, _size)| {
                                row.child(div().flex_none().ml(px(6.0)).text_color(tone).child(text))
                            }),
                    ),
            )
            .into_any_element()
    }

    fn sidebar_plain_agent(&mut self, terminal: &TerminalId, depth: usize, cx: &mut Context<Self>) -> AnyElement {
        let address = terminal.as_str().to_owned();
        let data = self.store.position(terminal).and_then(|row| self.store.get(row)).cloned();
        let label = data.as_ref().map(|terminal| terminal.label().to_owned()).unwrap_or_else(|| address.clone());
        let status = data.as_ref().and_then(|terminal| terminal.status.clone());
        let subtitle = data
            .as_ref()
            .map(|terminal| {
                let folder = terminal.folder();
                if folder.is_empty() {
                    terminal.status.as_ref().map(|status| status.state.label().to_owned()).unwrap_or_default()
                } else {
                    folder.to_owned()
                }
            })
            .unwrap_or_default();
        let kind = agent_icon_kind(data.as_ref(), status.as_ref());
        let has_icon = kind != AgentIconKind::Terminal;
        let mut leading = div()
            .flex_none()
            .h(px(20.0))
            .mt(px(3.0))
            .flex()
            .items_center()
            .gap(px(7.0))
            .child(status_dot_sized(status.as_ref(), 8.0));
        if has_icon {
            leading = leading
                .child(div().flex_none().w(px(17.0)).flex().items_center().justify_center().child(agent_icon_element(kind)));
        }
        div()
            .id(SharedString::from(format!("agent-{address}")))
            .h(px(SIDEBAR_WORKTREE_HEIGHT))
            .w_full()
            .flex()
            .items_start()
            .pl(px(18.0 + depth as f32 * 12.0))
            .pr(px(10.0))
            .cursor_pointer()
            .hover(|style| style.bg(color(observed::SIDEBAR_HOVER)))
            .on_click(cx.listener(move |this, _, window, cx| this.open_terminal(TerminalId::new(address.clone()), window, cx)))
            .child(leading)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .pl(px(if has_icon { 6.0 } else { 7.0 }))
                    .pt(px(3.0))
                    .child(
                        div()
                            .h(px(20.0))
                            .truncate()
                            .text_color(color(observed::SIDEBAR_WORKTREE_TEXT))
                            .child(label),
                    )
                    .child(
                        div()
                            .mt(px(2.0))
                            .h(px(20.0))
                            .truncate()
                            .text_color(color(observed::SIDEBAR_WORKTREE_BRANCH))
                            .child(subtitle),
                    ),
            )
            .into_any_element()
    }

    fn sidebar_worktree(&mut self, space_id: &str, project_id: &str, _terminals: &[TerminalId], cx: &mut Context<Self>) -> AnyElement {
        let space = self.workspace.space(space_id);
        let project = self.workspace.project(project_id);
        let info = self.space_info.get(space_id).or_else(|| self.project_info.get(project_id));
        let title = space_title(space, project, info);
        let branch = info
            .and_then(|info| info.branch.clone())
            .or_else(|| space.and_then(|space| space.branch.clone()))
            .filter(|branch| !branch.trim().is_empty())
            .or_else(|| space.map(|space| space.folder.clone()))
            .unwrap_or_default();
        let click_space = space_id.to_owned();
        div()
            .id(SharedString::from(format!("worktree-{space_id}")))
            .h(px(SIDEBAR_WORKTREE_HEIGHT))
            .w_full()
            .flex()
            .items_start()
            .pl(px(14.0))
            .pr(px(10.0))
            .cursor_pointer()
            .hover(|style| style.bg(color(observed::SIDEBAR_HOVER)))
            .on_click(cx.listener(move |this, _, window, cx| this.select_space(&click_space, window, cx)))
            .child(
                div()
                    .flex_none()
                    .mt(px(3.0))
                    .h(px(20.0))
                    .flex()
                    .items_center()
                    .child(icons::icon(icons::BRANCH, 14.0, 14.0, color(observed::BRANCH_ICON))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .pl(px(7.0))
                    .pt(px(3.0))
                    .child(
                        div()
                            .h(px(20.0))
                            .truncate()
                            .text_color(color(observed::SIDEBAR_WORKTREE_TEXT))
                            .child(title),
                    )
                    .child(
                        div()
                            .mt(px(2.0))
                            .h(px(20.0))
                            .truncate()
                            .text_color(color(observed::SIDEBAR_WORKTREE_BRANCH))
                            .child(branch),
                    ),
            )
            .into_any_element()
    }

    fn tab_label(&self, tab: &Tab) -> String {
        if let Some(terminal) = tab.focused_terminal()
            && let Some(row) = self.store.position(&TerminalId::new(terminal.clone()))
            && let Some(terminal) = self.store.get(row)
        {
            let label = terminal.label();
            if !label.trim().is_empty() {
                return label.to_owned();
            }
        }
        if !tab.name.trim().is_empty() {
            return tab.name.clone();
        }
        tab.focused_terminal().unwrap_or_else(|| tab.pane_ids().first().cloned().unwrap_or_default())
    }

    fn tab_attention(&self, tab: &Tab) -> Option<sasori_domain::AgentStatus> {
        tab.terminals().into_iter().find_map(|address| self.store.position(&TerminalId::new(address)).and_then(|row| self.store.get(row)).and_then(|terminal| terminal.status.clone()))
    }

    fn window_controls() -> Stateful<Div> {
        let control = |id: &'static str,
                       icon: &'static [u8],
                       area: WindowControlArea,
                       close: bool| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w(px(46.0))
                .h_full()
                .window_control_area(area)
                .hover(move |style| {
                    style.bg(color(if close { observed::WINDOW_CLOSE_HOVER } else { observed::WINDOW_CONTROL_HOVER }))
                })
                .child(icons::icon(icon, 10.0, 10.0, color(observed::WINDOW_CONTROL_ICON)))
        };
        div()
            .id("window-controls")
            .debug_selector(|| "window-controls".to_owned())
            .flex()
            .flex_none()
            .items_center()
            .h_full()
            .bg(color(observed::TITLEBAR_CONTROLS))
            .child(control("window-minimize", icons::WIN_MINIMIZE, WindowControlArea::Min, false))
            .child(control("window-maximize", icons::WIN_MAXIMIZE, WindowControlArea::Max, false))
            .child(control("window-close", icons::WIN_CLOSE, WindowControlArea::Close, true))
    }

    fn changes_center_tab(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let active = self.changes.center_open;
        div()
            .id("tab-uncommitted-changes")
            .debug_selector(|| "tab-uncommitted-changes".to_owned())
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .min_w(px(160.0))
            .max_w(px(226.0))
            .h_full()
            .px(px(12.0))
            .cursor_pointer()
            .bg(color(if active { observed::TAB_ACTIVE_BG } else { observed::TAB_BAR_BG }))
            .border_b_2()
            .border_color(color(if active { observed::TAB_ACTIVE_INDICATOR } else { observed::TAB_BAR_BG }))
            .hover(|style| style.bg(color(if active { observed::TAB_ACTIVE_BG } else { observed::SURFACE_HOVER })))
            .on_click(cx.listener(|this, _, _, cx| {
                this.changes.center_open = true;
                this.changes.tab = ChangesTab::Changes;
                cx.notify();
            }))
            .child(icons::icon(
                icons::BRANCH,
                12.0,
                14.0,
                color(if active { observed::TAB_ACTIVE_TEXT } else { observed::TAB_TEXT }),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                    .text_color(color(if active { observed::TAB_ACTIVE_TEXT } else { observed::TAB_TEXT }))
                    .child("Uncommitted changes"),
            )
            .child(
                div()
                    .id("tab-uncommitted-close")
                    .debug_selector(|| "tab-uncommitted-close".to_owned())
                    .flex_none()
                    .w(px(16.0))
                    .h(px(16.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(3.0))
                    .text_size(px(13.0))
                    .line_height(relative(1.0))
                    .text_color(color(if active { observed::TAB_ACTIVE_TEXT } else { observed::PANE_CONTROL }))
                    .hover(|style| style.bg(color(observed::SURFACE_SELECTED)).text_color(color(declared::TEXT_PRIMARY)))
                    .cursor_pointer()
                    .child("x")
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.changes.center_open = false;
                        this.focus_active_terminal(window, cx);
                        if this.workspace.active_terminal().is_none() {
                            this.restore_root_focus(window, cx);
                        }
                        cx.notify();
                    })),
            )
    }

    fn tab_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Some(space) = self.workspace.active_space_ref().cloned() else {
            let mut bar = div()
                .flex()
                .flex_none()
                .items_center()
                .h(px(TAB_BAR_HEIGHT))
                .bg(color(observed::TAB_BAR_BG))
                .border_b_1()
                .border_color(color(observed::BORDER));
            if self.sidebar_collapsed {
                bar = bar.child(self.tab_bar_sidebar_toggle(cx));
            }
            return bar
                .child(div().flex_1().h_full().window_control_area(WindowControlArea::Drag))
                .child(Self::window_controls());
        };
        let changes_center_open = self.changes.center_open;
        let tabs: Vec<(usize, String, AgentIconKind, bool, Option<sasori_domain::AgentStatus>)> = space
            .tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| {
                let data = tab
                    .focused_terminal()
                    .and_then(|address| self.store.position(&TerminalId::new(address)).and_then(|row| self.store.get(row)));
                let status = data.and_then(|terminal| terminal.status.clone()).or_else(|| self.tab_attention(tab));
                let kind = agent_icon_kind(data, status.as_ref());
                let label = self.tab_label(tab);
                let label = match status.as_ref().map(|status| &status.state) {
                    Some(AgentState::Blocked) => format!("{label} · blocked"),
                    Some(AgentState::Failed) => format!("{label} · error"),
                    _ => label,
                };
                (index, label, kind, !changes_center_open && space.active_tab.as_deref() == Some(tab.id.as_str()), status)
            })
            .collect();
        let can_create = self.can_create();
        let add_tab = move |cx: &mut Context<Self>| {
            let enabled = can_create;
            div()
                .id("new-tab")
                .debug_selector(|| "new-tab".to_owned())
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w(px(28.0))
                .h_full()
                .rounded(px(4.0))
                .text_size(px(17.0))
                .line_height(relative(1.0))
                .text_color(color(if enabled { observed::PANE_CONTROL } else { observed::TEXT_MUTED }))
                .when(enabled, |button| {
                    button
                        .cursor_pointer()
                        .hover(|style| style.bg(color(observed::SURFACE_HOVER)))
                        .on_click(cx.listener(|this, _, window, cx| this.new_terminal(window, cx)))
                })
                .child("+")
        };
        if tabs.is_empty() {
            let mut bar = div()
                .flex()
                .flex_none()
                .items_stretch()
                .h(px(TAB_BAR_HEIGHT))
                .bg(color(observed::TAB_BAR_BG))
                .border_b_1()
                .border_color(color(observed::BORDER));
            if self.sidebar_collapsed {
                bar = bar.child(self.tab_bar_sidebar_toggle(cx));
            }
            if self.changes.center_open {
                bar = bar.child(self.changes_center_tab(cx));
            }
            return bar
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .items_center()
                        .pl(px(12.0))
                        .window_control_area(WindowControlArea::Drag)
                        .text_color(color(observed::TAB_TEXT))
                        .child("No tabs in this space"),
                )
                .child(self.open_with_selector(cx))
                .child(add_tab(cx))
                .child(Self::window_controls());
        }
        let viewport = window.viewport_size().width.as_f32();
        let files_width = if self.files_panel_visible(viewport) { self.inspector_width(viewport) } else { 0.0 };
        let editor_width = if self.editor_panel_visible(viewport) { self.editor_panel_width(viewport) } else { 0.0 };
        let sidebar_width = if self.sidebar_collapsed { 0.0 } else { self.sidebar_width(viewport) };
        let sidebar_toggle_width = if self.sidebar_collapsed { 36.0 } else { 0.0 };
        let changes_width = if changes_center_open { 160.0 } else { 0.0 };
        // Open with + new tab + the three window controls stay pinned on the
        // right, so reserve them before deciding how many tabs fit.
        let right_controls_width = 86.0 + 28.0 + 138.0 + 8.0;
        let available = (viewport
            - sidebar_width
            - editor_width
            - files_width
            - sidebar_toggle_width
            - changes_width
            - right_controls_width)
            .max(118.0);
        let capacity = ((available / 148.0).floor() as usize).max(1);
        let active_index = tabs.iter().find(|(_, _, _, active, _)| *active).map(|(index, _, _, _, _)| *index);
        let (visible, overflow) = tab_overflow_window(tabs.len(), active_index, capacity);
        let visible_count = visible.len();
        let space_id = space.id.clone();
        let mut bar = div()
            .flex()
            .flex_none()
            .items_stretch()
            .h(px(TAB_BAR_HEIGHT))
            .bg(color(observed::TAB_BAR_BG))
            .border_b_1()
            .border_color(color(observed::BORDER));
        if self.sidebar_collapsed {
            bar = bar.child(self.tab_bar_sidebar_toggle(cx));
        }
        for index in visible {
            let Some((_, label, kind, active, _status)) = tabs.get(index).cloned() else { continue };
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
                    .gap(px(6.0))
                    .min_w(px(118.0))
                    .max_w(px(226.0))
                    .h_full()
                    .px(px(12.0))
                    .cursor_pointer()
                    .bg(color(if active { observed::TAB_ACTIVE_BG } else { observed::TAB_BAR_BG }))
                    .border_b_2()
                    .border_color(color(if active { observed::TAB_ACTIVE_INDICATOR } else { observed::TAB_BAR_BG }))
                    .hover(|style| style.bg(color(if active { observed::TAB_ACTIVE_BG } else { observed::SURFACE_HOVER })))
                    .on_click(cx.listener(move |this, _, window, cx| this.select_tab(&space_for_select, &tab_id, window, cx)))
                    .child(
                        div()
                            .flex_none()
                            .w(px(14.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(agent_icon_element(kind)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            
                            .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                            .text_color(color(if active {
                                observed::TAB_ACTIVE_TEXT
                            } else if kind == AgentIconKind::Terminal {
                                observed::TAB_TERMINAL_TEXT
                            } else {
                                observed::TAB_TEXT
                            }))
                            .child(label),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("tab-close-{tab_for_close}")))
                            .flex_none()
                            .w(px(16.0))
                            .h(px(16.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(3.0))
                            .text_size(px(13.0))
                            .line_height(relative(1.0))
                            .text_color(color(if active { observed::TAB_ACTIVE_TEXT } else { observed::PANE_CONTROL }))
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
        if changes_center_open {
            bar = bar.child(self.changes_center_tab(cx));
        }
        if overflow {
            let hidden = tabs.len().saturating_sub(visible_count);
            bar = bar.child(button(
                "tabs-overflow",
                format!("More ({hidden})"),
                true,
                cx.listener(|this, _, _, cx| {
                    this.tab_menu_open = !this.tab_menu_open;
                    cx.notify();
                }),
            ));
        }
        bar.child(div().flex_1().min_w_0().h_full().window_control_area(WindowControlArea::Drag))
            .child(self.open_with_selector(cx))
            .child(add_tab(cx))
            .child(Self::window_controls())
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
            .right(px(self.files_panel_width() + 8.0))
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
            let active = !self.changes.center_open && space.active_tab.as_deref() == Some(tab.id.as_str());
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

    fn pane_view(
        &mut self,
        space_id: &str,
        tab_id: &str,
        pane_id: &str,
        terminal: &str,
        focused: bool,
        reserve_files_button: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let data = self.store.position(&TerminalId::new(terminal)).and_then(|row| self.store.get(row)).cloned();
        let label = data.as_ref().map(|t| t.label().to_owned()).unwrap_or_else(|| terminal.to_owned());
        let status = data.as_ref().and_then(|t| t.status.clone());
        let kind = agent_icon_kind(data.as_ref(), status.as_ref());
        let program = data
            .as_ref()
            .map(|terminal| terminal.program.trim())
            .filter(|program| !program.is_empty() && !program.eq_ignore_ascii_case(&label))
            .map(|program| {
                let stem = program.strip_suffix(".exe").or_else(|| program.strip_suffix(".EXE")).unwrap_or(program);
                if stem.eq_ignore_ascii_case("pwsh") || stem.eq_ignore_ascii_case("powershell") {
                    "PowerShell".to_owned()
                } else {
                    stem.to_owned()
                }
            })
            .filter(|program| !program.eq_ignore_ascii_case(&label));
        let title = match program {
            Some(program) => format!("{label} · {program}"),
            None => label.clone(),
        };
        let title_color = if focused && kind == AgentIconKind::Claude {
            color(observed::PANE_CLAUDE_TITLE)
        } else if focused {
            color(observed::PANE_TITLE_ACTIVE)
        } else {
            color(observed::PANE_TITLE)
        };
        let space_for_focus = space_id.to_owned();
        let tab_for_focus = tab_id.to_owned();
        let pane_for_focus = pane_id.to_owned();
        let space_r = space_id.to_owned();
        let tab_r = tab_id.to_owned();
        let pane_r = pane_id.to_owned();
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
        let control = |id: String, icon: &'static [u8], size: f32| {
            let debug = id.clone();
            div()
                .id(SharedString::from(id))
                .debug_selector(move || debug.clone())
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(24.0))
                .rounded(px(4.0))
                .cursor_pointer()
                .hover(|style| style.bg(color(observed::PANE_CONTROL_HOVER)))
                .child(icons::icon(icon, size, size, color(observed::PANE_CONTROL)))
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
            .border_color(color(observed::BORDER))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| this.focus_pane(&space_for_focus, &tab_for_focus, &pane_for_focus, window, cx)))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(5.0))
                    .h(px(theme::HEADER_HEIGHT))
                    .pl(px(14.0))
                    .pr(px(if reserve_files_button { 10.0 + FILES_REOPEN_RESERVED_RIGHT } else { 10.0 }))
                    .bg(color(observed::PANE_HEADING))
                    .border_b_1()
                    .border_color(color(observed::BORDER))
                    .child(
                        div()
                            .flex_none()
                            .w(px(14.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(agent_icon_element(kind)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(title_color)
                            .child(title),
                    )
                    .child(
                        control(format!("pane-split-right-{pane_id}"), icons::PANE_SPLIT, 12.0).on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.focus_pane(&space_r, &tab_r, &pane_r, window, cx);
                            this.split_active(SplitAxis::Row, false, window, cx);
                        })),
                    )
                    .child(
                        control(format!("pane-more-{pane_id}"), icons::PANE_MORE, 12.0).on_click(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_palette(window, cx);
                        })),
                    )
                    .child(
                        control(format!("pane-close-{pane_id}"), icons::WIN_CLOSE, 10.0).on_click(cx.listener(move |this, _, window, cx| {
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

    fn render_pane_node(
        &mut self,
        space_id: &str,
        tab_id: &str,
        node: &PaneNode,
        focused: Option<&str>,
        reserve_files_button: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match node {
            PaneNode::Pane { id, terminal } => {
                self.pane_view(space_id, tab_id, id, terminal, focused == Some(id.as_str()), reserve_files_button, cx)
            }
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
                    let child_reserve = if is_row { reserve_files_button && index + 1 == count } else { reserve_files_button };
                    let pane = self.render_pane_node(space_id, tab_id, child, focused, child_reserve, cx);
                    container = container.child(div().flex_grow(weight).min_w_0().min_h_0().flex().child(pane));
                    if index + 1 < count {
                        let split_id = match node {
                            PaneNode::Split { id, .. } => id.clone(),
                            PaneNode::Pane { .. } => String::new(),
                        };
                        let space_for_drag = space_id.to_owned();
                        let tab_for_drag = tab_id.to_owned();
                        // A 7 px hit area over a 3 px line, with 2 px overlapping each
                        // neighbor so the visible layout keeps the 3 px divider.
                        let group = SharedString::from(format!("split-divider-{space_id}-{tab_id}-{split_id}-{index}"));
                        let line_group = group.clone();
                        let line = if is_row {
                            div()
                                .flex_none()
                                .w(px(3.0))
                                .h_full()
                                .mx_auto()
                                .bg(color(observed::BORDER))
                                .group_hover(line_group, |style| style.bg(color(observed::RESIZE_HANDLE)))
                        } else {
                            div()
                                .flex_none()
                                .h(px(3.0))
                                .w_full()
                                .my_auto()
                                .bg(color(observed::BORDER))
                                .group_hover(line_group, |style| style.bg(color(observed::RESIZE_HANDLE)))
                        };
                        let mut divider = if is_row {
                            div()
                                .group(group)
                                .id(("split-divider", index))
                                .flex()
                                .flex_none()
                                .w(px(7.0))
                                .h_full()
                                .ml(px(-2.0))
                                .mr(px(-2.0))
                                .cursor_col_resize()
                                .child(line)
                        } else {
                            div()
                                .group(group)
                                .id(("split-divider", index))
                                .flex()
                                .flex_col()
                                .flex_none()
                                .h(px(7.0))
                                .w_full()
                                .mt(px(-2.0))
                                .mb(px(-2.0))
                                .cursor_row_resize()
                                .child(line)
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
        let viewport = window.viewport_size().width.as_f32();
        let editor_visible = self.editor_panel_visible(viewport);
        let files_visible = self.files_panel_visible(viewport);
        let reserve_files_button = !self.workspace.files_visible && !editor_visible;
        let center: AnyElement = if self.active_project_sleeping() {
            let name = self
                .active_project_id()
                .and_then(|id| self.workspace.project(&id).map(|project| project.name.clone()))
                .unwrap_or_else(|| "Project".to_owned());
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
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(color(observed::FILES_TITLE)).child(format!("{name} is sleeping.")))
                .child(div().child("Terminals keep running in herdr-core. Wake the project to show them again."))
                .child(button("wake-project", "Wake project", true, cx.listener(|this, _, window, cx| this.toggle_sleep_active(window, cx))))
                .into_any_element()
        } else if self.changes.center_open {
            self.changes_diff_view(window, cx)
        } else if let Some((space, tab)) = active {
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
                .child(self.render_pane_node(&space.id, &tab.id, &shown, focused.as_deref(), reserve_files_button, cx))
                .into_any_element()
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
                .child(div().child("Add a project folder with + or start a terminal with Ctrl+Shift+T."))
                .child(button("empty-new-terminal", "New terminal", self.can_create(), cx.listener(|this, _, window, cx| this.new_terminal(window, cx))))
                .into_any_element()
        };
        if files_visible {
            self.sync_files_panel(window, cx);
        }
        let mut body = div().flex().flex_1().min_h_0().min_w_0().relative().child(center);
        if editor_visible {
            body = body.child(self.open_file_panel(window, cx));
        }
        if files_visible {
            if let Some(panel) = self.files_panel(window, cx) {
                body = body.child(panel);
            }
        } else if !self.workspace.files_visible {
            body = body.child(self.show_files_button(cx));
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
                    .child(div().flex_none().text_color(color(observed::TEXT_MUTED)).child(command.shortcut())),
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
                .bg(scrim())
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
            Prompt::Text(prompt) => {
                let input = prompt.input.clone();
                let error = prompt.error.clone();
                let title = prompt.title;
                let description = prompt.description.clone();
                Some(
                    div()
                        .id("text-prompt-overlay")
                        .absolute()
                        .size_full()
                        .top_0()
                        .left_0()
                        .flex()
                        .flex_col()
                        .items_center()
                        .pt(px(120.0))
                        .bg(scrim())
                        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close_prompt(window, cx)))
                        .child(
                            div()
                                .id("text-prompt")
                                .debug_selector(|| "text-prompt".to_owned())
                                .w(px(420.0))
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
                                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                                .child(div().text_size(px(12.0)).text_color(color(observed::TEXT_MUTED)).child(description))
                                .child(
                                    div()
                                        .id("text-prompt-input")
                                        .debug_selector(|| "text-prompt-input".to_owned())
                                        .flex()
                                        .items_center()
                                        .px_2()
                                        .py_1()
                                        .rounded(px(declared::RADIUS_CONTROL))
                                        .border_1()
                                        .border_color(color(if error.is_some() { observed::FILES_ERROR } else { observed::BORDER }))
                                        .bg(color(observed::SURFACE_TERMINAL))
                                        .child(Input::new(&input)),
                                )
                                .children(error.map(|error| div().text_color(color(declared::STATUS_ERROR)).child(error)))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_end()
                                        .gap_2()
                                        .child(button("text-prompt-cancel", "Cancel", true, cx.listener(|this, _, window, cx| this.close_prompt(window, cx))))
                                        .child(button(
                                            "text-prompt-confirm",
                                            "Save",
                                            true,
                                            cx.listener(|this, _, window, cx| this.submit_text_prompt(window, cx)),
                                        )),
                                ),
                        )
                        .into_any_element(),
                )
            }
            Prompt::FilesName(files_prompt) => {
                let input = files_prompt.input.clone();
                let error = files_prompt.error.clone();
                let kind = files_prompt.kind.clone();
                let (title, description, confirm_label) = match &kind {
                    FilesNameKind::NewFile { dir } => (
                        "New file",
                        if dir.is_empty() { "Create an empty file in the project root.".to_owned() } else { format!("Create an empty file in {dir}.") },
                        "Create",
                    ),
                    FilesNameKind::NewFolder { dir } => (
                        "New folder",
                        if dir.is_empty() { "Create a folder in the project root.".to_owned() } else { format!("Create a folder in {dir}.") },
                        "Create",
                    ),
                    FilesNameKind::Rename { .. } => ("Rename", "Enter the new name for this item.".to_owned(), "Rename"),
                };
                Some(
                    div()
                        .id("files-name-overlay")
                        .absolute()
                        .size_full()
                        .top_0()
                        .left_0()
                        .flex()
                        .flex_col()
                        .items_center()
                        .pt(px(120.0))
                        .bg(scrim())
                        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close_prompt(window, cx)))
                        .child(
                            div()
                                .id("files-name-prompt")
                                .debug_selector(|| "files-name-prompt".to_owned())
                                .w(px(420.0))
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
                                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                                .child(div().text_size(px(12.0)).text_color(color(observed::TEXT_MUTED)).child(description))
                                .child(
                                    div()
                                        .id("files-name-input")
                                        .debug_selector(|| "files-name-input".to_owned())
                                        .flex()
                                        .items_center()
                                        .px_2()
                                        .py_1()
                                        .rounded(px(declared::RADIUS_CONTROL))
                                        .border_1()
                                        .border_color(color(if error.is_some() { observed::FILES_ERROR } else { observed::BORDER }))
                                        .bg(color(observed::SURFACE_TERMINAL))
                                        .child(Input::new(&input)),
                                )
                                .children(error.map(|error| div().text_color(color(declared::STATUS_ERROR)).child(error)))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_end()
                                        .gap_2()
                                        .child(button("files-name-cancel", "Cancel", true, cx.listener(|this, _, window, cx| this.close_prompt(window, cx))))
                                        .child(button(
                                            "files-name-confirm",
                                            confirm_label,
                                            true,
                                            cx.listener(|this, _, window, cx| this.submit_files_name_prompt(window, cx)),
                                        )),
                                ),
                        )
                        .into_any_element(),
                )
            }
            Prompt::DeleteFile { rel, name, is_dir } => {
                let rel = rel.clone();
                let name = name.clone();
                let is_dir = *is_dir;
                Some(
                    div()
                        .id("delete-overlay")
                        .absolute()
                        .size_full()
                        .top_0()
                        .left_0()
                        .flex()
                        .flex_col()
                        .items_center()
                        .pt(px(120.0))
                        .bg(scrim())
                        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close_prompt(window, cx)))
                        .child(
                            div()
                                .id("delete-prompt")
                                .debug_selector(|| "delete-prompt".to_owned())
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
                                .child(div().font_weight(FontWeight::SEMIBOLD).child(if is_dir { "Delete folder?" } else { "Delete file?" }))
                                .child(
                                    div()
                                        .text_color(color(observed::TEXT_SECONDARY))
                                        .child(if is_dir {
                                            format!("Delete {name} and everything inside it? This can't be undone.")
                                        } else {
                                            format!("Delete {name}? This can't be undone.")
                                        }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_end()
                                        .gap_2()
                                        .child(button("delete-cancel", "Cancel", true, cx.listener(|this, _, window, cx| this.close_prompt(window, cx))))
                                        .child(button(
                                            "delete-confirm",
                                            "Delete",
                                            true,
                                            cx.listener(move |this, _, window, cx| this.confirm_delete_file(rel.clone(), name.clone(), window, cx)),
                                        )),
                                ),
                        )
                        .into_any_element(),
                )
            }
            Prompt::CloseFolder(confirm) => {
                let confirm = confirm.clone();
                let count = confirm.project_ids.len();
                let description = match count {
                    0 => format!("Close folder {}? It has no projects inside.", confirm.folder_name),
                    1 => format!("Close folder {} and its 1 project? This ends its terminal in herdr-core:", confirm.folder_name),
                    count => format!("Close folder {} and its {count} projects? This ends their terminals in herdr-core:", confirm.folder_name),
                };
                Some(
                    div()
                        .id("close-folder-overlay")
                        .absolute()
                        .size_full()
                        .top_0()
                        .left_0()
                        .flex()
                        .flex_col()
                        .items_center()
                        .pt(px(120.0))
                        .bg(scrim())
                        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close_prompt(window, cx)))
                        .child(
                            div()
                                .id("close-folder-prompt")
                                .debug_selector(|| "close-folder-prompt".to_owned())
                                .w(px(440.0))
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
                                .child(div().font_weight(FontWeight::SEMIBOLD).child("Close folder?"))
                                .child(div().text_color(color(observed::TEXT_SECONDARY)).child(description))
                                .children((!confirm.project_names.is_empty()).then(|| {
                                    div().flex().flex_col().gap_1().children(
                                        confirm
                                            .project_names
                                            .iter()
                                            .map(|name| div().text_color(color(declared::TEXT_PRIMARY)).child(format!("\u{2022} {name}"))),
                                    )
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_end()
                                        .gap_2()
                                        .child(button("close-folder-cancel", "Cancel", true, cx.listener(|this, _, window, cx| this.close_prompt(window, cx))))
                                        .child(button(
                                            "close-folder-confirm",
                                            "Close folder",
                                            true,
                                            cx.listener(move |this, _, window, cx| this.confirm_close_folder(confirm.clone(), window, cx)),
                                        )),
                                ),
                        )
                        .into_any_element(),
                )
            }
            Prompt::DiscardFile { name, action } => {
                let name = name.clone();
                let action = action.clone();
                Some(
                    div()
                        .id("discard-prompt-overlay")
                        .absolute()
                        .size_full()
                        .top_0()
                        .left_0()
                        .flex()
                        .flex_col()
                        .items_center()
                        .pt(px(120.0))
                        .bg(scrim())
                        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close_prompt(window, cx)))
                        .child(
                            div()
                                .id("discard-prompt")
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
                                .child(div().font_weight(FontWeight::SEMIBOLD).child("Discard unsaved changes?"))
                                .child(
                                    div()
                                        .text_color(color(observed::TEXT_SECONDARY))
                                        .child(format!("{name} has changes that haven't been saved.")),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_end()
                                        .gap_2()
                                        .child(button("discard-cancel", "Cancel", true, cx.listener(|this, _, window, cx| this.close_prompt(window, cx))))
                                        .child(button(
                                            "discard-confirm",
                                            "Discard",
                                            true,
                                            cx.listener(move |this, _, window, cx| this.confirm_discard_file(action.clone(), window, cx)),
                                        )),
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
                        .bg(scrim())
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

    fn tool_frame(&self, id: &'static str, title: &'static str, width: f32, body: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let selector = format!("tool-{id}");
        div()
            .id("tool-overlay")
            .debug_selector(|| "tool-overlay".to_owned())
            .absolute()
            .size_full()
            .top_0()
            .left_0()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(72.0))
            .bg(scrim())
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close_tool(window, cx)))
            .child(
                div()
                    .id(SharedString::from(format!("tool-panel-{id}")))
                    .debug_selector(move || selector.clone())
                    .w(px(width))
                    .max_h(px(620.0))
                    .flex()
                    .flex_col()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(color(observed::BORDER))
                    .bg(color(observed::SURFACE_STATUS))
                    .shadow_lg()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_between()
                            .h(px(36.0))
                            .px(px(14.0))
                            .border_b_1()
                            .border_color(color(observed::BORDER))
                            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(color(observed::TITLEBAR_TEXT)).child(title))
                            .child(button("tool-close", "Close", true, cx.listener(|this, _, window, cx| this.close_tool(window, cx)))),
                    )
                    .child(
                        div()
                            .id("tool-body")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .p(px(14.0))
                            .child(body),
                    ),
            )
            .into_any_element()
    }

    fn tool_overlay(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let tool = self.tool.clone()?;
        match tool {
            ToolOverlay::Worktree(dialog) => {
                let input = dialog.input.clone();
                let error = dialog.error.clone();
                let busy = dialog.busy;
                let source = dialog.source;
                let mut sources = div().flex().items_center().gap(px(6.0));
                for candidate in WorktreeSource::ALL.iter().copied() {
                    let active = candidate == source;
                    sources = sources.child(
                        div()
                            .id(SharedString::from(format!("worktree-source-{}", candidate.label())))
                            .debug_selector(move || format!("worktree-source-{}", candidate.label()))
                            .flex_none()
                            .px(px(9.0))
                            .py(px(4.0))
                            .rounded(px(5.0))
                            .border_1()
                            .border_color(color(if active { observed::TAB_ACTIVE_INDICATOR } else { observed::BORDER }))
                            .when(active, |item| item.bg(color(observed::SURFACE_SELECTED)))
                            .when(!active, |item| item.hover(|style| style.bg(color(observed::SURFACE_HOVER))))
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(color(if active { observed::TAB_ACTIVE_TEXT } else { observed::TAB_TEXT }))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(ToolOverlay::Worktree(dialog)) = this.tool.as_mut() {
                                    dialog.source = candidate;
                                    dialog.error = None;
                                    dialog.input.update(cx, |state, cx| state.set_placeholder(candidate.placeholder(), window, cx));
                                }
                                cx.notify();
                            }))
                            .child(candidate.label()),
                    );
                }
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(color(observed::TEXT_MUTED))
                            .child("Create a linked git worktree next to the project checkout. The branch, issue, PR or name decides the new folder and branch."),
                    )
                    .child(sources)
                    .child(
                        div()
                            .id("worktree-input")
                            .debug_selector(|| "worktree-input".to_owned())
                            .flex()
                            .items_center()
                            .h(px(32.0))
                            .px(px(8.0))
                            .rounded(px(5.0))
                            .border_1()
                            .border_color(color(if error.is_some() { observed::FILES_ERROR } else { observed::BORDER }))
                            .bg(color(observed::SURFACE_TERMINAL))
                            .child(Input::new(&input)),
                    )
                    .children(error.map(|error| div().text_size(px(11.5)).text_color(color(declared::STATUS_ERROR)).child(error)))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.0))
                            .child(button("worktree-cancel", "Cancel", true, cx.listener(|this, _, window, cx| this.close_tool(window, cx))))
                            .child(button(
                                "worktree-create",
                                if busy { "Creating\u{2026}" } else { "Create worktree" },
                                !busy,
                                cx.listener(|this, _, window, cx| this.submit_worktree(window, cx)),
                            )),
                    )
                    .into_any_element();
                Some(self.tool_frame("worktree", "New worktree", 520.0, body, cx))
            }
            ToolOverlay::Notes(dialog) => {
                let notes = self.active_notes();
                let selected = dialog.selected.clone();
                let title_input = dialog.title_input.clone();
                let body_input = dialog.body_input.clone();
                let error = dialog.error.clone();
                let busy = dialog.busy;
                let scope = self
                    .active_project_id()
                    .and_then(|id| self.workspace.project(&id).map(|project| project.name.clone()))
                    .unwrap_or_else(|| "No project".to_owned());
                let mut list = div()
                    .id("notes-list")
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap(px(3.0))
                    .w(px(210.0))
                    .max_h(px(340.0))
                    .overflow_y_scroll()
                    .child(button("notes-new", "New note", true, cx.listener(|this, _, window, cx| this.new_note(window, cx))));
                if notes.is_empty() {
                    list = list.child(div().px(px(4.0)).py(px(8.0)).text_size(px(11.5)).text_color(color(observed::FILES_TREE_MUTED)).child("No notes yet."));
                }
                for note in notes {
                    let id = note.id.clone();
                    let is_selected = selected.as_deref() == Some(note.id.as_str());
                    list = list.child(
                        div()
                            .id(SharedString::from(format!("note-row-{}", note.id)))
                            .debug_selector({
                                let selector = format!("note-row-{}", note.id);
                                move || selector.clone()
                            })
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .when(is_selected, |row| row.bg(color(observed::SURFACE_SELECTED)))
                            .when(!is_selected, |row| row.hover(|style| style.bg(color(observed::SURFACE_HOVER))))
                            .on_click(cx.listener(move |this, _, window, cx| this.select_note(&id, window, cx)))
                            .child(
                                div()
                                    .w_full()
                                    .truncate()
                                    .font_weight(if is_selected { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                                    .text_color(color(observed::TAB_ACTIVE_TEXT))
                                    .child(note.display_title()),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .truncate()
                                    .text_size(px(10.5))
                                    .text_color(color(observed::FILES_TREE_MUTED))
                                    .child(if note.body.is_empty() { "Empty note".to_owned() } else { note.body.lines().next().unwrap_or("").to_owned() }),
                            ),
                    );
                }
                let body = div()
                    .flex()
                    .items_start()
                    .gap(px(12.0))
                    .child(list)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(color(observed::FILES_TREE_MUTED))
                                    .child(format!("PROJECT: {scope}")),
                            )
                            .child(
                                div()
                                    .id("notes-title")
                                    .debug_selector(|| "notes-title".to_owned())
                                    .flex()
                                    .items_center()
                                    .h(px(30.0))
                                    .px(px(8.0))
                                    .rounded(px(5.0))
                                    .border_1()
                                    .border_color(color(observed::BORDER))
                                    .bg(color(observed::SURFACE_TERMINAL))
                                    .child(Input::new(&title_input)),
                            )
                            .child(
                                div()
                                    .id("notes-body")
                                    .debug_selector(|| "notes-body".to_owned())
                                    .h(px(240.0))
                                    .overflow_y_scroll()
                                    .p(px(8.0))
                                    .rounded(px(5.0))
                                    .border_1()
                                    .border_color(color(observed::BORDER))
                                    .bg(color(observed::SURFACE_TERMINAL))
                                    .child(div().w_full().child(Textarea::new(&body_input))),
                            )
                            .children(error.map(|error| div().text_size(px(11.5)).text_color(color(declared::STATUS_ERROR)).child(error)))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .gap(px(8.0))
                                    .child(button("notes-delete", "Delete", !busy, cx.listener(|this, _, window, cx| this.delete_note(window, cx))))
                                    .child(button(
                                        "notes-save",
                                        if busy { "Saving\u{2026}" } else { "Save note" },
                                        !busy,
                                        cx.listener(|this, _, window, cx| this.save_note(window, cx)),
                                    )),
                            ),
                    )
                    .into_any_element();
                Some(self.tool_frame("notes", "Notes", 760.0, body, cx))
            }
            ToolOverlay::Github(dialog) => {
                let filter_input = dialog.filter_input.clone();
                let query = dialog.query.trim().to_lowercase();
                let loading = dialog.loading;
                let error = dialog.error.clone();
                let items: Vec<GithubItem> = dialog
                    .items
                    .iter()
                    .filter(|item| {
                        query.is_empty()
                            || item.title.to_lowercase().contains(&query)
                            || item.number.to_string().contains(&query)
                            || item.author.to_lowercase().contains(&query)
                            || (if item.is_pr { "pr pull request" } else { "issue" }).contains(&query)
                    })
                    .cloned()
                    .collect();
                let mut rows = div().id("github-list").flex().flex_col().gap(px(3.0)).max_h(px(400.0)).overflow_y_scroll();
                if loading {
                    rows = rows.child(div().py(px(8.0)).text_color(color(observed::STATUS_WORKING)).child("Loading issues and pull requests\u{2026}"));
                } else if let Some(error) = error {
                    rows = rows.child(div().py(px(8.0)).text_size(px(11.5)).text_color(color(declared::STATUS_ERROR)).child(error));
                } else if items.is_empty() {
                    rows = rows.child(div().py(px(8.0)).text_color(color(observed::FILES_TREE_MUTED)).child("No issues or pull requests."));
                }
                for item in items {
                    let item_for_open = item.clone();
                    let item_for_worktree = item.clone();
                    let selector = format!("github-item-{}", item.number);
                    rows = rows.child(
                        div()
                            .id(SharedString::from(format!("github-row-{}", item.number)))
                            .debug_selector(move || selector.clone())
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(8.0))
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(5.0))
                            .hover(|style| style.bg(color(observed::SURFACE_HOVER)))
                            .child(
                                div()
                                    .flex_none()
                                    .px(px(5.0))
                                    .py(px(1.0))
                                    .rounded(px(3.0))
                                    .bg(color(if item.is_pr { 0x2B3A4A } else { 0x2B3A2D }))
                                    .text_size(px(9.5))
                                    .text_color(color(observed::TAB_TEXT))
                                    .child(if item.is_pr { "PR" } else { "ISSUE" }),
                            )
                            .child(div().flex_none().text_color(color(observed::FILES_TREE_MUTED)).child(format!("#{}", item.number)))
                            .child(
                                div()
                                    .id(SharedString::from(format!("github-title-{}", item.number)))
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .cursor_pointer()
                                    .text_color(color(observed::FILES_TREE_TEXT))
                                    .on_click(cx.listener(move |_, _, _, _| {
                                        if !item_for_open.url.is_empty() {
                                            crate::links::open(&crate::links::Target::Url(item_for_open.url.clone()));
                                        }
                                    }))
                                    .child(item.title.clone()),
                            )
                            .child(div().flex_none().text_size(px(10.5)).text_color(color(observed::FILES_TREE_MUTED)).child(item.state.clone()))
                            .when(!item.author.is_empty(), |row| {
                                row.child(div().flex_none().text_size(px(10.5)).text_color(color(observed::FILES_TREE_MUTED)).child(item.author.clone()))
                            })
                            .child(
                                button("github-worktree", "Worktree", true, cx.listener(move |this, _, window, cx| {
                                    let source = if item_for_worktree.is_pr { WorktreeSource::Pr } else { WorktreeSource::Issue };
                                    let value = format!("#{}", item_for_worktree.number);
                                    this.open_worktree_prefilled(source, &value, window, cx);
                                })),
                            ),
                    );
                }
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("github-filter")
                                    .debug_selector(|| "github-filter".to_owned())
                                    .flex()
                                    .flex_1()
                                    .items_center()
                                    .h(px(30.0))
                                    .px(px(8.0))
                                    .rounded(px(5.0))
                                    .border_1()
                                    .border_color(color(observed::BORDER))
                                    .bg(color(observed::SURFACE_TERMINAL))
                                    .child(Input::new(&filter_input)),
                            )
                            .child(button("github-refresh", "Refresh", !loading, cx.listener(|this, _, window, cx| this.refresh_github(window, cx)))),
                    )
                    .child(rows)
                    .into_any_element();
                Some(self.tool_frame("github", "Issues & pull requests", 640.0, body, cx))
            }
            ToolOverlay::Machines(dialog) => {
                let name_input = dialog.name_input.clone();
                let target_input = dialog.target_input.clone();
                let error = dialog.error.clone();
                let busy = dialog.busy;
                let machines = self.machines.clone();
                let mut list = div().id("machines-list").flex().flex_col().gap(px(4.0)).max_h(px(300.0)).overflow_y_scroll();
                if machines.is_empty() {
                    list = list.child(
                        div()
                            .py(px(6.0))
                            .text_size(px(11.5))
                            .text_color(color(observed::FILES_TREE_MUTED))
                            .child("No remote machines yet. Add one with its SSH target."),
                    );
                }
                for machine in machines {
                    let name_for_rename = machine.name.clone();
                    let name_for_connect = machine.name.clone();
                    let name_for_remove = machine.name.clone();
                    let state = machine.state.clone();
                    let selector = format!("machine-row-{}", machine.name);
                    list = list.child(
                        div()
                            .id(SharedString::from(format!("machine-row-{}", machine.name)))
                            .debug_selector(move || selector.clone())
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(8.0))
                            .px(px(8.0))
                            .py(px(6.0))
                            .rounded(px(5.0))
                            .border_1()
                            .border_color(color(observed::BORDER))
                            .bg(color(observed::SURFACE_TERMINAL))
                            .child(div().flex_none().size(px(7.0)).rounded_full().bg(color(machine.state_tone())))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().truncate().font_weight(FontWeight::SEMIBOLD).text_color(color(observed::TITLEBAR_TEXT)).child(machine.name.clone()))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(10.5))
                                            .text_color(color(observed::FILES_TREE_MUTED))
                                            .child(format!("{} \u{b7} {}", machine.target, if machine.version.is_empty() { &machine.state } else { &machine.version })),
                                    ),
                            )
                            .child(div().flex_none().text_size(px(10.5)).text_color(color(machine.state_tone())).child(state.clone()))
                            .when(state != "connected", |row| {
                                row.child(button("machine-connect", "Connect", !busy, cx.listener(move |this, _, window, cx| {
                                    this.machine_action(&name_for_connect, MachineAction::Connect, window, cx);
                                })))
                            })
                            .child(button("machine-rename", "Rename", !busy, cx.listener(move |this, _, window, cx| {
                                this.open_text_prompt(
                                    TextPromptAction::RenameMachine(name_for_rename.clone()),
                                    "Rename machine",
                                    "Enter the new local name for this remote machine.".to_owned(),
                                    &name_for_rename,
                                    window,
                                    cx,
                                );
                            })))
                            .child(button("machine-remove", "Remove", !busy, cx.listener(move |this, _, window, cx| {
                                this.machine_action(&name_for_remove, MachineAction::Remove, window, cx);
                            }))),
                    );
                }
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(color(observed::TEXT_MUTED))
                            .child("Remote machines are managed by herdr-core. Add an SSH target; terminals on removed machines keep running there."),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("machine-name")
                                    .flex()
                                    .flex_1()
                                    .items_center()
                                    .h(px(30.0))
                                    .px(px(8.0))
                                    .rounded(px(5.0))
                                    .border_1()
                                    .border_color(color(observed::BORDER))
                                    .bg(color(observed::SURFACE_TERMINAL))
                                    .child(Input::new(&name_input)),
                            )
                            .child(
                                div()
                                    .id("machine-target")
                                    .debug_selector(|| "machine-target".to_owned())
                                    .flex()
                                    .flex_1()
                                    .items_center()
                                    .h(px(30.0))
                                    .px(px(8.0))
                                    .rounded(px(5.0))
                                    .border_1()
                                    .border_color(color(observed::BORDER))
                                    .bg(color(observed::SURFACE_TERMINAL))
                                    .child(Input::new(&target_input)),
                            )
                            .child(button(
                                "machines-add",
                                if busy { "Adding\u{2026}" } else { "Add machine" },
                                !busy,
                                cx.listener(|this, _, window, cx| this.submit_add_machine(window, cx)),
                            )),
                    )
                    .children(error.map(|error| div().text_size(px(11.5)).text_color(color(declared::STATUS_ERROR)).child(error)))
                    .child(div().text_size(px(10.5)).font_weight(FontWeight::SEMIBOLD).text_color(color(observed::TEXT_MUTED)).child("REMOTE MACHINES"))
                    .child(list)
                    .into_any_element();
                Some(self.tool_frame("machines", "Machines", 720.0, body, cx))
            }
            ToolOverlay::Organize => {
                let folders = self.workspace.folders.clone();
                let projects = self.workspace.projects.clone();
                let total_folders = folders.len();
                let folder_count = total_folders;
                let mut folder_rows = div().flex().flex_col().gap(px(3.0));
                if folders.is_empty() {
                    folder_rows = folder_rows.child(div().py(px(4.0)).text_size(px(11.5)).text_color(color(observed::FILES_TREE_MUTED)).child("No folders yet."));
                }
                for (index, folder) in folders.iter().enumerate() {
                    let id_up = folder.id.clone();
                    let id_down = folder.id.clone();
                    let id_rename = folder.id.clone();
                    let id_rename_initial = folder.name.clone();
                    let id_delete = folder.id.clone();
                    folder_rows = folder_rows.child(
                        div()
                            .id(SharedString::from(format!("organize-folder-{}", folder.id)))
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(6.0))
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(5.0))
                            .bg(color(observed::SURFACE_TERMINAL))
                            .child(icons::icon(icons::FOLDER, 13.0, 13.0, color(observed::SIDEBAR_ICON)))
                            .child(div().flex_1().min_w_0().truncate().text_color(color(observed::TITLEBAR_TEXT)).child(folder.name.clone()))
                            .child(button("folder-up", "Up", index > 0, cx.listener(move |this, _, window, cx| {
                                if this.workspace.move_folder(&id_up, true) {
                                    this.rebuild_sidebar();
                                    this.persist_workspace(window, cx);
                                }
                                cx.notify();
                            })))
                            .child(button("folder-down", "Down", index + 1 < total_folders, cx.listener(move |this, _, window, cx| {
                                if this.workspace.move_folder(&id_down, false) {
                                    this.rebuild_sidebar();
                                    this.persist_workspace(window, cx);
                                }
                                cx.notify();
                            })))
                            .child(button("folder-rename", "Rename", true, cx.listener(move |this, _, window, cx| {
                                this.open_text_prompt(
                                    TextPromptAction::RenameFolder(id_rename.clone()),
                                    "Rename folder",
                                    "Enter the new folder name.".to_owned(),
                                    &id_rename_initial,
                                    window,
                                    cx,
                                );
                            })))
                            .child(button("folder-delete", "Delete", true, cx.listener(move |this, _, window, cx| {
                                if this.workspace.delete_folder(&id_delete) {
                                    this.rebuild_sidebar();
                                    this.persist_workspace(window, cx);
                                }
                                cx.notify();
                            }))),
                    );
                }
                let total_projects = projects.len();
                let mut project_rows = div().flex().flex_col().gap(px(3.0));
                for (index, project) in projects.iter().enumerate() {
                    let project_id = project.id.clone();
                    let project_id_up = project.id.clone();
                    let project_id_down = project.id.clone();
                    let project_id_folder = project.id.clone();
                    let project_id_sleep = project.id.clone();
                    let sleeping = project.sleeping;
                    let folder_label = project
                        .folder_id
                        .as_deref()
                        .and_then(|id| self.workspace.folders.iter().find(|folder| folder.id == id))
                        .map(|folder| format!("Folder: {}", folder.name))
                        .unwrap_or_else(|| "Folder: none".to_owned());
                    let mut folder_options: Vec<Option<String>> = vec![None];
                    folder_options.extend(self.workspace.folders.iter().map(|folder| Some(folder.id.clone())));
                    let current_folder = project.folder_id.clone();
                    let next_folder = {
                        let pos = folder_options.iter().position(|option| *option == current_folder).unwrap_or(0);
                        folder_options[(pos + 1) % folder_options.len()].clone()
                    };
                    let is_active_project = self.active_project_id().as_deref() == Some(project_id.as_str());
                    project_rows = project_rows.child(
                        div()
                            .id(SharedString::from(format!("organize-project-{}", project.id)))
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(6.0))
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(5.0))
                            .bg(color(observed::SURFACE_TERMINAL))
                            .child(self.project_badge(Some(&project.id), &project.name, 16.0))
                            .child(div().flex_1().min_w_0().truncate().text_color(color(if sleeping { observed::TEXT_MUTED } else { observed::TITLEBAR_TEXT })).child(project.name.clone()))
                            .when(sleeping, |row| row.child(div().flex_none().text_size(px(10.5)).text_color(color(observed::SIDEBAR_MUTED)).child("sleeping")))
                            .child(button("project-folder", folder_label, folder_count > 0, cx.listener(move |this, _, window, cx| {
                                if this.workspace.set_project_folder(&project_id_folder, next_folder.as_deref()) {
                                    this.rebuild_sidebar();
                                    this.persist_workspace(window, cx);
                                }
                                cx.notify();
                            })))
                            .child(button("project-up", "Up", index > 0, cx.listener(move |this, _, window, cx| {
                                if this.workspace.move_project(&project_id_up, true) {
                                    this.rebuild_sidebar();
                                    this.persist_workspace(window, cx);
                                }
                                cx.notify();
                            })))
                            .child(button("project-down", "Down", index + 1 < total_projects, cx.listener(move |this, _, window, cx| {
                                if this.workspace.move_project(&project_id_down, false) {
                                    this.rebuild_sidebar();
                                    this.persist_workspace(window, cx);
                                }
                                cx.notify();
                            })))
                            .child(button(
                                "project-sleep",
                                if sleeping { "Wake" } else { "Sleep" },
                                true,
                                cx.listener(move |this, _, window, cx| {
                                    this.workspace.set_project_sleeping(&project_id_sleep, !sleeping);
                                    this.last_focused_terminal = None;
                                    this.rebuild_sidebar();
                                    this.persist_workspace(window, cx);
                                    this.sync_views(window, cx);
                                    if is_active_project && !sleeping {
                                        this.restore_root_focus(window, cx);
                                    }
                                    cx.notify();
                                }),
                            )),
                    );
                }
                let spaces: Vec<(String, String, String, String)> = self
                    .workspace
                    .spaces
                    .iter()
                    .filter(|space| {
                        !space.folder.trim().is_empty()
                            && space
                                .project_id
                                .as_deref()
                                .and_then(|id| self.workspace.project(id))
                                .is_some_and(|project| {
                                    !project.path.trim().is_empty()
                                        && space.folder.replace('\\', "/").to_lowercase() != project.path.replace('\\', "/").trim_end_matches('/').to_lowercase()
                                })
                    })
                    .map(|space| {
                        let project_path = space
                            .project_id
                            .as_deref()
                            .and_then(|id| self.workspace.project(id))
                            .map(|project| project.path.clone())
                            .unwrap_or_default();
                        (space.id.clone(), space.name.clone(), space.folder.clone(), project_path)
                    })
                    .collect();
                let mut worktree_rows = div().flex().flex_col().gap(px(3.0));
                if spaces.is_empty() {
                    worktree_rows = worktree_rows.child(
                        div()
                            .py(px(4.0))
                            .text_size(px(11.5))
                            .text_color(color(observed::FILES_TREE_MUTED))
                            .child("No linked worktrees or extra spaces yet. Use New worktree or Add space from folder."),
                    );
                }
                for (space_id, name, folder, project_path) in spaces {
                    let space_id_for_button = space_id.clone();
                    let has_tabs = self.workspace.space(&space_id).is_some_and(|space| !space.tabs.is_empty());
                    worktree_rows = worktree_rows.child(
                        div()
                            .id(SharedString::from(format!("organize-space-{space_id}")))
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(6.0))
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(5.0))
                            .bg(color(observed::SURFACE_TERMINAL))
                            .child(icons::icon(icons::BRANCH, 12.0, 12.0, color(observed::BRANCH_ICON)))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().truncate().text_color(color(observed::TITLEBAR_TEXT)).child(name))
                                    .child(div().truncate().text_size(px(10.5)).text_color(color(observed::FILES_TREE_MUTED)).child(folder.clone())),
                            )
                            .child(button("worktree-remove", "Remove worktree", !has_tabs, cx.listener(move |_this, _, window, cx| {
                                if !project_path.trim().is_empty() {
                                    let space_id = space_id_for_button.clone();
                                    let root = project_path.clone();
                                    let folder = folder.clone();
                                    let task = cx.background_executor().spawn(async move { crate::worktrees::remove_worktree(&root, &folder) });
                                    cx.spawn_in(window, async move |this, cx| {
                                        let result = task.await;
                                        let _ = this.update_in(cx, |this, window, cx| {
                                            match result {
                                                Ok(()) => {
                                                    this.workspace.remove_space(&space_id);
                                                    this.last_focused_terminal = None;
                                                    this.rebuild_sidebar();
                                                    this.refresh_project_info(window, cx);
                                                    this.persist_workspace(window, cx);
                                                    this.sync_views(window, cx);
                                                    this.notice = Some("Removed worktree.".into());
                                                }
                                                Err(error) => this.notice = Some(format!("Couldn't remove worktree: {error}").into()),
                                            }
                                            cx.notify();
                                        });
                                    })
                                    .detach();
                                }
                                cx.notify();
                            }))),
                    );
                }
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(11.0)).text_color(color(observed::TEXT_MUTED)).child("FOLDERS"))
                            .child(button("organize-new-folder", "New folder", true, cx.listener(|this, _, window, cx| {
                                this.open_text_prompt(
                                    TextPromptAction::NewFolder,
                                    "New folder",
                                    "Group projects in the sidebar under a folder.".to_owned(),
                                    "",
                                    window,
                                    cx,
                                );
                            }))),
                    )
                    .child(folder_rows)
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(11.0)).text_color(color(observed::TEXT_MUTED)).child("PROJECTS"))
                    .child(project_rows)
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(11.0)).text_color(color(observed::TEXT_MUTED)).child("WORKTREES & EXTRA SPACES"))
                    .child(worktree_rows)
                    .into_any_element();
                Some(self.tool_frame("organize", "Organize sidebar", 680.0, body, cx))
            }
            ToolOverlay::Settings(dialog) => {
                let font_input = dialog.font_size_input.clone();
                let scroll_input = dialog.scroll_input.clone();
                let opacity_input = dialog.opacity_input.clone();
                let error = dialog.error.clone();
                let setting_row = |id: &'static str, label: &'static str, input: Entity<InputState>| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(div().w(px(250.0)).flex_none().text_color(color(observed::FILES_TREE_TEXT)).child(label))
                        .child(
                            div()
                                .id(id)
                                .debug_selector(move || id.to_owned())
                                .flex()
                                .items_center()
                                .w(px(120.0))
                                .h(px(30.0))
                                .px(px(8.0))
                                .rounded(px(5.0))
                                .border_1()
                                .border_color(color(observed::BORDER))
                                .bg(color(observed::SURFACE_TERMINAL))
                                .child(Input::new(&input)),
                        )
                };
                let integrations = dialog.integrations.clone();
                let settings_content = div()
                    .id("settings-scroll")
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .max_h(px(500.0))
                    .overflow_y_scroll()
                    .child(div().text_size(px(12.0)).text_color(color(observed::TEXT_MUTED)).child("Terminal preferences are saved in the Sasori home and apply to open terminals."))
                    .child(setting_row("settings-font-size", "Terminal font size (8-32)", font_input))
                    .child(setting_row("settings-scroll-speed", "Scroll speed (0.1-5.0)", scroll_input))
                    .child(setting_row("settings-opacity", "Opacity (0.3-1.0)", opacity_input))
                    .child(setting_toggle("settings-copy-select", "Copy on select", dialog.copy_on_select, cx.listener(|this, _, _, cx| {
                        if let Some(ToolOverlay::Settings(dialog)) = this.tool.as_mut() {
                            dialog.copy_on_select = !dialog.copy_on_select;
                        }
                        cx.notify();
                    })))
                    .child(setting_toggle("settings-clipboard-write", "Allow clipboard writes", dialog.clipboard_write, cx.listener(|this, _, _, cx| {
                        if let Some(ToolOverlay::Settings(dialog)) = this.tool.as_mut() {
                            dialog.clipboard_write = !dialog.clipboard_write;
                        }
                        cx.notify();
                    })))
                    .child(setting_toggle("settings-scrollbars", "Pane scrollbars", dialog.pane_scrollbars, cx.listener(|this, _, _, cx| {
                        if let Some(ToolOverlay::Settings(dialog)) = this.tool.as_mut() {
                            dialog.pane_scrollbars = !dialog.pane_scrollbars;
                        }
                        cx.notify();
                    })))
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(11.0)).text_color(color(observed::TEXT_MUTED)).child("NOTIFICATIONS"))
                    .child(setting_toggle("settings-desktop-notifications", "Desktop notifications", dialog.desktop_notifications, cx.listener(|this, _, _, cx| {
                        if let Some(ToolOverlay::Settings(dialog)) = this.tool.as_mut() {
                            dialog.desktop_notifications = !dialog.desktop_notifications;
                        }
                        cx.notify();
                    })))
                    .child(setting_toggle("settings-notify-done", "Notify when an agent finishes", dialog.notify_on_done, cx.listener(|this, _, _, cx| {
                        if let Some(ToolOverlay::Settings(dialog)) = this.tool.as_mut() {
                            dialog.notify_on_done = !dialog.notify_on_done;
                        }
                        cx.notify();
                    })))
                    .child(setting_toggle("settings-notify-unfocused", "Only when Sasori is not looking at that terminal", dialog.notify_only_when_unfocused, cx.listener(|this, _, _, cx| {
                        if let Some(ToolOverlay::Settings(dialog)) = this.tool.as_mut() {
                            dialog.notify_only_when_unfocused = !dialog.notify_only_when_unfocused;
                        }
                        cx.notify();
                    })))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(button("settings-test-notification", "Send test notification", true, cx.listener(|this, _, _, cx| this.send_test_notification(cx))))
                            .child(div().text_size(px(11.0)).text_color(color(observed::FILES_TREE_MUTED)).child("Uses the native OS notification center.")),
                    )
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(11.0)).text_color(color(observed::TEXT_MUTED)).child("AGENT INTEGRATIONS"))
                    .child(div().text_size(px(11.5)).text_color(color(observed::FILES_TREE_MUTED)).child("Optional hooks and extensions let Claude Code, Codex, OpenCode, GitHub Copilot, Pi and Antigravity report working/blocked/done status to Sasori. Non-Sasori hooks and extensions are preserved."))
                    .children(if integrations.is_empty() {
                        Some(div().text_size(px(11.5)).text_color(color(observed::FILES_TREE_MUTED)).child("Reading installed integrations\u{2026}"))
                    } else {
                        None
                    })
                    .children(integrations.into_iter().map(|integration| {
                        let agent_id = integration.id;
                        let installable = !matches!(integration.status, crate::agent_integrations::IntegrationStatus::Installed);
                        let action_label = if installable {
                            if matches!(integration.status, crate::agent_integrations::IntegrationStatus::Outdated) { "Update" } else { "Install" }
                        } else {
                            "Remove"
                        };
                        let action_selector = format!("integration-{}-{agent_id}", if installable { "install" } else { "remove" });
                        let action_selector_for_element = action_selector.clone();
                        let row_selector = format!("settings-integration-{agent_id}");
                        let tone = match integration.status {
                            crate::agent_integrations::IntegrationStatus::Installed => observed::STATUS_DONE,
                            crate::agent_integrations::IntegrationStatus::Outdated => observed::STATUS_WORKING,
                            crate::agent_integrations::IntegrationStatus::Error => declared::STATUS_ERROR,
                            crate::agent_integrations::IntegrationStatus::NotInstalled => observed::FILES_TREE_MUTED,
                        };
                        div()
                            .id(SharedString::from(row_selector.clone()))
                            .debug_selector(move || row_selector.clone())
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(5.0))
                            .border_1()
                            .border_color(color(observed::BORDER))
                            .bg(color(observed::SURFACE_TERMINAL))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(color(observed::TITLEBAR_TEXT)).child(integration.label))
                                            .child(div().text_size(px(10.5)).text_color(color(observed::FILES_TREE_MUTED)).child(if integration.detected { "CLI detected" } else { "CLI not found" }))
                                            .child(div().text_size(px(10.5)).text_color(color(tone)).child(integration.status.label())),
                                    )
                                    .child(div().truncate().text_size(px(10.5)).text_color(color(observed::FILES_TREE_MUTED)).child(integration.detail)),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("integration-action-{agent_id}")))
                                    .debug_selector(move || action_selector_for_element.clone())
                                    .flex_none()
                                    .px(px(10.0))
                                    .py(px(3.0))
                                    .rounded(px(declared::RADIUS_CONTROL))
                                    .border_1()
                                    .border_color(color(observed::BORDER))
                                    .text_color(color(declared::TEXT_PRIMARY))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(color(observed::SURFACE_HOVER)))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.integration_action(agent_id, installable, window, cx);
                                    }))
                                    .child(action_label),
                            )
                    }));
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(settings_content)
                    .children(error.map(|error| div().text_size(px(11.5)).text_color(color(declared::STATUS_ERROR)).child(error)))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.0))
                            .child(button("settings-cancel", "Cancel", true, cx.listener(|this, _, window, cx| this.close_tool(window, cx))))
                            .child(button("settings-save", "Save settings", true, cx.listener(|this, _, window, cx| this.save_settings(window, cx)))),
                    )
                    .into_any_element();
                Some(self.tool_frame("settings", "Settings", 680.0, body, cx))
            }
            ToolOverlay::Insights(dialog) => {
                let live = self.store.len();
                let working = (0..self.store.len())
                    .filter_map(|row| self.store.get(row))
                    .filter(|terminal| matches!(terminal.status.as_ref().map(|status| &status.state), Some(AgentState::Working)))
                    .count();
                let attention = (0..self.store.len())
                    .filter_map(|row| self.store.get(row))
                    .filter(|terminal| matches!(terminal.status.as_ref().map(|status| &status.state), Some(AgentState::Blocked | AgentState::Failed)))
                    .count();
                let projects = self.workspace.projects.len();
                let spaces = self.workspace.spaces.len();
                let notes = self.notes.len();
                let resource = |label: &'static str, value: String| {
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(4.0))
                        .bg(color(observed::SURFACE_TERMINAL))
                        .child(div().text_color(color(observed::FILES_TREE_MUTED)).child(label))
                        .child(div().text_color(color(observed::FILES_TITLE)).child(value))
                };
                let mut ports = div().id("ports-list").flex().flex_col().gap(px(2.0)).max_h(px(200.0)).overflow_y_scroll();
                if dialog.loading {
                    ports = ports.child(div().py(px(6.0)).text_color(color(observed::STATUS_WORKING)).child("Scanning local listening ports\u{2026}"));
                } else if dialog.ports.is_empty() {
                    ports = ports.child(div().py(px(6.0)).text_color(color(observed::FILES_TREE_MUTED)).child("No local listening TCP ports found."));
                } else {
                    for port in &dialog.ports {
                        ports = ports.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded(px(4.0))
                                .bg(color(observed::SURFACE_TERMINAL))
                                .child(div().text_color(color(observed::FILES_TITLE)).child(format!(":{}", port.port)))
                                .child(div().text_color(color(observed::FILES_TREE_MUTED)).child(port.process.clone())),
                        );
                    }
                }
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(11.0)).text_color(color(observed::TEXT_MUTED)).child("RESOURCES"))
                    .child(resource("Live terminals", live.to_string()))
                    .child(resource("Agents working / needing attention", format!("{working} / {attention}")))
                    .child(resource("Projects / spaces", format!("{projects} / {spaces}")))
                    .child(resource("Saved notes", notes.to_string()))
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(11.0)).text_color(color(observed::TEXT_MUTED)).child("USAGE LIMITS"))
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(4.0))
                            .bg(color(observed::SURFACE_TERMINAL))
                            .text_color(color(observed::FILES_TREE_MUTED))
                            .child("No usage limits are reported by herdr-core."),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(11.0)).text_color(color(observed::TEXT_MUTED)).child("LOCAL LISTENING PORTS"))
                            .child(button("insights-refresh", "Refresh", !dialog.loading, cx.listener(|this, _, window, cx| this.refresh_insights(window, cx)))),
                    )
                    .child(ports)
                    .into_any_element();
                Some(self.tool_frame("insights", "Resources, ports & limits", 560.0, body, cx))
            }
            ToolOverlay::Notifications => {
                let notifications = self.notifications.clone();
                let mut list = div().id("notifications-list").flex().flex_col().gap(px(4.0)).max_h(px(420.0)).overflow_y_scroll();
                if notifications.is_empty() {
                    list = list.child(div().py(px(8.0)).text_color(color(observed::FILES_TREE_MUTED)).child("No notifications yet."));
                }
                for item in notifications {
                    let terminal = item.terminal.clone();
                    let toast_tag = item.tag.clone();
                    let selector = format!("notification-{}", item.id);
                    list = list.child(
                        div()
                            .id(SharedString::from(format!("notification-row-{}", item.id)))
                            .debug_selector(move || selector.clone())
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .px(px(8.0))
                            .py(px(6.0))
                            .rounded(px(5.0))
                            .border_1()
                            .border_color(color(observed::BORDER))
                            .bg(color(observed::SURFACE_TERMINAL))
                            .when(item.terminal.is_some(), |row| {
                                row.cursor_pointer().hover(|style| style.bg(color(observed::SURFACE_HOVER)))
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(tag) = toast_tag.as_deref() {
                                    cx.dismiss_system_notification(tag).detach();
                                }
                                if let Some(address) = terminal.as_deref() {
                                    let id = TerminalId::new(address.to_owned());
                                    if this.store.contains(&id) {
                                        this.open_terminal(id, window, cx);
                                    }
                                }
                                this.close_tool(window, cx);
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(div().font_weight(FontWeight::SEMIBOLD).text_color(color(observed::TITLEBAR_TEXT)).child(item.title.clone()))
                                    .child(div().text_size(px(10.5)).text_color(color(observed::FILES_TREE_MUTED)).child(relative_activity(Some(item.time_ms), now_ms()).unwrap_or_default())),
                            )
                            .child(div().text_size(px(11.5)).text_color(color(observed::TEXT_SECONDARY)).child(item.body.clone())),
                    );
                }
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().text_size(px(12.0)).text_color(color(observed::TEXT_MUTED)).child("Agent attention changes and recent app notices."))
                            .child(button("notifications-clear", "Clear all", !self.notifications.is_empty(), cx.listener(|this, _, _, cx| {
                                this.dismiss_notification_toasts(cx);
                                this.notifications.clear();
                                cx.notify();
                            }))),
                    )
                    .child(list)
                    .into_any_element();
                Some(self.tool_frame("notifications", "Notifications", 600.0, body, cx))
            }
            ToolOverlay::Help => {
                let shortcuts = [
                    ("Ctrl+Shift+T", "New terminal tab"),
                    ("Ctrl+Shift+E / D", "Split right / down"),
                    ("Ctrl+Shift+Z", "Zoom focused pane"),
                    ("Ctrl+P / Ctrl+Shift+P", "Command palette"),
                    ("Ctrl+Shift+B", "Toggle Files panel"),
                    ("Ctrl+Alt+F", "Search in files"),
                    ("Ctrl+S / Ctrl+F / Ctrl+G", "Save / find / go to line in editor"),
                    ("Ctrl+Tab", "Next tab"),
                ];
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(div().text_color(color(observed::FILES_TREE_TEXT)).child("Sasori is a native desktop front-end for herdr-core."))
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(11.0)).text_color(color(observed::TEXT_MUTED)).child("SHORTCUTS"))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .children(shortcuts.into_iter().map(|(keys, action)| {
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .px(px(8.0))
                                    .py(px(3.0))
                                    .rounded(px(4.0))
                                    .bg(color(observed::SURFACE_TERMINAL))
                                    .child(div().w(px(190.0)).flex_none().text_color(color(observed::TITLEBAR_TEXT)).child(keys))
                                    .child(div().text_color(color(observed::TEXT_SECONDARY)).child(action))
                            })),
                    )
                    .child(div().text_size(px(11.0)).text_color(color(observed::FILES_TREE_MUTED)).child(format!("Version {} \u{b7} prefix with SASORI_HOME or HC_SESSION to use an isolated core.", env!("CARGO_PKG_VERSION"))))
                    .into_any_element();
                Some(self.tool_frame("help", "Help", 560.0, body, cx))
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
        let branch = self.active_branch();
        let changes = self
            .changes
            .status
            .as_ref()
            .map(|repo| repo.entries.len())
            .unwrap_or(self.files.git.count);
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
            
            .text_color(color(observed::TEXT_SECONDARY))
            .child(terminals)
            .children(project.map(|project| div().min_w_0().truncate().child(format!("· {project}"))))
            .children(branch.map(|branch| div().min_w_0().truncate().text_color(color(observed::TEXT_MUTED)).child(format!("· {branch}"))))
            .children((!save_state.is_empty()).then(|| div().text_color(color(observed::TEXT_MUTED)).child(save_state)))
            .children((changes > 0).then(|| {
                div()
                    .min_w(px(0.0))
                    .truncate()
                    .text_color(color(observed::TEXT_MUTED))
                    .child(format!("· {changes} {}", if changes == 1 { "change" } else { "changes" }))
            }))
            .child({
                let unread = self.notifications.iter().filter(|item| item.unread).count();
                let label = if unread > 0 { format!("Notifications ({unread})") } else { "Notifications".to_owned() };
                div()
                    .id("notifications-button")
                    .debug_selector(|| "notifications-button".to_owned())
                    .flex_none()
                    .px(px(6.0))
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(color(observed::SURFACE_HOVER)))
                    .text_color(color(if unread > 0 { observed::STATUS_WORKING } else { observed::TEXT_MUTED }))
                    .on_click(cx.listener(|this, _, _, cx| this.open_notifications(cx)))
                    .child(label)
            })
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

fn file_editor_style() -> InputEditorStyle {
    InputEditorStyle {
        foreground: color(observed::FILES_TREE_TEXT),
        muted_foreground: color(observed::FILES_TREE_MUTED),
        background: color(observed::FILES_EDITOR_BG),
        border: color(observed::BORDER),
        selection: rgba(0x383A3FCC).into(),
        caret: color(declared::TEXT_PRIMARY),
        editor_gutter_background: Some(color(observed::FILES_GUTTER_BG)),
        editor_active_line: Some(color(observed::FILES_ACTIVE_LINE)),
        highlight_styles: syntax::highlight_styles(),
        ..InputEditorStyle::default()
    }
}

fn search_input_style() -> InputEditorStyle {
    InputEditorStyle {
        foreground: color(observed::SEARCH_INPUT_TEXT),
        muted_foreground: color(observed::SEARCH_MUTED),
        selection: rgba(0x3A4050CC).into(),
        caret: color(declared::TEXT_PRIMARY),
        ..InputEditorStyle::default()
    }
}

fn summary_from_repo(repo: &RepoChanges) -> GitChangeSummary {
    GitChangeSummary {
        files: repo.entries.len(),
        added: repo.total_added(),
        deleted: repo.total_deleted(),
        ahead: repo.ahead,
        behind: repo.behind,
    }
}

fn same_path(left: &str, right: &str) -> bool {
    let normalize = |path: &str| path.trim_end_matches(['/', '\\']).replace('\\', "/").to_lowercase();
    normalize(left) == normalize(right)
}

fn format_diff_stat(value: u32) -> String {
    if value < 1000 {
        return value.to_string();
    }
    let scaled = format!("{:.1}", value as f64 / 1000.0);
    format!("{}k", scaled.strip_suffix(".0").unwrap_or(&scaled))
}

fn project_git_changes(project_id: &str, changes: &GitChangeSummary) -> Div {
    let selector = format!("project-git-changes-{project_id}");
    let debug = selector.clone();
    let mut row = div()
        .debug_selector(move || debug.clone())
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.0))
        .text_size(px(10.0))
        .line_height(relative(1.0));
    if changes.added == 0 && changes.deleted == 0 && changes.files > 0 {
        let label = if changes.files == 1 {
            "1 change".to_owned()
        } else {
            format!("{} changes", changes.files)
        };
        row = row.child(div().text_color(color(observed::FILES_TREE_MUTED)).child(label));
    }
    if changes.added > 0 {
        row = row.child(div().text_color(color(observed::CHANGES_ADDED)).child(format!("+{}", format_diff_stat(changes.added))));
    }
    if changes.deleted > 0 {
        row = row.child(div().text_color(color(observed::CHANGES_DELETED)).child(format!("-{}", format_diff_stat(changes.deleted))));
    }
    row
}

fn links_message(text: &str, tone: u32) -> Div {
    div().pl(px(14.0)).pr(px(4.0)).py(px(3.0)).text_size(px(10.5)).text_color(color(tone)).child(text.to_owned())
}

fn link_row(project_id: &str, section: &str, item: &GithubItem) -> AnyElement {
    let kind = if item.is_pr { "pr" } else { "issue" };
    let selector = format!("project-link-{project_id}-{section}-{kind}-{}", item.number);
    let debug = selector.clone();
    let url = item.url.clone();
    let icon = if item.is_pr {
        icons::icon(icons::BRANCH, 9.0, 10.0, color(0xB48CFF)).into_any_element()
    } else {
        div().flex_none().size(px(6.0)).rounded_full().bg(color(0x55BC8E)).into_any_element()
    };
    div()
        .id(SharedString::from(selector))
        .debug_selector(move || debug.clone())
        .flex()
        .items_center()
        .gap(px(6.0))
        .h(px(22.0))
        .pl(px(14.0))
        .pr(px(4.0))
        .rounded(px(3.0))
        .cursor_pointer()
        .hover(|style| style.bg(color(observed::SURFACE_HOVER)))
        .on_click(move |_, _, _| {
            if !url.is_empty() {
                crate::links::open(&crate::links::Target::Url(url.clone()));
            }
        })
        .child(icon)
        .child(div().flex_none().text_size(px(10.0)).text_color(color(observed::FILES_TREE_MUTED)).child(format!("#{}", item.number)))
        .child(div().flex_1().min_w_0().truncate().text_size(px(10.5)).text_color(color(observed::FILES_TREE_TEXT)).child(item.title.clone()))
        .child(icons::icon(icons::EXTERNAL, 9.0, 9.0, color(observed::FILES_TREE_MUTED)))
        .into_any_element()
}

fn links_section(
    project_id: &str,
    section_key: &str,
    title: &str,
    items: &[GithubItem],
    default_expanded: bool,
    expanded: &HashMap<String, bool>,
    show_all: &HashSet<String>,
    shell: &WeakEntity<Shell>,
) -> Div {
    let key = format!("{project_id}:{section_key}");
    let is_expanded = expanded.get(&key).copied().unwrap_or(default_expanded);
    let is_show_all = show_all.contains(&key);
    let toggle_selector = format!("project-links-{project_id}-{section_key}");
    let toggle_debug = toggle_selector.clone();
    let toggle_shell = shell.clone();
    let toggle_key = key.clone();
    let mut section = div().flex().flex_col().gap(px(1.0)).child(
        div()
            .id(SharedString::from(toggle_selector))
            .debug_selector(move || toggle_debug.clone())
            .flex()
            .items_center()
            .gap(px(4.0))
            .h(px(20.0))
            .rounded(px(3.0))
            .cursor_pointer()
            .hover(|style| style.bg(color(observed::SURFACE_HOVER)))
            .on_click(move |_, _, cx| {
                let key = toggle_key.clone();
                let _ = toggle_shell.update(cx, |shell, cx| {
                    let current = shell.project_links_expanded.get(&key).copied().unwrap_or(default_expanded);
                    shell.project_links_expanded.insert(key.clone(), !current);
                    cx.notify();
                });
            })
            .child(icons::icon(
                if is_expanded { icons::CHEVRON_DOWN } else { icons::CHEVRON_RIGHT },
                if is_expanded { 8.0 } else { 5.0 },
                if is_expanded { 5.0 } else { 8.0 },
                color(observed::FILES_TREE_MUTED),
            ))
            .child(div().text_size(px(10.5)).text_color(color(observed::TEXT_MUTED)).child(title.to_owned()))
            .child(div().text_size(px(10.0)).text_color(color(observed::FILES_TREE_MUTED)).child(items.len().to_string())),
    );
    if is_expanded {
        let visible = if is_show_all { items.len() } else { items.len().min(5) };
        for item in &items[..visible] {
            section = section.child(link_row(project_id, section_key, item));
        }
        if items.len() > 5 {
            let more_selector = format!("project-links-{project_id}-{section_key}-more");
            let more_debug = more_selector.clone();
            let more_shell = shell.clone();
            let more_key = key.clone();
            section = section.child(
                div()
                    .id(SharedString::from(more_selector))
                    .debug_selector(move || more_debug.clone())
                    .flex()
                    .items_center()
                    .h(px(20.0))
                    .pl(px(14.0))
                    .rounded(px(3.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(color(observed::SURFACE_HOVER)))
                    .text_size(px(10.0))
                    .text_color(color(observed::FILES_TREE_MUTED))
                    .on_click(move |_, _, cx| {
                        let key = more_key.clone();
                        let _ = more_shell.update(cx, |shell, cx| {
                            if !shell.project_links_show_all.remove(&key) {
                                shell.project_links_show_all.insert(key);
                            }
                            cx.notify();
                        });
                    })
                    .child(if is_show_all {
                        "Show less".to_owned()
                    } else {
                        format!("Show all {}", items.len())
                    }),
            );
        }
    }
    section
}

fn project_links_panel(
    project_id: &str,
    path: &str,
    links: Option<ProjectLinksState>,
    expanded: &HashMap<String, bool>,
    show_all: &HashSet<String>,
    shell: &WeakEntity<Shell>,
) -> Stateful<Div> {
    let selector = format!("project-links-{project_id}");
    let debug = selector.clone();
    let open_count = match links.as_ref() {
        Some(ProjectLinksState::Ready(links)) => links.open_count(),
        _ => 0,
    };
    let plus_shell = shell.clone();
    let plus_path = path.to_owned();
    let open_selector = format!("project-links-open-all-{project_id}");
    let open_debug = open_selector.clone();
    let refresh_shell = shell.clone();
    let refresh_path = path.to_owned();
    let refresh_id = project_id.to_owned();
    let refresh_selector = format!("project-links-refresh-{project_id}");
    let refresh_debug = refresh_selector.clone();
    let header = div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .h(px(22.0))
        .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(11.0)).text_color(color(observed::TITLEBAR_TEXT)).child("Links"))
        .child(div().text_size(px(10.0)).text_color(color(observed::FILES_TREE_MUTED)).child(format!("{open_count} open")))
        .child(div().flex_1())
        .child(
            div()
                .id(SharedString::from(refresh_selector))
                .debug_selector(move || refresh_debug.clone())
                .flex()
                .items_center()
                .justify_center()
                .size(px(18.0))
                .rounded(px(3.0))
                .cursor_pointer()
                .hover(|style| style.bg(color(observed::SURFACE_HOVER)))
                .on_click(move |_, window, cx| {
                    let id = refresh_id.clone();
                    let path = refresh_path.clone();
                    let _ = refresh_shell.update(cx, |shell, cx| shell.reload_project_links(&id, &path, window, cx));
                })
                .child(div().text_size(px(11.0)).line_height(relative(1.0)).text_color(color(observed::FILES_TREE_MUTED)).child("\u{21bb}")),
        )
        .child(
            div()
                .id(SharedString::from(open_selector))
                .debug_selector(move || open_debug.clone())
                .flex()
                .items_center()
                .justify_center()
                .size(px(18.0))
                .rounded(px(3.0))
                .cursor_pointer()
                .hover(|style| style.bg(color(observed::SURFACE_HOVER)))
                .on_click(move |_, window, cx| {
                    let path = plus_path.clone();
                    let _ = plus_shell.update(cx, |shell, cx| shell.open_github_for(Some(path.clone()), window, cx));
                })
                .child(div().text_size(px(12.0)).line_height(relative(1.0)).text_color(color(observed::SIDEBAR_ICON)).child("+")),
        );
    let mut panel = div()
        .id(SharedString::from(selector))
        .debug_selector(move || debug.clone())
        .flex()
        .flex_col()
        .gap(px(2.0))
        .pt(px(6.0))
        .mt(px(2.0))
        .border_t_1()
        .border_color(color(observed::BORDER))
        .child(header);
    match links {
        None => {}
        Some(ProjectLinksState::Loading) => {
            panel = panel.child(links_message("Loading links\u{2026}", observed::FILES_TREE_MUTED));
        }
        Some(ProjectLinksState::Error(error)) => {
            panel = panel.child(links_message(&format!("Links unavailable: {error}"), observed::FILES_TREE_MUTED));
        }
        Some(ProjectLinksState::Ready(links)) => {
            if !links.open.is_empty() {
                panel = panel.child(links_section(project_id, "open", "Open", &links.open, true, expanded, show_all, shell));
            }
            if !links.merged_closed.is_empty() {
                panel = panel.child(links_section(project_id, "merged", "Merged / Closed", &links.merged_closed, false, expanded, show_all, shell));
            }
            if !links.suggested.is_empty() {
                panel = panel.child(links_section(project_id, "suggested", "Suggested", &links.suggested, true, expanded, show_all, shell));
            }
            if links.open.is_empty() && links.merged_closed.is_empty() && links.suggested.is_empty() {
                panel = panel.child(links_message("No issues or pull requests.", observed::FILES_TREE_MUTED));
            }
        }
    }
    panel
}

fn change_stats(added: u32, deleted: u32) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.0))
        .text_size(px(10.0))
        .line_height(relative(1.0))
        .children((added > 0).then(|| div().text_color(color(observed::CHANGES_ADDED)).child(format!("+{added}"))))
        .children((deleted > 0).then(|| div().text_color(color(observed::CHANGES_DELETED)).child(format!("-{deleted}"))))
}

fn diff_cell(cell: Option<DiffCell>, new_side: bool) -> Div {
    let base = div()
        .flex()
        .flex_1()
        .min_w_0()
        .h(px(20.0))
        .border_r_1()
        .border_color(color(observed::BORDER));
    let Some(cell) = cell else {
        return base.bg(color(if new_side { 0x121417 } else { 0x101214 }));
    };
    let (bg, fg, sign) = match cell.kind {
        DiffKind::Delete => (Some(observed::CHANGES_DIFF_DELETED_BG), observed::CHANGES_DIFF_DELETED_TEXT, "-"),
        DiffKind::Add => (Some(observed::CHANGES_DIFF_ADDED_BG), observed::CHANGES_DIFF_ADDED_TEXT, "+"),
        DiffKind::Context => (None, observed::FILES_TREE_TEXT, " "),
    };
    let mut inner = div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .h_full()
        .text_size(px(12.0))
        .line_height(relative(1.0))
        .whitespace_nowrap()
        .overflow_hidden();
    if let Some(bg) = bg {
        inner = inner.bg(color(bg));
    }
    base.child(
        inner
            .child(
                div()
                    .flex()
                    .flex_none()
                    .justify_end()
                    .w(px(44.0))
                    .pr(px(8.0))
                    .text_size(px(10.5))
                    .text_color(color(observed::CHANGES_GUTTER_TEXT))
                    .child(cell.line.map(|line| line.to_string()).unwrap_or_default()),
            )
            .child(div().flex_none().w(px(14.0)).text_color(color(fg)).child(sign))
            .child(div().flex_1().min_w_0().whitespace_nowrap().overflow_hidden().text_color(color(fg)).child(cell.text)),
    )
}

fn glyph(text: &'static str, tone: u32, size: f32, weight: FontWeight) -> AnyElement {
    div()
        .flex_none()
        .size(px(14.0))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(size))
        .line_height(relative(1.0))
        .font_weight(weight)
        .text_color(color(tone))
        .child(text)
        .into_any_element()
}

fn file_icon(name: &str) -> AnyElement {
    let lower = name.to_ascii_lowercase();
    if matches!(lower.as_str(), ".gitignore" | ".gitattributes" | ".dockerignore" | ".npmignore") {
        return glyph("◆", observed::FILES_GITIGNORE, 11.0, FontWeight::NORMAL);
    }
    let extension = lower.rsplit_once('.').map(|(_, extension)| extension).unwrap_or("");
    match extension {
        "rs" => icons::icon(icons::RUST, 14.0, 14.0, color(observed::FILES_RUST)).into_any_element(),
        "toml" => glyph("T", observed::FILES_TOML, 12.0, FontWeight::BOLD),
        "lock" => {
            if lower == "cargo.lock" {
                icons::icon(icons::GEAR, 13.0, 13.0, color(observed::FILES_LOCK)).into_any_element()
            } else {
                glyph("⚙", observed::FILES_LOCK, 12.0, FontWeight::NORMAL)
            }
        }
        "md" | "markdown" => glyph("M↓", observed::FILES_MARKDOWN, 9.5, FontWeight::BOLD),
        "json" => glyph("{}", observed::FILES_JSON, 10.5, FontWeight::BOLD),
        "yml" | "yaml" => glyph("Y", observed::FILES_JSON, 12.0, FontWeight::BOLD),
        "js" | "mjs" | "cjs" | "jsx" => glyph("JS", observed::FILES_WEB, 9.5, FontWeight::BOLD),
        "ts" | "tsx" => glyph("TS", observed::FILES_WEB, 9.5, FontWeight::BOLD),
        "css" | "scss" | "less" => glyph("#", observed::FILES_WEB, 11.5, FontWeight::BOLD),
        "html" | "htm" => glyph("<>", observed::FILES_WEB, 9.5, FontWeight::BOLD),
        "xml" | "svg" => glyph("</>", observed::FILES_WEB, 8.0, FontWeight::BOLD),
        "py" => glyph("py", observed::FILES_MARKDOWN, 11.0, FontWeight::BOLD),
        "sh" | "bash" | "zsh" | "ps1" | "bat" | "cmd" => glyph("$_", observed::FILES_SHELL, 9.5, FontWeight::BOLD),
        "png" | "jpg" | "jpeg" | "gif" | "ico" | "webp" => glyph("IMG", observed::FILES_CODE, 7.0, FontWeight::BOLD),
        _ => icons::icon(icons::FILE, 12.0, 14.0, color(observed::FILES_TREE_MUTED)).into_any_element(),
    }
}

fn git_marker(code: char) -> (String, u32) {
    match code {
        'A' => ("A".to_owned(), observed::FILES_GIT_ADDED),
        'D' => ("D".to_owned(), observed::FILES_GIT_DELETED),
        'R' | 'C' => (code.to_string(), observed::FILES_GIT_RENAMED),
        'U' => ("U".to_owned(), observed::FILES_GIT_UNTRACKED),
        '?' => ("U".to_owned(), observed::FILES_GIT_UNTRACKED),
        _ => ("M".to_owned(), observed::FILES_GIT_MODIFIED),
    }
}

fn collect_tree_rows(
    rows: &mut Vec<TreeRow>,
    nodes: &HashMap<String, TreeNode>,
    expanded: &HashSet<String>,
    git: &RepoStatus,
    dir_rel: &str,
    depth: usize,
    budget: &mut usize,
) {
    let Some(node) = nodes.get(dir_rel) else { return };
    for entry in &node.entries {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        if entry.is_dir {
            let is_expanded = expanded.contains(&entry.rel);
            let child = nodes.get(&entry.rel);
            let loading = child.is_some_and(|node| node.loading);
            let error = child.and_then(|node| node.error.clone());
            rows.push(TreeRow {
                depth,
                name: entry.name.clone(),
                rel: entry.rel.clone(),
                kind: TreeRowKind::Dir { expanded: is_expanded, linked: entry.is_link },
                status: None,
                ignored: entry.ignored,
            });
            if is_expanded && !entry.is_link {
                match child {
                    Some(child) if loading && child.entries.is_empty() => rows.push(TreeRow {
                        depth: depth + 1,
                        name: String::new(),
                        rel: entry.rel.clone(),
                        kind: TreeRowKind::Message { text: "Loading…".to_owned(), retry: None, error: false },
                        status: None,
                        ignored: false,
                    }),
                    Some(_child) if error.is_some() => rows.push(TreeRow {
                        depth: depth + 1,
                        name: String::new(),
                        rel: entry.rel.clone(),
                        kind: TreeRowKind::Message {
                            text: error.unwrap_or_else(|| "Couldn't read folder.".to_owned()),
                            retry: Some(entry.rel.clone()),
                            error: true,
                        },
                        status: None,
                        ignored: false,
                    }),
                    Some(child) if child.loaded && child.entries.is_empty() => rows.push(TreeRow {
                        depth: depth + 1,
                        name: String::new(),
                        rel: entry.rel.clone(),
                        kind: TreeRowKind::Message { text: "Empty folder".to_owned(), retry: None, error: false },
                        status: None,
                        ignored: false,
                    }),
                    Some(_) => collect_tree_rows(rows, nodes, expanded, git, &entry.rel, depth + 1, budget),
                    None => rows.push(TreeRow {
                        depth: depth + 1,
                        name: String::new(),
                        rel: entry.rel.clone(),
                        kind: TreeRowKind::Message { text: "Loading…".to_owned(), retry: None, error: false },
                        status: None,
                        ignored: false,
                    }),
                }
            }
        } else {
            rows.push(TreeRow {
                depth,
                name: entry.name.clone(),
                rel: entry.rel.clone(),
                kind: TreeRowKind::File,
                status: files::change_code(git, &entry.rel),
                ignored: entry.ignored,
            });
        }
    }
}

fn setting_toggle(
    id: &'static str,
    label: &'static str,
    on: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .flex()
        .items_center()
        .gap(px(10.0))
        .child(div().w(px(250.0)).flex_none().text_color(color(observed::FILES_TREE_TEXT)).child(label))
        .child(
            div()
                .id(SharedString::from(format!("{id}-value")))
                .debug_selector(move || format!("{id}-value"))
                .flex()
                .items_center()
                .gap(px(6.0))
                .rounded(px(5.0))
                .border_1()
                .border_color(color(if on { observed::TAB_ACTIVE_INDICATOR } else { observed::BORDER }))
                .px(px(10.0))
                .py(px(3.0))
                .cursor_pointer()
                .text_color(color(if on { observed::STATUS_DONE } else { observed::TEXT_MUTED }))
                .on_click(on_click)
                .child(if on { "On" } else { "Off" }),
        )
}

fn inspector_message(title: impl Into<SharedString>, hint: Option<&str>, tone: u32) -> Div {
    let title = title.into();
    let mut content = div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(6.0))
        .w_full()
        .min_w_0()
        .px(px(16.0))
        .child(div().w_full().min_w_0().text_center().text_color(color(tone)).child(title));
    if let Some(hint) = hint {
        content = content.child(
            div()
                .w_full()
                .min_w_0()
                .text_center()
                .text_size(px(12.0))
                .line_height(relative(1.35))
                .text_color(color(observed::FILES_TREE_MUTED))
                .child(hint.to_owned()),
        );
    }
    div().flex().flex_1().min_h_0().min_w_0().w_full().items_center().justify_center().child(content)
}

fn search_summary(outcome: &SearchOutcome) -> String {
    let files = outcome.files.len();
    let results = if outcome.total == 1 { "1 result".to_owned() } else { format!("{} results", outcome.total) };
    let file_label = if files == 1 { "1 file".to_owned() } else { format!("{files} files") };
    if outcome.truncated {
        format!("{results} in {file_label} · showing the first {results}")
    } else {
        format!("{results} in {file_label}")
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::bench::count(&crate::bench::WINDOW);
        let _timed = crate::bench::timed(&crate::bench::WINDOW_US);
        crate::bench::frame_start();
        crate::terminal::next_frame();
        let viewport = window.viewport_size().width.as_f32();
        let sidebar = if self.sidebar_collapsed { None } else { Some(self.sidebar(self.sidebar_width(viewport), cx)) };
        let sidebar_handle = if self.sidebar_collapsed { None } else { Some(self.resize_handle(SidebarEdge::Left, cx)) };
        let main = self.main_area(window, cx);
        let status = self.status_bar(cx);
        let branch_menu = self.selector_menu(cx);
        let project_menu = self.project_menu_overlay(window, cx);
        let folder_menu = self.folder_menu_overlay(window, cx);
        let files_menu = self.files_menu_overlay(window, cx);
        let open_with = self.open_with_menu_overlay(cx);
        let tool = self.tool_overlay(cx);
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
            .line_height(relative(theme::UI_LINE_HEIGHT))
            .text_color(color(declared::TEXT_PRIMARY))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .when_some(sidebar, |row, sidebar| {
                        row.child(
                            div()
                                .relative()
                                .flex_none()
                                .h_full()
                                .w(px(self.sidebar_width(viewport)))
                                .child(sidebar)
                                .children(sidebar_handle),
                        )
                    })
                    .child(main),
            )
            .child(status)
            .children(branch_menu)
            .children(project_menu)
            .children(folder_menu)
            .children(files_menu)
            .children(open_with)
            .children(tool)
            .children(palette)
            .children(prompt)
            .child(crate::bench::frame_end())
    }
}

fn clamp_sidebar_width(width: f32, viewport: f32) -> f32 {
    let max = SIDEBAR_MAX_WIDTH.min((viewport - CENTER_MIN_WIDTH).max(SIDEBAR_MIN_WIDTH));
    width.clamp(SIDEBAR_MIN_WIDTH, max)
}

fn clamp_inspector_width(width: f32, viewport: f32, sidebar: f32) -> f32 {
    let max = INSPECTOR_MAX_WIDTH.min((viewport - sidebar - CENTER_MIN_WIDTH).max(INSPECTOR_MIN_WIDTH));
    width.clamp(INSPECTOR_MIN_WIDTH, max)
}

fn clamp_editor_width(width: f32, viewport: f32, sidebar: f32, inspector: f32) -> f32 {
    let max = EDITOR_MAX_WIDTH.min((viewport - sidebar - inspector - CENTER_MIN_WIDTH).max(EDITOR_MIN_WIDTH));
    width.clamp(EDITOR_MIN_WIDTH, max)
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
            let state = machine["state"].as_str().unwrap_or("connected").to_owned();
            let host = machine["host"].as_str().unwrap_or_default().to_owned();
            let why = machine["why"].as_str().map(str::to_owned);
            Some(MachineInfo { name, target, version, state, host, why })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        AgentIconKind, AiState, Command, DiffState, EditorBarMode, FilesClipMode, GitChangeSummary, HistoryState, InspectorMode, OpenFileView,
        ProjectInfo, ProjectLinksEntry, ProjectLinksState, Prompt, Shell, SidebarRow, SearchStatus, TAB_BAR_HEIGHT, ToolOverlay, WORKSPACE_DOC,
        agent_icon_kind, agent_icon_kind_for_id, clamp_inspector_width, clamp_sidebar_width, format_diff_stat, parse_machines, relative_activity,
        space_title, summary_from_repo, tab_overflow_window,
    };
    use crate::editors::EditorInfo;
    use crate::files::{GitChange, RepoStatus};
    use crate::git::CommitAiProvider;
    use crate::github::{GithubItem, GithubLinks};
    use crate::worktrees::WorktreeSource;
    use std::time::Duration;
    use gpui::{Entity, Modifiers, MouseButton, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point, px};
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
            activity_ms: None,
        }
    }

    fn statused(mut terminal: Terminal, state: AgentState) -> Terminal {
        terminal.status = Some(AgentStatus { state, app: Some("codex".into()), message: None });
        terminal
    }

    fn project_info(branch: &str, worktree: bool) -> ProjectInfo {
        ProjectInfo { branch: Some(branch.into()), worktree, branches: Vec::new(), favicon: None, changes: None, github: false }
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
            assert!(shell.sidebar_rows.iter().any(|row| matches!(row, SidebarRow::Agent { terminal, depth: 1, in_card: true, .. } if terminal.as_str() == "t2")));
            assert!(!shell.sidebar_rows.iter().any(|row| matches!(row, SidebarRow::Machine { .. })), "local projects need no machine header");
            assert!(shell.sidebar_rows.iter().any(|row| matches!(row, SidebarRow::CardTop { .. })));
            assert!(shell.sidebar_rows.iter().any(|row| matches!(row, SidebarRow::Project { agent_count: 2, .. })));
        });
    }

    #[gpui::test]
    fn remote_projects_keep_a_machine_header(cx: &mut TestAppContext) {
        let (shell, cx) = loaded_shell(cx);
        apply(&shell, cx, SessionEvent::Reset(vec![terminal("vps/t1", "remote", "/srv/app", None)]));
        shell.read_with(cx, |shell, _| {
            assert!(shell.sidebar_rows.iter().any(|row| matches!(row, SidebarRow::Machine { name, .. } if name == "vps")));
            assert!(shell.sidebar_rows.iter().any(|row| matches!(row, SidebarRow::Project { .. })));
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
    fn sidebar_and_inspector_handles_resize_both_sidebars(cx: &mut TestAppContext) {
        let (shell, cx, dir) = files_shell(cx, "resize");
        let sidebar = cx.debug_bounds("sidebar-resize").expect("left sidebar resize handle");
        let start = sidebar.center();
        cx.simulate_mouse_move(start, None::<MouseButton>, Modifiers::default());
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        shell.read_with(cx, |shell, _| assert!(shell.sidebar_drag.is_some(), "dragging starts on the sidebar edge"));
        let end = point(start.x + px(60.0), start.y);
        cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        shell.read_with(cx, |shell, _| {
            assert!(shell.sidebar_drag.is_none(), "mouse up ends the sidebar drag");
            assert!((shell.workspace.sidebar_width - 288.0).abs() < 1.0, "sidebar width is {}", shell.workspace.sidebar_width);
        });
        draw(cx);
        let inspector = cx.debug_bounds("inspector-resize").expect("right inspector resize handle");
        let start = inspector.center();
        cx.simulate_mouse_move(start, None::<MouseButton>, Modifiers::default());
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        shell.read_with(cx, |shell, _| assert!(shell.sidebar_drag.is_some(), "dragging starts on the inspector edge"));
        let end = point(start.x - px(80.0), start.y);
        cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        shell.read_with(cx, |shell, _| {
            assert!(shell.sidebar_drag.is_none());
            assert_eq!(shell.files_panel_width(), 320.0, "Files panel grew to 320 px");
            assert_eq!(shell.inspector_width(1440.0), 320.0);
        });
        assert_eq!(clamp_sidebar_width(50.0, 1440.0), 180.0);
        assert_eq!(clamp_sidebar_width(900.0, 1440.0), 420.0);
        assert_eq!(clamp_inspector_width(50.0, 1440.0, 288.0), 200.0);
        assert_eq!(clamp_inspector_width(900.0, 1440.0, 288.0), 720.0);
        assert_eq!(clamp_inspector_width(900.0, 1000.0, 288.0), 392.0, "the center keeps at least 320 px");
        let _ = std::fs::remove_dir_all(&dir);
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
                shell.palette.as_mut().expect("palette open").query = "split terminal".into();
                assert_eq!(
                    shell.palette_commands(),
                    vec![Command::SplitRight, Command::SplitDown, Command::SplitLeft, Command::SplitUp],
                    "all directions split inside the current tab"
                );
                shell.palette.as_mut().expect("palette open").query = "split up".into();
                assert_eq!(shell.palette_commands(), vec![Command::SplitUp]);
                shell.close_palette(window, cx);
            });
        });
        shell.read_with(cx, |shell, _| assert!(shell.palette.is_none()));
    }

    #[gpui::test]
    fn open_with_selector_lists_editors_and_closes_with_escape(cx: &mut TestAppContext) {
        let dir = crate::test_tmp().join(format!("corte2-open-with-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (shell, cx) = loaded_shell(cx);
        let mut workspace = Workspace::default();
        let (_, space_id) = workspace.add_project("repo", dir.to_str().unwrap(), None);
        workspace.select_space(&space_id);
        shell.update(cx, |shell, _| {
            shell.workspace = workspace;
            shell.workspace_loaded = true;
            shell.editors = vec![
                EditorInfo { id: "vscode".into(), label: "VS Code".into(), command: "C:/fake/Code.exe".into() },
                EditorInfo { id: "zed".into(), label: "Zed".into(), command: "C:/fake/Zed.exe".into() },
            ];
        });
        draw(cx);
        assert!(cx.debug_bounds("open-with").is_some(), "Open with sits beside the + and window controls");
        click(cx, "open-with");
        draw(cx);
        shell.read_with(cx, |shell, _| assert!(shell.editor_menu_open));
        assert!(cx.debug_bounds("open-with-menu").is_some());
        assert!(cx.debug_bounds("open-with-vscode").is_some());
        assert!(cx.debug_bounds("open-with-zed").is_some());
        assert!(cx.debug_bounds("open-with-explorer").is_some());
        cx.simulate_keystrokes("escape");
        draw(cx);
        shell.read_with(cx, |shell, _| assert!(!shell.editor_menu_open));
        shell.update(cx, |shell, _| shell.editors.clear());
        click(cx, "open-with");
        draw(cx);
        assert!(cx.debug_bounds("open-with-vscode").is_some(), "fixed menu still offers VS Code when detection finds nothing");
        assert!(cx.debug_bounds("open-with-zed").is_some());
        assert!(cx.debug_bounds("open-with-explorer").is_some());
        click(cx, "open-with-vscode");
        draw(cx);
        shell.read_with(cx, |shell, _| {
            assert!(!shell.editor_menu_open);
            assert_eq!(shell.notice.as_deref(), Some("VS Code isn't installed."));
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn open_with_and_new_tab_stay_pinned_when_a_terminal_tab_is_active(cx: &mut TestAppContext) {
        let dir = crate::test_tmp().join(format!("corte2-open-with-tabbar-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (shell, cx) = loaded_shell(cx);
        let mut workspace = Workspace::default();
        let (_, space_id) = workspace.add_project("repo", dir.to_str().unwrap(), None);
        workspace.select_space(&space_id);
        shell.update(cx, |shell, _| {
            shell.workspace = workspace;
            shell.workspace_loaded = true;
        });
        draw(cx);
        let empty_open = cx.debug_bounds("open-with").expect("Open with without tabs");
        let empty_add = cx.debug_bounds("new-tab").expect("new tab without tabs");
        shell.update(cx, |shell, _| {
            shell.workspace.add_tab(&space_id, "one", "t1").unwrap();
        });
        draw(cx);
        let open = cx.debug_bounds("open-with").expect("Open with with an active tab");
        let add = cx.debug_bounds("new-tab").expect("new tab with an active tab");
        let controls = cx.debug_bounds("window-controls").expect("window controls");
        assert!(open.origin.x <= empty_open.origin.x + px(1.0), "Open with must not move left when tabs appear: {open:?} vs {empty_open:?}");
        assert!(add.origin.x <= empty_add.origin.x + px(1.0), "new tab must not move left when tabs appear: {add:?} vs {empty_add:?}");
        assert!(open.right() <= controls.left() + px(1.0), "Open with stays beside the window controls");
        assert!(add.right() <= controls.left() + px(1.0), "new tab stays beside the window controls");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn add_project_path_adds_an_existing_folder(cx: &mut TestAppContext) {
        let dir = crate::test_tmp().join(format!("corte2-shell-project-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (shell, cx) = loaded_shell(cx);
        let missing = crate::test_tmp().join("corte2-missing-folder");
        let _ = std::fs::remove_dir_all(&missing);
        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                shell.add_project_path(missing.to_string_lossy().into_owned(), window, cx);
            });
        });
        cx.run_until_parked();
        shell.read_with(cx, |shell, _| {
            assert!(shell.notice.as_deref().is_some_and(|notice| notice.contains("doesn't exist")));
        });
        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                shell.add_project_path(dir.to_string_lossy().into_owned(), window, cx);
            });
        });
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
    fn sidebar_relative_activity_and_worktree_titles_follow_the_design() {
        let now = 1_000_000_000;
        assert_eq!(relative_activity(None, now), None);
        assert_eq!(relative_activity(Some(now - 120_000), now).as_deref(), Some("2m"));
        assert_eq!(relative_activity(Some(now - 3 * 3_600_000), now).as_deref(), Some("3h"));
        assert_eq!(relative_activity(Some(now - 2 * 86_400_000), now).as_deref(), Some("2d"));

        let mut space = sasori_domain::Space {
            id: "sp1".into(),
            project_id: Some("p1".into()),
            name: "repo".into(),
            folder: r"C:\src\repo".into(),
            machine: None,
            branch: None,
            tabs: Vec::new(),
            active_tab: None,
        };
        let project = sasori_domain::Project {
            id: "p1".into(),
            name: "repo".into(),
            path: r"C:\src\repo".into(),
            machine: None,
            collapsed: false,
            folder_id: None,
            sleeping: false,
        };
        assert_eq!(space_title(Some(&space), Some(&project), Some(&project_info("feat/pane-focus", false))), "pane-focus");
        assert_eq!(space_title(Some(&space), Some(&project), Some(&project_info("develop", false))), "develop");
        space.name = "linked".into();
        assert_eq!(space_title(Some(&space), Some(&project), Some(&project_info("main", true))), "repo");
    }

    #[test]
    fn git_change_stats_format_and_summary() {
        assert_eq!(format_diff_stat(0), "0");
        assert_eq!(format_diff_stat(999), "999");
        assert_eq!(format_diff_stat(1000), "1k");
        assert_eq!(format_diff_stat(1100), "1.1k");
        assert_eq!(format_diff_stat(2800), "2.8k");
        let repo = crate::git::RepoChanges {
            branch: Some("main".into()),
            upstream: None,
            ahead: 2,
            behind: 1,
            entries: vec![crate::git::ChangeEntry {
                rel: "src/main.rs".into(),
                orig_rel: None,
                index: 'M',
                worktree: 'M',
                staged_added: 10,
                staged_deleted: 2,
                unstaged_added: 5,
                unstaged_deleted: 1,
            }],
        };
        let summary = summary_from_repo(&repo);
        assert_eq!(
            summary,
            GitChangeSummary {
                files: 1,
                added: 15,
                deleted: 3,
                ahead: 2,
                behind: 1,
            }
        );
    }

    #[gpui::test]
    fn project_row_and_hover_show_git_summary_and_links(cx: &mut TestAppContext) {
        let (shell, cx) = loaded_shell(cx);
        let mut workspace = Workspace::default();
        workspace.files_visible = false;
        let (project, space) = workspace.add_project("repo", r"C:\repo", None);
        workspace.select_space(&space);
        let item = |number: u64, state: &str, is_pr: bool| GithubItem {
            number,
            title: format!("Item {number}"),
            state: state.into(),
            url: format!("https://example.test/{number}"),
            author: "ana".into(),
            is_pr,
            updated_at: format!("2026-01-{:02}T00:00:00Z", number.min(28)),
        };
        shell.update(cx, |shell, _| {
            shell.workspace = workspace;
            shell.workspace_loaded = true;
            shell.project_info.insert(
                project.clone(),
                ProjectInfo {
                    branch: Some("develop".into()),
                    worktree: false,
                    branches: vec!["develop".into(), "main".into()],
                    favicon: None,
                    changes: Some(GitChangeSummary {
                        files: 3,
                        added: 2800,
                        deleted: 1100,
                        ahead: 1,
                        behind: 0,
                    }),
                    github: true,
                },
            );
            shell.project_links.insert(
                project.clone(),
                ProjectLinksEntry {
                    state: ProjectLinksState::Ready(GithubLinks {
                        open: Vec::new(),
                        merged_closed: vec![item(1, "MERGED", true), item(2, "CLOSED", true), item(3, "MERGED", true)],
                        suggested: (10..18).map(|number| item(number, "MERGED", true)).collect(),
                    }),
                    generation: 0,
                    fetched_at: Some(std::time::Instant::now()),
                },
            );
            shell.rebuild_sidebar();
        });
        draw(cx);
        let stats_selector: &'static str = Box::leak(format!("project-git-changes-{project}").into_boxed_str());
        assert!(cx.debug_bounds(stats_selector).is_some(), "project row shows live git changes");
        let badge_selector: &'static str = Box::leak(format!("project-badge-{project}").into_boxed_str());
        let badge = cx.debug_bounds(badge_selector).expect("project letter badge");
        assert_eq!(badge.size, gpui::Size::new(px(14.0), px(14.0)), "letter badge matches favicon size");

        shell.update(cx, |shell, _| {
            shell.project_info.get_mut(&project).unwrap().changes = Some(GitChangeSummary {
                files: 0,
                added: 0,
                deleted: 0,
                ahead: 0,
                behind: 0,
            });
            shell.rebuild_sidebar();
        });
        draw(cx);
        assert!(cx.debug_bounds(stats_selector).is_none(), "clean repositories hide the changes summary");

        shell.update(cx, |shell, _| {
            shell.project_info.get_mut(&project).unwrap().changes = Some(GitChangeSummary {
                files: 3,
                added: 2800,
                deleted: 1100,
                ahead: 1,
                behind: 0,
            });
            shell.rebuild_sidebar();
        });
        draw(cx);
        draw(cx);
        let row_selector: &'static str = Box::leak(format!("project-row-{project}").into_boxed_str());
        let row = cx.debug_bounds(row_selector).expect("project row");
        cx.simulate_mouse_move(row.center(), None::<MouseButton>, Modifiers::default());
        cx.executor().advance_clock(Duration::from_millis(400));
        cx.run_until_parked();
        draw(cx);
        draw(cx);
        cx.run_until_parked();
        draw(cx);
        let links_selector: &'static str = Box::leak(format!("project-links-{project}").into_boxed_str());
        let card_selector: &'static str = Box::leak(format!("project-hover-card-{project}").into_boxed_str());
        let card = cx.debug_bounds(card_selector).expect("hover card content");
        assert!(card.origin.x >= row.origin.x + row.size.width, "hover card opens to the right of the project row");
        assert!(cx.debug_bounds(links_selector).is_some(), "hover shows the links panel");
        let suggested_selector: &'static str = Box::leak(format!("project-links-{project}-suggested").into_boxed_str());
        assert!(cx.debug_bounds(suggested_selector).is_some(), "suggested section is expanded by default");
        let merged_selector: &'static str = Box::leak(format!("project-links-{project}-merged").into_boxed_str());
        let merged = cx.debug_bounds(merged_selector).expect("merged section");
        cx.simulate_click(merged.center(), Modifiers::default());
        draw(cx);
        let merged_row_selector: &'static str = Box::leak(format!("project-link-{project}-merged-pr-1").into_boxed_str());
        assert!(cx.debug_bounds(merged_row_selector).is_some(), "clicking a section expands its rows");
        let more_selector: &'static str = Box::leak(format!("project-links-{project}-suggested-more").into_boxed_str());
        assert!(cx.debug_bounds(more_selector).is_some(), "long sections offer Show all");

        shell.update(cx, |shell, _| {
            shell.project_info.get_mut(&project).unwrap().github = false;
            shell.rebuild_sidebar();
        });
        draw(cx);
        draw(cx);
        assert!(cx.debug_bounds(card_selector).is_some(), "non-GitHub hover still shows the project card");
        assert!(cx.debug_bounds(links_selector).is_none(), "non-GitHub repositories hide the GitHub links panel");
    }

    #[gpui::test]
    fn sidebar_collapses_and_expands(cx: &mut TestAppContext) {
        let (shell, cx) = loaded_shell(cx);
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        let collapse = cx.debug_bounds("sidebar-toggle").expect("sidebar expand/collapse control");
        cx.simulate_mouse_move(collapse.center(), None::<MouseButton>, Modifiers::default());
        cx.simulate_click(collapse.center(), Modifiers::default());
        shell.read_with(cx, |shell, _| assert!(shell.sidebar_collapsed));

        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        let expand = cx.debug_bounds("sidebar-toggle").expect("sidebar toggle remains in the tab bar");
        assert!(f32::from(expand.origin.x) >= 7.0, "collapsed toggle keeps horizontal padding: {expand:?}");
        let center_y = f32::from(expand.origin.y) + f32::from(expand.size.height) / 2.0;
        assert!((center_y - TAB_BAR_HEIGHT / 2.0).abs() < 1.5, "collapsed toggle stays vertically centered: {expand:?}");
        cx.simulate_mouse_move(expand.center(), None::<MouseButton>, Modifiers::default());
        cx.simulate_click(expand.center(), Modifiers::default());
        shell.read_with(cx, |shell, _| assert!(!shell.sidebar_collapsed));
    }

    #[gpui::test]
    fn sidebar_footer_actions_align_to_the_bottom(cx: &mut TestAppContext) {
        let (shell, cx) = loaded_shell(cx);
        let dir = crate::test_tmp().join(format!("sasori-footer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut workspace = Workspace::default();
        let (_, space) = workspace.add_project("repo", dir.to_str().unwrap(), None);
        workspace.select_space(&space);
        shell.update(cx, |shell, _| {
            shell.workspace = workspace;
            shell.workspace_loaded = true;
        });
        draw(cx);
        let footer = cx.debug_bounds("sidebar-footer").expect("sidebar footer");
        let settings = cx.debug_bounds("open-settings").expect("settings button");
        assert!(settings.center().y > footer.center().y, "footer actions sit in the lower half of the footer");
        assert!(f32::from(footer.bottom() - settings.bottom()) <= 12.0, "footer actions keep a small bottom padding");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn project_context_menu_opens_actions_and_closes_project(cx: &mut TestAppContext) {
        let (shell, cx) = loaded_shell(cx);
        let mut workspace = Workspace::default();
        let (project, space) = workspace.add_project("repo", r"C:\repo", None);
        workspace.add_tab(&space, "work", "t1").unwrap();
        workspace.select_space(&space);
        shell.update(cx, |shell, _| {
            shell.workspace = workspace;
            shell.workspace_loaded = true;
            shell.agents = vec![
                crate::agents::AgentInfo { id: "claude".into(), label: "Claude".into(), command: "C:/fake/claude.exe".into() },
                crate::agents::AgentInfo { id: "codex".into(), label: "Codex".into(), command: "C:/fake/codex.cmd".into() },
                crate::agents::AgentInfo { id: "antigravity".into(), label: "Antigravity".into(), command: "C:/fake/agy.exe".into() },
            ];
            shell.rebuild_sidebar();
        });
        let row_selector: &'static str = Box::leak(format!("project-row-{project}").into_boxed_str());
        right_click(cx, row_selector);
        shell.read_with(cx, |shell, _| assert!(shell.project_menu.is_some(), "right-clicking a project opens its menu"));
        draw(cx);
        for item in [
            "project-menu",
            "project-menu-new-worktree",
            "project-menu-agent-claude",
            "project-menu-agent-codex",
            "project-menu-agent-antigravity",
            "project-menu-new-terminal",
            "project-menu-close",
        ] {
            assert!(cx.debug_bounds(item).is_some(), "{item} is in the project context menu");
        }
        click(cx, "project-menu-new-worktree");
        draw(cx);
        shell.read_with(cx, |shell, _| {
            assert!(matches!(&shell.tool, Some(ToolOverlay::Worktree(dialog)) if dialog.project_id.as_deref() == Some(project.as_str())));
        });
        cx.update(|window, app| shell.update(app, |shell, cx| shell.close_tool(window, cx)));
        right_click(cx, row_selector);
        click(cx, "project-menu-close");
        draw(cx);
        shell.read_with(cx, |shell, _| {
            assert!(shell.workspace.project(&project).is_none());
            assert!(shell.workspace.space(&space).is_none());
            assert!(shell.project_menu.is_none());
            assert!(shell.sidebar_rows.iter().all(|row| !matches!(row, SidebarRow::Project { .. })));
        });
    }

    #[gpui::test]
    fn workspace_selector_lists_branches(cx: &mut TestAppContext) {
        let (shell, cx) = loaded_shell(cx);
        let mut workspace = Workspace::default();
        let (project_a, space_a) = workspace.add_project("repo", r"C:\repo", None);
        workspace.add_tab(&space_a, "work", "t1").unwrap();
        let (project_b, _space_b) = workspace.add_project("other", r"C:\other", None);
        workspace.add_tab(&_space_b, "other", "t2").unwrap();
        workspace.select_space(&space_a);
        shell.update(cx, |shell, _| {
            shell.workspace = workspace;
            shell.workspace_loaded = true;
            shell.project_info.insert(
                project_a.clone(),
                ProjectInfo {
                    branch: Some("feat/pane-focus".into()),
                    worktree: false,
                    branches: vec!["develop".into(), "feat/pane-focus".into()],
                    favicon: None,
                    changes: None,
                    github: false,
                },
            );
            shell.project_info.insert(
                project_b.clone(),
                ProjectInfo {
                    branch: Some("develop".into()),
                    worktree: false,
                    branches: vec!["develop".into()],
                    favicon: None,
                    changes: None,
                    github: false,
                },
            );
            shell.rebuild_sidebar();
        });
        apply(&shell, cx, SessionEvent::Reset(vec![terminal("t1", "one", r"C:\repo", None), terminal("t2", "two", r"C:\other", None)]));
        shell.read_with(cx, |shell, _| assert_eq!(shell.selector_label(), "repo / feat/pane-focus"));

        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        let header = cx.debug_bounds("workspace-selector").expect("workspace selector header");
        cx.simulate_mouse_move(header.center(), None::<MouseButton>, Modifiers::default());
        cx.simulate_click(header.center(), Modifiers::default());
        shell.read_with(cx, |shell, _| assert!(shell.selector_open, "clicking the header opens the workspace selector"));

        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        assert!(cx.debug_bounds("selector-branch-current").is_some(), "current branch is listed");
        let other = cx.debug_bounds("selector-branch-other").expect("other branch is listed");
        cx.simulate_mouse_move(other.center(), None::<MouseButton>, Modifiers::default());
        assert!(cx.debug_bounds("selector-branch-other").is_some());
        let current = cx.debug_bounds("selector-branch-current").expect("current branch option");
        cx.simulate_mouse_move(current.center(), None::<MouseButton>, Modifiers::default());
        cx.simulate_click(current.center(), Modifiers::default());
        shell.read_with(cx, |shell, _| {
            assert!(!shell.selector_open, "choosing a branch closes the selector");
            assert_eq!(shell.workspace.active_space_id().as_deref(), Some(space_a.as_str()));
        });
    }

    #[gpui::test]
    fn tab_label_follows_the_live_session_name(cx: &mut TestAppContext) {
        let (shell, cx) = loaded_shell(cx);
        apply(&shell, cx, SessionEvent::Reset(vec![terminal("t1", "pwsh", r"C:\repo", None)]));
        shell.read_with(cx, |shell, _| {
            let tab = shell.workspace.active_tab().unwrap().1;
            assert_eq!(shell.tab_label(tab), "pwsh");
        });
        apply(&shell, cx, SessionEvent::Upsert(terminal("t1", "OpenCode", r"C:\repo", None)));
        shell.read_with(cx, |shell, _| {
            let tab = shell.workspace.active_tab().unwrap().1;
            assert_eq!(shell.tab_label(tab), "OpenCode");
        });
    }

    #[test]
    fn agent_icons_recognize_opencode_oh_my_pi_and_named_agents() {
        let mut t = terminal("t1", "pwsh", r"C:\repo", None);
        assert_eq!(agent_icon_kind(Some(&t), None), AgentIconKind::Terminal);
        t.name = Some("opencode".into());
        assert_eq!(agent_icon_kind(Some(&t), None), AgentIconKind::OpenCode);
        t.name = Some("oh-my-pi".into());
        assert_eq!(agent_icon_kind(Some(&t), None), AgentIconKind::Pi);
        t.name = None;
        t.program = "omp".into();
        assert_eq!(agent_icon_kind(Some(&t), None), AgentIconKind::Pi);
        t.program = "pwsh".into();
        let status = |app: &str| AgentStatus { state: AgentState::Idle, app: Some(app.into()), message: None };
        assert_eq!(agent_icon_kind(Some(&t), Some(&status("opencode"))), AgentIconKind::OpenCode);
        assert_eq!(agent_icon_kind(Some(&t), Some(&status("pi"))), AgentIconKind::Pi);
        assert_eq!(agent_icon_kind(Some(&t), Some(&status("claude"))), AgentIconKind::Claude);
        assert_eq!(agent_icon_kind(Some(&t), Some(&status("codex"))), AgentIconKind::Codex);
        assert_eq!(agent_icon_kind(Some(&t), Some(&status("copilot"))), AgentIconKind::Copilot);
        assert_eq!(agent_icon_kind(Some(&t), Some(&status("antigravity"))), AgentIconKind::Antigravity);
        t.program = "agy".into();
        assert_eq!(agent_icon_kind(Some(&t), None), AgentIconKind::Antigravity);
        t.program = "pwsh".into();
        assert_eq!(agent_icon_kind_for_id("copilot"), AgentIconKind::Copilot);
        assert_eq!(agent_icon_kind_for_id("antigravity"), AgentIconKind::Antigravity);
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

    fn draw(cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
    }

    fn files_shell<'a>(cx: &'a mut TestAppContext, name: &str) -> (Entity<Shell>, &'a mut VisualTestContext, std::path::PathBuf) {
        let dir = crate::test_tmp().join(format!("sasori-shell-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join(".gitignore"), "ignored.txt\n").unwrap();
        std::fs::write(dir.join("README.md"), "# repo\n").unwrap();
        std::fs::write(dir.join("ignored.txt"), "secret\n").unwrap();
        std::fs::write(dir.join("src/main.rs"), "fn focus_pane() {}\nlet x = focus_pane();\n").unwrap();
        let (shell, cx) = loaded_shell(cx);
        let mut workspace = Workspace::default();
        let (_, space_id) = workspace.add_project("repo", dir.to_str().unwrap(), None);
        workspace.select_space(&space_id);
        shell.update(cx, |shell, _| {
            shell.workspace = workspace;
            shell.workspace_loaded = true;
        });
        draw(cx);
        cx.run_until_parked();
        draw(cx);
        cx.run_until_parked();
        (shell, cx, dir)
    }

    fn click(cx: &mut VisualTestContext, debug: &'static str) {
        draw(cx);
        let bounds = cx.debug_bounds(debug).unwrap_or_else(|| panic!("missing bounds for {debug}"));
        cx.simulate_mouse_move(bounds.center(), None::<MouseButton>, Modifiers::default());
        cx.simulate_click(bounds.center(), Modifiers::default());
    }

    fn right_click(cx: &mut VisualTestContext, debug: &'static str) {
        draw(cx);
        let bounds = cx.debug_bounds(debug).unwrap_or_else(|| panic!("missing bounds for {debug}"));
        cx.simulate_mouse_move(bounds.center(), None::<MouseButton>, Modifiers::default());
        cx.simulate_mouse_down(bounds.center(), MouseButton::Right, Modifiers::default());
        cx.simulate_mouse_up(bounds.center(), MouseButton::Right, Modifiers::default());
    }

    fn submit_name_prompt(cx: &mut VisualTestContext, shell: &Entity<Shell>, value: &str) {
        draw(cx);
        assert!(cx.debug_bounds("files-name-prompt").is_some(), "name prompt is shown");
        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                if let Some(Prompt::FilesName(prompt)) = shell.prompt.as_ref() {
                    prompt.input.update(cx, |state, cx| state.set_value(value, window, cx));
                }
                shell.submit_files_name_prompt(window, cx);
            });
        });
        cx.run_until_parked();
        draw(cx);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn files_tree_loads_lazily_and_expands_folders(cx: &mut TestAppContext) {
        let (shell, cx, dir) = files_shell(cx, "tree");
        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.files.root.as_deref(), Some(dir.to_str().unwrap()));
            let names: Vec<&str> = shell.files.rows.iter().map(|row| row.name.as_str()).collect();
            assert!(names.contains(&"src"));
            assert!(names.contains(&"README.md"));
            let ignored = shell.files.rows.iter().find(|row| row.rel == "ignored.txt").expect("ignored files are shown dimmed");
            assert!(ignored.ignored, ".gitignore entries are flagged instead of hidden");
            let readme = shell.files.rows.iter().find(|row| row.rel == "README.md").unwrap();
            assert!(!readme.ignored);
            assert!(!shell.files.expanded.contains("src"));
        });
        shell.update(cx, |shell, _| {
            shell.files.git = RepoStatus { changes: vec![GitChange { rel: "src/main.rs".into(), code: 'M' }], count: 1 };
            shell.rebuild_tree_rows();
        });
        click(cx, "file-row-src");
        cx.run_until_parked();
        draw(cx);
        cx.run_until_parked();
        shell.read_with(cx, |shell, _| {
            assert!(shell.files.expanded.contains("src"));
            let file = shell.files.rows.iter().find(|row| row.rel == "src/main.rs").expect("src/main.rs is loaded on expand");
            assert_eq!(file.status, Some('M'));
        });
        click(cx, "file-row-src/main.rs");
        cx.run_until_parked();
        draw(cx);
        cx.run_until_parked();
        shell.read_with(cx, |shell, _| {
            assert!(matches!(shell.files.open_file, Some(OpenFileView::Ready(_))));
            assert_eq!(shell.files_panel_width(), 240.0, "the Files tree keeps its own width");
            assert_eq!(shell.files.mode, InspectorMode::Files);
            let width = shell.editor_panel_width(1280.0);
            assert!((400.0..=520.0).contains(&width), "editor dock width is {width}");
        });
        assert!(cx.debug_bounds("file-row-src").is_some(), "Files tree stays visible beside the editor");
        assert!(cx.debug_bounds("editor-panel").is_some(), "editor opens in its own dock");
        assert!(cx.debug_bounds("editor-cursor").is_some());
        assert!(cx.debug_bounds("editor-language").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn refresh_files(cx: &mut VisualTestContext, shell: &Entity<Shell>) {
        cx.update(|window, app| {
            shell.update(app, |shell, cx| shell.on_files_changed(window, cx));
        });
        cx.run_until_parked();
        draw(cx);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn files_tree_refreshes_external_changes_and_collapsed_folders(cx: &mut TestAppContext) {
        let (shell, cx, dir) = files_shell(cx, "auto-refresh");
        std::fs::write(dir.join("external.txt"), "hello\n").unwrap();
        refresh_files(cx, &shell);
        shell.read_with(cx, |shell, _| {
            assert!(
                shell.files.rows.iter().any(|row| row.rel == "external.txt"),
                "new root files appear without reopening the panel"
            );
        });

        click(cx, "file-row-src");
        cx.run_until_parked();
        draw(cx);
        cx.run_until_parked();
        assert!(cx.debug_bounds("file-row-src/main.rs").is_some(), "expanded folder loads its entries");

        std::fs::rename(dir.join("src/main.rs"), dir.join("src/renamed.rs")).unwrap();
        refresh_files(cx, &shell);
        shell.read_with(cx, |shell, _| {
            assert!(shell.files.rows.iter().any(|row| row.rel == "src/renamed.rs"), "renamed files replace their old row");
            assert!(shell.files.rows.iter().all(|row| row.rel != "src/main.rs"), "the old name is removed");
        });

        click(cx, "file-row-src");
        cx.run_until_parked();
        draw(cx);
        cx.run_until_parked();
        std::fs::write(dir.join("src/hidden.txt"), "inside a collapsed folder\n").unwrap();
        refresh_files(cx, &shell);
        shell.read_with(cx, |shell, _| {
            assert!(shell.files.rows.iter().all(|row| row.rel != "src/hidden.txt"), "collapsed folders stay collapsed");
        });
        click(cx, "file-row-src");
        cx.run_until_parked();
        draw(cx);
        cx.run_until_parked();
        shell.read_with(cx, |shell, _| {
            assert!(
                shell.files.rows.iter().any(|row| row.rel == "src/hidden.txt"),
                "expanding a folder after external changes lists fresh entries"
            );
        });

        std::fs::remove_file(dir.join("src/renamed.rs")).unwrap();
        refresh_files(cx, &shell);
        shell.read_with(cx, |shell, _| {
            assert!(shell.files.rows.iter().all(|row| row.rel != "src/renamed.rs"), "deleted files disappear");
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn files_tree_scrolls_to_the_last_row(cx: &mut TestAppContext) {
        let dir = crate::test_tmp().join(format!("sasori-shell-files-scroll-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for index in 0..80 {
            std::fs::write(dir.join(format!("file-{index:02}.txt")), "x\n").unwrap();
        }
        let (shell, cx) = loaded_shell(cx);
        let mut workspace = Workspace::default();
        let (_, space_id) = workspace.add_project("repo", dir.to_str().unwrap(), None);
        workspace.select_space(&space_id);
        shell.update(cx, |shell, _| {
            shell.workspace = workspace;
            shell.workspace_loaded = true;
        });
        draw(cx);
        cx.run_until_parked();
        draw(cx);
        cx.run_until_parked();
        let anchor = cx.debug_bounds("file-row-file-00.txt").expect("tree row");
        for _ in 0..40 {
            cx.simulate_event(ScrollEvent {
                position: anchor.center(),
                delta: ScrollDelta::Pixels(point(px(0.), px(-120.))),
                ..Default::default()
            });
            draw(cx);
        }
        assert!(cx.debug_bounds("file-row-file-79.txt").is_some(), "the last row is reachable by scrolling");
        let scrolled = shell.read_with(cx, |shell, _| shell.files.tree_list.logical_scroll_top());
        assert!(scrolled.item_ix > 0, "the tree scrolled away from the top");
        shell.update(cx, |shell, _| shell.rebuild_tree_rows());
        draw(cx);
        shell.read_with(cx, |shell, _| {
            let after = shell.files.tree_list.logical_scroll_top();
            assert_eq!(after.item_ix, scrolled.item_ix, "rebuilding rows keeps the tree scroll position");
        });
        assert!(cx.debug_bounds("file-row-file-79.txt").is_some(), "the last row stays visible after a row rebuild");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn hiding_files_shows_a_reopen_button(cx: &mut TestAppContext) {
        let (shell, cx, dir) = files_shell(cx, "hidden");
        let space_id = shell.read_with(cx, |shell, _| shell.workspace.active_space_id().unwrap());
        shell.update(cx, |shell, _| {
            shell.workspace.add_tab(&space_id, "work", "t1").unwrap();
        });
        apply(&shell, cx, SessionEvent::Reset(vec![terminal("t1", "pwsh", dir.to_str().unwrap(), None)]));
        click(cx, "files-close");
        draw(cx);
        shell.read_with(cx, |shell, _| assert!(!shell.workspace.files_visible));
        assert!(cx.debug_bounds("show-files").is_some(), "the Files reopen button is shown when hidden");
        let pane_id = shell.read_with(cx, |shell, _| shell.workspace.active_tab().unwrap().1.focused_pane_id().unwrap());
        let close_selector: &'static str = Box::leak(format!("pane-close-{pane_id}").into_boxed_str());
        let reopen = cx.debug_bounds("show-files").expect("Files reopen button bounds");
        let close = cx.debug_bounds(close_selector).expect("pane close button bounds");
        assert!(reopen.left() >= close.right(), "the Files reopen button sits to the right of the pane close button");
        assert!(reopen.origin.x > close.origin.x, "the Files reopen button stays at the far right");
        click(cx, "show-files");
        draw(cx);
        shell.read_with(cx, |shell, _| assert!(shell.workspace.files_visible));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn search_in_files_lists_matches_preserves_state_and_opens_result(cx: &mut TestAppContext) {
        let (shell, cx, dir) = files_shell(cx, "search");
        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                shell.open_search(window, cx);
                shell.files.query = "focus_pane".into();
                if let Some(input) = shell.files.search_input.clone() {
                    input.update(cx, |state, cx| state.set_value("focus_pane", window, cx));
                }
                shell.start_search(0, window, cx);
            });
        });
        cx.run_until_parked();
        draw(cx);
        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.files.mode, InspectorMode::Search);
            let SearchStatus::Ready(outcome) = &shell.files.search_status else { panic!("expected search results") };
            assert_eq!(outcome.total, 2);
            assert_eq!(outcome.files.len(), 1);
            assert_eq!(outcome.files[0].rel, "src/main.rs");
            assert_eq!(shell.files.search_rows.len(), 3);
        });
        assert!(cx.debug_bounds("search-match-src/main.rs-1").is_some());

        click(cx, "files-nav-files");
        draw(cx);
        shell.read_with(cx, |shell, _| assert_eq!(shell.files.mode, InspectorMode::Files));
        click(cx, "files-nav-search");
        draw(cx);
        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.files.mode, InspectorMode::Search);
            assert_eq!(shell.files.query, "focus_pane");
            assert!(matches!(&shell.files.search_status, SearchStatus::Ready(outcome) if outcome.total == 2));
        });

        click(cx, "search-match-src/main.rs-1");
        cx.run_until_parked();
        draw(cx);
        cx.run_until_parked();
        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.files.mode, InspectorMode::Search, "search results stay open beside the editor");
            let Some(OpenFileView::Ready(file)) = &shell.files.open_file else { panic!("match click opens the file") };
            assert_eq!(file.rel, "src/main.rs");
            assert_eq!(file.name, "main.rs");
        });
        assert!(cx.debug_bounds("editor-panel").is_some(), "search result opens the editor dock");
        assert!(cx.debug_bounds("search-match-src/main.rs-1").is_some(), "search results remain visible");

        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                shell.open_search(window, cx);
                shell.files.regex = true;
                shell.files.query = "(".into();
                if let Some(input) = shell.files.search_input.clone() {
                    input.update(cx, |state, cx| state.set_value("(", window, cx));
                }
                shell.start_search(0, window, cx);
            });
        });
        cx.run_until_parked();
        draw(cx);
        shell.read_with(cx, |shell, _| {
            let SearchStatus::Error(message) = &shell.files.search_status else { panic!("invalid regex is an error state") };
            assert!(message.contains("Invalid regular expression"));
        });
        assert!(cx.debug_bounds("search-retry").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn files_context_menu_creates_renames_copies_and_deletes(cx: &mut TestAppContext) {
        let (shell, cx, dir) = files_shell(cx, "context-menu");
        right_click(cx, "file-row-src");
        draw(cx);
        shell.read_with(cx, |shell, _| {
            let menu = shell.files_menu.as_ref().expect("right-click opens the context menu");
            assert_eq!(menu.rel, "src");
            assert!(menu.is_dir);
        });
        for item in [
            "files-menu-new-file",
            "files-menu-new-folder",
            "files-menu-new-scratch",
            "files-menu-paste",
            "files-menu-rename",
            "files-menu-delete",
            "files-menu-cut",
            "files-menu-copy",
            "files-menu-copy-path",
            "files-menu-reveal",
            "files-menu-open-terminal",
        ] {
            assert!(cx.debug_bounds(item).is_some(), "{item} is shown for a folder");
        }
        click(cx, "files-menu-new-file");
        submit_name_prompt(cx, &shell, "new.txt");
        assert!(dir.join("src/new.txt").is_file(), "new file is created inside the folder");
        shell.read_with(cx, |shell, _| {
            assert!(shell.files.expanded.contains("src"));
            let Some(OpenFileView::Ready(file)) = &shell.files.open_file else { panic!("new file opens in the editor") };
            assert_eq!(file.rel, "src/new.txt");
        });

        right_click(cx, "file-row-src/new.txt");
        click(cx, "files-menu-rename");
        submit_name_prompt(cx, &shell, "renamed.txt");
        assert!(!dir.join("src/new.txt").exists());
        assert!(dir.join("src/renamed.txt").is_file());
        shell.read_with(cx, |shell, _| {
            let Some(OpenFileView::Ready(file)) = &shell.files.open_file else { panic!("renamed file stays open") };
            assert_eq!(file.rel, "src/renamed.txt");
            assert_eq!(file.path, dir.join("src/renamed.txt"));
        });

        right_click(cx, "file-row-src");
        click(cx, "files-menu-new-folder");
        submit_name_prompt(cx, &shell, "nested");
        assert!(dir.join("src/nested").is_dir());

        right_click(cx, "file-row-src/renamed.txt");
        click(cx, "files-menu-copy");
        shell.read_with(cx, |shell, _| {
            let clip = shell.files_clipboard.as_ref().expect("copy fills the file clipboard");
            assert_eq!(clip.rel, "src/renamed.txt");
            assert_eq!(clip.mode, FilesClipMode::Copy);
        });
        right_click(cx, "file-row-src");
        click(cx, "files-menu-paste");
        cx.run_until_parked();
        draw(cx);
        cx.run_until_parked();
        assert!(dir.join("src/renamed copy.txt").is_file(), "paste creates a unique copy name");

        right_click(cx, "file-row-src/renamed copy.txt");
        click(cx, "files-menu-cut");
        cx.update(|_, app| {
            shell.update(app, |shell, cx| {
                shell.open_files_menu(px(20.0), px(20.0), String::new(), "repo".into(), true, cx);
            });
        });
        click(cx, "files-menu-paste");
        cx.run_until_parked();
        draw(cx);
        cx.run_until_parked();
        assert!(dir.join("renamed copy.txt").is_file(), "cut and paste moves the file");
        assert!(!dir.join("src/renamed copy.txt").exists());
        shell.read_with(cx, |shell, _| {
            assert!(shell.files_clipboard.is_none(), "cut clears the clipboard after a successful paste");
        });

        right_click(cx, "file-row-renamed copy.txt");
        click(cx, "files-menu-copy-path");
        cx.update(|_, app| {
            let clip = app.read_from_clipboard().and_then(|item| item.text()).expect("copy path writes text to the clipboard");
            assert_eq!(clip, dir.join("renamed copy.txt").to_string_lossy());
        });

        right_click(cx, "file-row-renamed copy.txt");
        click(cx, "files-menu-delete");
        draw(cx);
        assert!(cx.debug_bounds("delete-prompt").is_some());
        click(cx, "delete-confirm");
        cx.run_until_parked();
        draw(cx);
        cx.run_until_parked();
        assert!(!dir.join("renamed copy.txt").exists(), "delete removes the file");

        cx.update(|window, app| {
            shell.update(app, |shell, cx| shell.run_command(Command::NewScratchFile, window, cx));
        });
        cx.run_until_parked();
        draw(cx);
        cx.run_until_parked();
        let scratch_path = shell.read_with(cx, |shell, _| {
            let Some(OpenFileView::Ready(file)) = &shell.files.open_file else { panic!("scratch file opens in the editor") };
            assert!(file.path.starts_with(crate::app_home::dir().join("scratch")), "scratch lives in Sasori's home: {:?}", file.path);
            file.path.clone()
        });
        let _ = std::fs::remove_file(&scratch_path);
        cx.update(|window, app| shell.update(app, |shell, cx| shell.close_open_file_now(window, cx)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn editor_dock_keeps_tree_visible_and_handles_find_goto_and_resize(cx: &mut TestAppContext) {
        let (shell, cx, dir) = files_shell(cx, "dock");
        cx.update(|window, app| shell.update(app, |shell, cx| shell.open_file_now("src/main.rs".into(), None, window, cx)));
        cx.run_until_parked();
        draw(cx);
        cx.run_until_parked();
        assert!(cx.debug_bounds("file-row-src").is_some(), "tree remains beside the editor");
        assert!(cx.debug_bounds("editor-panel").is_some());
        assert!(cx.debug_bounds("editor-resize").is_some());
        let before_width = shell.read_with(cx, |shell, cx| {
            let Some(OpenFileView::Ready(file)) = &shell.files.open_file else { panic!("file opened") };
            assert_eq!(file.language, "rust");
            assert_eq!(file.editor.read(cx).language_name().as_ref(), "rust");
            assert_eq!(shell.files_panel_width(), 240.0);
            shell.editor_panel_width(1280.0)
        });
        cx.update(|_, app| crate::keys::install(app));
        cx.simulate_keystrokes("ctrl-f");
        cx.run_until_parked();
        shell.read_with(cx, |shell, _| {
            assert!(matches!(shell.editor_bar.as_ref().map(|bar| bar.mode), Some(EditorBarMode::Find)), "Ctrl+F opens the find bar in the editor");
        });
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        shell.read_with(cx, |shell, _| assert!(shell.editor_bar.is_none(), "Escape closes the editor bar"));

        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                shell.open_editor_find(window, cx);
                if let Some(bar) = shell.editor_bar.as_ref() {
                    bar.input.update(cx, |state, cx| state.set_value("focus_pane", window, cx));
                }
                shell.on_editor_find_changed(cx);
            });
        });
        cx.run_until_parked();
        draw(cx);
        assert!(cx.debug_bounds("editor-find-next").is_some());
        shell.read_with(cx, |shell, cx| {
            let Some(OpenFileView::Ready(file)) = &shell.files.open_file else { panic!("file opened") };
            let session = file.editor.read(cx).search_session();
            assert!(session.is_active(), "find highlights matches in the editor");
            assert_eq!(session.query, "focus_pane");
            assert_eq!(session.matcher.len(), 2);
        });
        cx.update(|window, app| shell.update(app, |shell, cx| shell.editor_find_step(1, window, cx)));
        shell.read_with(cx, |shell, cx| {
            let Some(OpenFileView::Ready(file)) = &shell.files.open_file else { panic!("file opened") };
            let editor = file.editor.read(cx);
            assert_eq!(editor.search_session().matcher.label(), "2/2");
            assert!(!editor.selected_range().is_empty(), "the active match is selected");
        });

        cx.update(|window, app| shell.update(app, |shell, cx| shell.close_editor_bar(window, cx)));
        cx.simulate_keystrokes("ctrl-g");
        cx.run_until_parked();
        shell.read_with(cx, |shell, _| {
            assert!(matches!(shell.editor_bar.as_ref().map(|bar| bar.mode), Some(EditorBarMode::GoToLine)), "Ctrl+G opens go-to-line");
        });
        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                if let Some(bar) = shell.editor_bar.as_ref() {
                    bar.input.update(cx, |state, cx| state.set_value("2", window, cx));
                }
                shell.submit_go_to_line(window, cx);
            });
        });
        shell.read_with(cx, |shell, cx| {
            assert!(shell.editor_bar.is_none(), "go to line closes its bar");
            let Some(OpenFileView::Ready(file)) = &shell.files.open_file else { panic!("file opened") };
            assert_eq!(file.editor.read(cx).cursor_position().line, 1);
        });

        draw(cx);
        let bounds = cx.debug_bounds("editor-resize").expect("editor resize handle");
        let start = bounds.center();
        let end = point(start.x + px(40.0), start.y);
        cx.simulate_mouse_move(start, None::<MouseButton>, Modifiers::default());
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        shell.read_with(cx, |shell, _| assert!(shell.sidebar_drag.is_some(), "dragging starts on the editor edge"));
        cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        shell.read_with(cx, |shell, _| {
            assert!(shell.sidebar_drag.is_none());
            assert!(shell.editor_panel_width(1280.0) < before_width, "dragging right narrows the editor dock");
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn git_test(dir: &std::path::Path, args: &[&str]) -> String {
        let output = crate::spawn::command("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("run git in test");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    fn changes_repo(name: &str) -> std::path::PathBuf {
        let dir = crate::test_tmp().join(format!("sasori-shell-changes-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        git_test(&dir, &["init", "-q"]);
        git_test(&dir, &["config", "user.name", "Sasori Test"]);
        git_test(&dir, &["config", "user.email", "sasori@example.invalid"]);
        git_test(&dir, &["config", "core.autocrlf", "false"]);
        std::fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
        std::fs::write(dir.join("b.txt"), "keep\n").unwrap();
        git_test(&dir, &["add", "-A"]);
        git_test(&dir, &["commit", "-qm", "Initial commit"]);
        std::fs::write(dir.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        git_test(&dir, &["add", "a.txt"]);
        std::fs::write(dir.join("b.txt"), "keep\nchanged\n").unwrap();
        std::fs::write(dir.join("notes.txt"), "hello\n").unwrap();
        dir
    }

    fn settle_changes(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        draw(cx);
        cx.run_until_parked();
        draw(cx);
    }

    fn changes_shell<'a>(
        cx: &'a mut TestAppContext,
        name: &str,
    ) -> (Entity<Shell>, &'a mut VisualTestContext, std::path::PathBuf) {
        let dir = changes_repo(name);
        let (shell, cx) = loaded_shell(cx);
        let mut workspace = Workspace::default();
        let (_, space_id) = workspace.add_project("repo", dir.to_str().unwrap(), None);
        workspace.select_space(&space_id);
        shell.update(cx, |shell, _| {
            shell.workspace = workspace;
            shell.workspace_loaded = true;
        });
        settle_changes(cx);
        click(cx, "files-nav-changes");
        settle_changes(cx);
        (shell, cx, dir)
    }

    #[gpui::test]
    fn changes_panel_stages_diffs_and_cancels(cx: &mut TestAppContext) {
        let (shell, cx, dir) = changes_shell(cx, "panel");
        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.files.mode, InspectorMode::Changes);
            assert_eq!(shell.inspector_width(1400.0), 320.0, "Changes inspector defaults to 320");
            let repo = shell.changes.status.as_ref().expect("repository status");
            assert_eq!(repo.staged_count(), 1);
            assert_eq!(repo.unstaged_count(), 2);
            assert!(shell.changes.status_loaded);
        });
        draw(cx);
        assert!(cx.debug_bounds("changes-stage-all").is_some());
        assert!(cx.debug_bounds("change-row-staged-a.txt").is_some());
        assert!(cx.debug_bounds("change-toggle-unstaged-b.txt").is_some());

        click(cx, "change-toggle-unstaged-b.txt");
        settle_changes(cx);
        shell.read_with(cx, |shell, _| {
            let repo = shell.changes.status.as_ref().unwrap();
            assert_eq!(repo.staged_count(), 2);
            assert_eq!(repo.unstaged_count(), 1);
        });

        click(cx, "change-toggle-staged-a.txt");
        settle_changes(cx);
        shell.read_with(cx, |shell, _| {
            let repo = shell.changes.status.as_ref().unwrap();
            assert_eq!(repo.staged_count(), 1);
            assert_eq!(repo.unstaged_count(), 2);
        });

        click(cx, "change-row-unstaged-a.txt");
        settle_changes(cx);
        shell.read_with(cx, |shell, _| {
            assert!(shell.changes.center_open);
            assert!(matches!(shell.changes.diff, DiffState::Ready(_)));
        });
        draw(cx);
        assert!(cx.debug_bounds("tab-uncommitted-changes").is_some(), "diff opens its own tab");
        assert!(cx.debug_bounds("changes-diff").is_some());
        assert!(cx.debug_bounds("changes-diff-toggle-stage").is_some());
        assert!(cx.debug_bounds("changes-diff-open-file").is_some());

        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                shell.select_change("a.txt".into(), false, window, cx);
                shell.cancel_change_diff(cx);
            });
        });
        settle_changes(cx);
        shell.read_with(cx, |shell, _| assert!(matches!(shell.changes.diff, DiffState::Cancelled)));
        draw(cx);
        assert!(cx.debug_bounds("changes-diff-retry").is_some());
        click(cx, "changes-diff-retry");
        settle_changes(cx);
        shell.read_with(cx, |shell, _| assert!(matches!(shell.changes.diff, DiffState::Ready(_))));

        click(cx, "changes-diff-toggle-stage");
        settle_changes(cx);
        shell.read_with(cx, |shell, _| {
            assert!(!shell.changes.center_open, "staging the selected side closes the stale diff");
            assert!(shell.changes.selected.is_none());
            assert_eq!(shell.changes.status.as_ref().unwrap().staged_count(), 2);
        });

        click(cx, "changes-stage-all");
        settle_changes(cx);
        shell.read_with(cx, |shell, _| assert_eq!(shell.changes.status.as_ref().unwrap().unstaged_count(), 0));
        click(cx, "changes-stage-all");
        settle_changes(cx);
        shell.read_with(cx, |shell, _| assert_eq!(shell.changes.status.as_ref().unwrap().staged_count(), 0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn changes_ai_local_draft_never_commits_and_can_be_cancelled(cx: &mut TestAppContext) {
        let (shell, cx, dir) = changes_shell(cx, "ai");
        click(cx, "change-toggle-unstaged-b.txt");
        settle_changes(cx);
        click(cx, "changes-ai-generate");
        settle_changes(cx);
        shell.read_with(cx, |shell, cx| {
            assert!(matches!(shell.changes.ai, AiState::Ready));
            let message = shell.changes.message.clone();
            assert!(message.starts_with("Update"), "local draft: {message}");
            assert!(message.contains("a.txt") && message.contains("b.txt"));
            let input = shell.changes.message_input.as_ref().expect("message input");
            assert_eq!(input.read(cx).value().as_ref(), message);
        });
        assert_eq!(git_test(&dir, &["log", "--oneline"]).lines().count(), 1, "generating never commits");
        shell.read_with(cx, |shell, _| assert_eq!(shell.changes.status.as_ref().unwrap().staged_count(), 2));

        click(cx, "changes-provider");
        draw(cx);
        assert!(cx.debug_bounds("changes-provider-menu").is_some());
        click(cx, "changes-provider-claude");
        draw(cx);
        shell.read_with(cx, |shell, _| assert_eq!(shell.changes.provider, CommitAiProvider::Claude));
        click(cx, "changes-provider");
        draw(cx);
        click(cx, "changes-provider-local");
        draw(cx);
        shell.read_with(cx, |shell, _| assert_eq!(shell.changes.provider, CommitAiProvider::Local));

        let before = shell.read_with(cx, |shell, _| shell.changes.message.clone());
        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                shell.request_ai_message(window, cx);
                shell.cancel_ai_message(cx);
            });
        });
        settle_changes(cx);
        shell.read_with(cx, |shell, _| {
            assert!(matches!(shell.changes.ai, AiState::Idle));
            assert_eq!(shell.changes.message, before, "cancelling leaves the draft untouched");
        });
        assert_eq!(git_test(&dir, &["log", "--oneline"]).lines().count(), 1, "cancelling never commits");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn changes_commit_push_failure_keeps_commit_and_history_lists_it(cx: &mut TestAppContext) {
        let (shell, cx, dir) = changes_shell(cx, "commit");
        click(cx, "changes-stage-all");
        settle_changes(cx);
        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                let input = shell.changes.message_input.clone().expect("commit message input");
                input.update(cx, |state, cx| state.set_value("Add notes and update files", window, cx));
            });
        });
        settle_changes(cx);
        shell.read_with(cx, |shell, _| assert_eq!(shell.changes.message, "Add notes and update files"));

        click(cx, "changes-commit-menu");
        draw(cx);
        assert!(cx.debug_bounds("changes-commit-menu-commit-push").is_some());
        click(cx, "changes-commit-menu-commit-push");
        settle_changes(cx);
        settle_changes(cx);
        shell.read_with(cx, |shell, _| {
            assert!(
                shell.changes.error.as_ref().is_some_and(|error| error.contains("push failed")),
                "push failure is reported: {:?}",
                shell.changes.error
            );
            assert!(shell.changes.message.is_empty(), "the commit happened so the message clears");
            let repo = shell.changes.status.as_ref().unwrap();
            assert_eq!(repo.entries.len(), 0);
        });
        assert_eq!(git_test(&dir, &["log", "--oneline"]).lines().count(), 2, "the commit is kept after a failed push");

        click(cx, "changes-tab-history");
        settle_changes(cx);
        shell.read_with(cx, |shell, _| match &shell.changes.history {
            HistoryState::Ready(entries) => {
                assert_eq!(entries.len(), 2);
                assert_eq!(entries[0].subject, "Add notes and update files");
            }
            _ => panic!("history did not load"),
        });
        draw(cx);
        assert!(cx.debug_bounds("history-row-0").is_some());

        click(cx, "changes-tab-changes");
        settle_changes(cx);
        std::fs::write(dir.join("a.txt"), "one\ntwo\nthree\nfour\n").unwrap();
        cx.update(|window, app| shell.update(app, |shell, cx| shell.load_git_status(window, cx)));
        settle_changes(cx);
        click(cx, "change-toggle-unstaged-a.txt");
        settle_changes(cx);
        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                let input = shell.changes.message_input.clone().expect("commit message input");
                input.update(cx, |state, cx| state.set_value("Extend a", window, cx));
            });
        });
        settle_changes(cx);
        click(cx, "changes-commit");
        settle_changes(cx);
        settle_changes(cx);
        shell.read_with(cx, |shell, _| {
            assert!(shell.changes.error.is_none(), "new operation clears the old error: {:?}", shell.changes.error);
            assert!(shell.changes.success.as_deref().is_some_and(|message| message.starts_with("Committed ")));
            assert!(shell.changes.message.is_empty());
            assert_eq!(shell.changes.status.as_ref().unwrap().entries.len(), 0);
        });
        assert_eq!(git_test(&dir, &["log", "--oneline"]).lines().count(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn file_editor_saves_atomically_and_rejects_external_overwrite(cx: &mut TestAppContext) {
        let (shell, cx, dir) = files_shell(cx, "editor");
        let path = dir.join("src/main.rs");
        cx.update(|window, app| shell.update(app, |shell, cx| shell.open_file_now("src/main.rs".into(), None, window, cx)));
        cx.run_until_parked();
        draw(cx);
        cx.run_until_parked();
        shell.read_with(cx, |shell, _| assert!(matches!(shell.files.open_file, Some(OpenFileView::Ready(_)))));

        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                let Some(OpenFileView::Ready(file)) = shell.files.open_file.as_ref() else { panic!() };
                file.editor.update(cx, |state, cx| state.set_value("changed\n", window, cx));
                shell.on_editor_changed(window, cx);
            });
        });
        shell.read_with(cx, |shell, _| {
            let Some(OpenFileView::Ready(file)) = shell.files.open_file.as_ref() else { panic!() };
            assert!(file.dirty);
        });
        click(cx, "file-save");
        cx.run_until_parked();
        draw(cx);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "changed\n");
        shell.read_with(cx, |shell, _| {
            let Some(OpenFileView::Ready(file)) = shell.files.open_file.as_ref() else { panic!() };
            assert!(!file.dirty);
            assert!(file.saved);
        });

        std::fs::write(&path, "external\n").unwrap();
        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                let Some(OpenFileView::Ready(file)) = shell.files.open_file.as_ref() else { panic!() };
                file.editor.update(cx, |state, cx| state.set_value("mine\n", window, cx));
                shell.on_editor_changed(window, cx);
                shell.save_open_file(window, cx);
            });
        });
        cx.run_until_parked();
        draw(cx);
        shell.read_with(cx, |shell, _| {
            let Some(OpenFileView::Ready(file)) = shell.files.open_file.as_ref() else { panic!() };
            assert_eq!(file.save_error.as_deref(), Some("File changed on disk since it was opened. Reload before saving."));
            assert!(file.external.is_some());
            assert!(file.dirty);
        });
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "external\n", "the external edit is never overwritten");
        click(cx, "file-reload");
        cx.run_until_parked();
        draw(cx);
        cx.run_until_parked();
        shell.read_with(cx, |shell, cx| {
            let Some(OpenFileView::Ready(file)) = shell.files.open_file.as_ref() else { panic!() };
            assert_eq!(file.editor.read(cx).value().as_ref(), "external\n");
            assert!(!file.dirty);
            assert!(file.external.is_none());
        });

        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                let Some(OpenFileView::Ready(file)) = shell.files.open_file.as_ref() else { panic!() };
                file.editor.update(cx, |state, cx| state.set_value("unsaved\n", window, cx));
                shell.on_editor_changed(window, cx);
                shell.close_open_file(window, cx);
            });
        });
        shell.read_with(cx, |shell, _| assert!(matches!(shell.prompt, Some(Prompt::DiscardFile { .. }))));
        draw(cx);
        assert!(cx.debug_bounds("discard-cancel").is_some());
        click(cx, "discard-cancel");
        draw(cx);
        shell.read_with(cx, |shell, _| {
            assert!(shell.prompt.is_none());
            assert!(matches!(shell.files.open_file, Some(OpenFileView::Ready(_))));
        });
        cx.update(|window, app| shell.update(app, |shell, cx| shell.close_open_file_now(window, cx)));
        shell.read_with(cx, |shell, _| assert!(shell.files.open_file.is_none()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn branch_selector_filters_and_closes_with_escape(cx: &mut TestAppContext) {
        let (shell, cx) = loaded_shell(cx);
        let mut workspace = Workspace::default();
        let (project, space) = workspace.add_project("repo", r"C:\repo", None);
        workspace.select_space(&space);
        shell.update(cx, |shell, _| {
            shell.workspace = workspace;
            shell.workspace_loaded = true;
            shell.project_info.insert(
                project,
                ProjectInfo {
                    branch: Some("feat/a".into()),
                    worktree: false,
                    branches: vec!["develop".into(), "feat/a".into(), "main".into()],
                    favicon: None,
                    changes: None,
                    github: false,
                },
            );
        });
        cx.update(|window, app| shell.update(app, |shell, cx| shell.toggle_selector(window, cx)));
        draw(cx);
        let selector = cx.debug_bounds("branch-selector").expect("branch selector overlay");
        assert_eq!(selector.size.width, px(276.0));
        assert!(selector.origin.x + selector.size.width > px(228.0), "branch selector extends past the sidebar width");
        let input = shell.read_with(cx, |shell, _| shell.branch_selector.as_ref().expect("selector open").input.clone());
        assert!(input.read_with(cx, |state, _| state.value().to_string()).is_empty());
        cx.update(|window, app| {
            shell.update(app, |shell, _| {
                if let Some(selector) = shell.branch_selector.as_mut() {
                    selector.query = "main".into();
                    selector.selected = 0;
                }
            });
            let _ = window;
        });
        cx.run_until_parked();
        draw(cx);
        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.filtered_branches(), vec!["main".to_owned()]);
            assert_eq!(shell.branch_selector.as_ref().map(|selector| selector.selected), Some(0));
        });
        assert!(cx.debug_bounds("selector-branch-other").is_some());
        cx.simulate_keystrokes("escape");
        draw(cx);
        shell.read_with(cx, |shell, _| {
            assert!(!shell.selector_open);
            assert!(shell.branch_selector.is_none());
        });
    }

    #[gpui::test]
    fn notes_modal_creates_edits_and_deletes_a_note(cx: &mut TestAppContext) {
        let dir = crate::test_tmp().join(format!("sasori-notes-modal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (shell, cx) = loaded_shell(cx);
        let mut workspace = Workspace::default();
        let (project, space) = workspace.add_project("repo", dir.to_str().unwrap(), None);
        workspace.select_space(&space);
        shell.update(cx, |shell, _| {
            shell.workspace = workspace;
            shell.workspace_loaded = true;
            shell.notes.clear();
        });
        cx.update(|window, app| shell.update(app, |shell, cx| shell.open_notes(window, cx)));
        draw(cx);
        assert!(cx.debug_bounds("tool-notes").is_some());
        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                if let Some(ToolOverlay::Notes(dialog)) = shell.tool.as_ref() {
                    dialog.title_input.update(cx, |state, cx| state.set_value("Plan", window, cx));
                    dialog.body_input.update(cx, |state, cx| state.set_value("Write the plan", window, cx));
                }
                shell.save_note(window, cx);
            });
        });
        cx.run_until_parked();
        draw(cx);
        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.notes.len(), 1);
            assert_eq!(shell.notes[0].title, "Plan");
            assert_eq!(shell.notes[0].body, "Write the plan");
            assert_eq!(shell.notes[0].project_id.as_deref(), Some(project.as_str()));
            let Some(ToolOverlay::Notes(dialog)) = shell.tool.as_ref() else { panic!("notes modal stays open") };
            assert_eq!(dialog.selected.as_deref(), Some(shell.notes[0].id.as_str()));
        });
        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                if let Some(ToolOverlay::Notes(dialog)) = shell.tool.as_ref() {
                    dialog.title_input.update(cx, |state, cx| state.set_value("Plan v2", window, cx));
                }
                shell.save_note(window, cx);
            });
        });
        cx.run_until_parked();
        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.notes.len(), 1, "saving an existing note updates it in place");
            assert_eq!(shell.notes[0].title, "Plan v2");
        });
        cx.update(|window, app| shell.update(app, |shell, cx| shell.delete_note(window, cx)));
        cx.run_until_parked();
        shell.read_with(cx, |shell, _| assert!(shell.notes.is_empty()));
        let _ = std::fs::remove_file(crate::notes::home_path());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn new_folder_button_and_folder_context_menu_close_projects_with_confirmation(cx: &mut TestAppContext) {
        let root = crate::test_tmp().join(format!("sasori-folder-close-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::create_dir_all(root.join("a"));
        let _ = std::fs::create_dir_all(root.join("b"));
        let (shell, cx) = loaded_shell(cx);
        let mut workspace = Workspace::default();
        let (project_a, space_a) = workspace.add_project("a", root.join("a").to_str().unwrap(), None);
        let (project_b, space_b) = workspace.add_project("b", root.join("b").to_str().unwrap(), None);
        workspace.add_tab(&space_a, "work-a", "t1").unwrap();
        workspace.add_tab(&space_b, "work-b", "t2").unwrap();
        workspace.select_space(&space_a);
        shell.update(cx, |shell, _| {
            shell.workspace = workspace;
            shell.workspace_loaded = true;
            shell.rebuild_sidebar();
        });
        click(cx, "new-folder");
        draw(cx);
        assert!(cx.debug_bounds("text-prompt").is_some());
        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                if let Some(Prompt::Text(prompt)) = shell.prompt.as_ref() {
                    prompt.input.update(cx, |state, cx| state.set_value("Clients", window, cx));
                }
                shell.submit_text_prompt(window, cx);
            });
        });
        let folder_id = shell.read_with(cx, |shell, _| {
            shell.workspace.folders.iter().find(|folder| folder.name == "Clients").expect("folder created").id.clone()
        });
        shell.update(cx, |shell, _| {
            shell.workspace.set_project_folder(&project_a, Some(&folder_id));
            shell.workspace.set_project_folder(&project_b, Some(&folder_id));
            shell.rebuild_sidebar();
        });
        draw(cx);
        assert!(shell.read_with(cx, |shell, _| shell.workspace.project(&project_a).unwrap().folder_id.as_deref() == Some(folder_id.as_str())));
        let folder_selector: &'static str = Box::leak(format!("folder-{folder_id}").into_boxed_str());
        right_click(cx, folder_selector);
        shell.read_with(cx, |shell, _| assert!(shell.folder_menu.is_some(), "right-clicking a folder opens its menu"));
        draw(cx);
        assert!(cx.debug_bounds("folder-menu").is_some());
        click(cx, "folder-menu-close");
        draw(cx);
        assert!(cx.debug_bounds("close-folder-prompt").is_some());
        shell.read_with(cx, |shell, _| {
            let Some(Prompt::CloseFolder(confirm)) = shell.prompt.as_ref() else { panic!("confirmation opens") };
            assert_eq!(confirm.project_names.len(), 2);
        });
        click(cx, "close-folder-cancel");
        draw(cx);
        shell.read_with(cx, |shell, _| {
            assert!(shell.prompt.is_none());
            assert!(shell.workspace.project(&project_a).is_some());
            assert!(shell.workspace.folders.iter().any(|folder| folder.id == folder_id));
        });
        right_click(cx, folder_selector);
        click(cx, "folder-menu-close");
        click(cx, "close-folder-confirm");
        draw(cx);
        shell.read_with(cx, |shell, _| {
            assert!(shell.prompt.is_none());
            assert!(!shell.workspace.folders.iter().any(|folder| folder.id == folder_id));
            assert!(shell.workspace.project(&project_a).is_none());
            assert!(shell.workspace.project(&project_b).is_none());
            assert!(shell.workspace.space(&space_a).is_none());
            assert!(shell.workspace.space(&space_b).is_none());
            assert!(shell.sidebar_rows.iter().all(|row| !matches!(row, SidebarRow::Project { .. })));
        });
        let _ = std::fs::remove_dir_all(&root);
    }

    #[gpui::test]
    fn project_context_menu_adds_and_removes_folder(cx: &mut TestAppContext) {
        let (shell, cx) = loaded_shell(cx);
        let mut workspace = Workspace::default();
        let (project, space) = workspace.add_project("repo", r"C:\repo", None);
        let folder = workspace.add_folder("Clients");
        workspace.select_space(&space);
        shell.update(cx, |shell, _| {
            shell.workspace = workspace;
            shell.workspace_loaded = true;
            shell.rebuild_sidebar();
        });
        let row_selector: &'static str = Box::leak(format!("project-row-{project}").into_boxed_str());
        let folder_action: &'static str = Box::leak(format!("project-menu-folder-{folder}").into_boxed_str());
        right_click(cx, row_selector);
        draw(cx);
        assert!(cx.debug_bounds(folder_action).is_some(), "each folder is listed in the project context menu");
        click(cx, folder_action);
        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.workspace.project(&project).unwrap().folder_id.as_deref(), Some(folder.as_str()));
            assert!(shell.project_menu.is_none());
        });
        right_click(cx, row_selector);
        draw(cx);
        assert!(cx.debug_bounds("project-menu-ungroup").is_some());
        click(cx, "project-menu-ungroup");
        shell.read_with(cx, |shell, _| assert!(shell.workspace.project(&project).unwrap().folder_id.is_none()));
    }

    #[gpui::test]
    #[gpui::test]
    fn ungrouped_projects_align_with_folders_and_grouped_projects_are_indented(cx: &mut TestAppContext) {
        let (shell, cx) = loaded_shell(cx);
        let mut workspace = Workspace::default();
        let (grouped, _space_grouped) = workspace.add_project("grouped", r"C:\grouped", None);
        let (ungrouped, space_ungrouped) = workspace.add_project("ungrouped", r"C:\ungrouped", None);
        let folder = workspace.add_folder("Clients");
        workspace.set_project_folder(&grouped, Some(&folder));
        workspace.select_space(&space_ungrouped);
        shell.update(cx, |shell, _| {
            shell.workspace = workspace;
            shell.workspace_loaded = true;
            shell.rebuild_sidebar();
        });
        draw(cx);
        let folder_chevron: &'static str = Box::leak(format!("folder-chevron-{folder}").into_boxed_str());
        let grouped_toggle: &'static str = Box::leak(format!("project-toggle-{grouped}").into_boxed_str());
        let ungrouped_toggle: &'static str = Box::leak(format!("project-toggle-{ungrouped}").into_boxed_str());
        let folder_x = cx.debug_bounds(folder_chevron).expect("folder chevron").origin.x;
        let grouped_x = cx.debug_bounds(grouped_toggle).expect("grouped project toggle").origin.x;
        let ungrouped_x = cx.debug_bounds(ungrouped_toggle).expect("ungrouped project toggle").origin.x;
        assert_eq!(ungrouped_x, folder_x, "ungrouped projects share the folder left edge");
        assert!(grouped_x > ungrouped_x, "projects inside a folder are indented");
    }

    #[gpui::test]
    fn folded_projects_show_agent_icons_with_status_under_the_name(cx: &mut TestAppContext) {
        let (shell, cx) = loaded_shell(cx);
        let mut claude = terminal("t1", "Claude", r"C:\repo", None);
        claude.name = Some("Claude".into());
        claude.status = Some(AgentStatus { state: AgentState::Working, app: Some("claude".into()), message: None });
        let mut opencode = terminal("t2", "OpenCode", r"C:\repo", None);
        opencode.name = Some("OpenCode".into());
        opencode.status = Some(AgentStatus { state: AgentState::Blocked, app: Some("opencode".into()), message: None });
        let plain = terminal("t3", "pwsh", r"C:\repo", None);
        apply(&shell, cx, SessionEvent::Reset(vec![claude, opencode, plain]));
        shell.update(cx, |shell, _| {
            let project = shell.workspace.projects[0].id.clone();
            shell.workspace.toggle_project_collapsed(&project);
            shell.rebuild_sidebar();
        });
        let (project_id, agents) = shell.read_with(cx, |shell, _| {
            let (project_id, agents) = shell
                .sidebar_rows
                .iter()
                .find_map(|row| match row {
                    SidebarRow::Project { project_id, agents, .. } => Some((project_id.clone(), agents.clone())),
                    _ => None,
                })
                .expect("project row");
            (project_id, agents)
        });
        assert_eq!(agents, vec![TerminalId::new("t1"), TerminalId::new("t2")], "only agents get folded-strip icons");
        let row_selector: &'static str = Box::leak(format!("project-row-{project_id}").into_boxed_str());
        let toggle_selector: &'static str = Box::leak(format!("project-toggle-{project_id}").into_boxed_str());
        let claude_selector: &'static str = Box::leak(format!("project-agent-{project_id}-t1").into_boxed_str());
        let opencode_selector: &'static str = Box::leak(format!("project-agent-{project_id}-t2").into_boxed_str());
        let claude_status_selector: &'static str = Box::leak(format!("project-agent-status-{project_id}-t1").into_boxed_str());
        let opencode_status_selector: &'static str = Box::leak(format!("project-agent-status-{project_id}-t2").into_boxed_str());
        let plain_selector: &'static str = Box::leak(format!("project-agent-{project_id}-t3").into_boxed_str());

        draw(cx);
        let row = cx.debug_bounds(row_selector).expect("folded project row");
        let toggle = cx.debug_bounds(toggle_selector).expect("project toggle");
        let claude = cx.debug_bounds(claude_selector).expect("Claude icon under the folded project");
        let opencode = cx.debug_bounds(opencode_selector).expect("OpenCode icon under the folded project");
        let claude_status = cx.debug_bounds(claude_status_selector).expect("Claude status indicator");
        let opencode_status = cx.debug_bounds(opencode_status_selector).expect("OpenCode status indicator");
        assert!(cx.debug_bounds(plain_selector).is_none(), "plain terminals do not appear in the agent strip");
        assert!(f32::from(row.size.height) >= 56.0, "the folded project grows to fit the agent strip: {:?}", row.size);
        assert!(claude.origin.y >= toggle.bottom(), "agent icons sit below the project name");
        assert!(opencode.origin.y == claude.origin.y && opencode.origin.x > claude.origin.x, "icons are aligned in a row");
        assert!((f32::from(claude_status.center().x) - f32::from(claude.center().x)).abs() < 0.5);
        assert!((f32::from(opencode_status.center().x) - f32::from(opencode.center().x)).abs() < 0.5);
        assert!(f32::from(claude_status.origin.y) > f32::from(claude.origin.y), "the status dot sits under its icon");
        assert!(f32::from(opencode_status.origin.y) > f32::from(opencode.origin.y), "the status dot sits under its icon");
        let expected_x = f32::from(row.origin.x) + 56.0;
        assert!((f32::from(claude.origin.x) - expected_x).abs() < 0.5, "icons align with the project name column");

        shell.update(cx, |shell, _| {
            let folder = shell.workspace.add_folder("Sasori");
            let project = shell.workspace.projects[0].id.clone();
            shell.workspace.set_project_folder(&project, Some(&folder));
            shell.rebuild_sidebar();
        });
        draw(cx);
        let grouped = cx.debug_bounds(claude_selector).expect("the strip is still shown inside an expanded folder");
        assert!(f32::from(grouped.origin.x) > expected_x + 15.0, "a grouped project keeps the strip aligned with its indented name");

        shell.update(cx, |shell, _| {
            let project = shell.workspace.projects[0].id.clone();
            shell.workspace.toggle_project_collapsed(&project);
            shell.rebuild_sidebar();
        });
        draw(cx);
        assert!(cx.debug_bounds(claude_selector).is_none(), "expanded projects use their agent rows instead of the strip");

        shell.update(cx, |shell, _| {
            let project = shell.workspace.projects[0].id.clone();
            shell.workspace.toggle_project_collapsed(&project);
            shell.rebuild_sidebar();
        });
        draw(cx);
        let opencode = cx.debug_bounds(opencode_selector).expect("collapsed strip returns");
        cx.simulate_mouse_move(opencode.center(), None::<MouseButton>, Modifiers::default());
        cx.simulate_click(opencode.center(), Modifiers::default());
        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.workspace.active_terminal().as_deref(), Some("t2"), "clicking a folded agent icon opens its terminal");
        });
    }

    fn drag(cx: &mut VisualTestContext, from: gpui::Point<gpui::Pixels>, to: gpui::Point<gpui::Pixels>) {
        cx.simulate_mouse_move(from, None::<MouseButton>, Modifiers::default());
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.simulate_mouse_move(point(from.x + px(12.0), from.y + px(8.0)), Some(MouseButton::Left), Modifiers::default());
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::default());
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    }

    #[gpui::test]
    fn drag_projects_into_folders_reorders_and_reorders_folders(cx: &mut TestAppContext) {
        let root = crate::test_tmp().join(format!("sasori-drag-sidebar-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::create_dir_all(root.join("a"));
        let _ = std::fs::create_dir_all(root.join("b"));
        let (shell, cx) = loaded_shell(cx);
        let mut workspace = Workspace::default();
        let (project_a, space_a) = workspace.add_project("a", root.join("a").to_str().unwrap(), None);
        let (project_b, _space_b) = workspace.add_project("b", root.join("b").to_str().unwrap(), None);
        let folder_clients = workspace.add_folder("Clients");
        let folder_internal = workspace.add_folder("Internal");
        workspace.select_space(&space_a);
        shell.update(cx, |shell, _| {
            shell.workspace = workspace;
            shell.workspace_loaded = true;
            shell.rebuild_sidebar();
        });
        draw(cx);
        let row_a: &'static str = Box::leak(format!("project-row-{project_a}").into_boxed_str());
        let row_b: &'static str = Box::leak(format!("project-row-{project_b}").into_boxed_str());
        let clients: &'static str = Box::leak(format!("folder-{folder_clients}").into_boxed_str());
        let internal: &'static str = Box::leak(format!("folder-{folder_internal}").into_boxed_str());
        let from = cx.debug_bounds(row_a).expect("project a").center();
        let to = cx.debug_bounds(clients).expect("Clients folder").center();
        drag(cx, from, to);
        shell.update(cx, |shell, _| {
            let order: Vec<&str> = shell
                .workspace
                .projects
                .iter()
                .filter(|project| project.folder_id.as_deref() == Some(folder_clients.as_str()))
                .map(|project| project.name.as_str())
                .collect();
            assert_eq!(order, ["a"], "dragging a project onto a folder assigns it");
        });
        draw(cx);
        let from = cx.debug_bounds(row_b).expect("project b").center();
        let to = cx.debug_bounds(row_a).expect("project a").center();
        drag(cx, from, to);
        draw(cx);
        let from = cx.debug_bounds(row_a).expect("project a").center();
        let to = cx.debug_bounds(row_b).expect("project b").center();
        drag(cx, from, to);
        shell.update(cx, |shell, _| {
            let order: Vec<&str> = shell
                .workspace
                .projects
                .iter()
                .filter(|project| project.folder_id.as_deref() == Some(folder_clients.as_str()))
                .map(|project| project.name.as_str())
                .collect();
            assert_eq!(order, ["b", "a"], "dropping a project on another reorders it inside the folder");
        });
        draw(cx);
        let from = cx.debug_bounds(internal).expect("Internal folder").center();
        let to = cx.debug_bounds(clients).expect("Clients folder").center();
        drag(cx, from, to);
        shell.update(cx, |shell, _| {
            let names: Vec<&str> = shell.workspace.folders.iter().map(|folder| folder.name.as_str()).collect();
            assert_eq!(names, ["Internal", "Clients"], "dropping a folder on another reorders folders");
        });
        let _ = std::fs::remove_dir_all(&root);
    }

    #[gpui::test]
    fn organizer_modal_creates_folder_assigns_project_and_sleeps(cx: &mut TestAppContext) {
        let dir = crate::test_tmp().join(format!("sasori-organize-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (shell, cx) = loaded_shell(cx);
        let mut workspace = Workspace::default();
        let (project, space) = workspace.add_project("repo", dir.to_str().unwrap(), None);
        workspace.select_space(&space);
        shell.update(cx, |shell, _| {
            shell.workspace = workspace;
            shell.workspace_loaded = true;
        });
        cx.update(|window, app| shell.update(app, |shell, cx| shell.open_organize(window, cx)));
        draw(cx);
        assert!(cx.debug_bounds("tool-organize").is_some());
        click(cx, "organize-new-folder");
        draw(cx);
        assert!(cx.debug_bounds("text-prompt").is_some());
        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                if let Some(Prompt::Text(prompt)) = shell.prompt.as_ref() {
                    prompt.input.update(cx, |state, cx| state.set_value("Clients", window, cx));
                }
                shell.submit_text_prompt(window, cx);
            });
        });
        draw(cx);
        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.workspace.folders.len(), 1);
            assert_eq!(shell.workspace.folders[0].name, "Clients");
            assert!(shell.sidebar_rows.iter().any(|row| matches!(row, SidebarRow::Folder { name, .. } if name == "Clients")));
            assert!(matches!(shell.tool, Some(ToolOverlay::Organize)), "folder prompt returns to Organize");
        });
        click(cx, "project-folder");
        shell.read_with(cx, |shell, _| assert!(shell.workspace.project(&project).unwrap().folder_id.is_some()));
        click(cx, "project-sleep");
        shell.read_with(cx, |shell, _| assert!(shell.workspace.project(&project).unwrap().sleeping));
        cx.update(|window, app| shell.update(app, |shell, cx| shell.close_tool(window, cx)));
        draw(cx);
        assert!(cx.debug_bounds("wake-project").is_some(), "sleeping project shows the wake view");
        click(cx, "wake-project");
        shell.read_with(cx, |shell, _| assert!(!shell.workspace.project(&project).unwrap().sleeping));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn settings_modal_validates_and_saves_preferences(cx: &mut TestAppContext) {
        let original = (*crate::settings::get()).clone();
        let (shell, cx) = loaded_shell(cx);
        cx.update(|window, app| shell.update(app, |shell, cx| shell.open_settings(window, cx)));
        draw(cx);
        assert!(cx.debug_bounds("tool-settings").is_some());
        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                if let Some(ToolOverlay::Settings(dialog)) = shell.tool.as_ref() {
                    dialog.font_size_input.update(cx, |state, cx| state.set_value("20", window, cx));
                    dialog.scroll_input.update(cx, |state, cx| state.set_value("2.0", window, cx));
                    dialog.opacity_input.update(cx, |state, cx| state.set_value("0.9", window, cx));
                }
                shell.save_settings(window, cx);
            });
        });
        cx.run_until_parked();
        draw(cx);
        shell.read_with(cx, |shell, _| assert!(shell.tool.is_none()));
        assert_eq!(crate::settings::get().font_size, 20.0);
        assert_eq!(crate::settings::get().terminal_scroll_speed, 2.0);
        assert_eq!(crate::settings::get().terminal_opacity, 0.9);
        crate::settings::set(original);
        let _ = std::fs::remove_file(crate::settings::home_path());
    }

    #[gpui::test]
    fn agent_attention_adds_notifications_and_clears_unread_when_opened(cx: &mut TestAppContext) {
        let (shell, cx) = loaded_shell(cx);
        apply(&shell, cx, SessionEvent::Reset(vec![terminal("t1", "OpenCode", r"C:\repo", None)]));
        apply(&shell, cx, SessionEvent::Upsert(statused(terminal("t1", "OpenCode", r"C:\repo", None), AgentState::Blocked)));
        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.notifications.len(), 1);
            assert!(shell.notifications[0].unread);
            assert!(shell.notifications[0].title.contains("blocked"));
        });
        draw(cx);
        click(cx, "notifications-button");
        draw(cx);
        shell.read_with(cx, |shell, _| {
            assert!(matches!(shell.tool, Some(ToolOverlay::Notifications)));
            assert!(!shell.notifications[0].unread);
        });
        assert!(cx.debug_bounds("tool-notifications").is_some());
    }

    #[gpui::test]
    fn native_os_notifications_follow_focus_rules_and_route_clicks(cx: &mut TestAppContext) {
        let (shell, cx) = loaded_shell(cx);
        cx.cx.update(|cx| cx.set_app_identity("dev.sasori.desktop", "Sasori"));
        let original_settings = (*crate::settings::get()).clone();
        let root = crate::test_tmp().join(format!("sasori-native-notify-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut workspace = Workspace::default();
        let (_project, space) = workspace.add_project("repo", root.to_str().unwrap(), None);
        workspace.add_tab(&space, "one", "t1").unwrap();
        workspace.add_tab(&space, "two", "t2").unwrap();
        let (space_id, tab_two) = workspace
            .tab_for_terminal("t2")
            .map(|(space, tab)| (space.id.clone(), tab.id.clone()))
            .unwrap();
        workspace.select_space(&space_id);
        let (space_id, tab_one) = workspace
            .tab_for_terminal("t1")
            .map(|(space, tab)| (space.id.clone(), tab.id.clone()))
            .unwrap();
        workspace.select_tab(&space_id, &tab_one);
        shell.update(cx, |shell, _| {
            shell.workspace = workspace;
            shell.workspace_loaded = true;
            shell.rebuild_sidebar();
        });
        apply(&shell, cx, SessionEvent::Reset(vec![terminal("t1", "OpenCode", r"C:\repo", None), terminal("t2", "pwsh", r"C:\repo", None)]));
        draw(cx);
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();

        // Focused on t1: blocked is recorded in-app, but no OS toast is posted.
        apply(&shell, cx, SessionEvent::Upsert(statused(terminal("t1", "OpenCode", r"C:\repo", None), AgentState::Blocked)));
        assert!(cx.shown_system_notifications().is_empty(), "focused terminal does not post a toast");
        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.notifications.len(), 1);
            assert!(shell.notifications[0].title.contains("blocked"));
        });
        apply(&shell, cx, SessionEvent::Upsert(statused(terminal("t1", "OpenCode", r"C:\repo", None), AgentState::Working)));
        apply(&shell, cx, SessionEvent::Upsert(statused(terminal("t1", "OpenCode", r"C:\repo", None), AgentState::Done)));
        assert!(cx.shown_system_notifications().is_empty(), "finished while looking does not alert");

        // Switch to t2 and leave the window: working -> done for t1 now posts a toast.
        shell.update(cx, |shell, _| {
            if let Some((space, tab)) = shell.workspace.tab_for_terminal("t2").map(|(space, tab)| (space.id.clone(), tab.id.clone())) {
                shell.workspace.select_tab(&space, &tab);
                shell.rebuild_sidebar();
            }
        });
        draw(cx);
        cx.deactivate_window();
        apply(&shell, cx, SessionEvent::Upsert(statused(terminal("t1", "OpenCode", r"C:\repo", None), AgentState::Working)));
        apply(&shell, cx, SessionEvent::Upsert(statused(terminal("t1", "OpenCode", r"C:\repo", None), AgentState::Done)));
        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.notifications.len(), 2);
            assert!(shell.notifications[0].title.contains("finished"));
        });
        assert_eq!(cx.shown_system_notifications().last().map(|n| n.tag.as_ref()), Some("sasori/agent/done/t1"));

        apply(&shell, cx, SessionEvent::Upsert(statused(terminal("t1", "OpenCode", r"C:\repo", None), AgentState::Working)));
        apply(&shell, cx, SessionEvent::Upsert(statused(terminal("t1", "OpenCode", r"C:\repo", None), AgentState::Blocked)));
        assert_eq!(cx.shown_system_notifications().last().map(|n| n.tag.as_ref()), Some("sasori/agent/blocked/t1"));
        let blocked_tag = crate::notifications::notification_tag("t1", crate::notifications::AlertKind::Blocked);
        cx.update(|window, app| {
            shell.update(app, |shell, cx| shell.handle_system_notification_response(&blocked_tag, window, cx));
        });
        cx.run_until_parked();
        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.workspace.active_terminal().as_deref(), Some("t1"), "clicking the toast opens its terminal");
            assert!(shell.notifications.iter().all(|notification| !notification.unread));
        });
        assert!(cx.dismissed_system_notifications().iter().any(|tag| tag.as_ref() == blocked_tag));
        let _ = tab_two;
        crate::settings::set(original_settings);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[gpui::test]
    fn settings_sends_test_notification_and_persists_notification_toggles(cx: &mut TestAppContext) {
        let (shell, cx) = loaded_shell(cx);
        cx.cx.update(|cx| cx.set_app_identity("dev.sasori.desktop", "Sasori"));
        let original_settings = (*crate::settings::get()).clone();
        draw(cx);
        click(cx, "open-settings");
        draw(cx);
        cx.run_until_parked();
        draw(cx);
        assert!(cx.debug_bounds("settings-desktop-notifications").is_some());
        assert!(cx.debug_bounds("settings-integration-claude").is_some());
        assert!(cx.debug_bounds("settings-integration-opencode").is_some());
        assert!(cx.debug_bounds("settings-integration-copilot").is_some());
        assert!(cx.debug_bounds("settings-integration-codex").is_some());
        assert!(cx.debug_bounds("settings-integration-pi").is_some());
        assert!(cx.debug_bounds("settings-integration-antigravity").is_some());
        click(cx, "settings-test-notification");
        cx.run_until_parked();
        assert_eq!(cx.shown_system_notifications().last().map(|n| n.tag.as_ref()), Some("sasori/test"));
        click(cx, "settings-notify-done-value");
        click(cx, "settings-desktop-notifications-value");
        cx.update(|window, app| {
            shell.update(app, |shell, cx| shell.save_settings(window, cx));
        });
        cx.run_until_parked();
        draw(cx);
        let saved = crate::settings::get().clone();
        assert!(!saved.notify_on_done, "the finished toggle persists");
        assert!(!saved.desktop_notifications, "the desktop toggle persists");
        assert!(saved.notify_only_when_unfocused);
        crate::settings::set(original_settings);
        let _ = std::fs::remove_file(crate::settings::home_path());
    }

    #[gpui::test]
    fn worktree_dialog_validates_and_switches_source(cx: &mut TestAppContext) {
        let (shell, cx) = loaded_shell(cx);
        let mut workspace = Workspace::default();
        let (_, space) = workspace.add_project("repo", r"C:\repo", None);
        workspace.select_space(&space);
        shell.update(cx, |shell, _| {
            shell.workspace = workspace;
            shell.workspace_loaded = true;
        });
        cx.update(|window, app| shell.update(app, |shell, cx| shell.open_worktree(window, cx)));
        draw(cx);
        assert!(cx.debug_bounds("tool-worktree").is_some());
        click(cx, "worktree-create");
        draw(cx);
        shell.read_with(cx, |shell, _| {
            let Some(ToolOverlay::Worktree(dialog)) = shell.tool.as_ref() else { panic!() };
            assert_eq!(dialog.source, WorktreeSource::Name);
            assert!(dialog.error.is_some());
        });
        click(cx, "worktree-source-Branch");
        shell.read_with(cx, |shell, _| {
            let Some(ToolOverlay::Worktree(dialog)) = shell.tool.as_ref() else { panic!() };
            assert_eq!(dialog.source, WorktreeSource::Branch);
        });
        cx.simulate_keystrokes("escape");
        draw(cx);
        shell.read_with(cx, |shell, _| assert!(shell.tool.is_none()));
    }

    #[gpui::test]
    fn corte5_commands_are_discoverable_in_the_palette(cx: &mut TestAppContext) {
        let (shell, cx) = loaded_shell(cx);
        cx.update(|window, app| {
            shell.update(app, |shell, cx| {
                shell.open_palette(window, cx);
                shell.palette.as_mut().unwrap().query = "notes".into();
                assert_eq!(shell.palette_commands(), vec![Command::ShowNotes]);
                shell.palette.as_mut().unwrap().query = "worktree".into();
                assert_eq!(shell.palette_commands(), vec![Command::NewWorktree]);
                shell.palette.as_mut().unwrap().query = "settings".into();
                assert_eq!(shell.palette_commands(), vec![Command::OpenSettings]);
                shell.close_palette(window, cx);
            });
        });
    }

    #[test]
    fn machine_list_parses_connection_state_and_target() {
        let parsed = parse_machines(&serde_json::json!({
            "machines": [{"name": "vps", "target": "me@example", "version": "0.1.23", "state": "needs_login", "host": "vps-host", "why": "login"}]
        }));
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].state, "needs_login");
        assert_eq!(parsed[0].target, "me@example");
        assert_eq!(parsed[0].detail(), "me@example \u{b7} 0.1.23");
    }

}
