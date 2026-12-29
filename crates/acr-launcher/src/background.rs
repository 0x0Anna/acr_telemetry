//! Run file work off the UI thread.

use slint::ComponentHandle;

use crate::AppWindow;

/// Run `work` on its own thread, then `done` with its result on the UI
/// thread. `done` is skipped if the window is gone by then.
pub(crate) fn run<T: Send + 'static>(
    window: &AppWindow,
    work: impl FnOnce() -> T + Send + 'static,
    done: impl FnOnce(&AppWindow, T) + Send + 'static,
) {
    let window_weak = window.as_weak();
    std::thread::spawn(move || {
        let result = work();
        let _ = window_weak.upgrade_in_event_loop(move |window| done(&window, result));
    });
}
