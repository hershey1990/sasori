//! Counts how often the window and terminals are drawn. With
//! SASORI_BENCH=<file>, one JSON line per second goes there.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

pub static WINDOW: AtomicU64 = AtomicU64::new(0);
pub static TERMINAL: AtomicU64 = AtomicU64::new(0);
pub static GRID: AtomicU64 = AtomicU64::new(0);
/// Terminal rows whose drawing was built again (the rest were kept).
pub static ROWS: AtomicU64 = AtomicU64::new(0);
/// Microseconds spent in the window's own render.
pub static WINDOW_US: AtomicU64 = AtomicU64::new(0);

/// Microseconds from the window's render to the end of its paint: the
/// main thread's work for a frame, before the GPU.
pub static FRAME_US: AtomicU64 = AtomicU64::new(0);
static FRAME_START: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

pub fn frame_start() {
    *FRAME_START.lock().unwrap() = Some(std::time::Instant::now());
}

/// Put last in the window: painted last, it ends the frame's clock.
pub fn frame_end() -> impl gpui::IntoElement {
    gpui::canvas(|_, _, _| {}, |_, _, _, _| {
        if let Some(t) = FRAME_START.lock().unwrap().take() {
            FRAME_US.fetch_add(t.elapsed().as_micros() as u64, Relaxed);
        }
    })
}

/// Adds the time until it's dropped to a counter.
pub struct Timed(&'static AtomicU64, std::time::Instant);

pub fn timed(c: &'static AtomicU64) -> Timed {
    Timed(c, std::time::Instant::now())
}

impl Drop for Timed {
    fn drop(&mut self) {
        self.0.fetch_add(self.1.elapsed().as_micros() as u64, Relaxed);
    }
}

pub fn count(c: &AtomicU64) {
    c.fetch_add(1, Relaxed);
}

pub fn start() {
    let Some(path) = std::env::var_os("SASORI_BENCH") else { return };
    std::thread::spawn(move || {
        use std::io::Write;
        let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) else { return };
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            let _ = writeln!(
                f,
                r#"{{"t":{t},"window":{},"terminal":{},"grid":{},"rows":{},"window_ms":{},"frame_ms":{}}}"#,
                WINDOW.swap(0, Relaxed),
                TERMINAL.swap(0, Relaxed),
                GRID.swap(0, Relaxed),
                ROWS.swap(0, Relaxed),
                WINDOW_US.swap(0, Relaxed) as f64 / 1000.0,
                FRAME_US.swap(0, Relaxed) as f64 / 1000.0
            );
        }
    });
}
