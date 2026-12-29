//! Sasori's own workspace document: projects/folders, spaces, tabs, pane
//! splits and the terminal each pane shows. The core stores the opaque JSON
//! document; this model owns the mutations and keeps them testable off GPUI.

use crate::{Terminal, TerminalId};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub const WORKSPACE_DOC: &str = "sasori";
pub const WORKSPACE_VERSION: u32 = 1;
const MIN_WEIGHT: f32 = 0.1;
pub const DEFAULT_SIDEBAR_WIDTH: f32 = 228.0;
pub const DEFAULT_FILES_WIDTH: f32 = 240.0;
pub const DEFAULT_SEARCH_WIDTH: f32 = 320.0;
pub const DEFAULT_CHANGES_WIDTH: f32 = 320.0;
pub const DEFAULT_EDITOR_WIDTH: f32 = 520.0;

fn yes() -> bool {
    true
}

fn sidebar_width() -> f32 {
    DEFAULT_SIDEBAR_WIDTH
}

fn files_width() -> f32 {
    DEFAULT_FILES_WIDTH
}

fn search_width() -> f32 {
    DEFAULT_SEARCH_WIDTH
}

fn changes_width() -> f32 {
    DEFAULT_CHANGES_WIDTH
}

fn editor_width() -> f32 {
    DEFAULT_EDITOR_WIDTH
}

