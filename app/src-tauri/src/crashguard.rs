//! The window's own processes (WebView2 draws the window in separate
//! processes: the page, the graphics) can end on their own — most often when
//! the graphics card's memory runs out. Then the window stays black and the
//! only way out was closing the app. Now the page is loaded again at once
//! (the vault stays open, so it comes straight back to the library), and
//! what happened goes into the 3D model log, so the timing report
//! (Ctrl+Shift+T) shows it afterwards, and into diagnostics.log (diaglog.rs).
//! If the window's main process itself ends, the page can't be loaded again:
//! the library is saved and the app starts again (the vault asks for its
//! password again).
//!
//! There is a brake on both: something that ends the page every time it is
//! opened must not reload for ever. After three failures in a minute the
//! vault is locked and the start screen says what happened; after three
//! restarts in three minutes the app says so and closes. A page that only
//! stopped answering gets time (it may be busy, with an edit open): the third
//! sign in a row loads it again.

use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// What to do about a failure.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    Wait,
    Reload,
    LockAndReload,
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Default)]
struct Brake {
    failures: Vec<Instant>,
    silent: Vec<Instant>,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl Brake {
    const fn new() -> Brake {
        Brake { failures: Vec::new(), silent: Vec::new() }
    }

    /// The page failed. `silent`: it only doesn't answer (told again every few seconds while that lasts).
    fn failed(&mut self, now: Instant, silent: bool) -> Act {
        let recent = |t: &Instant| now.duration_since(*t) < Duration::from_secs(60);
        if silent {
            self.silent.retain(recent);
            self.silent.push(now);
            if self.silent.len() < 3 {
                return Act::Wait;
            }
        }
        self.silent.clear();
        self.failures.retain(recent);
        self.failures.push(now);
        if self.failures.len() < 3 {
            return Act::Reload;
        }
        self.failures.clear();
        Act::LockAndReload
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
static BRAKE: Mutex<Brake> = Mutex::new(Brake::new());

/// Something to tell once the page is up again.
static MESSAGE: Mutex<Option<String>> = Mutex::new(None);

/// The message for the page that has just loaded, once (engine_started).
pub fn take_message() -> Option<String> {
    MESSAGE.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// Whether the app may start itself again: not for the fourth time in three minutes.
/// (Each start is a new process, so the times are kept in a small file.)
#[cfg_attr(not(windows), allow(dead_code))]
fn may_restart(config_dir: &Path, now: i64) -> bool {
    let file = config_dir.join("window-restarts");
    let mut times: Vec<i64> = std::fs::read_to_string(&file).unwrap_or_default().lines().filter_map(|l| l.parse().ok()).collect();
    times.retain(|t| (0..180).contains(&(now - t)));
    if times.len() >= 3 {
        let _ = std::fs::remove_file(&file);
        return false;
    }
    times.push(now);
    let _ = std::fs::write(&file, times.iter().map(|t| t.to_string()).collect::<Vec<_>>().join("\n"));
    true
}

#[cfg(windows)]
pub fn watch(app: &tauri::AppHandle, win: &tauri::WebviewWindow) {
    use tauri::Manager;
    let app = app.clone();
    let label = win.label().to_string();
    crate::diaglog::note(&format!("window '{}': watching its processes", win.label()));
    let _ = win.with_webview(move |wv| unsafe {
        use webview2_com::Microsoft::Web::WebView2::Win32::*;
        use webview2_com::ProcessFailedEventHandler;
        use windows::core::Interface;
        let Ok(core) = wv.controller().CoreWebView2() else {
            crate::diaglog::note("couldn't watch the window's processes: no WebView2 yet");
            return;
        };
        let handler = ProcessFailedEventHandler::create(Box::new(move |sender, args| {
            let (Some(sender), Some(args)) = (sender, args) else { return Ok(()) };
            let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
            args.ProcessFailedKind(&mut kind)?;
            let browser_gone = kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED;
            let silent = kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE;
            let (what, reload) = match kind {
                COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED => ("its graphics process ended", true),
                COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => ("its page process ended", true),
                COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE => ("its page stopped answering", true),
                COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => ("its main process ended", false),
                _ => ("a helper process ended", false),
            };
            let mut why = String::new();
            if let Ok(a2) = args.cast::<ICoreWebView2ProcessFailedEventArgs2>() {
                let mut reason = COREWEBVIEW2_PROCESS_FAILED_REASON::default();
                if a2.Reason(&mut reason).is_ok() {
                    why = match reason {
                        COREWEBVIEW2_PROCESS_FAILED_REASON_OUT_OF_MEMORY => "out of memory",
                        COREWEBVIEW2_PROCESS_FAILED_REASON_CRASHED => "crashed",
                        COREWEBVIEW2_PROCESS_FAILED_REASON_UNRESPONSIVE => "not answering",
                        COREWEBVIEW2_PROCESS_FAILED_REASON_TERMINATED => "ended by something else",
                        COREWEBVIEW2_PROCESS_FAILED_REASON_LAUNCH_FAILED => "couldn't start",
                        _ => "unexpected",
                    }
                    .to_string();
                }
                let mut code = 0i32;
                if a2.ExitCode(&mut code).is_ok() && code != 0 {
                    why = format!("{why} (exit code {code:#x})");
                }
            }
            crate::gpuroom::note_window(what, &why);
            let card = crate::gpuroom::card_memory().map(|(u, b)| format!(" · card memory {} of {} MB", u >> 20, b >> 20)).unwrap_or_default();
            crate::diaglog::note(&format!("THE WINDOW FAILED: {what} · {why} (kind {}){card}", kind.0));
            let dir = app.state::<crate::Shared>().config_dir.clone();
            if browser_gone {
                let app = app.clone();
                std::thread::spawn(move || {
                    crate::save_open(&app);
                    crate::windowstate::save_now(&app, &dir);
                    if may_restart(&dir, crate::util::now_secs()) {
                        crate::diaglog::note("library saved, starting the app again");
                        app.restart();
                    }
                    crate::diaglog::note("the window keeps ending: closed instead of starting again");
                    use tauri_plugin_dialog::DialogExt;
                    app.dialog()
                        .message("The window closed unexpectedly several times in a row, so Media Vault stopped trying. Everything is saved. Restarting the PC often helps; so does updating the graphics driver.")
                        .title("Media Vault")
                        .blocking_show();
                    app.exit(1);
                });
                return Ok(());
            }
            // The engine's dump of the process that ended can hold pieces of pictures: not kept.
            if !silent {
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(15));
                    crate::engine::delete_crash_dumps(&crate::engine::profiles(&dir));
                });
            }
            if reload {
                let act = BRAKE.lock().unwrap_or_else(|e| e.into_inner()).failed(Instant::now(), silent);
                if act != Act::Wait {
                    // Give the graphics card's memory back before the page comes again.
                    std::thread::spawn(crate::gpuroom::free_idle);
                }
                match act {
                    Act::Wait => {}
                    Act::Reload => sender.Reload()?,
                    Act::LockAndReload => {
                        crate::diaglog::note("the third failure in a minute: locking the vault, then the start screen");
                        let (app, label) = (app.clone(), label.clone());
                        std::thread::spawn(move || {
                            let inner = app.state::<crate::Shared>().inner().clone();
                            crate::lock_now(&app, &inner, crate::activity::LockReason::Manual);
                            *MESSAGE.lock().unwrap_or_else(|e| e.into_inner()) = Some(
                                "The window failed three times in a minute, so the vault was locked. Everything is saved. If one picture or video brings this on, leave it closed for now.".into(),
                            );
                            if let Some(w) = app.get_webview_window(&label) {
                                let _ = w.with_webview(|wv| {
                                    if let Ok(c) = wv.controller().CoreWebView2() {
                                        let _ = c.Reload();
                                    }
                                });
                            }
                        });
                    }
                }
            }
            Ok(())
        }));
        let mut token = 0i64;
        match core.add_ProcessFailed(&handler, &mut token) {
            Ok(()) => crate::diaglog::note("watching the window's processes"),
            Err(e) => crate::diaglog::note(&format!("couldn't watch the window's processes: {e}")),
        }
    });
}

#[cfg(not(windows))]
pub fn watch(_app: &tauri::AppHandle, _win: &tauri::WebviewWindow) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_failures_in_a_minute_end_the_reloading() {
        let s = Duration::from_secs;
        let t = Instant::now();
        let mut b = Brake::new();
        assert_eq!(b.failed(t, false), Act::Reload);
        assert_eq!(b.failed(t + s(10), false), Act::Reload);
        assert_eq!(b.failed(t + s(20), false), Act::LockAndReload);
        // Counted from the start again, and far apart is no problem.
        assert_eq!(b.failed(t + s(30), false), Act::Reload);
        assert_eq!(b.failed(t + s(100), false), Act::Reload);
        assert_eq!(b.failed(t + s(170), false), Act::Reload);
    }

