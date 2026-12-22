//! One running copy per settings folder. Starting the app again brings the
//! window that is open to the front. When that one is just closing (it may
//! still be saving, without a window), the new one waits for it and then opens
//! as usual; so does the app when an update or a crash started it again.
//!
//! Whoever holds the lock on `running.lock` next to the settings is the one.
//! Windows lets go of it however a program ends. On Windows two named events
//! go with it: "show yourself" and "done".

use std::fs::{self, File};
use std::path::Path;
use std::time::{Duration, Instant};

/// A copy that is closing saves for up to 45 s, and stays up to 30 s more.
#[cfg_attr(not(windows), allow(dead_code))]
const CLOSES_WITHIN: Duration = Duration::from_secs(80);

/// What a start of the app does.
pub enum Start {
    /// Go on. The lock is kept for as long as the app runs (None: there is none here).
    Open(#[allow(dead_code)] Option<File>),
    /// The copy that runs shows itself: nothing more to do.
    #[cfg_attr(not(windows), allow(dead_code))]
    Shown,
    /// Another one runs and doesn't answer.
    #[cfg_attr(not(windows), allow(dead_code))]
    Silent,
}

/// None: another copy has it.
#[cfg_attr(not(windows), allow(dead_code))]
fn take(dir: &Path) -> std::io::Result<Option<File>> {
    let f = fs::OpenOptions::new().create(true).write(true).truncate(false).open(dir.join("running.lock"))?;
    match f.try_lock() {
        Ok(()) => Ok(Some(f)),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(e)) => Err(e),
    }
}

/// Try to be the one; else `knock` every now and then, until the other copy
/// has `seen` it or is gone, for `most` at the longest.
#[cfg_attr(not(windows), allow(dead_code))]
fn settle(mut take: impl FnMut() -> std::io::Result<Option<File>>, mut knock: impl FnMut(), mut seen: impl FnMut() -> bool, most: Duration) -> Start {
    const LOOK: Duration = Duration::from_millis(50);
    const KNOCK: Duration = Duration::from_millis(500);
    let t0 = Instant::now();
    let mut knocked: Option<Instant> = None;
    loop {
        match take() {
            Ok(Some(f)) => return Start::Open(Some(f)),
            Ok(None) => {}
            // No lock can be had in this folder at all: as it always was.
            Err(_) => return Start::Open(None),
        }
        if knocked.is_some() && seen() {
            return Start::Shown;
        }
        if t0.elapsed() > most {
            return Start::Silent;
        }
        if knocked.is_none_or(|t| t.elapsed() >= KNOCK) {
            knock();
            knocked = Some(Instant::now());
        }
        std::thread::sleep(LOOK);
    }
}

/// At the start, before the settings are read. `quiet`: only wait, never
/// bring the other one up (the self-test, which has to report by itself).
#[cfg(windows)]
pub fn start(dir: &Path, quiet: bool) -> Start {
    use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;
    let (show, done) = (win::Event::new(dir, "show"), win::Event::new(dir, "done"));
    done.is_set(); // (left from an earlier start that didn't wait for it)
    settle(
        || take(dir),
        || {
            if !quiet {
                // This process was just started by the user, so it may pass the front on.
                // SAFETY: a plain call; !0 = any process.
                unsafe { AllowSetForegroundWindow(u32::MAX) };
                show.set();
            }
        },
        || done.is_set(),
        CLOSES_WITHIN,
    )
}

/// (Linux builds are only made for testing.)
#[cfg(not(windows))]
pub fn start(_: &Path, _: bool) -> Start {
    Start::Open(None)
}

/// From now on this copy comes to the front when the app is started again.
#[cfg(windows)]
pub fn listen(app: &tauri::AppHandle, dir: &Path) {
    use tauri::Manager;
    let (show, done) = (win::Event::new(dir, "show"), win::Event::new(dir, "done"));
    let app = app.clone();
    let _ = std::thread::Builder::new().name("one-copy".into()).spawn(move || {
        while show.wait() {
            // Closing: no answer, so the new one waits until this one is gone.
            if crate::closing::going() {
                continue;
            }
            let Some(w) = app.get_webview_window("main") else { continue };
            done.set();
            let _ = w.unminimize();
            let _ = w.show();
            let _ = w.set_focus();
            crate::diaglog::note("started a second time: this window came to the front");
        }
    });
}

