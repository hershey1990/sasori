//! Files panel background work: lazy directory listings with gitignore rules,
//! repository status, content search and atomic, conflict-aware file saves.
//! Nothing here runs on the UI thread.

use globset::{GlobBuilder, GlobMatcher};
use ignore::WalkBuilder;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use regex::RegexBuilder;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Files larger than this are not opened for viewing or editing.
pub const MAX_OPEN_BYTES: u64 = 2 * 1024 * 1024;
/// Search skips files larger than this.
pub const MAX_SEARCH_FILE_BYTES: u64 = 2 * 1024 * 1024;
/// Search stops after this many matching lines.
pub const MAX_SEARCH_MATCHES: usize = 1000;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeEntry {
    pub name: String,
    /// Path relative to the workspace root, using forward slashes.
    pub rel: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_link: bool,
    /// Matched by `.gitignore` or `.git/info/exclude`; shown dimmed.
    pub ignored: bool,
}

/// Normalizes a workspace-relative path to forward slashes. Returns `None` for
/// absolute paths, parent traversal, Windows prefixes or drive-absolute input.
pub fn clean_rel(input: &str) -> Option<String> {
    let input = input.trim();
    if input.is_empty() || input == "." {
        return Some(String::new());
    }
    let path = Path::new(input);
    if path.is_absolute() {
        return None;
    }
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(value) => parts.push(value.to_string_lossy().replace('\\', "/")),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(parts.join("/"))
}

/// Joins a cleaned relative path to `root`, refusing anything that escapes it.
pub fn safe_join(root: &Path, rel: &str) -> Option<PathBuf> {
    let rel = clean_rel(rel)?;
    let mut out = root.to_path_buf();
    for part in rel.split('/').filter(|part| !part.is_empty()) {
        out.push(part);
    }
    Some(out)
}

fn slash_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn rel_from_path(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    Some(slash_path(rel))
}

fn friendly_io(action: &str, target: &str, error: &std::io::Error) -> String {
    let target = if target.is_empty() { "." } else { target };
    match error.kind() {
        std::io::ErrorKind::NotFound => format!("{target} no longer exists."),
        std::io::ErrorKind::PermissionDenied => format!("Permission denied while reading {target}."),
        _ => format!("Couldn't {action} {target}: {error}"),
    }
}

