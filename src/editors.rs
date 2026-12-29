//! Detects locally installed code editors and opens a project folder in the
//! chosen one. Detection only inspects PATH and known install locations; it
//! never runs an editor or starts a process on the UI thread.

use std::path::{Path, PathBuf};
use std::process::Stdio;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorInfo {
    pub id: String,
    pub label: String,
    pub command: PathBuf,
}

struct EditorSpec {
    id: &'static str,
    label: &'static str,
    path_names: &'static [&'static str],
}

const SPECS: &[EditorSpec] = &[
    EditorSpec { id: "vscode", label: "VS Code", path_names: &["code.exe", "code.cmd", "code.bat", "code"] },
    EditorSpec { id: "zed", label: "Zed", path_names: &["zed.exe", "zed"] },
    EditorSpec { id: "cursor", label: "Cursor", path_names: &["cursor.exe", "cursor.cmd", "cursor.bat", "cursor"] },
    EditorSpec { id: "windsurf", label: "Windsurf", path_names: &["windsurf.exe", "windsurf.cmd", "windsurf.bat", "windsurf"] },
];

/// Reads the env/PATH once and returns the installed editors in a stable,
/// recommended order. Runs off the UI thread.
pub fn detect() -> Vec<EditorInfo> {
    let path_var = std::env::var_os("PATH");
    detect_from(path_var.as_deref(), &known_locations)
}

fn detect_from(path_var: Option<&std::ffi::OsStr>, known_locations: &dyn Fn(&str) -> Vec<PathBuf>) -> Vec<EditorInfo> {
    let mut found = Vec::new();
    for spec in SPECS {
        let from_known = known_locations(spec.id).into_iter().find(|path| path.is_file());
        let command = from_known.or_else(|| find_in_path(spec.path_names, path_var));
        if let Some(command) = command {
            found.push(EditorInfo { id: spec.id.to_owned(), label: spec.label.to_owned(), command });
        }
    }
    found
}