#[cfg(not(windows))]
pub fn listen(_: &tauri::AppHandle, _: &Path) {}

#[cfg(windows)]
mod win {
    use std::path::Path;

    use sha2::{Digest, Sha256};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForSingleObject};

    /// A named event of this user's session, one pair for each settings folder. Taken = off again.
    pub struct Event(HANDLE);

    // SAFETY: the handle of an event may be used from any thread.
    unsafe impl Send for Event {}

    impl Event {
        pub fn new(dir: &Path, what: &str) -> Event {
            let full = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
            let id = hex::encode(&Sha256::digest(full.to_string_lossy().to_lowercase().as_bytes())[..12]);
            let name: Vec<u16> = format!("Local\\MediaVault-{id}-{what}").encode_utf16().chain([0]).collect();
            // SAFETY: `name` ends with a zero and lives through the call; no security attributes.
            Event(unsafe { CreateEventW(std::ptr::null(), 0, 0, name.as_ptr()) })
        }

        pub fn set(&self) {
            if !self.0.is_null() {
                // SAFETY: a valid handle, closed only when this is dropped.
                unsafe { SetEvent(self.0) };
            }
        }

        pub fn is_set(&self) -> bool {
            // SAFETY: as above.
            !self.0.is_null() && unsafe { WaitForSingleObject(self.0, 0) } == WAIT_OBJECT_0
        }

        /// Until it is set. False: it can't be waited for.
        pub fn wait(&self) -> bool {
            // SAFETY: as above.
            !self.0.is_null() && unsafe { WaitForSingleObject(self.0, INFINITE) } == WAIT_OBJECT_0
        }
    }

    impl Drop for Event {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: made by this, closed once.
                unsafe { CloseHandle(self.0) };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn a_second_start_shows_the_first_one() {
        let t = tempfile::tempdir().unwrap();
        let first = take(t.path()).unwrap().expect("nobody else is here");
        assert!(take(t.path()).unwrap().is_none());
        let knocks = Cell::new(0);
        let r = settle(|| take(t.path()), || knocks.set(knocks.get() + 1), || knocks.get() > 0, Duration::from_secs(20));
        assert!(matches!(r, Start::Shown));
        assert_eq!(knocks.get(), 1);
        drop(first);
        assert!(take(t.path()).unwrap().is_some());
    }

    /// With the real events: the one that runs answers, one that closes doesn't.
    #[cfg(windows)]
    #[test]
    fn the_two_hear_each_other() {
        let t = tempfile::tempdir().unwrap();
        let first = take(t.path()).unwrap().unwrap();
        let (show, done) = (win::Event::new(t.path(), "show"), win::Event::new(t.path(), "done"));
        let (heard, asked) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for answer in [true, false] {
                show.wait();
                if answer {
                    done.set();
                }
                let _ = heard.send(());
            }
            drop(first); // it has saved and is gone
        });
        assert!(matches!(start(t.path(), false), Start::Shown));
        asked.recv().unwrap();
        assert!(matches!(start(t.path(), false), Start::Open(Some(_))));
        // Another settings folder is another app.
        assert!(matches!(start(tempfile::tempdir().unwrap().path(), false), Start::Open(Some(_))));
    }

    /// The first one is closing and still saving: no answer, and then it is gone.
    #[test]
    fn a_start_during_closing_waits_and_then_opens() {
        let t = tempfile::tempdir().unwrap();
        let first = Cell::new(take(t.path()).unwrap());
        let knocks = Cell::new(0);
        let knock = || {
            knocks.set(knocks.get() + 1);
            if knocks.get() == 3 {
                drop(first.take());
            }
        };
        let r = settle(|| take(t.path()), knock, || false, Duration::from_secs(20));
        assert!(matches!(r, Start::Open(Some(_))));
        // One that neither answers nor goes away isn't waited for for ever; a folder that can't be locked doesn't stop anything.
        let _first = r;
        assert!(matches!(settle(|| take(t.path()), || {}, || false, Duration::from_millis(200)), Start::Silent));
        assert!(matches!(settle(|| take(&t.path().join("not there")), || {}, || false, Duration::ZERO), Start::Open(None)));
    }
}