fn is_link_metadata(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

fn build_ignore(root: &Path, dir: &Path) -> Gitignore {
    let mut builder = GitignoreBuilder::new(root);
    let mut dirs = vec![root.to_path_buf()];
    if let Ok(rel) = dir.strip_prefix(root) {
        let mut current = root.to_path_buf();
        for component in rel.components() {
            current.push(component);
            dirs.push(current.clone());
        }
    }
    for ancestor in dirs {
        let file = ancestor.join(".gitignore");
        if file.is_file() {
            let _ = builder.add(file);
        }
    }
    let exclude = root.join(".git/info/exclude");
    if exclude.is_file() {
        let _ = builder.add(exclude);
    }
    builder.build().unwrap_or_else(|_| Gitignore::empty())
}

/// Lists one directory lazily, hiding `.git` and flagging entries ignored by `.gitignore`.
pub fn list_dir(root: &str, rel: &str) -> Result<Vec<TreeEntry>, String> {
    let root_path = Path::new(root);
    let Some(rel) = clean_rel(rel) else {
        return Err("Invalid folder path.".to_owned());
    };
    let Some(dir) = safe_join(root_path, &rel) else {
        return Err("Invalid folder path.".to_owned());
    };
    let ignore = build_ignore(root_path, &dir);
    let read = fs::read_dir(&dir).map_err(|error| friendly_io("read", &rel, &error))?;
    let mut entries = Vec::new();
    for entry in read.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.eq_ignore_ascii_case(".git") {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else { continue };
        let is_link = is_link_metadata(&meta);
        let is_dir = meta.is_dir() || (is_link && fs::metadata(&path).is_ok_and(|target| target.is_dir()));
        let child_rel = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
        let ignored = ignore.matched_path_or_any_parents(&path, is_dir).is_ignore();
        entries.push(TreeEntry { name, rel: child_rel, path, is_dir, is_link, ignored });
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(entries)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitChange {
    pub rel: String,
    pub code: char,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RepoStatus {
    pub changes: Vec<GitChange>,
    pub count: usize,
}

/// Reads `git status --porcelain` for the workspace root off the UI thread.
pub fn git_status(root: &str) -> Option<RepoStatus> {
    let output = crate::spawn::command("git")
        .args(["--no-optional-locks", "-C", root, "status", "--porcelain=v1", "-z", "--untracked-files=all"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(parse_git_status(&output.stdout))
}

fn parse_git_status(bytes: &[u8]) -> RepoStatus {
    let fields: Vec<&[u8]> = bytes.split(|&byte| byte == 0).filter(|field| !field.is_empty()).collect();
    let mut changes = Vec::new();
    let mut index = 0;
    while index < fields.len() {
        let field = fields[index];
        index += 1;
        if field.len() < 4 {
            continue;
        }
        let x = field[0] as char;
        let y = field[1] as char;
        let rel = String::from_utf8_lossy(&field[3..]).replace('\\', "/");
        if matches!(x, 'R' | 'C') {
            // `-z` puts the original path in the following field.
            index += 1;
        }
        let code = if matches!(x, '?' | '!') || matches!(y, '?' | '!') {
            '?'
        } else if x == 'A' || y == 'A' {
            'A'
        } else if x == 'D' || y == 'D' {
            'D'
        } else if x == 'R' || y == 'R' {
            'R'
        } else if x == 'C' || y == 'C' {
            'C'
        } else if x == 'U' || y == 'U' {
            'U'
        } else {
            'M'
        };
        changes.push(GitChange { rel, code });
    }
    let count = changes.len();
    RepoStatus { changes, count }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchOptions {
    pub query: String,
    pub case_sensitive: bool,
    pub regex: bool,
    /// Relative folder path or glob shown as the "Include" filter.
    pub include: String,
    /// Comma/newline separated exclude globs or folder names.
    pub exclude: String,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self { query: String::new(), case_sensitive: false, regex: false, include: String::new(), exclude: String::new() }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchMatch {
    pub line: usize,
    pub column: usize,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchFileResult {
    pub rel: String,
    pub name: String,
    pub matches: Vec<SearchMatch>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchOutcome {
    pub files: Vec<SearchFileResult>,
    pub total: usize,
    pub truncated: bool,
}

fn glob_matcher(pattern: &str) -> Result<GlobMatcher, String> {
    let mut builder = GlobBuilder::new(pattern);
    builder.case_insensitive(cfg!(windows)).literal_separator(false);
    let glob = builder.build().map_err(|error| format!("Invalid filter \"{pattern}\": {error}"))?;
    Ok(glob.compile_matcher())
}

fn has_glob(pattern: &str) -> bool {
    pattern.contains(['*', '?', '['])
}

fn scope_folder(root: &Path, include: &str) -> Result<(PathBuf, String), String> {
    let trimmed = include.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == "./" {
        return Ok((root.to_path_buf(), String::new()));
    }
    if has_glob(trimmed) {
        return Ok((root.to_path_buf(), String::new()));
    }
    let Some(rel) = clean_rel(trimmed) else {
        return Err("Include must be a relative folder or glob inside the workspace.".to_owned());
    };
    let Some(path) = safe_join(root, &rel) else {
        return Err("Include must be a relative folder or glob inside the workspace.".to_owned());
    };
    let meta = fs::metadata(&path).map_err(|error| friendly_io("read", &rel, &error))?;
    if !meta.is_dir() {
        return Err(format!("Include folder not found: {rel}"));
    }
    Ok((path, rel))
}

fn snippet(line: &str, column: usize) -> String {
    const MAX_CHARS: usize = 240;
    let trimmed = line.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= MAX_CHARS {
        return trimmed.to_owned();
    }
    let focus = column.saturating_sub(1).min(chars.len().saturating_sub(1));
    let start = focus.saturating_sub(MAX_CHARS / 2).min(chars.len() - MAX_CHARS);
    let end = (start + MAX_CHARS).min(chars.len());
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.extend(&chars[start..end]);
    if end < chars.len() {
        out.push('…');
    }
    out
}

/// Searches text files under the workspace root, respecting gitignore, hidden
/// files, binary detection and a 2 MB per-file limit. Never called on the UI thread.
pub fn search_files(root: &str, options: &SearchOptions) -> Result<SearchOutcome, String> {
    let query = options.query.trim();
    if query.is_empty() {
        return Ok(SearchOutcome::default());
    }
    let root_path = Path::new(root);
    let include = options.include.trim();
    let (walk_root, _scope_rel) = scope_folder(root_path, include)?;
    let include_glob = if has_glob(include) { Some(glob_matcher(include)?) } else { None };
    let folder_prefix = if !include.is_empty() && !has_glob(include) { clean_rel(include).unwrap_or_default() } else { String::new() };
    let exclude_patterns: Vec<(String, Option<GlobMatcher>)> = options
        .exclude
        .split([',', '\n'])
        .map(str::trim)
        .filter(|pattern| !pattern.is_empty())
        .map(|pattern| (pattern.to_owned(), glob_matcher(pattern).ok()))
        .collect();
    let pattern = if options.regex {
        query.to_owned()
    } else {
        regex::escape(query)
    };
    let matcher = RegexBuilder::new(&pattern)
        .case_insensitive(!options.case_sensitive)
        .build()
        .map_err(|error| format!("Invalid regular expression: {error}"))?;

    let mut walker = WalkBuilder::new(&walk_root);
    walker
        .hidden(true)
        .parents(true)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .ignore(true)
        .follow_links(false)
        .max_filesize(Some(MAX_SEARCH_FILE_BYTES))
        .threads(1);

    let mut files = Vec::new();
    let mut total = 0usize;
    let mut truncated = false;
    'walk: for entry in walker.build().flatten() {
        let Some(file_type) = entry.file_type() else { continue };
        if !file_type.is_file() {
            continue;
        }
        let path = entry.path();
        let Some(rel) = rel_from_path(root_path, path) else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(matcher) = &include_glob
            && !matcher.is_match(&rel)
            && !matcher.is_match(&name)
        {
            continue;
        }
        if !folder_prefix.is_empty() && rel != folder_prefix && !rel.starts_with(&format!("{folder_prefix}/")) {
            continue;
        }
        if exclude_patterns.iter().any(|(raw, compiled)| {
            let folder = raw.trim_end_matches('/');
            rel == folder
                || rel.starts_with(&format!("{folder}/"))
                || compiled.as_ref().is_some_and(|matcher| matcher.is_match(&rel) || matcher.is_match(&name))
        }) {
            continue;
        }
        let Ok(bytes) = fs::read(path) else { continue };
        if bytes.len() as u64 > MAX_SEARCH_FILE_BYTES {
            continue;
        }
        if bytes.iter().take(8192).any(|&byte| byte == 0) {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        let mut matches = Vec::new();
        for (index, line) in text.lines().enumerate() {
            let line = line.strip_suffix('\r').unwrap_or(line);
            let Some(found) = matcher.find(line) else { continue };
            let column = line[..found.start()].chars().count() + 1;
            matches.push(SearchMatch { line: index + 1, column, text: snippet(line, column) });
            total += 1;
            if total >= MAX_SEARCH_MATCHES {
                truncated = true;
                if !matches.is_empty() {
                    files.push(SearchFileResult { rel: rel.clone(), name: name.clone(), matches });
                }
                break 'walk;
            }
        }
        if !matches.is_empty() {
            files.push(SearchFileResult { rel, name, matches });
        }
    }
    files.sort_by(|a, b| a.rel.to_lowercase().cmp(&b.rel.to_lowercase()).then_with(|| a.rel.cmp(&b.rel)));
    Ok(SearchOutcome { files, total, truncated })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedFile {
    pub rel: String,
    pub path: PathBuf,
    /// Text normalized to `\n` line endings and without a leading UTF-8 BOM.
    pub text: String,
    /// Exact bytes read from disk when the file was opened; used to reject
    /// overwriting a file that changed externally.
    pub disk_bytes: Vec<u8>,
    pub crlf: bool,
    pub bom: bool,
}

fn decode_text(bytes: Vec<u8>, rel: &str, path: PathBuf) -> Result<LoadedFile, String> {
    if bytes.iter().take(8192).any(|&byte| byte == 0) {
        return Err("Binary files can't be shown as text.".to_owned());
    }
    let bom = bytes.starts_with(&[0xEF, 0xBB, 0xBF]);
    let content = if bom { &bytes[3..] } else { &bytes[..] };
    let raw = String::from_utf8(content.to_vec()).map_err(|_| "This file isn't UTF-8 text.".to_owned())?;
    let crlf = raw.contains("\r\n");
    let text = raw.replace("\r\n", "\n").replace('\r', "\n");
    Ok(LoadedFile { rel: rel.to_owned(), path, text, disk_bytes: bytes, crlf, bom })
}

/// Reads a text file for the inspector viewer/editor.
pub fn read_file(root: &Path, rel: &str) -> Result<LoadedFile, String> {
    let Some(rel) = clean_rel(rel) else {
        return Err("Invalid file path.".to_owned());
    };
    if rel.is_empty() {
        return Err("Invalid file path.".to_owned());
    }
    let Some(path) = safe_join(root, &rel) else {
        return Err("Invalid file path.".to_owned());
    };
    let display = rel.clone();
    read_path_as(&path, &rel).map(|(mut loaded, _)| {
        loaded.rel = display;
        loaded
    })
}

fn read_path_as(path: &Path, rel: &str) -> Result<(LoadedFile, PathBuf), String> {
    let meta = fs::metadata(path).map_err(|error| friendly_io("read", rel, &error))?;
    if !meta.is_file() {
        return Err("Not a file.".to_owned());
    }
    if meta.len() > MAX_OPEN_BYTES {
        return Err("File is too large to open in Sasori (limit 2 MB).".to_owned());
    }
    let bytes = fs::read(path).map_err(|error| friendly_io("read", rel, &error))?;
    Ok((decode_text(bytes, rel, path.to_path_buf())?, path.to_path_buf()))
}

/// Reads a text file by absolute path (used for scratch files outside the project root).
pub fn read_path(path: &Path) -> Result<LoadedFile, String> {
    let rel = path.to_string_lossy().replace('\\', "/");
    read_path_as(path, &rel).map(|(loaded, _)| loaded)
}

/// Validates a single file or folder name typed by the person.
pub fn validate_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Enter a name.".to_owned());
    }
    if name == "." || name == ".." {
        return Err("That name isn't allowed.".to_owned());
    }
    if name.contains(['/', '\\', '\0']) || name.chars().any(char::is_control) {
        return Err("Names can't contain path separators or control characters.".to_owned());
    }
    if cfg!(windows) && (name.contains(['<', '>', ':', '"', '|', '?', '*']) || name.ends_with('.')) {
        return Err("That name contains characters Windows doesn't allow.".to_owned());
    }
    Ok(name.to_owned())
}

fn parent_rel(rel: &str) -> String {
    rel.rsplit_once('/').map(|(parent, _)| parent.to_owned()).unwrap_or_default()
}

fn join_rel(dir_rel: &str, name: &str) -> String {
    if dir_rel.is_empty() { name.to_owned() } else { format!("{dir_rel}/{name}") }
}

fn path_exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn resolve_dir(root: &Path, dir_rel: &str) -> Result<(String, PathBuf), String> {
    let Some(dir_rel) = clean_rel(dir_rel) else {
        return Err("Invalid folder path.".to_owned());
    };
    let Some(dir) = safe_join(root, &dir_rel) else {
        return Err("Invalid folder path.".to_owned());
    };
    let meta = fs::metadata(&dir).map_err(|error| friendly_io("read", &dir_rel, &error))?;
    if !meta.is_dir() {
        return Err("Target is not a folder.".to_owned());
    }
    Ok((dir_rel, dir))
}

/// Creates an empty file under `dir_rel`, refusing to overwrite existing entries.
pub fn create_file(root: &Path, dir_rel: &str, name: &str) -> Result<String, String> {
    let name = validate_name(name)?;
    let (dir_rel, dir) = resolve_dir(root, dir_rel)?;
    let path = dir.join(&name);
    match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(_) => Ok(join_rel(&dir_rel, &name)),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Err(format!("{name} already exists.")),
        Err(error) => Err(friendly_io("create", &name, &error)),
    }
}

/// Creates a folder under `dir_rel`.
pub fn create_folder(root: &Path, dir_rel: &str, name: &str) -> Result<String, String> {
    let name = validate_name(name)?;
    let (dir_rel, dir) = resolve_dir(root, dir_rel)?;
    let path = dir.join(&name);
    match fs::create_dir(&path) {
        Ok(()) => Ok(join_rel(&dir_rel, &name)),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Err(format!("{name} already exists.")),
        Err(error) => Err(friendly_io("create folder", &name, &error)),
    }
}

/// Renames an entry in place without changing its parent folder.
pub fn rename_entry(root: &Path, rel: &str, new_name: &str) -> Result<String, String> {
    let Some(rel) = clean_rel(rel).filter(|rel| !rel.is_empty()) else {
        return Err("The project folder can't be renamed here.".to_owned());
    };
    let new_name = validate_name(new_name)?;
    let Some(source) = safe_join(root, &rel) else {
        return Err("Invalid file path.".to_owned());
    };
    let meta = fs::symlink_metadata(&source).map_err(|error| friendly_io("rename", &rel, &error))?;
    let old_name = Path::new(&rel).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let parent = parent_rel(&rel);
    let Some(parent_path) = safe_join(root, &parent) else {
        return Err("Invalid file path.".to_owned());
    };
    if old_name == new_name {
        return Ok(rel);
    }
    let target = parent_path.join(&new_name);
    let case_only = cfg!(windows) && old_name.eq_ignore_ascii_case(&new_name);
    if path_exists(&target) && !case_only {
        return Err(format!("{new_name} already exists."));
    }
    if case_only {
        let temp = parent_path.join(format!(".{old_name}.sasori-rename-{}", std::process::id()));
        fs::rename(&source, &temp).map_err(|error| friendly_io("rename", &old_name, &error))?;
        if let Err(error) = fs::rename(&temp, &target) {
            let _ = fs::rename(&temp, &source);
            return Err(friendly_io("rename", &old_name, &error));
        }
    } else {
        fs::rename(&source, &target).map_err(|error| friendly_io("rename", &old_name, &error))?;
    }
    let _ = meta;
    Ok(join_rel(&parent, &new_name))
}

/// Deletes a file or folder (recursively), refusing to delete the project root.
pub fn delete_entry(root: &Path, rel: &str) -> Result<(), String> {
    let Some(rel) = clean_rel(rel).filter(|rel| !rel.is_empty()) else {
        return Err("The project folder can't be deleted here.".to_owned());
    };
    let Some(path) = safe_join(root, &rel) else {
        return Err("Invalid file path.".to_owned());
    };
    let meta = fs::symlink_metadata(&path).map_err(|error| friendly_io("delete", &rel, &error))?;
    let name = Path::new(&rel).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| rel.clone());
    if meta.is_dir() && !is_link_metadata(&meta) {
        fs::remove_dir_all(&path).map_err(|error| friendly_io("delete", &name, &error))
    } else {
        fs::remove_file(&path).map_err(|error| friendly_io("delete", &name, &error))
    }
}

fn split_copy_name(name: &str, is_dir: bool) -> (String, String) {
    if is_dir {
        return (name.to_owned(), String::new());
    }
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem.to_owned(), format!(".{extension}")),
        _ => (name.to_owned(), String::new()),
    }
}

fn unique_destination(parent: &Path, name: &str, is_dir: bool) -> PathBuf {
    let direct = parent.join(name);
    if !path_exists(&direct) {
        return direct;
    }
    let (stem, extension) = split_copy_name(name, is_dir);
    let first = parent.join(format!("{stem} copy{extension}"));
    if !path_exists(&first) {
        return first;
    }
    let mut index = 2u32;
    loop {
        let candidate = parent.join(format!("{stem} copy {index}{extension}"));
        if !path_exists(&candidate) {
            return candidate;
        }
        index += 1;
    }
}

fn copy_tree(source: &Path, destination: &Path) -> Result<(), std::io::Error> {
    let meta = fs::symlink_metadata(source)?;
    if meta.is_dir() {
        if is_link_metadata(&meta) {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "Linked folders can't be copied."));
        }
        fs::create_dir(destination)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            copy_tree(&entry.path(), &destination.join(entry.file_name()))?;
        }
    } else {
        fs::copy(source, destination)?;
    }
    Ok(())
}

fn move_path(source: &Path, destination: &Path) -> Result<(), std::io::Error> {
    match fs::rename(source, destination) {
        Ok(()) => Ok(()),
        Err(first) => {
            copy_tree(source, destination)?;
            let meta = fs::symlink_metadata(source)?;
            if meta.is_dir() && !is_link_metadata(&meta) {
                fs::remove_dir_all(source)
            } else {
                fs::remove_file(source)
            }
            .map_err(|error| {
                tracing::warn!("moved {source:?} but couldn't remove the source: {first}");
                error
            })
        }
    }
}

/// Copies or moves `source_rel` into `dir_rel`, choosing a free "copy" name when needed.
pub fn paste_entry(root: &Path, source_rel: &str, dir_rel: &str, cut: bool) -> Result<String, String> {
    let Some(source_rel) = clean_rel(source_rel).filter(|rel| !rel.is_empty()) else {
        return Err("Invalid source path.".to_owned());
    };
    let Some(source) = safe_join(root, &source_rel) else {
        return Err("Invalid source path.".to_owned());
    };
    let meta = fs::symlink_metadata(&source).map_err(|error| friendly_io("read", &source_rel, &error))?;
    let (dir_rel, dest_dir) = resolve_dir(root, dir_rel)?;
    let linked = is_link_metadata(&meta);
    let is_dir = meta.is_dir() || (linked && fs::metadata(&source).is_ok_and(|target| target.is_dir()));
    if cut && parent_rel(&source_rel) == dir_rel {
        return Ok(source_rel);
    }
    if is_dir && (dir_rel == source_rel || dir_rel.starts_with(&format!("{source_rel}/"))) {
        return Err("A folder can't be copied or moved into itself.".to_owned());
    }
    if is_dir && linked {
        return Err("Linked folders can't be copied or moved.".to_owned());
    }
    let name = source.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "item".to_owned());
    let destination = unique_destination(&dest_dir, &name, is_dir);
    let destination_name = destination.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| name.clone());
    let result = if cut { move_path(&source, &destination) } else { copy_tree(&source, &destination) };
    result.map_err(|error| friendly_io(if cut { "move" } else { "copy" }, &name, &error))?;
    Ok(join_rel(&dir_rel, &destination_name))
}

