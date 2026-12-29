//! Catches blocking core calls on the UI thread in debug builds, so "the UI
//! never waits" is checked on every run and test.

use std::cell::Cell;

thread_local! {
    static UI: Cell<bool> = const { Cell::new(false) };
}

/// Call once on the thread that draws.
pub fn mark_ui_thread() {
    UI.with(|ui| ui.set(true));
}

/// Panics in debug builds when `what` would block the UI thread.
pub fn assert_off_ui_thread(what: &str) {
    if cfg!(debug_assertions) && UI.with(Cell::get) {
        panic!("{what} would block the UI thread");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_marked_thread_is_refused() {
        std::thread::spawn(|| {
            mark_ui_thread();
            assert!(std::panic::catch_unwind(|| assert_off_ui_thread("probe")).is_err());
            std::thread::spawn(|| assert_off_ui_thread("probe")).join().unwrap();
        })
        .join()
        .unwrap();
    }
}