fn find_in_path(names: &[&str], path_var: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let path_var = path_var?;
    let dirs: Vec<PathBuf> = std::env::split_paths(path_var)
        .filter(|dir| !dir.as_os_str().is_empty())
        .collect();
    for name in names {
        for dir in &dirs {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn known_locations(id: &str) -> Vec<PathBuf> {
    let key = match id {
        "vscode" => "vscode",
        "zed" => "zed",
        "cursor" => "cursor",
        "windsurf" => "windsurf",
        _ => return Vec::new(),
    };
    let mut paths = Vec::new();
    if cfg!(windows) {
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        let program_files = std::env::var_os("ProgramFiles").map(PathBuf::from);
        let program_files_x86 = std::env::var_os("ProgramFiles(x86)").map(PathBuf::from);
        match key {
            "vscode" => {
                if let Some(local) = &local {
                    paths.push(local.join("Programs").join("Microsoft VS Code").join("Code.exe"));
                }
                for base in [&program_files, &program_files_x86].into_iter().flatten() {
                    paths.push(base.join("Microsoft VS Code").join("Code.exe"));
                }
            }
            "zed" => {
                if let Some(local) = &local {
                    paths.push(local.join("Programs").join("Zed").join("bin").join("Zed.exe"));
                    paths.push(local.join("Programs").join("Zed").join("Zed.exe"));
                    paths.push(local.join("Zed").join("Zed.exe"));
                }
                if let Some(base) = &program_files {
                    paths.push(base.join("Zed").join("Zed.exe"));
                }
            }
            "cursor" => {
                if let Some(local) = &local {
                    paths.push(local.join("Programs").join("cursor").join("Cursor.exe"));
                    paths.push(local.join("Programs").join("Cursor").join("Cursor.exe"));
                }
                if let Some(base) = &program_files {
                    paths.push(base.join("Cursor").join("Cursor.exe"));
                }
            }
            "windsurf" => {
                if let Some(local) = &local {
                    paths.push(local.join("Programs").join("Windsurf").join("Windsurf.exe"));
                }
                if let Some(base) = &program_files {
                    paths.push(base.join("Windsurf").join("Windsurf.exe"));
                }
            }
            _ => {}
        }
    } else if cfg!(target_os = "macos") {
        let base = PathBuf::from("/Applications");
        match key {
            "vscode" => paths.push(base.join("Visual Studio Code.app/Contents/Resources/app/bin/code")),
            "zed" => paths.push(base.join("Zed.app/Contents/MacOS/cli")),
            "cursor" => paths.push(base.join("Cursor.app/Contents/Resources/app/bin/cursor")),
            "windsurf" => paths.push(base.join("Windsurf.app/Contents/Resources/app/bin/windsurf")),
            _ => {}
        }
    }
    paths
}

/// Opens `folder` in the chosen editor. Must run off the UI thread.
pub fn open(editor: &EditorInfo, folder: &Path) -> Result<(), String> {
    if !folder.is_dir() {
        return Err("The project folder doesn't exist.".to_owned());
    }
    let mut command = if cfg!(windows) && is_script(&editor.command) {
        let mut command = crate::spawn::command("cmd");
        command.arg("/D").arg("/S").arg("/C");
        let script = editor.command.as_os_str().to_string_lossy();
        let folder = folder.as_os_str().to_string_lossy();
        // cmd /S /C strips the outer pair of quotes; keep the script and folder quoted.
        command.raw_arg(format!("\"\"{script}\" \"{folder}\"\""));
        command
    } else {
        let mut command = crate::spawn::command(&editor.command);
        command.arg(folder);
        command
    };
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| error.to_string())?;
    // Editors are long-lived; reap the child without blocking the caller.
    std::thread::Builder::new()
        .name("sasori-editor-wait".to_owned())
        .spawn(move || {
            let _ = child.wait();
        })
        .ok();
    Ok(())
}

#[cfg(windows)]
fn is_script(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat"))
}

#[cfg(not(windows))]
fn is_script(_path: &Path) -> bool {
    false
}

#[cfg(windows)]
use std::os::windows::process::CommandExt as _;

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = crate::test_tmp().join(format!("sasori-editors-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn find_in_path_returns_the_first_existing_name_in_order() {
        let dir = temp_dir("path");
        let nested = dir.join("bin");
        std::fs::create_dir_all(&nested).unwrap();
        let zed = nested.join(if cfg!(windows) { "zed.exe" } else { "zed" });
        std::fs::write(&zed, "fake").unwrap();
        let path = std::env::join_paths([&nested]).unwrap();
        assert_eq!(find_in_path(&["missing", if cfg!(windows) { "zed.exe" } else { "zed" }], Some(&path)), Some(zed));
        assert_eq!(find_in_path(&["missing"], Some(&path)), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detect_from_prefers_known_installations_and_keeps_recommended_order() {
        let dir = temp_dir("detect");
        let code = dir.join("Code.exe");
        let zed = dir.join("Zed.exe");
        std::fs::write(&code, "fake").unwrap();
        std::fs::write(&zed, "fake").unwrap();
        let known = |id: &str| match id {
            "vscode" => vec![dir.join("missing.exe"), code.clone()],
            "zed" => vec![zed.clone()],
            _ => Vec::new(),
        };
        let path = std::env::join_paths(std::iter::empty::<PathBuf>()).unwrap();
        let found = detect_from(Some(&path), &known);
        let ids: Vec<&str> = found.iter().map(|editor| editor.id.as_str()).collect();
        assert_eq!(ids, vec!["vscode", "zed"], "recommended order with VS Code before Zed");
        assert_eq!(found[0].command, code);
        assert_eq!(found[1].command, zed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn open_runs_the_editor_command_with_the_project_folder() {
        let dir = temp_dir("open");
        let folder = dir.join("project");
        std::fs::create_dir_all(&folder).unwrap();
        let script = dir.join("fake editor.cmd");
        let output = dir.join("opened.txt");
        std::fs::write(&script, format!("@echo off\r\necho %~1>\"{}\"\r\n", output.display())).unwrap();
        let editor = EditorInfo { id: "fake".to_owned(), label: "Fake".to_owned(), command: script };
        open(&editor, &folder).unwrap();
        let mut opened = None;
        for _ in 0..100 {
            if let Ok(text) = std::fs::read_to_string(&output) {
                opened = Some(text);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let opened = opened.expect("the fake editor wrote the folder argument");
        assert!(opened.trim().eq_ignore_ascii_case(folder.to_string_lossy().as_ref()), "{opened}");
        assert!(open(&editor, &dir.join("missing")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
