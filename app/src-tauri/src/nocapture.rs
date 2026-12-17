//! Hide the app's windows from screenshots, screen recording and screen
//! sharing. On Windows this is `SetWindowDisplayAffinity`: capture tools
//! (Snipping Tool, OBS, Discord, Zoom, Teams…) get a black window instead.
//! Elsewhere it does nothing.
//!
//! [`apply`] works on any window, so windows created later get it too: the
//! page-load hook in lib.rs calls it for every webview's window.

use std::sync::atomic::{AtomicBool, Ordering};

use tauri::{AppHandle, Manager, Runtime, Window};

use crate::Shared;

/// The recovery words are on the screen: hidden whatever the setting says.
static HELD: AtomicBool = AtomicBool::new(false);

/// What a window gets: the setting, or hidden anyway while secrets show.
fn hide(setting: bool) -> bool {
    setting || HELD.load(Ordering::SeqCst)
}

/// The window shows (or no longer shows) something that must never be in a
/// screenshot: the 24 recovery words.
#[tauri::command]
pub fn capture_hold(app: AppHandle, on: bool) {
    HELD.store(on, Ordering::SeqCst);
    apply_all(&app, enabled(&app));
}

/// The page was loaded again: nothing secret shows any more.
pub fn release() {
    HELD.store(false, Ordering::SeqCst);
}

/// Whether the setting is on right now.
pub fn enabled<R: Runtime>(app: &AppHandle<R>) -> bool {
    app.try_state::<Shared>()
        .map(|s| s.config.lock().unwrap().block_capture)
        .unwrap_or(true)
}

/// Apply (or lift) the protection on one window.
pub fn apply<R: Runtime>(window: &Window<R>, on: bool) {
    let on = hide(on);
    #[cfg(windows)]
    {
        if let Ok(hwnd) = window.hwnd() {
            win::set(hwnd.0, on);
        }
    }
    #[cfg(not(windows))]
    let _ = (window, on);
}

/// Apply (or lift) the protection on every open window.
pub fn apply_all<R: Runtime>(app: &AppHandle<R>, on: bool) {
    for w in app.webview_windows().values() {
        apply(&w.as_ref().window(), on);
    }
}

#[cfg(windows)]
mod win {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_MONITOR, WDA_NONE,
    };

    pub fn set(hwnd: *mut core::ffi::c_void, on: bool) {
        // SAFETY: plain Win32 call on a window handle owned by this process;
        // a stale handle only makes the call fail.
        unsafe {
            if !on {
                SetWindowDisplayAffinity(hwnd, WDA_NONE);
                return;
            }
            // Windows 10 2004 and later: the window is left out of captures.
            if SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) == 0 {
                // Older Windows: the window is captured as a black rectangle.
                SetWindowDisplayAffinity(hwnd, WDA_MONITOR);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_on_the_screen_win_over_the_setting() {
        assert!(!hide(false) && hide(true));
        HELD.store(true, Ordering::SeqCst);
        assert!(hide(false), "hidden although the setting is off (saving the settings meanwhile doesn't lift it)");
        release();
        assert!(!hide(false));
    }
}