/// Creates a new scratch markdown file in Sasori's own home, outside project roots.
pub fn create_scratch_file() -> Result<PathBuf, String> {
    let dir = crate::app_home::dir().join("scratch");
    create_scratch_file_in(&dir)
}

fn create_scratch_file_in(dir: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|error| friendly_io("create scratch folder", "scratch", &error))?;
    for index in 1..=9999u32 {
        let path = dir.join(format!("scratch-{index}.md"));
        match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(friendly_io("create scratch file", "scratch", &error)),
        }
    }
    Err("Couldn't allocate a scratch file.".to_owned())
}

/// Opens a folder itself in the system file manager.
pub fn open_in_explorer(path: &Path) {
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        #[cfg(windows)]
        {
            if let Err(error) = std::process::Command::new("explorer").arg(&path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
                tracing::warn!("cannot open {path:?} in Explorer: {error}");
            }
        }
        #[cfg(target_os = "macos")]
        {
            let _ = std::process::Command::new("open")
                .arg(&path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let _ = std::process::Command::new("xdg-open")
                .arg(&path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
    });
}

/// Reveals a file or folder in the system file manager.
pub fn reveal_in_explorer(path: &Path) {
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        #[cfg(windows)]
        {
            let arg = format!("/select,{}", path.to_string_lossy());
            if let Err(error) = std::process::Command::new("explorer").arg(arg).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
                tracing::warn!("cannot reveal {path:?} in Explorer: {error}");
            }
        }
        #[cfg(target_os = "macos")]
        {
            let _ = std::process::Command::new("open")
                .arg("-R")
                .arg(&path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let target = if path.is_dir() { path.clone() } else { path.parent().map(Path::to_path_buf).unwrap_or(path.clone()) };
            let _ = std::process::Command::new("xdg-open")
                .arg(&target)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
    });
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveError {
    ExternalChange,
    Deleted,
    Io(String),
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ExternalChange => write!(formatter, "File changed on disk since it was opened. Reload before saving."),
            Self::Deleted => write!(formatter, "File was deleted on disk. Reload or close the editor."),
            Self::Io(message) => write!(formatter, "{message}"),
        }
    }
}