    #[test]
    fn a_busy_page_gets_time_before_it_is_loaded_again() {
        let s = Duration::from_secs;
        let t = Instant::now();
        let mut b = Brake::new();
        assert_eq!(b.failed(t, true), Act::Wait);
        assert_eq!(b.failed(t + s(5), true), Act::Wait);
        assert_eq!(b.failed(t + s(10), true), Act::Reload);
        // It answered again, and much later stopped once more.
        assert_eq!(b.failed(t + s(300), true), Act::Wait);
        assert_eq!(b.failed(t + s(305), true), Act::Wait);
        // A page that really ended is loaded again at once.
        assert_eq!(b.failed(t + s(306), false), Act::Reload);
    }

    #[test]
    fn the_app_does_not_restart_for_ever() {
        let t = tempfile::tempdir().unwrap();
        assert!(may_restart(t.path(), 1000) && may_restart(t.path(), 1020) && may_restart(t.path(), 1040));
        assert!(!may_restart(t.path(), 1060), "the fourth in three minutes");
        // Opened by hand afterwards: counted from the start again.
        assert!(may_restart(t.path(), 1070));
        // Hours apart is fine, and so is a clock put back.
        assert!(may_restart(t.path(), 9000) && may_restart(t.path(), 20_000) && may_restart(t.path(), 500) && may_restart(t.path(), 600));
    }

    #[test]
    fn the_message_is_told_once() {
        *MESSAGE.lock().unwrap() = Some("x".into());
        assert_eq!(take_message().as_deref(), Some("x"));
        assert_eq!(take_message(), None);
    }
}
