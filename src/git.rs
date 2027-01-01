//! Git CLI adapter for the Changes panel. Everything here talks to `git` in a
//! child process, so callers run it off the UI thread. No command ever forces,
//! resets or rewrites history: staging, committing and pushing are explicit.

use crate::spawn;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeEntry {
    pub rel: String,
    pub orig_rel: Option<String>,
    /// Index (staged) status char from porcelain `XY`.
    pub index: char,
    /// Worktree (unstaged) status char from porcelain `XY`.
    pub worktree: char,
    pub staged_added: u32,
    pub staged_deleted: u32,
    pub unstaged_added: u32,
    pub unstaged_deleted: u32,
}

impl ChangeEntry {
    pub fn has_staged(&self) -> bool {
        self.index != ' ' && self.index != '?'
    }

    pub fn has_unstaged(&self) -> bool {
        self.worktree != ' ' || self.index == '?'
    }

    pub fn name(&self) -> &str {
        self.rel.rsplit('/').next().unwrap_or(&self.rel)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RepoChanges {
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub entries: Vec<ChangeEntry>,
}

impl RepoChanges {
    pub fn staged(&self) -> impl Iterator<Item = &ChangeEntry> {
        self.entries.iter().filter(|entry| entry.has_staged())
    }

    pub fn unstaged(&self) -> impl Iterator<Item = &ChangeEntry> {
        self.entries.iter().filter(|entry| entry.has_unstaged())
    }

    pub fn staged_count(&self) -> usize {
        self.staged().count()
    }

    pub fn unstaged_count(&self) -> usize {
        self.unstaged().count()
    }

    pub fn total_added(&self) -> u32 {
        self.entries
            .iter()
            .map(|entry| {
                let staged = if entry.has_staged() { entry.staged_added } else { 0 };
                let unstaged = if entry.has_unstaged() { entry.unstaged_added } else { 0 };
                staged + unstaged
            })
            .sum()
    }

    pub fn total_deleted(&self) -> u32 {
        self.entries
            .iter()
            .map(|entry| {
                let staged = if entry.has_staged() { entry.staged_deleted } else { 0 };
                let unstaged = if entry.has_unstaged() { entry.unstaged_deleted } else { 0 };
                staged + unstaged
            })
            .sum()
    }

    pub fn entry(&self, rel: &str, staged: bool) -> Option<&ChangeEntry> {
        self.entries
            .iter()
            .find(|entry| entry.rel == rel && if staged { entry.has_staged() } else { entry.has_unstaged() })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    pub hash: String,
    pub subject: String,
    pub author: String,
    pub time_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffKind {
    Context,
    Add,
    Delete,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffKind,
    pub text: String,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffHunk {
    pub header: String,
    pub lines: Vec<DiffLine>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiffFile {
    pub old_path: String,
    pub new_path: String,
    pub binary: bool,
    pub hunks: Vec<DiffHunk>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffCell {
    pub line: Option<u32>,
    pub text: String,
    pub kind: DiffKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffRow {
    Hunk(String),
    Line { old: Option<DiffCell>, new: Option<DiffCell> },
    Note(String),
}

impl DiffFile {
    pub fn is_empty(&self) -> bool {
        !self.binary && self.hunks.iter().all(|hunk| hunk.lines.is_empty())
    }

    /// Pair removed and added lines of each hunk side by side for the split view.
    pub fn split_rows(&self) -> Vec<DiffRow> {
        let mut rows = Vec::new();
        if self.binary {
            rows.push(DiffRow::Note("Binary file — no text diff available.".to_owned()));
            return rows;
        }
        for hunk in &self.hunks {
            rows.push(DiffRow::Hunk(hunk.header.clone()));
            let lines = &hunk.lines;
            let mut index = 0;
            while index < lines.len() {
                match lines[index].kind {
                    DiffKind::Context => {
                        let line = &lines[index];
                        rows.push(DiffRow::Line {
                            old: Some(DiffCell { line: line.old_line, text: line.text.clone(), kind: DiffKind::Context }),
                            new: Some(DiffCell { line: line.new_line, text: line.text.clone(), kind: DiffKind::Context }),
                        });
                        index += 1;
                    }
                    DiffKind::Delete | DiffKind::Add => {
                        let start = index;
                        while index < lines.len() && lines[index].kind == DiffKind::Delete {
                            index += 1;
                        }
                        let deletes = &lines[start..index];
                        let add_start = index;
                        while index < lines.len() && lines[index].kind == DiffKind::Add {
                            index += 1;
                        }
                        let adds = &lines[add_start..index];
                        if deletes.is_empty() && adds.is_empty() {
                            index += 1;
                            continue;
                        }
                        let count = deletes.len().max(adds.len());
                        for pair in 0..count {
                            let old = deletes.get(pair).map(|line| DiffCell {
                                line: line.old_line,
                                text: line.text.clone(),
                                kind: DiffKind::Delete,
                            });
                            let new = adds.get(pair).map(|line| DiffCell {
                                line: line.new_line,
                                text: line.text.clone(),
                                kind: DiffKind::Add,
                            });
                            rows.push(DiffRow::Line { old, new });
                        }
                        if index == start {
                            index += 1;
                        }
                    }
                }
            }
        }
        rows
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommitAiProvider {
    Local,
    Claude,
    Codex,
    OpenCode,
    Antigravity,
}

impl CommitAiProvider {
    pub const ALL: &'static [CommitAiProvider] = &[
        CommitAiProvider::Local,
        CommitAiProvider::Claude,
        CommitAiProvider::Codex,
        CommitAiProvider::OpenCode,
        CommitAiProvider::Antigravity,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::OpenCode => "opencode",
            Self::Antigravity => "antigravity",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Local => "Local draft",
            Self::Claude => "Claude",
            Self::Codex => "Codex",
            Self::OpenCode => "OpenCode",
            Self::Antigravity => "Antigravity",
        }
    }

    pub fn model(self) -> &'static str {
        match self {
            Self::Local => "offline",
            Self::Claude => "Sonnet 4",
            Self::Codex => "default",
            Self::OpenCode => "default",
            Self::Antigravity => "default",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitPushResult {
    pub committed: Option<String>,
    pub pushed: bool,
    pub error: Option<String>,
}

fn git_command() -> Command {
    let mut command = spawn::command("git");
    command.env("GIT_TERMINAL_PROMPT", "0");
    command
}

fn run_git(root: &str, args: &[&str]) -> std::io::Result<std::process::Output> {
    let mut command = git_command();
    // Never let read-only refreshes touch the index or take optional locks:
    // that keeps watchers quiet and keeps status checks runnable in parallel.
    command
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(root)
        .arg("-c")
        .arg("core.quotepath=false")
        .args(args);
    command.stdin(Stdio::null()).stderr(Stdio::piped()).stdout(Stdio::piped()).output()
}

fn error_text(output: &std::process::Output, fallback: &str) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if !stderr.is_empty() {
        return stderr;
    }
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if !stdout.is_empty() { stdout } else { fallback.to_owned() }
}

fn valid_rel(rel: &str) -> Result<String, String> {
    crate::files::clean_rel(rel).ok_or_else(|| "Invalid path.".to_owned())
}

/// Reads staged/unstaged entries, branch divergence and per-file stats.
/// Returns None when the folder is not a git checkout.
pub fn status(root: &str) -> Option<RepoChanges> {
    let output = run_git(root, &["status", "--porcelain=v1", "-z", "--branch", "--untracked-files=all"]).ok()?;
    if !output.status.success() {
        return None;
    }
    let mut repo = parse_status(&output.stdout);
    let staged = run_git(root, &["diff", "--cached", "--numstat", "-z"])
        .ok()
        .filter(|output| output.status.success())
        .map(|output| parse_numstat(&output.stdout))
        .unwrap_or_default();
    let unstaged = run_git(root, &["diff", "--numstat", "-z"])
        .ok()
        .filter(|output| output.status.success())
        .map(|output| parse_numstat(&output.stdout))
        .unwrap_or_default();
    for entry in &mut repo.entries {
        if let Some(&(added, deleted)) = staged.get(&entry.rel) {
            entry.staged_added = added;
            entry.staged_deleted = deleted;
        }
        if entry.index == '?' {
            if let Some((added, deleted)) = untracked_stat(&Path::new(root).join(&entry.rel)) {
                entry.unstaged_added = added;
                entry.unstaged_deleted = deleted;
            }
        } else if let Some(&(added, deleted)) = unstaged.get(&entry.rel) {
            entry.unstaged_added = added;
            entry.unstaged_deleted = deleted;
        }
    }
    Some(repo)
}

fn untracked_stat(path: &Path) -> Option<(u32, u32)> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > 2 * 1024 * 1024 {
        return Some((0, 0));
    }
    let bytes = std::fs::read(path).ok()?;
    if bytes.contains(&0) {
        return Some((0, 0));
    }
    let lines = bytes.iter().filter(|&&byte| byte == b'\n').count() + usize::from(!bytes.is_empty() && !bytes.ends_with(b"\n"));
    Some((lines as u32, 0))
}

fn parse_status(bytes: &[u8]) -> RepoChanges {
    let mut repo = RepoChanges::default();
    let fields: Vec<&[u8]> = bytes.split(|&byte| byte == 0).filter(|field| !field.is_empty()).collect();
    let mut index = 0;
    while index < fields.len() {
        let field = fields[index];
        index += 1;
        if let Some(rest) = field.strip_prefix(b"## ") {
            let line = String::from_utf8_lossy(rest);
            parse_branch_line(line.trim(), &mut repo);
            continue;
        }
        if field.len() < 4 {
            continue;
        }
        let x = field[0] as char;
        let y = field[1] as char;
        if x == '!' && y == '!' {
            continue;
        }
        let rel = String::from_utf8_lossy(&field[3..]).replace('\\', "/");
        let mut orig_rel = None;
        if matches!(x, 'R' | 'C') && index < fields.len() {
            orig_rel = Some(String::from_utf8_lossy(fields[index]).replace('\\', "/"));
            index += 1;
        }
        repo.entries.push(ChangeEntry {
            rel,
            orig_rel,
            index: if x == ' ' { ' ' } else { x },
            worktree: if y == ' ' { ' ' } else { y },
            staged_added: 0,
            staged_deleted: 0,
            unstaged_added: 0,
            unstaged_deleted: 0,
        });
    }
    repo
}

fn parse_branch_line(line: &str, repo: &mut RepoChanges) {
    if let Some(branch) = line.strip_prefix("No commits yet on ").or_else(|| line.strip_prefix("Initial commit on ")) {
        let branch = branch.trim();
        if !branch.is_empty() {
            repo.branch = Some(branch.to_owned());
        }
        return;
    }
    let (left, right) = line.split_once("...").unwrap_or((line, ""));
    let branch = left.trim();
    if !branch.is_empty() && branch != "HEAD (no branch)" && branch != "HEAD" {
        repo.branch = Some(branch.to_owned());
    }
    let right = right.trim();
    if right.is_empty() {
        return;
    }
    let (upstream, counts) = match right.split_once(" [") {
        Some((upstream, counts)) => (upstream.trim(), Some(counts.trim_end_matches(']'))),
        None => (right, None),
    };
    if !upstream.is_empty() && upstream != "gone" {
        repo.upstream = Some(upstream.to_owned());
    }
    if let Some(counts) = counts {
        for part in counts.split(',') {
            let mut words = part.split_whitespace();
            let key = words.next().unwrap_or_default();
            let value = words.next().and_then(|value| value.parse::<u32>().ok()).unwrap_or(0);
            match key {
                "ahead" => repo.ahead = value,
                "behind" => repo.behind = value,
                _ => {}
            }
        }
    }
}

fn parse_numstat(bytes: &[u8]) -> HashMap<String, (u32, u32)> {
    let mut map = HashMap::new();
    let fields: Vec<&[u8]> = bytes.split(|&byte| byte == 0).filter(|field| !field.is_empty()).collect();
    let mut index = 0;
    while index < fields.len() {
        let field = fields[index];
        index += 1;
        let Some(tab1) = field.iter().position(|&byte| byte == b'\t') else { continue };
        let Some(tab2) = field[tab1 + 1..].iter().position(|&byte| byte == b'\t').map(|offset| tab1 + 1 + offset) else {
            continue;
        };
        let added = parse_stat_number(&field[..tab1]);
        let deleted = parse_stat_number(&field[tab1 + 1..tab2]);
        let path_bytes = &field[tab2 + 1..];
        let path = if path_bytes.is_empty() {
            // Renames with `-z` put the old and new paths in the next two fields.
            let new_path = fields.get(index + 1).copied();
            index += 2;
            match new_path {
                Some(path) => path,
                None => continue,
            }
        } else {
            path_bytes
        };
        let rel = String::from_utf8_lossy(path).replace('\\', "/");
        map.insert(rel, (added, deleted));
    }
    map
}

fn parse_stat_number(bytes: &[u8]) -> u32 {
    std::str::from_utf8(bytes).ok().and_then(|value| value.trim().parse::<u32>().ok()).unwrap_or(0)
}

fn ensure_ok(output: std::process::Output, fallback: &str) -> Result<std::process::Output, String> {
    if output.status.success() {
        Ok(output)
    } else {
        Err(error_text(&output, fallback))
    }
}

pub fn stage(root: &str, rel: &str) -> Result<(), String> {
    let rel = valid_rel(rel)?;
    let output = run_git(root, &["add", "--", &rel]).map_err(|error| error.to_string())?;
    ensure_ok(output, "git add failed").map(|_| ())
}

pub fn unstage(root: &str, rel: &str) -> Result<(), String> {
    let rel = valid_rel(rel)?;
    let output = run_git(root, &["restore", "--staged", "--", &rel]).map_err(|error| error.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let fallback = run_git(root, &["rm", "--cached", "-r", "-q", "--", &rel]).map_err(|error| error.to_string())?;
    ensure_ok(fallback, "git unstage failed").map(|_| ())
}

pub fn stage_all(root: &str) -> Result<(), String> {
    let output = run_git(root, &["add", "-A"]).map_err(|error| error.to_string())?;
    ensure_ok(output, "git add failed").map(|_| ())
}

pub fn unstage_all(root: &str) -> Result<(), String> {
    let output = run_git(root, &["restore", "--staged", "--", "."]).map_err(|error| error.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let fallback = run_git(root, &["rm", "--cached", "-r", "-q", "--", "."]).map_err(|error| error.to_string())?;
    ensure_ok(fallback, "git unstage failed").map(|_| ())
}

pub fn commit(root: &str, message: &str) -> Result<String, String> {
    if message.trim().is_empty() {
        return Err("Enter a commit message.".to_owned());
    }
    let mut command = git_command();
    command
        .arg("-C")
        .arg(root)
        .args(["commit", "-F", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| error.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(message.as_bytes()).map_err(|error| error.to_string())?;
    }
    let output = child.wait_with_output().map_err(|error| error.to_string())?;
    ensure_ok(output, "git commit failed")?;
    let hash = run_git(root, &["rev-parse", "--short", "HEAD"])
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .filter(|hash| !hash.is_empty())
        .unwrap_or_else(|| "HEAD".to_owned());
    Ok(hash)
}

pub fn push(root: &str, branch: Option<&str>, publish: bool) -> Result<(), String> {
    let branch = branch.filter(|branch| !branch.trim().is_empty());
    let output = if publish {
        let mut args = vec!["push", "-u", "origin"];
        args.push(branch.unwrap_or("HEAD"));
        run_git(root, &args).map_err(|error| error.to_string())?
    } else {
        run_git(root, &["push"]).map_err(|error| error.to_string())?
    };
    ensure_ok(output, "git push failed").map(|_| ())
}

/// Commits first and then pushes. If the commit succeeded and the push failed,
/// the commit is kept and reported; nothing is rolled back or amended.
pub fn commit_and_push(root: &str, message: &str, branch: Option<&str>, publish: bool) -> CommitPushResult {
    let hash = match commit(root, message) {
        Ok(hash) => hash,
        Err(error) => {
            return CommitPushResult { committed: None, pushed: false, error: Some(error) };
        }
    };
    match push(root, branch, publish) {
        Ok(()) => CommitPushResult { committed: Some(hash), pushed: true, error: None },
        Err(error) => CommitPushResult { committed: Some(hash.clone()), pushed: false, error: Some(error) },
    }
}

pub fn history(root: &str) -> Result<Vec<HistoryEntry>, String> {
    let head = run_git(root, &["rev-parse", "--verify", "--quiet", "HEAD"]).map_err(|error| error.to_string())?;
    if !head.status.success() {
        return Ok(Vec::new());
    }
    let output = run_git(root, &["log", "-n", "30", "--date-order", "--format=%h%x1f%s%x1f%an%x1f%ct"])
        .map_err(|error| error.to_string())?;
    let output = ensure_ok(output, "git log failed")?;
    let mut entries = Vec::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let mut parts = line.split('\u{1f}');
        let hash = parts.next().unwrap_or_default().trim();
        let subject = parts.next().unwrap_or_default().trim();
        let author = parts.next().unwrap_or_default().trim();
        let seconds = parts.next().and_then(|value| value.trim().parse::<u64>().ok()).unwrap_or(0);
        if hash.is_empty() {
            continue;
        }
        entries.push(HistoryEntry { hash: hash.to_owned(), subject: subject.to_owned(), author: author.to_owned(), time_ms: seconds.saturating_mul(1000) });
    }
    Ok(entries)
}

/// Reads one file's diff off the UI thread. `staged` selects index vs HEAD;
/// otherwise it is the worktree vs index, with untracked files synthesized.
pub fn diff(root: &str, rel: &str, staged: bool) -> Result<DiffFile, String> {
    let rel = valid_rel(rel)?;
    let mut args = vec!["diff", "--no-ext-diff", "--no-color", "--unified=3"];
    if staged {
        args.push("--cached");
    }
    args.extend(["--", &rel]);
    let output = run_git(root, &args).map_err(|error| error.to_string())?;
    let output = ensure_ok(output, "git diff failed")?;
    let bytes = &output.stdout;
    if bytes.is_empty() && !staged {
        let tracked = run_git(root, &["ls-files", "--error-unmatch", "--", &rel])
            .map_err(|error| error.to_string())?;
        if !tracked.status.success() {
            let path = Path::new(root).join(&rel);
            if let Ok(raw) = std::fs::read(&path) {
                return Ok(untracked_diff(&rel, raw));
            }
            return Ok(DiffFile { old_path: rel.clone(), new_path: rel, ..Default::default() });
        }
    }
    Ok(parse_diff(bytes))
}

fn untracked_diff(rel: &str, raw: Vec<u8>) -> DiffFile {
    let mut file = DiffFile { old_path: "/dev/null".to_owned(), new_path: rel.to_owned(), binary: false, hunks: Vec::new() };
    if raw.contains(&0) {
        file.binary = true;
        return file;
    }
    let text = String::from_utf8_lossy(&raw);
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return file;
    }
    let diff_lines = lines
        .iter()
        .enumerate()
        .map(|(index, line)| DiffLine {
            kind: DiffKind::Add,
            text: (*line).trim_end_matches('\r').to_owned(),
            old_line: None,
            new_line: Some(index as u32 + 1),
        })
        .collect();
    file.hunks.push(DiffHunk { header: format!("@@ -0,0 +1,{} @@", lines.len()), lines: diff_lines });
    file
}

fn parse_diff(bytes: &[u8]) -> DiffFile {
    let text = String::from_utf8_lossy(bytes);
    let mut file = DiffFile::default();
    let mut current: Option<DiffHunk> = None;
    let mut old_line = 0u32;
    let mut new_line = 0u32;
    let finish = |file: &mut DiffFile, current: &mut Option<DiffHunk>| {
        if let Some(hunk) = current.take() {
            file.hunks.push(hunk);
        }
    };
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("--- ") {
            file.old_path = strip_diff_path(rest, "a/");
        } else if let Some(rest) = line.strip_prefix("+++ ") {
            file.new_path = strip_diff_path(rest, "b/");
        } else if line.starts_with("Binary files ") || line == "GIT binary patch" {
            file.binary = true;
        } else if line.starts_with("@@ ") {
            finish(&mut file, &mut current);
            let (old_start, new_start) = parse_hunk_header(line);
            old_line = old_start;
            new_line = new_start;
            current = Some(DiffHunk { header: line.to_owned(), lines: Vec::new() });
        } else if let Some(hunk) = current.as_mut() {
            if let Some(rest) = line.strip_prefix('+') {
                hunk.lines.push(DiffLine {
                    kind: DiffKind::Add,
                    text: rest.to_owned(),
                    old_line: None,
                    new_line: Some(new_line),
                });
                new_line += 1;
            } else if let Some(rest) = line.strip_prefix('-') {
                hunk.lines.push(DiffLine {
                    kind: DiffKind::Delete,
                    text: rest.to_owned(),
                    old_line: Some(old_line),
                    new_line: None,
                });
                old_line += 1;
            } else if let Some(rest) = line.strip_prefix(' ') {
                hunk.lines.push(DiffLine {
                    kind: DiffKind::Context,
                    text: rest.to_owned(),
                    old_line: Some(old_line),
                    new_line: Some(new_line),
                });
                old_line += 1;
                new_line += 1;
            }
        }
    }
    finish(&mut file, &mut current);
    if file.old_path.is_empty() {
        file.old_path = file.new_path.clone();
    }
    if file.new_path.is_empty() {
        file.new_path = file.old_path.clone();
    }
    file
}

fn strip_diff_path(value: &str, prefix: &str) -> String {
    let value = value.trim().split('\t').next().unwrap_or(value).trim();
    let value = if value == "/dev/null" { value } else { value.strip_prefix(prefix).unwrap_or(value) };
    value.trim_matches('"').to_owned()
}

fn parse_hunk_header(line: &str) -> (u32, u32) {
    let mut parts = line.split_whitespace();
    let _ = parts.next();
    let old = parts.next().and_then(parse_hunk_range).unwrap_or(1);
    let new = parts.next().and_then(parse_hunk_range).unwrap_or(1);
    (old, new)
}

fn parse_hunk_range(value: &str) -> Option<u32> {
    let digits = value.trim_start_matches(['-', '+']).split(',').next()?;
    digits.parse::<u32>().ok()
}

/// Builds a commit message draft. `Local` works offline without any external
/// tool; the CLI providers run in a child process and only ever return text.
/// None of them commits: the person reviews and presses Commit explicitly.
pub fn generate_commit_message(root: &str, provider: CommitAiProvider, cancel: Arc<AtomicBool>) -> Result<String, String> {
    let names = run_git(root, &["diff", "--cached", "--name-status"])
        .map_err(|error| error.to_string())?;
    let names = ensure_ok(names, "git diff failed")?;
    let entries = parse_name_status(&String::from_utf8_lossy(&names.stdout));
    if entries.is_empty() {
        return Err("Stage files before generating a commit message.".to_owned());
    }
    if cancel.load(Ordering::Acquire) {
        return Err("Generation cancelled.".to_owned());
    }
    match provider {
        CommitAiProvider::Local => Ok(local_commit_message(&entries)),
        CommitAiProvider::Claude | CommitAiProvider::Codex | CommitAiProvider::OpenCode | CommitAiProvider::Antigravity => {
            let patch = run_git(root, &["diff", "--cached", "--no-color", "--no-ext-diff"])
                .map_err(|error| error.to_string())?;
            let patch = ensure_ok(patch, "git diff failed")?;
            let patch = String::from_utf8_lossy(&patch.stdout);
            let patch: String = patch.chars().take(24_000).collect();
            let stat_output = run_git(root, &["diff", "--cached", "--stat"]).map_err(|error| error.to_string())?;
            let stat = if stat_output.status.success() { String::from_utf8_lossy(&stat_output.stdout).into_owned() } else { String::new() };
            let prompt = format!(
                "Write a concise git commit message for the staged changes below. Reply with only the message: a subject line under 72 characters, then optionally a blank line and short body bullets. No markdown fences, no preamble, do not run commands.\n\nSummary:\n{stat}\nPatch:\n{patch}"
            );
            run_provider(provider, &prompt, cancel)
        }
    }
}

fn parse_name_status(text: &str) -> Vec<(char, String)> {
    let mut entries = Vec::new();
    for line in text.lines() {
        let mut parts = line.split('\t');
        let status = parts.next().and_then(|value| value.chars().next()).unwrap_or('M');
        let paths: Vec<&str> = parts.collect();
        if let Some(path) = paths.last().filter(|path| !path.trim().is_empty()) {
            entries.push((status, (*path).trim().to_owned()));
        }
    }
    entries
}

fn local_commit_message(entries: &[(char, String)]) -> String {
    let verb = |status: char| match status {
        'A' => "Add",
        'D' => "Remove",
        'R' => "Rename",
        'C' => "Copy",
        _ => "Update",
    };
    if entries.len() == 1 {
        let (status, rel) = &entries[0];
        return format!("{} {}", verb(*status), rel);
    }
    let all_added = entries.iter().all(|(status, _)| *status == 'A');
    let all_deleted = entries.iter().all(|(status, _)| *status == 'D');
    let headline = if all_added {
        format!("Add {} files", entries.len())
    } else if all_deleted {
        format!("Remove {} files", entries.len())
    } else {
        format!("Update {} files", entries.len())
    };
    let body: Vec<String> = entries
        .iter()
        .map(|(status, rel)| format!("- {} {}", verb(*status).to_lowercase(), rel))
        .collect();
    format!("{headline}\n\n{}", body.join("\n"))
}

fn run_provider(provider: CommitAiProvider, prompt: &str, cancel: Arc<AtomicBool>) -> Result<String, String> {
    let prompt_in_stdin = !matches!(provider, CommitAiProvider::Antigravity);
    let (program, args): (String, Vec<String>) = match provider {
        CommitAiProvider::Claude => ("claude".to_owned(), vec!["-p".into(), "--output-format".into(), "text".into()]),
        CommitAiProvider::Codex => ("codex".to_owned(), vec!["exec".into(), "--skip-git-repo-check".into(), "-".into()]),
        CommitAiProvider::OpenCode => ("opencode".to_owned(), vec!["run".into()]),
        CommitAiProvider::Antigravity => {
            let program = crate::agents::resolve("antigravity")
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_else(|| "agy".to_owned());
            (program, vec!["-p".into(), prompt.to_owned()])
        }
        CommitAiProvider::Local => return Err("Local drafts do not need a provider process.".to_owned()),
    };
    let mut command = spawn::command(&program);
    command
        .args(&args)
        .stdin(if prompt_in_stdin { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            format!("{} CLI isn't installed. Choose Local draft or install the CLI.", provider.label())
        } else {
            error.to_string()
        }
    })?;
    if prompt_in_stdin && let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(prompt.as_bytes());
    }
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let out_handle = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut out) = stdout {
            let _ = out.read_to_end(&mut bytes);
        }
        bytes
    });
    let err_handle = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut err) = stderr {
            let _ = err.read_to_end(&mut bytes);
        }
        bytes
    });
    let status = loop {
        if cancel.load(Ordering::Acquire) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = out_handle.join();
            let _ = err_handle.join();
            return Err("Generation cancelled.".to_owned());
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = out_handle.join();
                let _ = err_handle.join();
                return Err(error.to_string());
            }
        }
    };
    let stdout = out_handle.join().unwrap_or_default();
    let stderr = err_handle.join().unwrap_or_default();
    if !status.success() {
        let message = String::from_utf8_lossy(&stderr).trim().to_owned();
        return Err(if message.is_empty() { format!("{} failed.", provider.label()) } else { message });
    }
    let text = String::from_utf8_lossy(&stdout);
    let cleaned = clean_provider_message(&text);
    if cleaned.is_empty() {
        Err("The provider returned an empty commit message.".to_owned())
    } else {
        Ok(cleaned)
    }
}