pub fn encode_text(text: &str, crlf: bool, bom: bool) -> Vec<u8> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let body = if crlf { normalized.replace('\n', "\r\n") } else { normalized };
    let mut bytes = Vec::with_capacity(body.len() + if bom { 3 } else { 0 });
    if bom {
        bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    }
    bytes.extend_from_slice(body.as_bytes());
    bytes
}

/// Saves through a temporary file in the same folder and an atomic rename.
/// It refuses to overwrite when the bytes on disk differ from `expected_disk`.
pub fn save_file(path: &Path, expected_disk: &[u8], text: &str, crlf: bool, bom: bool) -> Result<Vec<u8>, SaveError> {
    let current = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Err(SaveError::Deleted),
        Err(error) => return Err(SaveError::Io(format!("Couldn't read the file before saving: {error}"))),
    };
    if current != expected_disk {
        return Err(SaveError::ExternalChange);
    }
    let bytes = encode_text(text, crlf, bom);
    let parent = path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "file".to_owned());
    let mut temp = None;
    for _ in 0..16 {
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{name}.sasori-{}-{counter}.tmp", std::process::id()));
        match fs::OpenOptions::new().write(true).create_new(true).open(&candidate) {
            Ok(file) => {
                temp = Some((candidate, file));
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(SaveError::Io(format!("Couldn't create a temporary file: {error}"))),
        }
    }
    let Some((temp_path, mut file)) = temp else {
        return Err(SaveError::Io("Couldn't create a temporary file for saving.".to_owned()));
    };
    let result = (|| -> Result<(), std::io::Error> {
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        if let Ok(meta) = fs::metadata(path) {
            let _ = fs::set_permissions(&temp_path, meta.permissions());
        }
        fs::rename(&temp_path, path)
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&temp_path);
        return Err(SaveError::Io(format!("Couldn't save the file: {error}")));
    }
    Ok(bytes)
}

