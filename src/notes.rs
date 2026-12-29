//! Sasori-owned project notes persisted under the app home. Reads and writes
//! happen off the UI thread; the shell only keeps an in-memory snapshot.

use crate::app_home;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub updated_ms: u64,
}

impl Note {
    pub fn new(project_id: Option<String>, title: impl Into<String>, body: impl Into<String>) -> Self {
        let now = now_ms();
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        Self {
            id: format!("note-{now}-{seq}"),
            project_id,
            title: title.into(),
            body: body.into(),
            updated_ms: now,
        }
    }

    pub fn display_title(&self) -> String {
        let title = self.title.trim();
        if title.is_empty() {
            let first = self.body.lines().find(|line| !line.trim().is_empty()).map(str::trim).unwrap_or("Untitled note");
            let mut out: String = first.chars().take(48).collect();
            if first.chars().count() > 48 {
                out.push_str("\u{2026}");
            }
            out
        } else {
            title.to_owned()
        }
    }
}

static COUNTER: AtomicU64 = AtomicU64::new(1);
static TMP_COUNTER: AtomicU64 = AtomicU64::new(1);

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub fn home_path() -> PathBuf {
    app_home::dir().join("notes.json")
}

pub fn load(path: &Path) -> Vec<Note> {
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    let Ok(mut notes) = serde_json::from_str::<Vec<Note>>(&text) else { return Vec::new() };
    notes.sort_by(|a, b| b.updated_ms.cmp(&a.updated_ms));
    notes
}

pub fn save(path: &Path, notes: &[Note]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("Couldn't create the notes folder: {error}"))?;
    }
    let json = serde_json::to_string_pretty(notes).map_err(|error| format!("Couldn't encode notes: {error}"))?;
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("notes.json");
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let temp = parent.join(format!(".{name}.sasori-{}-{}.tmp", std::process::id(), TMP_COUNTER.fetch_add(1, Ordering::Relaxed)));
    std::fs::write(&temp, json).map_err(|error| format!("Couldn't write notes: {error}"))?;
    std::fs::rename(&temp, path).map_err(|error| {
        let _ = std::fs::remove_file(&temp);
        format!("Couldn't replace notes: {error}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_round_trip_atomically_and_sort_newest_first() {
        let dir = crate::test_tmp().join(format!("sasori-notes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("notes.json");
        let mut a = Note::new(Some("p1".into()), "First", "body");
        a.updated_ms = 10;
        let mut b = Note::new(Some("p1".into()), "", "Body title");
        b.updated_ms = 20;
        assert_eq!(b.display_title(), "Body title");
        save(&path, &[a.clone(), b.clone()]).unwrap();
        let loaded = load(&path);
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].id, b.id);
        assert_eq!(loaded[1].id, a.id);
        let mut edited = loaded.clone();
        edited[0].body = "changed".into();
        save(&path, &edited).unwrap();
        assert_eq!(load(&path)[0].body, "changed");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no temporary files are left behind");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_or_corrupt_notes_load_empty() {
        let dir = crate::test_tmp().join(format!("sasori-notes-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("notes.json");
        assert!(load(&path).is_empty());
        std::fs::write(&path, "not json").unwrap();
        assert!(load(&path).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