fn clean_provider_message(text: &str) -> String {
    let mut message = text.trim();
    if let Some(rest) = message.strip_prefix("```") {
        message = rest.split_once('\n').map(|(_, body)| body).unwrap_or(rest).trim_end();
    }
    if let Some(rest) = message.strip_suffix("```") {
        message = rest.trim_end();
    }
    message.chars().take(4000).collect::<String>().trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = crate::test_tmp().join(format!("sasori-git-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn init_repo(name: &str) -> PathBuf {
        let dir = temp_dir(name);
        let root = dir.to_str().unwrap();
        let run = |args: &[&str]| {
            let output = run_git(root, args).unwrap();
            assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
        };
        run(&["init", "-q"]);
        run(&["config", "user.name", "Sasori Test"]);
        run(&["config", "user.email", "sasori@example.invalid"]);
        run(&["config", "core.autocrlf", "false"]);
        dir
    }

    fn write(dir: &Path, rel: &str, text: &str) {
        let path = dir.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn status_parses_branch_staged_unstaged_and_stats() {
        let dir = init_repo("status");
        let root = dir.to_str().unwrap();
        write(&dir, "a.txt", "one\ntwo\n");
        write(&dir, "b.txt", "old\n");
        assert!(stage_all(root).is_ok());
        let hash = commit(root, "initial").unwrap();
        assert!(!hash.is_empty());

        write(&dir, "a.txt", "one\ntwo\nthree\n");
        write(&dir, "b.txt", "new\n");
        write(&dir, "new.txt", "x\ny\n");
        stage(root, "a.txt").unwrap();
        stage(root, "b.txt").unwrap();
        write(&dir, "b.txt", "new\nline\n");

        let repo = status(root).unwrap();
        assert!(repo.branch.is_some(), "branch is reported");
        assert_eq!(repo.staged_count(), 2);
        assert_eq!(repo.unstaged_count(), 2);
        let a = repo.entry("a.txt", true).unwrap();
        assert_eq!(a.index, 'M');
        assert_eq!((a.staged_added, a.staged_deleted), (1, 0));
        let b_staged = repo.entry("b.txt", true).unwrap();
        assert_eq!((b_staged.staged_added, b_staged.staged_deleted), (1, 1));
        let b_unstaged = repo.entry("b.txt", false).unwrap();
        assert_eq!((b_unstaged.unstaged_added, b_unstaged.unstaged_deleted), (1, 0));
        let new = repo.entry("new.txt", false).unwrap();
        assert_eq!(new.index, '?');
        assert_eq!((new.unstaged_added, new.unstaged_deleted), (2, 0));
        assert_eq!(repo.total_added(), 5);
        assert_eq!(repo.total_deleted(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stage_unstage_commit_and_history_cycle_explicitly() {
        let dir = init_repo("cycle");
        let root = dir.to_str().unwrap();
        write(&dir, "src/main.rs", "fn main() {}\n");
        let repo = status(root).unwrap();
        assert_eq!(repo.unstaged_count(), 1);
        assert_eq!(repo.staged_count(), 0);
        stage(root, "src/main.rs").unwrap();
        let repo = status(root).unwrap();
        assert_eq!(repo.staged_count(), 1);
        unstage(root, "src/main.rs").unwrap();
        assert_eq!(status(root).unwrap().staged_count(), 0);
        stage_all(root).unwrap();
        let hash = commit(root, "Add main").unwrap();
        assert!(!hash.is_empty());
        assert!(commit(root, "   ").is_err());
        let entries = history(root).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].subject, "Add main");
        assert_eq!(entries[0].author, "Sasori Test");

        write(&dir, "src/main.rs", "fn main() { let _ = 1; }\n");
        write(&dir, "notes.txt", "todo\n");
        stage_all(root).unwrap();
        assert_eq!(status(root).unwrap().staged_count(), 2);
        unstage_all(root).unwrap();
        assert_eq!(status(root).unwrap().staged_count(), 0);
        assert_eq!(status(root).unwrap().unstaged_count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parsed_diff_pairs_removed_and_added_lines() {
        let raw = b"diff --git a/src/a.rs b/src/a.rs\nindex 1..2 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,4 +1,4 @@\n fn keep() {\n-    old();\n+    new();\n+    more();\n }\n";
        let file = parse_diff(raw);
        assert_eq!(file.old_path, "src/a.rs");
        assert_eq!(file.new_path, "src/a.rs");
        assert_eq!(file.hunks.len(), 1);
        let rows = file.split_rows();
        assert!(matches!(&rows[0], DiffRow::Hunk(header) if header.contains("-1,4 +1,4")));
        assert!(matches!(&rows[1], DiffRow::Line { old: Some(old), new: Some(new) } if old.text == "fn keep() {" && new.text == "fn keep() {"));
        assert!(matches!(&rows[2], DiffRow::Line { old: Some(old), new: Some(new) } if old.line == Some(2) && new.line == Some(2) && old.text == "    old();" && new.text == "    new();"));
        assert!(matches!(&rows[3], DiffRow::Line { old: None, new: Some(new) } if new.line == Some(3) && new.text == "    more();"));
        assert!(matches!(&rows[4], DiffRow::Line { old: Some(old), new: Some(new) } if old.line == Some(3) && new.line == Some(4) && old.text == "}"));
    }

    #[test]
    fn diff_reads_staged_worktree_and_untracked_files() {
        let dir = init_repo("diff");
        let root = dir.to_str().unwrap();
        write(&dir, "a.txt", "one\n");
        stage_all(root).unwrap();
        commit(root, "init").unwrap();
        write(&dir, "a.txt", "one\ntwo\n");
        let unstaged = diff(root, "a.txt", false).unwrap();
        assert!(!unstaged.hunks.is_empty());
        assert!(unstaged.split_rows().iter().any(|row| matches!(row, DiffRow::Line { new: Some(cell), .. } if cell.text == "two")));
        stage(root, "a.txt").unwrap();
        let staged = diff(root, "a.txt", true).unwrap();
        assert!(staged.split_rows().iter().any(|row| matches!(row, DiffRow::Line { new: Some(cell), .. } if cell.text == "two")));
        write(&dir, "untracked.txt", "alpha\nbeta\n");
        let untracked = diff(root, "untracked.txt", false).unwrap();
        assert_eq!(untracked.old_path, "/dev/null");
        assert_eq!(untracked.hunks.len(), 1);
        assert_eq!(untracked.hunks[0].lines.len(), 2);
        assert!(diff(root, "../outside", false).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn commit_and_push_reports_push_failure_without_rolling_back_the_commit() {
        let dir = init_repo("push-fail");
        let root = dir.to_str().unwrap();
        write(&dir, "a.txt", "one\n");
        stage_all(root).unwrap();
        let result = commit_and_push(root, "Add a", Some("main"), true);
        assert!(result.committed.is_some(), "the local commit exists");
        assert!(!result.pushed);
        assert!(result.error.is_some(), "the missing origin is reported");
        let entries = history(root).unwrap();
        assert_eq!(entries.len(), 1, "no rollback happened");
        assert_eq!(entries[0].subject, "Add a");

        let remote = temp_dir("push-fail-remote");
        let output = run_git(remote.to_str().unwrap(), &["init", "--bare", "-q"]).unwrap();
        assert!(output.status.success());
        let remote_url = remote.to_string_lossy().replace('\\', "/");
        let output = run_git(root, &["remote", "add", "origin", &remote_url]).unwrap();
        assert!(output.status.success());
        write(&dir, "b.txt", "two\n");
        stage_all(root).unwrap();
        let pushed = commit_and_push(root, "Add a second file", Some("master"), true);
        assert!(pushed.pushed, "{:?}", pushed.error);
        assert_eq!(history(root).unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&remote);
    }

    #[test]
    fn local_draft_lists_staged_files_and_cancel_is_honoured() {
        let dir = init_repo("draft");
        let root = dir.to_str().unwrap();
        write(&dir, "src/a.rs", "fn a() {}\n");
        write(&dir, "src/b.rs", "fn b() {}\n");
        let empty = generate_commit_message(root, CommitAiProvider::Local, Arc::new(AtomicBool::new(false)));
        assert!(empty.is_err(), "nothing staged is an error");
        stage_all(root).unwrap();
        let message = generate_commit_message(root, CommitAiProvider::Local, Arc::new(AtomicBool::new(false))).unwrap();
        assert!(message.starts_with("Add 2 files"), "{message}");
        assert!(message.contains("src/a.rs"));
        let cancelled = generate_commit_message(root, CommitAiProvider::Local, Arc::new(AtomicBool::new(true)));
        assert_eq!(cancelled.unwrap_err(), "Generation cancelled.");
        assert_eq!(status(root).unwrap().staged_count(), 2, "generating never commits or stages");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clean_provider_message_strips_code_fences() {
        assert_eq!(clean_provider_message("```\nAdd thing\n```\n"), "Add thing");
        assert_eq!(clean_provider_message("  Update x  \n"), "Update x");
    }
}