/// Hands a file to the system's default editor.
pub fn open_externally(path: &Path) {
    crate::links::open(&crate::links::Target::File(path.to_path_buf()));
}

enum WatchCommand {
    Watch(PathBuf),
    Unwatch(PathBuf),
    Stop,
}

const WATCH_RETRY_INTERVAL: Duration = Duration::from_millis(500);

struct WatchState {
    dirty: bool,
    last_event: Option<Instant>,
}

/// Keeps non-recursive watches on the expanded folders and the open file's
/// folder. The OS watcher and its directory registration live on a dedicated
/// thread, so no filesystem work touches the UI thread. Coalescing/debouncing
/// happens in the shell through [`FsWatcher::take_event_after`].
pub struct FsWatcher {
    commands: std::sync::mpsc::Sender<WatchCommand>,
    state: Arc<Mutex<WatchState>>,
}

impl FsWatcher {
    pub fn new() -> Result<Self, String> {
        let (commands, receiver) = std::sync::mpsc::channel::<WatchCommand>();
        let state = Arc::new(Mutex::new(WatchState { dirty: false, last_event: None }));
        let callback_state = state.clone();
        std::thread::Builder::new()
            .name("sasori-files-watch".to_owned())
            .spawn(move || {
                let mark_changed = |state: &Arc<Mutex<WatchState>>| {
                    let mut state = state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                    state.dirty = true;
                    state.last_event = Some(Instant::now());
                };
                let notify_state = callback_state.clone();
                let Ok(mut watcher) = notify::recommended_watcher(move |result: Result<notify::Event, notify::Error>| {
                    match result {
                        Ok(event) if matches!(event.kind, notify::EventKind::Access(_)) => {}
                        Ok(_) => mark_changed(&notify_state),
                        Err(error) => {
                            tracing::warn!("file watcher reported an error: {error}");
                            mark_changed(&notify_state);
                        }
                    }
                }) else {
                    tracing::warn!("could not create the filesystem watcher");
                    return;
                };
                use notify::Watcher as _;
                let mut failed: Vec<PathBuf> = Vec::new();
                loop {
                    match receiver.recv_timeout(WATCH_RETRY_INTERVAL) {
                        Ok(WatchCommand::Watch(path)) => {
                            failed.retain(|existing| existing != &path);
                            if let Err(error) = watcher.watch(&path, notify::RecursiveMode::NonRecursive) {
                                tracing::warn!(path = %path.display(), "cannot watch folder: {error}");
                                if !failed.contains(&path) {
                                    failed.push(path);
                                }
                            }
                        }
                        Ok(WatchCommand::Unwatch(path)) => {
                            failed.retain(|existing| existing != &path);
                            let _ = watcher.unwatch(&path);
                        }
                        Ok(WatchCommand::Stop) => break,
                        Err(RecvTimeoutError::Timeout) => {
                            failed.retain(|path| match watcher.watch(path, notify::RecursiveMode::NonRecursive) {
                                Ok(()) => {
                                    tracing::debug!(path = %path.display(), "resumed folder watch");
                                    false
                                }
                                Err(_) => true,
                            });
                        }
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Self { commands, state })
    }

    pub fn watch_dir(&mut self, dir: &Path) {
        let _ = self.commands.send(WatchCommand::Watch(dir.to_path_buf()));
    }

    pub fn unwatch_dir(&mut self, dir: &Path) {
        let _ = self.commands.send(WatchCommand::Unwatch(dir.to_path_buf()));
    }

    /// Returns whether filesystem events arrived and the burst has been quiet
    /// for at least `quiet`, so bursts coalesce into a single refresh.
    pub fn take_event_after(&self, quiet: Duration) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if !state.dirty {
            return false;
        }
        if state.last_event.is_some_and(|last| last.elapsed() < quiet) {
            return false;
        }
        state.dirty = false;
        true
    }
}

impl Drop for FsWatcher {
    fn drop(&mut self) {
        let _ = self.commands.send(WatchCommand::Stop);
    }
}

/// Returns the tree marker for a relative path, if git reports a change.
pub fn change_code(status: &RepoStatus, rel: &str) -> Option<char> {
    status.changes.iter().find(|change| change.rel == rel).map(|change| change.code)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = crate::test_tmp().join(format!("sasori-files-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn safe_join_rejects_escape_attempts() {
        assert_eq!(clean_rel("crates/sasori\\src").as_deref(), Some("crates/sasori/src"));
        assert!(clean_rel("../secret").is_none());
        assert!(clean_rel("/etc/passwd").is_none());
        assert!(clean_rel("C:/Windows").is_none());
        assert!(safe_join(Path::new("C:/repo"), "../outside").is_none());
    }

    #[test]
    fn list_dir_marks_ignored_entries_and_sorts_folders_first() {
        let dir = temp_dir("tree");
        fs::write(dir.join(".gitignore"), "ignored.txt\nsecret/\n").unwrap();
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::create_dir_all(dir.join("secret")).unwrap();
        fs::write(dir.join("README.md"), "hi").unwrap();
        fs::write(dir.join("ignored.txt"), "no").unwrap();
        fs::write(dir.join("secret/key.txt"), "no").unwrap();
        fs::create_dir_all(dir.join(".git")).unwrap();
        let entries = list_dir(dir.to_str().unwrap(), "").unwrap();
        let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, vec!["secret", "src", ".gitignore", "ignored.txt", "README.md"]);
        let ignored: Vec<(bool, bool)> = entries.iter().map(|entry| (entry.is_dir, entry.ignored)).collect();
        assert_eq!(
            ignored,
            vec![(true, true), (true, false), (false, false), (false, true), (false, false)],
            "ignored folders and files stay visible but are flagged"
        );
        let nested = list_dir(dir.to_str().unwrap(), "src").unwrap();
        assert!(nested.is_empty());
        let secret = list_dir(dir.to_str().unwrap(), "secret").unwrap();
        assert_eq!(secret.len(), 1);
        assert!(secret[0].ignored, "children of an ignored folder are ignored too");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn create_rename_and_delete_keep_paths_inside_root() {
        let dir = temp_dir("mutations");
        let root = dir.as_path();
        assert!(validate_name("../x").is_err());
        assert!(validate_name("a/b").is_err());
        assert!(validate_name("  ").is_err());
        assert_eq!(validate_name(" notes.md ").unwrap(), "notes.md");

        let rel = create_file(root, "", "notes.md").unwrap();
        assert_eq!(rel, "notes.md");
        assert!(root.join("notes.md").is_file());
        assert!(create_file(root, "", "notes.md").unwrap_err().contains("already exists"));
        assert!(create_file(root, "../outside", "x.txt").is_err());

        let folder = create_folder(root, "", "docs").unwrap();
        assert_eq!(folder, "docs");
        let nested = create_file(root, "docs", "guide.md").unwrap();
        assert_eq!(nested, "docs/guide.md");
        assert!(root.join("docs/guide.md").is_file());

        let renamed = rename_entry(root, "docs/guide.md", "intro.md").unwrap();
        assert_eq!(renamed, "docs/intro.md");
        assert!(!root.join("docs/guide.md").exists());
        assert!(root.join("docs/intro.md").is_file());
        assert!(rename_entry(root, "docs", "notes.md").is_err(), "existing sibling target is rejected");
        assert!(rename_entry(root, "", "x").is_err(), "the project root cannot be renamed");

        delete_entry(root, "docs/intro.md").unwrap();
        assert!(!root.join("docs/intro.md").exists());
        delete_entry(root, "docs").unwrap();
        assert!(!root.join("docs").exists());
        assert!(delete_entry(root, "").is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn paste_copies_moves_and_picks_unique_names() {
        let dir = temp_dir("paste");
        let root = dir.as_path();
        fs::create_dir(root.join("src")).unwrap();
        fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
        fs::create_dir(root.join("dest")).unwrap();

        let copied = paste_entry(root, "src/main.rs", "dest", false).unwrap();
        assert_eq!(copied, "dest/main.rs");
        assert_eq!(fs::read_to_string(root.join("dest/main.rs")).unwrap(), "fn main() {}\n");

        let again = paste_entry(root, "src/main.rs", "dest", false).unwrap();
        assert_eq!(again, "dest/main copy.rs");
        let third = paste_entry(root, "src/main.rs", "dest", false).unwrap();
        assert_eq!(third, "dest/main copy 2.rs");

        let folder_copy = paste_entry(root, "src", "dest", false).unwrap();
        assert_eq!(folder_copy, "dest/src");
        assert!(root.join("dest/src/main.rs").is_file());
        assert!(paste_entry(root, "src", "src", false).is_err(), "a folder cannot be copied into itself");

        let moved = paste_entry(root, "dest/main.rs", "src", true).unwrap();
        assert_eq!(moved, "src/main copy.rs");
        assert!(!root.join("dest/main.rs").exists());
        assert_eq!(
            paste_entry(root, "src/main copy.rs", "src", true).unwrap(),
            "src/main copy.rs",
            "cutting a file into its own folder is a no-op"
        );
        assert!(paste_entry(root, "src", "src", true).is_err(), "a folder cannot be moved into itself");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn scratch_files_are_unique_and_outside_projects() {
        let dir = temp_dir("scratch");
        let first = create_scratch_file_in(&dir).unwrap();
        let second = create_scratch_file_in(&dir).unwrap();
        assert_eq!(first.file_name().unwrap(), "scratch-1.md");
        assert_eq!(second.file_name().unwrap(), "scratch-2.md");
        assert!(first.is_file() && second.is_file());
        let loaded = read_path(&first).unwrap();
        assert_eq!(loaded.text, "");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_respects_gitignore_filters_and_flags() {
        let dir = temp_dir("search");
        fs::write(dir.join(".gitignore"), "ignored.txt\n").unwrap();
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/a.rs"), "fn focus_pane() {}\nlet x = FOCUS_PANE;\n").unwrap();
        fs::write(dir.join("src/b.txt"), "focus_pane again\n").unwrap();
        fs::write(dir.join("ignored.txt"), "focus_pane\n").unwrap();
        let root = dir.to_str().unwrap();
        let all = search_files(root, &SearchOptions { query: "focus_pane".into(), ..Default::default() }).unwrap();
        assert_eq!(all.total, 3);
        assert_eq!(all.files.len(), 2);
        assert_eq!(all.files[0].rel, "src/a.rs");
        assert_eq!(all.files[0].matches[0].line, 1);
        assert_eq!(all.files[1].rel, "src/b.txt");

        let cases = search_files(root, &SearchOptions { query: "focus_pane".into(), case_sensitive: true, ..Default::default() }).unwrap();
        assert_eq!(cases.total, 2);

        let regex = search_files(root, &SearchOptions { query: "FOCUS_\\w+".into(), regex: true, case_sensitive: true, ..Default::default() }).unwrap();
        assert_eq!(regex.total, 1);
        assert!(search_files(root, &SearchOptions { query: "(".into(), regex: true, ..Default::default() }).is_err());

        let scoped = search_files(root, &SearchOptions { query: "focus_pane".into(), include: "src/b.txt".into(), ..Default::default() }).unwrap_err();
        assert!(scoped.contains("Include folder not found"));
        let scoped = search_files(root, &SearchOptions { query: "focus_pane".into(), include: "src".into(), ..Default::default() }).unwrap();
        assert_eq!(scoped.total, 3);
        let filtered = search_files(root, &SearchOptions { query: "focus_pane".into(), exclude: "*.txt".into(), ..Default::default() }).unwrap();
        assert_eq!(filtered.total, 2);
        let glob = search_files(root, &SearchOptions { query: "focus_pane".into(), include: "src/*.txt".into(), ..Default::default() }).unwrap();
        assert_eq!(glob.total, 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_is_atomic_and_rejects_external_changes() {
        let dir = temp_dir("save");
        let file = dir.join("notes.txt");
        fs::write(&file, "one\r\ntwo\r\n").unwrap();
        let loaded = read_file(&dir, "notes.txt").unwrap();
        assert!(loaded.crlf);
        assert_eq!(loaded.text, "one\ntwo\n");

        let saved = save_file(&file, &loaded.disk_bytes, "one\ntwo\nthree\n", true, false).unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"one\r\ntwo\r\nthree\r\n");
        assert_eq!(saved, b"one\r\ntwo\r\nthree\r\n");

        fs::write(&file, b"external edit").unwrap();
        let error = save_file(&file, &saved, "mine", true, false).unwrap_err();
        assert_eq!(error, SaveError::ExternalChange);
        assert_eq!(fs::read(&file).unwrap(), b"external edit");
        assert!(
            fs::read_dir(&dir).unwrap().flatten().all(|entry| !entry.file_name().to_string_lossy().contains(".sasori-")),
            "no temporary file is left behind"
        );

        fs::remove_file(&file).unwrap();
        let error = save_file(&file, &saved, "mine", true, false).unwrap_err();
        assert_eq!(error, SaveError::Deleted);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_file_normalizes_bom_and_rejects_binary_and_large_files() {
        let dir = temp_dir("read");
        fs::write(dir.join("bom.txt"), [0xEF, 0xBB, 0xBF, b'h', b'i']).unwrap();
        let loaded = read_file(&dir, "bom.txt").unwrap();
        assert!(loaded.bom);
        assert_eq!(loaded.text, "hi");
        assert_eq!(encode_text(&loaded.text, loaded.crlf, loaded.bom), b"\xEF\xBB\xBFhi");

        fs::write(dir.join("binary.dat"), b"abc\0def").unwrap();
        assert!(read_file(&dir, "binary.dat").unwrap_err().contains("Binary"));
        assert!(read_file(&dir, "../outside").is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn list_dir_marks_linked_folders_without_following_them() {
        let dir = temp_dir("links");
        let target = dir.join("target");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("inside.txt"), "x").unwrap();
        let link = dir.join("linked");
        #[cfg(unix)]
        let created = std::os::unix::fs::symlink(&target, &link).is_ok();
        #[cfg(windows)]
        let created = crate::spawn::command("cmd")
            .args(["/C", "mklink", "/J", link.to_str().unwrap(), target.to_str().unwrap()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        if !created {
            let _ = fs::remove_dir_all(&dir);
            return;
        }
        let entries = list_dir(dir.to_str().unwrap(), "").unwrap();
        let linked = entries.iter().find(|entry| entry.name == "linked").expect("linked folder is listed");
        assert!(linked.is_link);
        assert!(linked.is_dir, "a folder link is still shown as a folder");
        let target_entry = entries.iter().find(|entry| entry.name == "target").expect("real folder");
        assert!(target_entry.is_dir && !target_entry.is_link);
        assert_eq!(list_dir(dir.to_str().unwrap(), "linked").unwrap().len(), 1, "links are only followed explicitly");
        #[cfg(windows)]
        let _ = fs::remove_dir(&link);
        #[cfg(unix)]
        let _ = fs::remove_file(&link);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn git_status_parses_porcelain_entries() {
        let status = parse_git_status(b" M src/a.rs\0?? notes.txt\0A  added.md\0R  new.rs\0old.rs\0");
        assert_eq!(status.count, 4);
        assert_eq!(change_code(&status, "src/a.rs"), Some('M'));
        assert_eq!(change_code(&status, "notes.txt"), Some('?'));
        assert_eq!(change_code(&status, "added.md"), Some('A'));
        assert_eq!(change_code(&status, "new.rs"), Some('R'));
    }

    #[test]
    fn fs_watcher_reports_changes_and_coalesces_bursts() {
        let dir = temp_dir("watch");
        let mut watcher = FsWatcher::new().expect("watcher starts");
        watcher.watch_dir(&dir);
        // Let the watch thread register the directory before creating files.
        std::thread::sleep(Duration::from_millis(100));
        fs::write(dir.join("first.txt"), "one").unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut saw_event = false;
        while Instant::now() < deadline {
            if watcher.take_event_after(Duration::ZERO) {
                saw_event = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(saw_event, "creating a file marks the watcher dirty");

        fs::write(dir.join("second.txt"), "two").unwrap();
        std::thread::sleep(Duration::from_millis(50));
        assert!(!watcher.take_event_after(Duration::from_millis(400)), "a fresh burst waits for the quiet window");
        std::thread::sleep(Duration::from_millis(450));
        assert!(watcher.take_event_after(Duration::from_millis(400)), "the burst refreshes once it settles");
        drop(watcher);
        let _ = fs::remove_dir_all(&dir);
    }
}
