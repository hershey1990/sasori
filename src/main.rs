// Windows: a window app, but tests inherit Cargo's console for their child processes.
#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod action;
mod agent_integrations;
mod agents;
mod app_home;
mod bench;
mod core_bin;
mod editors;
mod files;
mod folder_picker;
mod git;
mod github;
mod insights;
mod keys;
// Inherited from herdr-app. The parts only its mods used stay, so upstream
// fixes still apply (docs/upstream.md).
#[allow(dead_code)]
mod links;
mod notes;
mod notifications;
mod services;
mod settings;
mod spawn;
mod sprites;
mod syntax;
#[allow(dead_code)]
mod terminal;
mod theme;
mod views;
#[allow(dead_code)]
mod vt;
mod win32_keys;
// Inherited WSL support; Corte 1 never turns it on (docs/decisiones.md).
#[allow(dead_code)]
mod wsl;
mod worktrees;

/// The inherited terminal code calls the protocol adapter `hc`.
mod hc {
    pub use sasori_protocol::*;
}

use gpui::*;

const APP_ID: &str = "dev.sasori.desktop";

/// The folder tests put their scratch data in: `SASORI_TEST_TMPDIR`, else the system's.
#[cfg(test)]
fn test_tmp() -> std::path::PathBuf {
    std::env::var_os("SASORI_TEST_TMPDIR").map_or_else(std::env::temp_dir, Into::into)
}

/// A Windows window app has no console: `--version` answers in the terminal
/// it was started from, unless the output is already piped.
#[cfg(windows)]
fn attach_console() {
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE};
    let out = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
    if out.is_null() || out == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }
}

/// Logs to `<home>/logs/sasori.log`. Only errors and states: never terminal
/// contents, input, tokens or prompts.
fn start_logging() {
    let dir = app_home::dir().join("logs");
    let file = std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::OpenOptions::new().create(true).append(true).open(dir.join("sasori.log")));
    let filter = tracing_subscriber::EnvFilter::try_from_env("SASORI_LOG")
        .unwrap_or_else(|_| "warn,sasori=info,sasori_protocol=info".into());
    match file {
        Ok(file) => tracing_subscriber::fmt().with_env_filter(filter).with_ansi(false).with_writer(std::sync::Mutex::new(file)).init(),
        Err(_) => tracing_subscriber::fmt().with_env_filter(filter).init(),
    }
}

fn main() {
    #[cfg(windows)]
    if std::env::args().len() > 1 {
        attach_console();
    }
    if let Some(arg) = std::env::args().nth(1) {
        match arg.as_str() {
            "-V" | "--version" => println!("sasori {}", env!("CARGO_PKG_VERSION")),
            "-h" | "--help" => println!("sasori: a desktop front-end for herdr-core.\n\nUsage: sasori [--version]"),
            other => {
                eprintln!("sasori: unknown argument {other:?}");
                std::process::exit(2);
            }
        }
        return;
    }
    if cfg!(debug_assertions) {
        let missing = app_home::isolation_problems(|k| std::env::var(k).ok());
        if !missing.is_empty() {
            eprintln!("sasori (debug build): set {} to run on an isolated core (`just dev`).", missing.join(", "));
            std::process::exit(2);
        }
    }
    start_logging();
    sasori_protocol::mark_ui_thread();
    bench::start();

    gpui_platform::application().run(|cx| {
        cx.set_app_identity(APP_ID, "Sasori");
        let fonts = settings::BUNDLED_FONTS.iter().map(|f| std::borrow::Cow::Borrowed(*f)).collect();
        if let Err(e) = cx.text_system().add_fonts(fonts) {
            tracing::warn!("bundled fonts not loaded: {e:#}");
        }
        settings::note_fonts(cx.text_system().all_font_names());
        settings::load_home();
        gpui_base::init(cx);
        keys::install(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.on_system_notification_response(|response, cx| {
            cx.activate(true);
            if let Some(handle) = cx.windows().into_iter().find_map(|window| window.downcast::<views::Shell>()) {
                let _ = handle.update(cx, |shell, window, cx| {
                    window.activate_window();
                    shell.handle_system_notification_response(&response.tag, window, cx);
                });
            }
        });
        open_window(cx);
    });
}

fn open_window(cx: &mut App) {
    let (session, events) = match services::connect() {
        Ok((session, events)) => (Some(session), events),
        Err(e) => {
            tracing::error!("cannot start the core session: {e}");
            (None, async_channel::bounded(1).1)
        }
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1440.0), px(900.0)), cx))),
        window_min_size: Some(size(px(720.0), px(480.0))),
        titlebar: Some(TitlebarOptions {
            title: Some("Sasori".into()),
            // The workspace draws the 34 px title row: sidebar selector on the
            // left, tabs, drag filler and Windows controls on the right.
            appears_transparent: true,
            ..Default::default()
        }),
        app_id: Some(APP_ID.into()),
        ..Default::default()
    };
    cx.open_window(options, |window, cx| cx.new(|cx| views::Shell::new(session, events, window, cx)))
        .expect("cannot open the Sasori window");
    cx.activate(true);
}