fn version() -> u32 {
    WORKSPACE_VERSION
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub machine: Option<String>,
    #[serde(default)]
    pub collapsed: bool,
    /// Folder/group in the sidebar, or None for top-level projects.
    #[serde(default)]
    pub folder_id: Option<String>,
    /// Sleeping projects hide their agents and keep their terminals running.
    #[serde(default)]
    pub sleeping: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Folder {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub collapsed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Space {
    pub id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    pub machine: Option<String>,
    /// Known branch for a worktree or branch space, shown before git reloads it.
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub tabs: Vec<Tab>,
    #[serde(default)]
    pub active_tab: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SplitAxis {
    /// Side by side, left to right.
    Row,
    /// Stacked, top to bottom.
    Column,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PaneNode {
    Pane {
        id: String,
        terminal: String,
    },
    Split {
        id: String,
        axis: SplitAxis,
        children: Vec<PaneNode>,
        #[serde(default)]
        weights: Vec<f32>,
    },
}

impl PaneNode {
    pub fn pane(id: impl Into<String>, terminal: impl Into<String>) -> Self {
        Self::Pane { id: id.into(), terminal: terminal.into() }
    }

    pub fn pane_id(&self) -> Option<&str> {
        match self {
            Self::Pane { id, .. } => Some(id),
            Self::Split { .. } => None,
        }
    }

    pub fn terminal(&self) -> Option<&str> {
        match self {
            Self::Pane { terminal, .. } => Some(terminal),
            Self::Split { .. } => None,
        }
    }

    fn pane_ids_into(&self, out: &mut Vec<String>) {
        match self {
            Self::Pane { id, .. } => out.push(id.clone()),
            Self::Split { children, .. } => children.iter().for_each(|child| child.pane_ids_into(out)),
        }
    }

    pub fn pane_ids(&self) -> Vec<String> {
        let mut out = Vec::new();
        self.pane_ids_into(&mut out);
        out
    }

    fn pane_terminals_into(&self, out: &mut Vec<(String, String)>) {
        match self {
            Self::Pane { id, terminal } => out.push((id.clone(), terminal.clone())),
            Self::Split { children, .. } => children.iter().for_each(|child| child.pane_terminals_into(out)),
        }
    }

    pub fn pane_terminals(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        self.pane_terminals_into(&mut out);
        out
    }

    pub fn terminals(&self) -> Vec<String> {
        self.pane_terminals().into_iter().map(|(_, terminal)| terminal).collect()
    }

    fn find_pane(&self, pane_id: &str) -> bool {
        match self {
            Self::Pane { id, .. } => id == pane_id,
            Self::Split { children, .. } => children.iter().any(|child| child.find_pane(pane_id)),
        }
    }

    fn find_terminal_pane(&self, terminal: &str) -> Option<String> {
        match self {
            Self::Pane { id, terminal: current } if current == terminal => Some(id.clone()),
            Self::Pane { .. } => None,
            Self::Split { children, .. } => children.iter().find_map(|child| child.find_terminal_pane(terminal)),
        }
    }

    fn find_zoom_pane(&self, pane_id: &str) -> Option<&Self> {
        match self {
            Self::Pane { id, .. } if id == pane_id => Some(self),
            Self::Pane { .. } => None,
            Self::Split { children, .. } => children.iter().find_map(|child| child.find_zoom_pane(pane_id)),
        }
    }

    fn split_pane(&mut self, target: &str, axis: SplitAxis, new_pane: PaneNode, new_split_id: &str, before: bool) -> bool {
        match self {
            Self::Pane { id, .. } => {
                if id != target {
                    return false;
                }
                let old = self.clone();
                let children = if before { vec![new_pane, old] } else { vec![old, new_pane] };
                *self = Self::Split { id: new_split_id.to_owned(), axis, children, weights: vec![0.5, 0.5] };
                true
            }
            Self::Split { axis: current_axis, children, weights, .. } => {
                // Splitting a direct child along the same axis inserts a
                // sibling instead of nesting, so 3 and 4 panes stay even.
                if *current_axis == axis
                    && let Some(position) = children.iter().position(|child| child.pane_id() == Some(target))
                {
                    let mut next = normalize_weights(weights, children.len());
                    let weight = next[position];
                    next[position] = weight / 2.0;
                    let insert_at = if before {
                        next.insert(position, weight / 2.0);
                        position
                    } else {
                        next.insert(position + 1, weight / 2.0);
                        position + 1
                    };
                    children.insert(insert_at, new_pane);
                    *weights = next;
                    return true;
                }
                children.iter_mut().any(|child| child.split_pane(target, axis, new_pane.clone(), new_split_id, before))
            }
        }
    }

    fn remove_pane(&mut self, pane_id: &str) -> bool {
        let Self::Split { children, weights, .. } = self else { return false };
        if let Some(position) = children.iter().position(|child| child.pane_id() == Some(pane_id)) {
            children.remove(position);
            let mut next = normalize_weights(weights, children.len() + 1);
            next.remove(position);
            if children.len() == 1 {
                *self = children.remove(0);
            } else {
                *weights = normalize_weights(&next, children.len());
            }
            return true;
        }
        children.iter_mut().any(|child| child.remove_pane(pane_id))
    }

    fn resize_split(&mut self, split_id: &str, index: usize, delta: f32) -> bool {
        match self {
            Self::Pane { .. } => false,
            Self::Split { id, children, weights, .. } if id == split_id => {
                if index + 1 >= children.len() {
                    return false;
                }
                let mut values = normalize_weights(weights, children.len());
                let total = values[index] + values[index + 1];
                let min = MIN_WEIGHT.min(total / 2.0);
                let next = (values[index] + delta).clamp(min, total - min);
                values[index] = next;
                values[index + 1] = total - next;
                *weights = values;
                true
            }
            Self::Split { children, .. } => children.iter_mut().any(|child| child.resize_split(split_id, index, delta)),
        }
    }

    fn resize_pane(&mut self, pane_id: &str, delta: f32) -> bool {
        let Self::Split { children, weights, .. } = self else { return false };
        if let Some(position) = children.iter().position(|child| child.pane_id() == Some(pane_id)) {
            let mut values = normalize_weights(weights, children.len());
            let neighbor = if position + 1 < values.len() { position + 1 } else if position > 0 { position - 1 } else { return false };
            let total = values[position] + values[neighbor];
            let min = MIN_WEIGHT.min(total / 2.0);
            let next = if position < neighbor { (values[position] + delta).clamp(min, total - min) } else { (values[position] - delta).clamp(min, total - min) };
            let other = total - next;
            values[position] = next;
            values[neighbor] = other;
            *weights = values;
            return true;
        }
        children.iter_mut().any(|child| child.resize_pane(pane_id, delta))
    }
}

fn normalize_weights(weights: &[f32], count: usize) -> Vec<f32> {
    if count == 0 {
        return Vec::new();
    }
    let mut values: Vec<f32> = (0..count)
        .map(|i| weights.get(i).copied().filter(|w| w.is_finite() && *w > 0.0).unwrap_or(1.0))
        .collect();
    let sum: f32 = values.iter().sum();
    if sum <= 0.0 {
        values = vec![1.0; count];
    } else {
        values.iter_mut().for_each(|w| *w /= sum);
    }
    values
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tab {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub root: PaneNode,
    #[serde(default)]
    pub focused: Option<String>,
    #[serde(default)]
    pub zoomed: Option<String>,
}

impl Tab {
    pub fn new(id: impl Into<String>, name: impl Into<String>, pane_id: impl Into<String>, terminal: impl Into<String>) -> Self {
        let pane_id = pane_id.into();
        Self {
            id: id.into(),
            name: name.into(),
            root: PaneNode::pane(pane_id.clone(), terminal),
            focused: Some(pane_id),
            zoomed: None,
        }
    }

    pub fn pane_count(&self) -> usize {
        self.root.pane_ids().len()
    }

    pub fn pane_ids(&self) -> Vec<String> {
        self.root.pane_ids()
    }

    pub fn terminals(&self) -> Vec<String> {
        self.root.terminals()
    }

    pub fn focused_pane_id(&self) -> Option<String> {
        self.focused.clone().filter(|id| self.root.find_pane(id)).or_else(|| self.root.pane_ids().into_iter().next())
    }

    pub fn shown_root(&self) -> &PaneNode {
        self.zoomed
            .as_deref()
            .and_then(|id| self.root.find_zoom_pane(id))
            .unwrap_or(&self.root)
    }

    pub fn focus(&mut self, pane_id: &str) -> bool {
        if !self.root.find_pane(pane_id) {
            return false;
        }
        self.focused = Some(pane_id.to_owned());
        if self.zoomed.is_some() {
            self.zoomed = Some(pane_id.to_owned());
        }
        true
    }

    pub fn terminal_for_pane(&self, pane_id: &str) -> Option<String> {
        self.root.pane_terminals().into_iter().find_map(|(id, terminal)| (id == pane_id).then_some(terminal))
    }

    pub fn pane_for_terminal(&self, terminal: &str) -> Option<String> {
        self.root.find_terminal_pane(terminal)
    }

    pub fn focused_terminal(&self) -> Option<String> {
        self.focused_pane_id().and_then(|pane| self.terminal_for_pane(&pane))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Workspace {
    #[serde(default = "version")]
    pub version: u32,
    #[serde(default)]
    pub next_id: u64,
    #[serde(default)]
    pub projects: Vec<Project>,
    #[serde(default)]
    pub spaces: Vec<Space>,
    #[serde(default)]
    pub active_space: Option<String>,
    #[serde(default = "yes")]
    pub files_visible: bool,
    /// Left sidebar width in logical pixels.
    #[serde(default = "sidebar_width")]
    pub sidebar_width: f32,
    /// Right inspector width for the Files tree.
    #[serde(default = "files_width")]
    pub files_width: f32,
    /// Sidebar folders/groups; projects refer to them with `folder_id`.
    #[serde(default)]
    pub folders: Vec<Folder>,
    /// Right inspector width for Search in files.
    #[serde(default = "search_width")]
    pub search_width: f32,
    /// Right inspector width for the Changes panel.
    #[serde(default = "changes_width")]
    pub changes_width: f32,
    /// Right inspector width for the file viewer/editor.
    #[serde(default = "editor_width")]
    pub editor_width: f32,
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            version: WORKSPACE_VERSION,
            next_id: 1,
            projects: Vec::new(),
            spaces: Vec::new(),
            active_space: None,
            files_visible: true,
            sidebar_width: DEFAULT_SIDEBAR_WIDTH,
            files_width: DEFAULT_FILES_WIDTH,
            folders: Vec::new(),
            search_width: DEFAULT_SEARCH_WIDTH,
            changes_width: DEFAULT_CHANGES_WIDTH,
            editor_width: DEFAULT_EDITOR_WIDTH,
        }
    }
}

impl Workspace {
    pub fn fresh_id(&mut self, prefix: &str) -> String {
        if self.next_id == 0 {
            self.next_id = 1;
        }
        let id = format!("{prefix}{}", self.next_id);
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    pub fn project(&self, id: &str) -> Option<&Project> {
        self.projects.iter().find(|project| project.id == id)
    }

    pub fn project_mut(&mut self, id: &str) -> Option<&mut Project> {
        self.projects.iter_mut().find(|project| project.id == id)
    }

    pub fn space(&self, id: &str) -> Option<&Space> {
        self.spaces.iter().find(|space| space.id == id)
    }

    pub fn space_mut(&mut self, id: &str) -> Option<&mut Space> {
        self.spaces.iter_mut().find(|space| space.id == id)
    }

    pub fn active_space_ref(&self) -> Option<&Space> {
        self.active_space.as_deref().and_then(|id| self.space(id)).or_else(|| self.spaces.first())
    }

    pub fn active_space_id(&self) -> Option<String> {
        self.active_space_ref().map(|space| space.id.clone())
    }

    pub fn active_tab(&self) -> Option<(&Space, &Tab)> {
        let space = self.active_space_ref()?;
        let tab = space.active_tab.as_deref().and_then(|id| space.tabs.iter().find(|tab| tab.id == id)).or_else(|| space.tabs.first())?;
        Some((space, tab))
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut Tab> {
        let space_id = self.active_space_id()?;
        let space = self.spaces.iter_mut().find(|space| space.id == space_id)?;
        let active = space.active_tab.clone();
        let position = active.as_deref().and_then(|id| space.tabs.iter().position(|tab| tab.id == id)).or_else(|| (!space.tabs.is_empty()).then_some(0))?;
        space.tabs.get_mut(position)
    }

    pub fn active_terminal(&self) -> Option<String> {
        self.active_tab()?.1.focused_terminal()
    }

    fn space_for_project(&self, project_id: &str) -> Option<&Space> {
        self.spaces.iter().find(|space| space.project_id.as_deref() == Some(project_id))
    }

    fn normalized_path(path: &str) -> String {
        let mut value = path.trim().replace('\\', "/").to_lowercase();
        while value.len() > 1 && value.ends_with('/') {
            value.pop();
        }
        value
    }

    fn matches_project_path(project: &Project, cwd: &str, machine: Option<&str>) -> bool {
        if project.machine.as_deref() != machine {
            return false;
        }
        let path = Self::normalized_path(&project.path);
        let cwd = Self::normalized_path(cwd);
        if path.is_empty() || cwd.is_empty() {
            return false;
        }
        cwd == path || cwd.strip_prefix(&path).is_some_and(|rest| rest.starts_with('/'))
    }

    pub fn project_for_path(&self, cwd: &str, machine: Option<&str>) -> Option<&Project> {
        self.projects.iter().filter(|project| Self::matches_project_path(project, cwd, machine)).max_by_key(|project| project.path.len())
    }

    /// Adds a project and its workspace space. A folder already registered on
    /// that machine returns the existing ids instead of duplicating it.
    pub fn add_project(&mut self, name: &str, path: &str, machine: Option<&str>) -> (String, String) {
        let normalized = Self::normalized_path(path);
        if let Some(existing) = self.projects.iter().find(|project| {
            Self::normalized_path(&project.path) == normalized && project.machine.as_deref() == machine
        }) {
            let project_id = existing.id.clone();
            if let Some(space) = self.space_for_project(&project_id) {
                return (project_id, space.id.clone());
            }
            let space_id = self.fresh_id("sp");
            self.spaces.push(Space {
                id: space_id.clone(),
                project_id: Some(project_id.clone()),
                name: name.to_owned(),
                folder: path.to_owned(),
                machine: machine.map(str::to_owned),
                branch: None,
                tabs: Vec::new(),
                active_tab: None,
            });
            return (project_id, space_id);
        }
        let project_id = self.fresh_id("p");
        let space_id = self.fresh_id("sp");
        let label = if name.trim().is_empty() { folder_name(path) } else { name.trim().to_owned() };
        self.projects.push(Project {
            id: project_id.clone(),
            name: label.clone(),
            path: path.to_owned(),
            machine: machine.map(str::to_owned),
            collapsed: false,
            folder_id: None,
            sleeping: false,
        });
        self.spaces.push(Space {
            id: space_id.clone(),
            project_id: Some(project_id.clone()),
            name: label,
            folder: path.to_owned(),
            machine: machine.map(str::to_owned),
            branch: None,
            tabs: Vec::new(),
            active_tab: None,
        });
        if self.active_space.is_none() {
            self.active_space = Some(space_id.clone());
        }
        (project_id, space_id)
    }

    /// Adds another named space under an existing project (folder or linked
    /// worktree). Reuses an existing space on the same path and machine.
    pub fn add_space(&mut self, project_id: &str, name: &str, folder: &str, machine: Option<&str>, branch: Option<&str>) -> Option<String> {
        if !self.projects.iter().any(|project| project.id == project_id) {
            return None;
        }
        let normalized = Self::normalized_path(folder);
        if let Some(existing) = self.spaces.iter().find(|space| {
            space.project_id.as_deref() == Some(project_id)
                && space.machine.as_deref() == machine
                && Self::normalized_path(&space.folder) == normalized
        }) {
            return Some(existing.id.clone());
        }
        let space_id = self.fresh_id("sp");
        let label = if name.trim().is_empty() { folder_name(folder) } else { name.trim().to_owned() };
        self.spaces.push(Space {
            id: space_id.clone(),
            project_id: Some(project_id.to_owned()),
            name: label,
            folder: folder.to_owned(),
            machine: machine.map(str::to_owned),
            branch: branch.map(str::to_owned),
            tabs: Vec::new(),
            active_tab: None,
        });
        Some(space_id)
    }

    pub fn remove_space(&mut self, space_id: &str) -> bool {
        let Some(index) = self.spaces.iter().position(|space| space.id == space_id) else { return false };
        let space = self.spaces.remove(index);
        if self.active_space.as_deref() == Some(space.id.as_str()) {
            self.active_space = space
                .project_id
                .as_deref()
                .and_then(|project_id| self.spaces.iter().find(|space| space.project_id.as_deref() == Some(project_id)))
                .or_else(|| self.spaces.first())
                .map(|space| space.id.clone());
        }
        true
    }

    /// Removes a project and all its spaces, returning the terminal addresses
    /// that belonged to it so the caller can end them in the core.
    pub fn remove_project(&mut self, project_id: &str) -> Option<Vec<String>> {
        let index = self.projects.iter().position(|project| project.id == project_id)?;
        self.projects.remove(index);
        let mut terminals = Vec::new();
        self.spaces.retain(|space| {
            if space.project_id.as_deref() != Some(project_id) {
                return true;
            }
            for tab in &space.tabs {
                for terminal in tab.terminals() {
                    if !terminals.contains(&terminal) {
                        terminals.push(terminal);
                    }
                }
            }
            false
        });
        if self.active_space.as_deref().is_some_and(|id| self.space(id).is_none()) {
            self.active_space = self.spaces.first().map(|space| space.id.clone());
        }
        Some(terminals)
    }

    pub fn add_folder(&mut self, name: &str) -> String {
        let id = self.fresh_id("f");
        let label = if name.trim().is_empty() { "Folder".to_owned() } else { name.trim().to_owned() };
        self.folders.push(Folder { id: id.clone(), name: label, collapsed: false });
        id
    }

    pub fn rename_folder(&mut self, folder_id: &str, name: &str) -> bool {
        let Some(folder) = self.folders.iter_mut().find(|folder| folder.id == folder_id) else { return false };
        let name = name.trim();
        if name.is_empty() {
            return false;
        }
        folder.name = name.to_owned();
        true
    }

    pub fn delete_folder(&mut self, folder_id: &str) -> bool {
        let Some(index) = self.folders.iter().position(|folder| folder.id == folder_id) else { return false };
        self.folders.remove(index);
        for project in &mut self.projects {
            if project.folder_id.as_deref() == Some(folder_id) {
                project.folder_id = None;
            }
        }
        true
    }

    pub fn toggle_folder_collapsed(&mut self, folder_id: &str) -> bool {
        let Some(folder) = self.folders.iter_mut().find(|folder| folder.id == folder_id) else { return false };
        folder.collapsed = !folder.collapsed;
        true
    }

    pub fn move_folder(&mut self, folder_id: &str, up: bool) -> bool {
        let Some(index) = self.folders.iter().position(|folder| folder.id == folder_id) else { return false };
        let next = if up { index.checked_sub(1) } else { (index + 1 < self.folders.len()).then_some(index + 1) };
        let Some(next) = next else { return false };
        self.folders.swap(index, next);
        true
    }

    pub fn move_folder_to(&mut self, folder_id: &str, target_folder_id: &str) -> bool {
        if folder_id == target_folder_id {
            return false;
        }
        let Some(from) = self.folders.iter().position(|folder| folder.id == folder_id) else { return false };
        let Some(target) = self.folders.iter().position(|folder| folder.id == target_folder_id) else { return false };
        let folder = self.folders.remove(from);
        let insert_at = target.min(self.folders.len());
        self.folders.insert(insert_at, folder);
        true
    }

    pub fn set_project_folder(&mut self, project_id: &str, folder_id: Option<&str>) -> bool {
        if let Some(folder_id) = folder_id
            && !self.folders.iter().any(|folder| folder.id == folder_id)
        {
            return false;
        }
        let Some(project) = self.projects.iter_mut().find(|project| project.id == project_id) else { return false };
        project.folder_id = folder_id.map(str::to_owned);
        true
    }

    pub fn move_project(&mut self, project_id: &str, up: bool) -> bool {
        let Some(index) = self.projects.iter().position(|project| project.id == project_id) else { return false };
        let next = if up { index.checked_sub(1) } else { (index + 1 < self.projects.len()).then_some(index + 1) };
        let Some(next) = next else { return false };
        self.projects.swap(index, next);
        true
    }

    /// Moves a project to the target project's slot (before it when moving up,
    /// after it when moving down) and adopts the target's folder.
    pub fn move_project_to(&mut self, project_id: &str, target_project_id: &str) -> bool {
        if project_id == target_project_id {
            return false;
        }
        let Some(from) = self.projects.iter().position(|project| project.id == project_id) else { return false };
        let Some(target) = self.projects.iter().position(|project| project.id == target_project_id) else { return false };
        let target_folder = self.projects[target].folder_id.clone();
        let mut project = self.projects.remove(from);
        project.folder_id = target_folder;
        let insert_at = target.min(self.projects.len());
        self.projects.insert(insert_at, project);
        true
    }

    /// Moves a project into a folder (or to the ungrouped section when None)
    /// and appends it after the existing projects of that group.
    pub fn move_project_into_folder(&mut self, project_id: &str, folder_id: Option<&str>) -> bool {
        if let Some(folder_id) = folder_id
            && !self.folders.iter().any(|folder| folder.id == folder_id)
        {
            return false;
        }
        let Some(index) = self.projects.iter().position(|project| project.id == project_id) else { return false };
        let mut project = self.projects.remove(index);
        project.folder_id = folder_id.map(str::to_owned);
        let insert_at = self
            .projects
            .iter()
            .rposition(|project| project.folder_id.as_deref() == folder_id)
            .map(|position| position + 1)
            .unwrap_or(self.projects.len());
        self.projects.insert(insert_at, project);
        true
    }

    pub fn set_project_sleeping(&mut self, project_id: &str, sleeping: bool) -> bool {
        let Some(project) = self.projects.iter_mut().find(|project| project.id == project_id) else { return false };
        project.sleeping = sleeping;
        true
    }

    pub fn add_tab(&mut self, space_id: &str, name: &str, terminal: &str) -> Option<(String, String)> {
        let tab_id = self.fresh_id("t");
        let pane_id = self.fresh_id("pn");
        let space = self.space_mut(space_id)?;
        let tab = Tab::new(tab_id.clone(), name, pane_id.clone(), terminal);
        space.tabs.push(tab);
        space.active_tab = Some(tab_id.clone());
        if self.active_space.is_none() {
            self.active_space = Some(space_id.to_owned());
        }
        Some((tab_id, pane_id))
    }

    fn project_space_for_terminal(&mut self, terminal: &Terminal) -> String {
        let machine = terminal.id.machine();
        if let Some(project) = self.project_for_path(&terminal.cwd, machine).cloned() {
            if let Some(space) = self.space_for_project(&project.id) {
                return space.id.clone();
            }
            let (_, space_id) = self.add_project(&project.name, &project.path, project.machine.as_deref());
            return space_id;
        }
        let name = if terminal.cwd.trim().is_empty() { terminal.label().to_owned() } else { folder_name(&terminal.cwd) };
        let (_, space_id) = self.add_project(&name, &terminal.cwd, machine);
        space_id
    }

    pub fn add_terminal_tab(&mut self, terminal: &Terminal, activate: bool) -> Option<(String, String, String)> {
        let space_id = self.project_space_for_terminal(terminal);
        let previous_active_space = self.active_space.clone();
        let previous_active_tab = self.space(&space_id).and_then(|space| space.active_tab.clone());
        let (tab_id, pane_id) = self.add_tab(&space_id, terminal.label(), terminal.id.as_str())?;
        if activate {
            self.active_space = Some(space_id.clone());
            if let Some(space) = self.space_mut(&space_id) {
                space.active_tab = Some(tab_id.clone());
            }
        } else {
            if let Some(space) = self.space_mut(&space_id) {
                space.active_tab = previous_active_tab.or(Some(tab_id.clone()));
            }
            if previous_active_space.is_some() {
                self.active_space = previous_active_space;
            }
        }
        Some((space_id, tab_id, pane_id))
    }

    pub fn space_for_terminal(&self, terminal: &str) -> Option<&Space> {
        self.spaces.iter().find(|space| space.tabs.iter().any(|tab| tab.pane_for_terminal(terminal).is_some()))
    }

    pub fn tab_for_terminal(&self, terminal: &str) -> Option<(&Space, &Tab)> {
        self.spaces.iter().find_map(|space| {
            space.tabs.iter().find(|tab| tab.pane_for_terminal(terminal).is_some()).map(|tab| (space, tab))
        })
    }

    pub fn project_for_terminal(&self, terminal: &Terminal, live: &[Terminal]) -> Option<String> {
        if let Some((space, _)) = self.tab_for_terminal(terminal.id.as_str()) {
            return space.project_id.clone();
        }
        if let Some(parent) = &terminal.parent
            && let Some(parent_terminal) = live.iter().find(|candidate| candidate.id == *parent)
        {
            return self.project_for_terminal(parent_terminal, live);
        }
        self.project_for_path(&terminal.cwd, terminal.id.machine()).map(|project| project.id.clone())
    }

    /// Reconciles the document with the live terminals: drops panes/tabs for
    /// gone terminals, adopts new root terminals into their project (or a new
    /// folder project), and keeps child agents available to the sidebar
    /// without opening extra tabs for them. Returns whether the doc changed.
    pub fn reconcile(&mut self, live: &[Terminal]) -> bool {
        let before = self.clone();
        let live_by_id: HashMap<&str, &Terminal> = live.iter().map(|terminal| (terminal.id.as_str(), terminal)).collect();
        let live_ids: HashSet<&str> = live_by_id.keys().copied().collect();

        for space in &mut self.spaces {
            space.tabs.retain_mut(|tab| {
                let gone: Vec<String> = tab.root.terminals().into_iter().filter(|terminal| !live_ids.contains(terminal.as_str())).collect();
                for terminal in gone {
                    let Some(pane) = tab.pane_for_terminal(&terminal) else { continue };
                    if tab.pane_count() <= 1 {
                        return false;
                    }
                    tab.root.remove_pane(&pane);
                    if tab.zoomed.as_deref() == Some(pane.as_str()) {
                        tab.zoomed = None;
                    }
                    if tab.focused.as_deref() == Some(pane.as_str()) {
                        tab.focused = tab.pane_ids().into_iter().next();
                    }
                }
                if tab.focused.as_deref().is_none_or(|pane| !tab.root.find_pane(pane)) {
                    tab.focused = tab.pane_ids().into_iter().next();
                }
                if tab.zoomed.as_deref().is_some_and(|pane| !tab.root.find_pane(pane) || tab.pane_count() < 2) {
                    tab.zoomed = None;
                }
                !tab.terminals().is_empty()
            });
            if space.active_tab.as_deref().is_none_or(|active| !space.tabs.iter().any(|tab| tab.id == active)) {
                space.active_tab = space.tabs.first().map(|tab| tab.id.clone());
            }
        }

        // New root terminals get their own tab. Children are intentionally
        // left unassigned until the person opens them from the sidebar.
        let referenced: HashSet<String> = self.spaces.iter().flat_map(|space| space.tabs.iter()).flat_map(|tab| tab.terminals()).collect();
        let roots: Vec<&Terminal> = live
            .iter()
            .filter(|terminal| !referenced.contains(terminal.id.as_str()))
            .filter(|terminal| terminal.parent.as_ref().is_none_or(|parent| !live_by_id.contains_key(parent.as_str())))
            .collect();
        for terminal in roots {
            self.add_terminal_tab(terminal, self.active_space.is_none());
        }

        if let Some(active) = &self.active_space
            && !self.spaces.iter().any(|space| &space.id == active)
        {
            self.active_space = self.spaces.first().map(|space| space.id.clone());
        }
        if self.active_space.is_none() {
            self.active_space = self.spaces.first().map(|space| space.id.clone());
        }
        *self != before
    }

    /// Removes every pane/tab that shows a terminal without touching the
    /// terminal itself. Used when a just-created terminal was briefly adopted
    /// before a split moved it into its target pane.
    pub fn forget_terminal(&mut self, terminal: &str) -> bool {
        let before = self.clone();
        for space in &mut self.spaces {
            space.tabs.retain_mut(|tab| {
                if let Some(pane) = tab.pane_for_terminal(terminal) {
                    if tab.pane_count() <= 1 {
                        return false;
                    }
                    tab.root.remove_pane(&pane);
                    if tab.zoomed.as_deref() == Some(pane.as_str()) {
                        tab.zoomed = None;
                    }
                    if tab.focused.as_deref() == Some(pane.as_str()) {
                        tab.focused = tab.pane_ids().into_iter().next();
                    }
                }
                true
            });
            if space.active_tab.as_deref().is_none_or(|id| !space.tabs.iter().any(|tab| tab.id == id)) {
                space.active_tab = space.tabs.first().map(|tab| tab.id.clone());
            }
        }
        *self != before
    }

    pub fn ensure_terminal_visible(&mut self, terminal: &Terminal) -> (String, String, String) {
        if let Some((space, tab)) = self.tab_for_terminal(terminal.id.as_str())
            && let Some(pane) = tab.pane_for_terminal(terminal.id.as_str())
        {
            let (space_id, tab_id) = (space.id.clone(), tab.id.clone());
            self.active_space = Some(space_id.clone());
            if let Some(space) = self.space_mut(&space_id) {
                space.active_tab = Some(tab_id.clone());
                if let Some(tab) = space.tabs.iter_mut().find(|tab| tab.id == tab_id) {
                    tab.focus(&pane);
                    if tab.zoomed.is_some() {
                        tab.zoomed = Some(pane.clone());
                    }
                }
            }
            return (space_id, tab_id, pane);
        }
        self.add_terminal_tab(terminal, true).expect("a terminal can always be added to a tab")
    }

    pub fn select_space(&mut self, space_id: &str) -> bool {
        let Some(space) = self.space_mut(space_id) else { return false };
        if space.active_tab.as_deref().is_none_or(|id| !space.tabs.iter().any(|tab| tab.id == id)) {
            space.active_tab = space.tabs.first().map(|tab| tab.id.clone());
        }
        self.active_space = Some(space_id.to_owned());
        true
    }

    pub fn select_tab(&mut self, space_id: &str, tab_id: &str) -> bool {
        let Some(space) = self.space_mut(space_id) else { return false };
        if !space.tabs.iter().any(|tab| tab.id == tab_id) {
            return false;
        }
        space.active_tab = Some(tab_id.to_owned());
        self.active_space = Some(space_id.to_owned());
        true
    }

    pub fn focus_pane(&mut self, space_id: &str, tab_id: &str, pane_id: &str) -> bool {
        let Some(space) = self.space_mut(space_id) else { return false };
        let Some(tab) = space.tabs.iter_mut().find(|tab| tab.id == tab_id) else { return false };
        if !tab.focus(pane_id) {
            return false;
        }
        space.active_tab = Some(tab_id.to_owned());
        self.active_space = Some(space_id.to_owned());
        true
    }

    pub fn split_pane(&mut self, space_id: &str, tab_id: &str, target_pane: &str, axis: SplitAxis, terminal: &str) -> Option<String> {
        self.split_pane_with_placement(space_id, tab_id, target_pane, axis, terminal, false)
    }

    /// Splits `target_pane` inserting the new terminal before it (left or up).
    pub fn split_pane_before(&mut self, space_id: &str, tab_id: &str, target_pane: &str, axis: SplitAxis, terminal: &str) -> Option<String> {
        self.split_pane_with_placement(space_id, tab_id, target_pane, axis, terminal, true)
    }

    fn split_pane_with_placement(
        &mut self,
        space_id: &str,
        tab_id: &str,
        target_pane: &str,
        axis: SplitAxis,
        terminal: &str,
        before: bool,
    ) -> Option<String> {
        let pane_id = self.fresh_id("pn");
        let split_id = self.fresh_id("s");
        let space = self.space_mut(space_id)?;
        let tab = space.tabs.iter_mut().find(|tab| tab.id == tab_id)?;
        if !tab.root.split_pane(target_pane, axis, PaneNode::pane(pane_id.clone(), terminal), &split_id, before) {
            return None;
        }
        tab.focused = Some(pane_id.clone());
        tab.zoomed = None;
        space.active_tab = Some(tab_id.to_owned());
        self.active_space = Some(space_id.to_owned());
        Some(pane_id)
    }

    pub fn toggle_zoom(&mut self) -> bool {
        let Some(tab) = self.active_tab_mut() else { return false };
        if tab.pane_count() < 2 {
            tab.zoomed = None;
            return false;
        }
        if tab.zoomed.is_some() {
            tab.zoomed = None;
        } else {
            tab.zoomed = tab.focused_pane_id();
        }
        true
    }

    pub fn focus_adjacent(&mut self, forward: bool) -> bool {
        let Some(tab) = self.active_tab_mut() else { return false };
        let panes = tab.pane_ids();
        if panes.len() < 2 {
            return false;
        }
        let focus = tab.focused_pane_id();
        let index = focus.and_then(|pane| panes.iter().position(|id| *id == pane)).unwrap_or(0);
        let next = if forward { (index + 1) % panes.len() } else { (index + panes.len() - 1) % panes.len() };
        tab.focus(&panes[next]);
        true
    }

    pub fn resize_split_child(&mut self, space_id: &str, tab_id: &str, split_id: &str, index: usize, delta: f32) -> bool {
        let Some(space) = self.space_mut(space_id) else { return false };
        let Some(tab) = space.tabs.iter_mut().find(|tab| tab.id == tab_id) else { return false };
        tab.root.resize_split(split_id, index, delta)
    }

    pub fn resize_focused_pane(&mut self, delta: f32) -> bool {
        let Some(tab) = self.active_tab_mut() else { return false };
        let Some(pane) = tab.focused_pane_id() else { return false };
        tab.root.resize_pane(&pane, delta)
    }

    pub fn close_pane(&mut self, space_id: &str, tab_id: &str, pane_id: &str) -> Vec<TerminalId> {
        let Some(space) = self.space_mut(space_id) else { return Vec::new() };
        let Some(position) = space.tabs.iter().position(|tab| tab.id == tab_id) else { return Vec::new() };
        let Some(terminal) = space.tabs[position].terminal_for_pane(pane_id) else { return Vec::new() };
        if space.tabs[position].pane_count() <= 1 {
            return self.close_tab(space_id, tab_id);
        }
        let panes = space.tabs[position].pane_ids();
        let pane_index = panes.iter().position(|id| id == pane_id).unwrap_or(0);
        let tab = &mut space.tabs[position];
        tab.root.remove_pane(pane_id);
        let remaining = tab.pane_ids();
        let next = remaining
            .get(pane_index)
            .or_else(|| pane_index.checked_sub(1).and_then(|at| remaining.get(at)))
            .or_else(|| remaining.first())
            .cloned();
        tab.focused = next.clone();
        if tab.zoomed.as_deref() == Some(pane_id) || tab.zoomed.is_some() {
            tab.zoomed = None;
        }
        if tab.focused.is_none() {
            tab.focused = next;
        }
        vec![TerminalId::new(terminal)]
    }

    pub fn close_tab(&mut self, space_id: &str, tab_id: &str) -> Vec<TerminalId> {
        let Some(space) = self.space_mut(space_id) else { return Vec::new() };
        let Some(position) = space.tabs.iter().position(|tab| tab.id == tab_id) else { return Vec::new() };
        let tab = space.tabs.remove(position);
        if space.active_tab.as_deref() == Some(tab_id) {
            let next = space.tabs.get(position).or_else(|| position.checked_sub(1).and_then(|at| space.tabs.get(at)));
            space.active_tab = next.map(|tab| tab.id.clone());
        }
        tab.terminals().into_iter().map(TerminalId::new).collect()
    }

    pub fn toggle_project_collapsed(&mut self, project_id: &str) -> bool {
        let Some(project) = self.project_mut(project_id) else { return false };
        project.collapsed = !project.collapsed;
        true
    }

    pub fn toggle_files_visible(&mut self) -> bool {
        self.files_visible = !self.files_visible;
        self.files_visible
    }
}

fn folder_name(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    trimmed.rsplit(['/', '\\']).next().filter(|name| !name.is_empty()).unwrap_or("workspace").to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AgentState;

    fn terminal(id: &str, cwd: &str, parent: Option<&str>) -> Terminal {
        Terminal {
            id: TerminalId::new(id),
            name: Some(id.into()),
            title: id.into(),
            program: "pwsh".into(),
            cwd: cwd.into(),
            status: None,
            parent: parent.map(TerminalId::new),
            activity_ms: None,
        }
    }

    fn sheet(_n: usize) -> (Workspace, String, String) {
        let mut ws = Workspace::default();
        let (_, space) = ws.add_project("repo", r"C:\src\repo", None);
        let (tab, _) = ws.add_tab(&space, "tab", "t1").unwrap();
        (ws, space, tab)
    }

    #[test]
    fn splitting_builds_three_and_four_even_panes_and_cycles_focus() {
        let (mut ws, space, tab) = sheet(1);
        let first = ws.active_tab().unwrap().1.focused_pane_id().unwrap();
        let second = ws.split_pane(&space, &tab, &first, SplitAxis::Row, "t2").unwrap();
        let third = ws.split_pane(&space, &tab, &second, SplitAxis::Row, "t3").unwrap();
        assert_eq!(ws.active_tab().unwrap().1.pane_count(), 3);
        let fourth = ws.split_pane(&space, &tab, &third, SplitAxis::Column, "t4").unwrap();
        let current = ws.active_tab().unwrap().1;
        assert_eq!(current.pane_count(), 4);
        assert_eq!(current.focused_pane_id().as_deref(), Some(fourth.as_str()));
        assert_eq!(current.terminals(), ["t1", "t2", "t3", "t4"]);

        let mut focused = Vec::new();
        for _ in 0..4 {
            focused.push(ws.active_tab().unwrap().1.focused_pane_id().unwrap());
            assert!(ws.focus_adjacent(true));
        }
        assert_eq!(focused.len(), 4);
        assert_eq!(focused.iter().collect::<HashSet<_>>().len(), 4);
        assert!(ws.focus_adjacent(false));
        ws.focus_pane(&space, &tab, &second);
        assert!(ws.focus_adjacent(false));
        assert_eq!(ws.active_tab().unwrap().1.focused_pane_id().as_deref(), Some(first.as_str()));
    }

    #[test]
    fn split_before_inserts_left_or_up_and_keeps_even_weights() {
        let (mut ws, space, tab) = sheet(1);
        let first = ws.active_tab().unwrap().1.focused_pane_id().unwrap();
        let left = ws.split_pane_before(&space, &tab, &first, SplitAxis::Row, "t2").unwrap();
        let current = ws.active_tab().unwrap().1.clone();
        assert_eq!(current.terminals(), ["t2", "t1"], "the new terminal is inserted before the target");
        assert_eq!(current.focused_pane_id().as_deref(), Some(left.as_str()));
        match &current.root {
            PaneNode::Split { axis, weights, .. } => {
                assert_eq!(*axis, SplitAxis::Row);
                assert!((weights[0] - 0.5).abs() < 0.001 && (weights[1] - 0.5).abs() < 0.001);
            }
            other => panic!("expected a split, got {other:?}"),
        }
        let third = ws.split_pane_before(&space, &tab, &left, SplitAxis::Row, "t3").unwrap();
        let current = ws.active_tab().unwrap().1.clone();
        assert_eq!(current.terminals(), ["t3", "t2", "t1"], "same-axis split inserts a sibling before the target");
        assert_eq!(current.pane_ids()[0], third);
        assert_eq!(current.focused_pane_id().as_deref(), Some(third.as_str()));
        if let PaneNode::Split { weights, .. } = &current.root {
            assert_eq!(weights.len(), 3);
            assert!((weights.iter().sum::<f32>() - 1.0).abs() < 0.001);
            assert!((weights[0] - weights[1]).abs() < 0.001, "the new pane and the target share its weight");
            assert!((weights[2] - 0.5).abs() < 0.001);
        } else {
            panic!("expected the root row split");
        }
        let up = ws.split_pane_before(&space, &tab, &first, SplitAxis::Column, "t4").unwrap();
        let current = ws.active_tab().unwrap().1.clone();
        assert_eq!(current.pane_count(), 4);
        assert_eq!(current.terminals(), ["t3", "t2", "t4", "t1"], "the column split goes above its target");
        assert_eq!(current.focused_pane_id().as_deref(), Some(up.as_str()));
    }

    #[test]
    fn zoom_only_applies_with_two_panes_and_follows_focus() {
        let (mut ws, space, tab) = sheet(1);
        assert!(!ws.toggle_zoom());
        let pane = ws.active_tab().unwrap().1.focused_pane_id().unwrap();
        let second = ws.split_pane(&space, &tab, &pane, SplitAxis::Row, "t2").unwrap();
        assert!(ws.toggle_zoom());
        assert_eq!(ws.active_tab().unwrap().1.zoomed.as_deref(), Some(second.as_str()));
        assert_eq!(ws.active_tab().unwrap().1.shown_root().terminal(), Some("t2"));
        assert!(ws.focus_adjacent(false));
        assert_eq!(ws.active_tab().unwrap().1.zoomed.as_deref(), Some(pane.as_str()));
        assert!(ws.toggle_zoom());
        assert!(ws.active_tab().unwrap().1.zoomed.is_none());
        assert_eq!(ws.active_tab().unwrap().1.shown_root().terminals().len(), 2);
    }

    #[test]
    fn closing_a_pane_focuses_a_neighbor_and_last_pane_closes_the_tab() {
        let (mut ws, space, tab) = sheet(1);
        let pane = ws.active_tab().unwrap().1.focused_pane_id().unwrap();
        let second = ws.split_pane(&space, &tab, &pane, SplitAxis::Row, "t2").unwrap();
        let third = ws.split_pane(&space, &tab, &second, SplitAxis::Row, "t3").unwrap();
        let closed = ws.close_pane(&space, &tab, &second);
        assert_eq!(closed, [TerminalId::new("t2")]);
        let current = ws.active_tab().unwrap().1;
        assert_eq!(current.pane_count(), 2);
        assert_eq!(current.terminals(), ["t1", "t3"]);
        assert!(current.focused_pane_id().is_some());
        assert_ne!(current.focused_pane_id().as_deref(), Some(second.as_str()), "{third}");

        let last = ws.close_pane(&space, &tab, &third);
        assert_eq!(last, [TerminalId::new("t3")]);
        let remaining = ws.close_tab(&space, &tab);
        assert_eq!(remaining, [TerminalId::new("t1")]);
        assert!(ws.space(&space).unwrap().tabs.is_empty());
        assert!(ws.active_space.is_some());
    }

    #[test]
    fn resize_keeps_neighbor_weights_positive_and_stable() {
        let (mut ws, space, tab) = sheet(1);
        let pane = ws.active_tab().unwrap().1.focused_pane_id().unwrap();
        let second = ws.split_pane(&space, &tab, &pane, SplitAxis::Row, "t2").unwrap();
        ws.focus_pane(&space, &tab, &pane);
        assert!(ws.resize_focused_pane(0.2));
        let weights = match &ws.active_tab().unwrap().1.root {
            PaneNode::Split { weights, .. } => weights.clone(),
            _ => panic!("expected split"),
        };
        assert!((weights[0] - 0.7).abs() < 0.001);
        assert!((weights[1] - 0.3).abs() < 0.001);
        for _ in 0..20 {
            ws.resize_focused_pane(1.0);
        }
        let weights = match &ws.active_tab().unwrap().1.root {
            PaneNode::Split { weights, .. } => weights.clone(),
            _ => panic!("expected split"),
        };
        assert!(weights[0] >= MIN_WEIGHT - 0.001);
        assert!(weights[1] >= MIN_WEIGHT - 0.001);
        assert!((weights[0] + weights[1] - 1.0).abs() < 0.001);
        assert_eq!(ws.active_tab().unwrap().1.terminals(), ["t1", "t2"]);
        let split_id = match &ws.active_tab().unwrap().1.root {
            PaneNode::Split { id, .. } => id.clone(),
            _ => panic!("expected split"),
        };
        assert!(ws.resize_split_child(&space, &tab, &split_id, 0, -0.2));
        let weights = match &ws.active_tab().unwrap().1.root {
            PaneNode::Split { weights, .. } => weights.clone(),
            _ => panic!("expected split"),
        };
        assert!((weights[0] - 0.7).abs() < 0.001);
        assert!((weights[1] - 0.3).abs() < 0.001);
        assert!(!ws.resize_split_child(&space, &tab, "missing", 0, 0.1));
        let _ = second;
    }

    #[test]
    fn reconcile_adopts_roots_by_longest_path_and_skips_child_agents() {
        let mut ws = Workspace::default();
        ws.add_project("outer", r"C:\src", None);
        let (inner_id, _) = ws.add_project("inner", r"C:\src\repo", None);
        let parent = terminal("t1", r"C:\src\repo\crates", None);
        let child = terminal("t2", r"C:\src\repo\crates", Some("t1"));
        let other = terminal("t3", r"C:\elsewhere", None);
        assert!(ws.reconcile(&[parent.clone(), child.clone(), other.clone()]));
        assert!(!ws.reconcile(&[parent.clone(), child.clone(), other.clone()]));
        assert_eq!(ws.spaces.iter().map(|s| s.tabs.len()).sum::<usize>(), 2);
        let parent_tab = ws.tab_for_terminal("t1").unwrap();
        assert_eq!(parent_tab.0.project_id.as_deref(), Some(inner_id.as_str()));
        assert!(ws.tab_for_terminal("t2").is_none(), "subagent should stay in the sidebar only");
        assert_eq!(ws.project_for_terminal(&child, &[parent.clone(), child.clone()]), Some(inner_id));
        let other_project = ws.project_for_terminal(&other, &[other.clone()]).unwrap();
        assert_eq!(ws.project(&other_project).unwrap().name, "elsewhere");
    }

    #[test]
    fn reconcile_prunes_dead_terminals_and_keeps_focus_valid() {
        let (mut ws, _, _) = sheet(1);
        let parent = ws.active_tab().unwrap().0.clone();
        let tab = ws.active_tab().unwrap().1.clone();
        let pane = tab.focused_pane_id().unwrap();
        ws.split_pane(&parent.id, &tab.id, &pane, SplitAxis::Row, "t2").unwrap();
        assert!(ws.reconcile(&[terminal("t1", r"C:\src\repo", None)]));
        let current = ws.active_tab().unwrap().1;
        assert_eq!(current.terminals(), ["t1"]);
        assert!(current.focused_pane_id().is_some());
        assert!(!ws.reconcile(&[terminal("t1", r"C:\src\repo", None)]));
    }

    #[test]
    fn workspace_round_trips_through_the_document_json() {
        let (mut ws, space, tab) = sheet(1);
        let pane = ws.active_tab().unwrap().1.focused_pane_id().unwrap();
        ws.split_pane(&space, &tab, &pane, SplitAxis::Row, "t2").unwrap();
        let second = ws.split_pane(&space, &tab, &pane, SplitAxis::Row, "t3").unwrap();
        let third = ws.split_pane(&space, &tab, &pane, SplitAxis::Row, "t4").unwrap();
        ws.focus_pane(&space, &tab, &second);
        ws.toggle_zoom();
        ws.toggle_files_visible();
        ws.toggle_project_collapsed("p1");
        ws.sidebar_width = 300.0;
        ws.files_width = 280.0;
        ws.search_width = 360.0;
        ws.changes_width = 340.0;
        ws.editor_width = 520.0;
        let json = serde_json::to_value(&ws).unwrap();
        let restored: Workspace = serde_json::from_value(json).unwrap();
        assert_eq!(restored, ws);
        assert_eq!(restored.sidebar_width, 300.0);
        assert_eq!(restored.files_width, 280.0);
        assert_eq!(restored.search_width, 360.0);
        assert_eq!(restored.changes_width, 340.0);
        assert_eq!(restored.editor_width, 520.0);
        assert_eq!(restored.active_tab().unwrap().1.terminals(), ["t1", "t4", "t3", "t2"]);
        assert_eq!(restored.active_terminal().as_deref(), Some("t3"));
        assert!(!restored.files_visible);
        assert!(restored.project("p1").unwrap().collapsed);
        assert_eq!(restored.active_tab().unwrap().1.zoomed.as_deref(), Some(second.as_str()));
        assert_eq!(restored.active_tab().unwrap().1.pane_ids().len(), 4);
        assert!(restored.active_tab().unwrap().1.pane_ids().contains(&third));
        assert!(restored.active_tab().unwrap().1.pane_ids().contains(&second));
        assert_eq!(restored.active_tab().unwrap().1.shown_root().terminal(), Some("t3"));
    }

    #[test]
    fn documents_without_changes_width_default_it() {
        let ws: Workspace = serde_json::from_value(serde_json::json!({ "version": 1 })).unwrap();
        assert_eq!(ws.changes_width, crate::DEFAULT_CHANGES_WIDTH);
    }

    #[test]
    fn splitting_a_later_tab_keeps_that_tab_and_its_new_pane_focused() {
        let mut ws = Workspace::default();
        let (_, space) = ws.add_project("repo", r"C:\repo", None);
        ws.add_tab(&space, "one", "t1").unwrap();
        let (second, pane) = ws.add_tab(&space, "two", "t2").unwrap();
        ws.add_tab(&space, "three", "t3").unwrap();
        assert!(ws.select_tab(&space, &second));
        let new_pane = ws.split_pane(&space, &second, &pane, SplitAxis::Row, "t4").unwrap();
        assert_eq!(ws.active_space_id().as_deref(), Some(space.as_str()));
        assert_eq!(ws.active_tab().map(|(_, tab)| tab.id.as_str()), Some(second.as_str()));
        assert_eq!(ws.active_tab().and_then(|(_, tab)| tab.focused_pane_id()).as_deref(), Some(new_pane.as_str()));
        assert_eq!(ws.active_terminal().as_deref(), Some("t4"));
    }

    #[test]
    fn adopting_a_new_root_terminal_does_not_steal_the_active_tab() {
        let mut ws = Workspace::default();
        let (_, space) = ws.add_project("repo", r"C:\repo", None);
        ws.add_tab(&space, "one", "t1").unwrap();
        let (second, _) = ws.add_tab(&space, "two", "t2").unwrap();
        assert!(ws.select_tab(&space, &second));
        let live = [terminal("t1", r"C:\repo", None), terminal("t2", r"C:\repo", None), terminal("t3", r"C:\repo", None)];
        assert!(ws.reconcile(&live));
        assert_eq!(ws.active_tab().map(|(_, tab)| tab.id.as_str()), Some(second.as_str()), "adopting a root terminal must not switch away from the active tab");
        assert!(ws.forget_terminal("t3"), "the transient tab can be cleaned up");
        assert_eq!(ws.active_tab().map(|(_, tab)| tab.id.as_str()), Some(second.as_str()), "removing the transient tab keeps the original active tab");
    }

    #[test]
    fn reconcile_removes_a_tab_whose_only_terminal_is_gone() {
        let (mut ws, space, tab) = sheet(1);
        assert!(ws.reconcile(&[]));
        assert!(ws.space(&space).unwrap().tabs.is_empty());
        assert!(ws.space(&space).unwrap().tabs.iter().all(|item| item.id != tab));
        assert!(!ws.reconcile(&[]));
    }

    #[test]
    fn forgetting_a_terminal_removes_its_pane_without_killing_it() {
        let mut ws = Workspace::default();
        let (_, space) = ws.add_project("repo", r"C:\repo", None);
        ws.add_tab(&space, "one", "t1").unwrap();
        ws.add_tab(&space, "two", "t2").unwrap();
        assert!(ws.tab_for_terminal("t2").is_some());
        assert!(ws.forget_terminal("t2"));
        assert!(ws.tab_for_terminal("t2").is_none());
        assert!(ws.tab_for_terminal("t1").is_some());
        assert!(!ws.forget_terminal("t2"));
    }

    #[test]
    fn spaces_folders_order_and_sleep_persist_in_the_workspace() {
        let mut ws = Workspace::default();
        let (project, main_space) = ws.add_project("repo", r"C:\src\repo", None);
        let worktree = ws.add_space(&project, "feat-a", r"C:\src\repo-a", None, Some("feat/a")).unwrap();
        assert_eq!(ws.space(&worktree).unwrap().project_id.as_deref(), Some(project.as_str()));
        assert_eq!(ws.space(&worktree).unwrap().branch.as_deref(), Some("feat/a"));
        assert_eq!(ws.add_space(&project, "dup", r"C:\src\repo-a", None, None).as_deref(), Some(worktree.as_str()));
        let folder = ws.add_folder("Clients");
        assert!(ws.set_project_folder(&project, Some(&folder)));
        assert!(ws.toggle_folder_collapsed(&folder));
        ws.add_project("other", r"C:\src\other", None);
        assert!(ws.move_project(&project, false));
        assert!(ws.move_folder(&folder, false) == false);
        assert!(ws.set_project_sleeping(&project, true));
        let other_folder = ws.add_folder("Other");
        assert!(ws.move_folder(&other_folder, true));
        assert_eq!(ws.folders.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["Other", "Clients"]);
        let json = serde_json::to_value(&ws).unwrap();
        let mut restored: Workspace = serde_json::from_value(json).unwrap();
        assert_eq!(restored, ws);
        assert_eq!(restored.space(&main_space).unwrap().folder, r"C:\src\repo");
        assert!(restored.project(&project).unwrap().sleeping);
        assert_eq!(restored.project(&project).unwrap().folder_id.as_deref(), Some(folder.as_str()));
        assert!(restored.remove_space(&worktree));
        assert!(restored.space(&worktree).is_none());
        assert!(restored.delete_folder(&folder));
        assert!(restored.project(&project).unwrap().folder_id.is_none());
        assert!(!restored.delete_folder(&folder));
        let other_project = restored.projects.iter().find(|project| project.name == "other").unwrap().id.clone();
        let other_space = restored.spaces.iter().find(|space| space.project_id.as_deref() == Some(other_project.as_str())).unwrap().id.clone();
        restored.add_tab(&other_space, "work", "t7").unwrap();
        assert_eq!(restored.remove_project(&other_project), Some(vec!["t7".to_owned()]));
        assert!(restored.project(&other_project).is_none());
        assert!(restored.space(&other_space).is_none());
        assert_eq!(restored.remove_project(&other_project), None);
    }

    #[test]
    fn drag_moves_reorder_projects_across_folders_and_reorder_folders() {
        let mut ws = Workspace::default();
        let (a, _) = ws.add_project("a", r"C:\a", None);
        let (b, _) = ws.add_project("b", r"C:\b", None);
        let (c, _) = ws.add_project("c", r"C:\c", None);
        let f1 = ws.add_folder("Clients");
        let f2 = ws.add_folder("Internal");
        assert!(ws.move_project_into_folder(&b, Some(&f1)));
        assert!(ws.move_project_into_folder(&a, Some(&f1)));
        let folder_order = |ws: &Workspace, folder: &str| -> Vec<String> {
            ws.projects
                .iter()
                .filter(|project| project.folder_id.as_deref() == Some(folder))
                .map(|project| project.name.clone())
                .collect()
        };
        assert_eq!(folder_order(&ws, &f1), ["b", "a"], "dropping into a folder appends in drop order");
        assert_eq!(ws.projects.iter().find(|project| project.id == c).map(|project| project.folder_id.clone()), Some(None));
        assert!(ws.move_project_to(&c, &a));
        assert_eq!(folder_order(&ws, &f1), ["b", "a", "c"], "dropping below a project adopts its folder and slot");
        assert!(!ws.move_project_to(&a, &a));
        assert!(ws.move_project_to(&b, &a));
        assert_eq!(folder_order(&ws, &f1), ["a", "b", "c"], "moving down onto the next project lands after it");
        assert!(ws.move_folder_to(&f2, &f1));
        assert_eq!(ws.folders.iter().map(|folder| folder.name.as_str()).collect::<Vec<_>>(), ["Internal", "Clients"]);
        assert!(!ws.move_folder_to(&f1, &f1));
        assert!(ws.move_project_into_folder(&a, None));
        assert_eq!(ws.projects.iter().find(|project| project.id == a).unwrap().folder_id, None);
        assert!(ws.move_project_into_folder(&a, Some("missing")) == false);
    }

    #[test]
    fn add_project_is_idempotent_and_selecting_a_terminal_activates_its_pane() {
        let mut ws = Workspace::default();
        let (p1, sp1) = ws.add_project("repo", r"C:\src\repo\\", None);
        let (p2, sp2) = ws.add_project("other", r"c:/src/repo", None);
        assert_eq!((p1, sp1), (p2, sp2));
        let t1 = terminal("t1", r"C:\src\repo", None);
        let t2 = terminal("t2", r"C:\src\repo", None);
        ws.ensure_terminal_visible(&t1);
        ws.ensure_terminal_visible(&t2);
        assert!(ws.tab_for_terminal("t1").is_some());
        assert!(ws.tab_for_terminal("t2").is_some());
        assert_eq!(ws.ensure_terminal_visible(&t1).1, ws.tab_for_terminal("t1").unwrap().1.id);
        assert_eq!(ws.active_terminal().as_deref(), Some("t1"));
        let _ = AgentState::Idle;
    }
}
