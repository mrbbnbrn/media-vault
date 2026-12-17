//! Locking the vault, closing the window and ending the app.
//!
//! The panic key hides first: the window goes down and is told the vault is
//! locked at once. Saving the last changes, writing the face graphs and
//! letting the vault's files go happen on a thread of their own, which the
//! next unlock and the end of the app wait for (never for ever).
//!
//! A last save that fails is tried again a few times. If it still fails, it
//! is written down (`unsaved.json` next to the settings: which vault, since
//! when, why), and the start screen says so. Closing the window asks first in
//! that case; Windows shutting down, and the panic key, never wait for an
//! answer.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State, Window};

use crate::activity::LockReason;
use crate::session::{Session, folder_name};
use crate::{Inner, Shared, blocking, diaglog, util};

/// How long an unlock waits for the vault locked just before.
const UNLOCK_WAITS: Duration = Duration::from_secs(60);
/// How long the app stays (without a window) to finish saving when it ends.
const EXIT_WAITS: Duration = Duration::from_secs(30);
/// A save while closing that takes longer than this: the window comes back and asks.
const CLOSE_SAVE: Duration = Duration::from_secs(45);

static APP: OnceLock<AppHandle> = OnceLock::new();

/// The app has started.
pub fn set_app(app: AppHandle) {
    let _ = APP.set(app);
}

/// A vault was opened: the window may be pictured in the taskbar again.
pub fn opened() {
    if let Some(app) = APP.get() {
        cover(app, false);
    }
}

/// Tell the window something from a place that has no handle to the app.
pub fn tell<T: Serialize + Clone>(event: &str, what: T) {
    if let Some(app) = APP.get() {
        let _ = app.emit(event, what);
    }
}

// ---- vaults being let go in the background --------------------------------------------------

/// Counts the vaults that are still being saved and let go.
struct Pending {
    n: Mutex<usize>,
    changed: Condvar,
}

static PENDING: Pending = Pending { n: Mutex::new(0), changed: Condvar::new() };

impl Pending {
    fn begin(&'static self) -> PendingTurn {
        *self.n.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        PendingTurn(self)
    }

    /// Wait until none is left, at most `most`. False: something still isn't done.
    fn wait(&self, most: Duration) -> bool {
        let g = self.n.lock().unwrap_or_else(|e| e.into_inner());
        let (g, _) = self.changed.wait_timeout_while(g, most, |n| *n > 0).unwrap_or_else(|e| e.into_inner());
        *g == 0
    }
}

struct PendingTurn(&'static Pending);

impl Drop for PendingTurn {
    fn drop(&mut self) {
        let mut n = self.0.n.lock().unwrap_or_else(|e| e.into_inner());
        *n = n.saturating_sub(1);
        self.0.changed.notify_all();
    }
}

/// Before a vault is opened: the one locked a moment ago is saved and let go first.
pub fn wait_for_locked() {
    let t0 = Instant::now();
    let done = PENDING.wait(UNLOCK_WAITS);
    if t0.elapsed() > Duration::from_millis(300) || !done {
        diaglog::note(&format!("unlock: waited {} ms for the vault locked before{}", t0.elapsed().as_millis(), if done { "" } else { " (it still isn't done)" }));
    }
}

/// Run `f` on a thread of its own and wait for it at most `most`. The
/// receiver tells when it is really done.
fn bounded(most: Duration, what: &str, f: impl FnOnce() + Send + 'static) -> mpsc::Receiver<()> {
    let (tx, rx) = mpsc::channel();
    let (tx2, rx2) = mpsc::channel();
    std::thread::spawn(move || {
        f();
        let _ = tx.send(());
        let _ = tx2.send(());
    });
    if rx.recv_timeout(most).is_err() {
        diaglog::note(&format!("lock: {what} takes longer than {} s: not waited for", most.as_secs()));
    }
    rx2
}

/// The last saves before a vault is let go. Two when needed: files replaced
/// since the last save are removed after the first, which the second
/// records. A save that fails is tried again after each of `waits`.
fn save_last(s: &Session, waits: &[Duration]) -> Result<(), String> {
    let mut tries = waits.iter();
    let mut good = 0;
    while s.is_dirty() && good < 2 {
        if s.is_saving() {
            // One is being written: when it is done, it is asked again.
            drop(s.hold_saves());
            continue;
        }
        match s.save() {
            Ok(()) => good += 1,
            Err(e) => match tries.next() {
                Some(w) => std::thread::sleep(*w),
                None => return Err(e),
            },
        }
    }
    Ok(())
}

/// Save a closed session for the last time and let its vault go. What
/// couldn't be saved is written down for the start screen.
fn let_go(app: Option<&AppHandle>, config_dir: &Path, s: Arc<Session>) {
    let since = s.save_trouble().map(|t| t.since);
    let t0 = Instant::now();
    let saved = save_last(&s, &[Duration::from_secs(1), Duration::from_secs(3)]);
    diaglog::note(&format!(
        "lock: {} after {} ms; {}",
        if saved.is_ok() { "everything saved" } else { "NOT SAVED" },
        t0.elapsed().as_millis(),
        s.save_summary()
    ));
    if let Err(why) = saved {
        let path = s.vault().root().to_path_buf();
        let now = util::now_ms();
        let u = Unsaved { name: folder_name(&path), path: path.display().to_string(), at: now, since: since.unwrap_or(now), why };
        remember_unsaved(config_dir, &u);
        if let Some(app) = app {
            let _ = app.emit("vault-unsaved", &u);
        }
    }
    // Background work may still hold it for a moment: the vault can be opened again meanwhile.
    s.release();
    // The last reference wipes the keys.
}

/// Another vault took this one's place: it is saved and let go in the background.
pub fn replace(config_dir: &Path, old: Arc<Session>) {
    old.close();
    let turn = PENDING.begin();
    let dir = config_dir.to_path_buf();
    std::thread::spawn(move || {
        let_go(None, &dir, old);
        drop(turn);
    });
}

/// Lock the open vault: gone from the window at once, saved and wiped from
/// memory in the background. Safe to call any time, from any thread; never waits.
pub fn lock(app: &AppHandle, inner: &Inner, reason: LockReason) {
    // Counted before anything else, so an unlock right after this waits.
    let turn = PENDING.begin();
    let taken = inner.session.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(s) = &taken {
        s.close(); // background work and everything being shown stop now
        cover(app, true);
    }
    // Hidden before anything that could take a moment.
    if reason == LockReason::PanicKey
        && let Some(w) = app.get_webview_window("main")
    {
        let _ = w.minimize();
    }
    let was_open = taken.is_some();
    if was_open {
        let _ = app.emit("vault-locked", reason.as_str());
        diaglog::note(&format!("lock: {}", reason.as_str()));
    }
    let (app, dir) = (app.clone(), inner.config_dir.clone());
    std::thread::spawn(move || {
        if was_open {
            crate::winshell::on_lock(&app);
        }
        crate::beatlisten::stop(&app);
        crate::upscale::cancel();
        crate::upscale::forget_all();
        crate::focus::set(None);
        crate::analyse::stop();
        crate::userbusy::reset();
        crate::gpuroom::reset();
        crate::protocol::forget_cache();
        crate::library::forget_cache();
        crate::video3d::stop_all();
        // The phone hears about it (and nothing more is received).
        let mut left = vec![bounded(Duration::from_secs(3), "stopping the phone transfer", crate::transfer::stop)];
        if let Some(s) = &taken {
            // The face look-alike graph goes into the library (saved just below).
            let s = s.clone();
            left.push(bounded(Duration::from_secs(5), "keeping the face graphs", move || crate::faces::keep_graphs(&*s)));
        }
        left.push(bounded(Duration::from_secs(5), "forgetting the faces", || {
            crate::faces::forget_cache();
            crate::facecrops::forget();
        }));
        if let Some(s) = taken {
            // Again: whatever a request still running put back.
            crate::protocol::forget_cache();
            let_go(Some(&app), &dir, s);
        }
        crate::faceid::unload();
        crate::depth::unload();
        crate::subject::unload();
        crate::inpaint::unload();
        // What wasn't waited for above must not run into the next vault.
        let end = Instant::now() + Duration::from_secs(20);
        for rx in left {
            let _ = rx.recv_timeout(end.saturating_duration_since(Instant::now()));
        }
        drop(turn);
    });
}

// ---- what couldn't be saved ------------------------------------------------------------------

/// The last changes of a vault that couldn't be saved when it was locked or closed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Unsaved {
    pub path: String,
    pub name: String,
    /// When it was locked (milliseconds since 1970).
    pub at: i64,
    /// Since when saving hadn't worked.
    pub since: i64,
    pub why: String,
}

const UNSAVED_FILE: &str = "unsaved.json";

pub fn unsaved(config_dir: &Path) -> Option<Unsaved> {
    serde_json::from_slice(&std::fs::read(config_dir.join(UNSAVED_FILE)).ok()?).ok()
}

fn remember_unsaved(config_dir: &Path, u: &Unsaved) {
    // An earlier one of the same vault that nobody has seen yet: since then.
    let mut u = u.clone();
    if let Some(old) = unsaved(config_dir).filter(|o| o.path == u.path) {
        u.since = u.since.min(old.since);
    }
    if let Ok(json) = serde_json::to_vec(&u) {
        let _ = std::fs::write(config_dir.join(UNSAVED_FILE), json);
    }
}

fn forget_unsaved(config_dir: &Path) {
    let _ = std::fs::remove_file(config_dir.join(UNSAVED_FILE));
}

/// The notice about unsaved changes was read.
#[tauri::command]
pub fn unsaved_seen(state: State<'_, Shared>) {
    forget_unsaved(&state.config_dir);
}

// ---- locking by hand -------------------------------------------------------------------------

/// Lock. When the last changes can't be saved, nothing is locked and the
/// reason comes back, so the window can ask; `force` locks anyway.
#[tauri::command]
pub async fn lock_vault(app: AppHandle, state: State<'_, Shared>, force: Option<bool>) -> Result<Option<String>, String> {
    let inner = state.inner().clone();
    blocking(move || {
        if force != Some(true) {
            let open = inner.session.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(s) = open
                && s.is_dirty()
                && s.in_trouble()
                && let Err(why) = save_last(&s, &[])
            {
                return Ok(Some(why));
            }
        }
        lock(&app, &inner, LockReason::Manual);
        Ok(None)
    })
    .await
}

// ---- closing the window and ending the app ----------------------------------------------------

#[derive(Default)]
struct Closing {
    /// A save for closing is running.
    saving: bool,
    /// The window was asked "close anyway?".
    asked: bool,
    /// …and shows the question (a window that died never answers).
    shown: bool,
    /// Close without saving: the answer was yes.
    anyway: bool,
}

static CLOSING: Mutex<Closing> = Mutex::new(Closing { saving: false, asked: false, shown: false, anyway: false });

fn closing() -> std::sync::MutexGuard<'static, Closing> {
    CLOSING.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether the main window may close right now.
#[derive(Debug, PartialEq)]
enum Verdict {
    Close,
    /// Not yet: a save is running.
    Wait,
    /// Save first (the window is hidden meanwhile), then close.
    SaveFirst,
}

fn verdict(c: &mut Closing, unsaved: bool) -> Verdict {
    if c.anyway || !unsaved {
        return Verdict::Close;
    }
    if c.saving {
        return Verdict::Wait;
    }
    // Asked before, and the window never showed the question (it isn't
    // working): closing again closes.
    if c.asked && !c.shown {
        c.anyway = true;
        return Verdict::Close;
    }
    c.saving = true;
    Verdict::SaveFirst
}

/// The window's close button. True: the window stays for now (it closes by
/// itself once the library is saved, or comes back with a question).
pub fn close_requested(window: &Window) -> bool {
    let inner = window.app_handle().state::<Shared>().inner().clone();
    let open = inner.session.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let Some(s) = open else { return false };
    let now = verdict(&mut closing(), s.is_dirty());
    match now {
        Verdict::Close => false,
        Verdict::Wait => true,
        Verdict::SaveFirst => {
            let _ = window.hide();
            let window = window.clone();
            std::thread::spawn(move || {
                let (tx, rx) = mpsc::channel();
                std::thread::spawn(move || {
                    let _ = tx.send(save_last(&s, &[Duration::from_secs(1)]));
                });
                let saved = rx.recv_timeout(CLOSE_SAVE).unwrap_or_else(|_| Err("The vault's drive doesn't answer.".into()));
                let mut c = closing();
                c.saving = false;
                match saved {
                    Ok(()) => {
                        c.anyway = true; // saved: nothing to ask any more
                        drop(c);
                        let _ = window.destroy();
                    }
                    Err(why) => {
                        (c.asked, c.shown) = (true, false);
                        drop(c);
                        diaglog::note("close: the library couldn't be saved, the window asks");
                        let _ = window.show();
                        let _ = window.set_focus();
                        let _ = window.emit("close-asks", why);
                    }
                }
            });
            true
        }
    }
}

/// The window shows the question ("the last changes couldn't be saved").
#[tauri::command]
pub fn close_question_shown() {
    closing().shown = true;
}

/// The question was answered: `anyway` closes without saving, otherwise the
/// app stays open ("Try again" closes the window again, which saves first).
#[tauri::command]
pub fn close_answer(app: AppHandle, anyway: bool) {
    {
        let mut c = closing();
        (c.asked, c.shown) = (false, false);
        c.anyway = anyway;
    }
    if anyway && let Some(w) = app.get_webview_window("main") {
        let _ = w.destroy();
    }
}

/// The app ends, or its window died: save what is still unsaved, and wait
/// for a vault that is still being let go. Never longer than `EXIT_WAITS`.
pub fn finish(app: &AppHandle) {
    // Asked to exit, then exiting: once is enough.
    static DONE: AtomicBool = AtomicBool::new(false);
    if DONE.swap(true, Ordering::SeqCst) {
        return;
    }
    let inner = app.state::<Shared>().inner().clone();
    let open = inner.session.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let end = Instant::now() + EXIT_WAITS;
    if let Some(s) = open.filter(|s| s.is_dirty()) {
        // "Close anyway": one more try, but the start screen will tell.
        let waits: Vec<Duration> = if closing().anyway { Vec::new() } else { vec![Duration::from_secs(1), Duration::from_secs(2)] };
        let dir = inner.config_dir.clone();
        let rx = {
            let (tx, rx) = mpsc::channel();
            let s = s.clone();
            std::thread::spawn(move || {
                let _ = tx.send(save_last(&s, &waits));
            });
            rx
        };
        let saved = rx.recv_timeout(EXIT_WAITS).unwrap_or_else(|_| Err("The vault's drive didn't answer.".into()));
        diaglog::note(&format!("exit: {}; {}", if saved.is_ok() { "everything saved" } else { "NOT SAVED" }, s.save_summary()));
        if let Err(why) = saved {
            let path = s.vault().root().to_path_buf();
            let now = util::now_ms();
            remember_unsaved(
                &dir,
                &Unsaved {
                    name: folder_name(&path),
                    path: path.display().to_string(),
                    at: now,
                    since: s.save_trouble().map_or(now, |t| t.since),
                    why,
                },
            );
        }
    }
    PENDING.wait(end.saturating_duration_since(Instant::now()));
}

// ---- nothing of the vault in the taskbar's picture --------------------------------------------

/// While locked, Windows shows the app's icon instead of a picture of the
/// window (taskbar, Alt+Tab, Task View): a window that was minimised keeps
/// its last picture there, and that was the vault.
pub fn cover(app: &AppHandle, on: bool) {
    #[cfg(windows)]
    if let Some(w) = app.get_webview_window("main")
        && let Ok(hwnd) = w.hwnd()
    {
        use windows_sys::Win32::Graphics::Dwm::{DWMWA_FORCE_ICONIC_REPRESENTATION, DwmSetWindowAttribute};
        let v: i32 = on as i32;
        // SAFETY: `hwnd` is this app's own window; the attribute is a BOOL read during the call.
        unsafe {
            let _ = DwmSetWindowAttribute(hwnd.0, DWMWA_FORCE_ICONIC_REPRESENTATION as u32, (&v as *const i32).cast(), std::mem::size_of::<i32>() as u32);
        }
    }
    #[cfg(not(windows))]
    let _ = (app, on);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session;
    use vault_core::KdfParams;

    fn vault(t: &Path) -> Arc<Session> {
        Arc::new(session::create(t.to_str().unwrap(), "V", "long enough pw", KdfParams::TEST_ONLY).unwrap().0)
    }

    fn folder(s: &Session, name: &str) {
        s.db().execute("INSERT INTO folders(name, created_at) VALUES (?, 0)", [name]).unwrap();
        s.mark_dirty();
    }

    #[test]
    fn what_could_not_be_saved_is_written_down_and_told_once() {
        let t = tempfile::tempdir().unwrap();
        let cfg = t.path().join("settings");
        std::fs::create_dir(&cfg).unwrap();
        let s = vault(t.path());
        let root = s.vault().root().to_path_buf();
        s.save().unwrap();
        folder(&s, "New");
        // Another vault's header in its place: nothing may be saved here.
        let other = t.path().join("other");
        std::fs::create_dir(&other).unwrap();
        drop(vault(&other));
        let own = std::fs::read(root.join("vault.json")).unwrap();
        std::fs::copy(other.join("V/vault.json"), root.join("vault.json")).unwrap();
        assert!(s.save().is_err());
        assert!(s.in_trouble() && s.is_dirty());
        let since = s.save_trouble().unwrap().since;
        s.close();
        let_go(None, &cfg, s);
        let u = unsaved(&cfg).expect("written down");
        assert_eq!((u.name.as_str(), u.since), ("V", since));
        assert!(!u.why.is_empty());

        // Opened again and saved without trouble: still told, until it was read.
        std::fs::write(root.join("vault.json"), own).unwrap();
        let s = Arc::new(session::unlock(root.to_str().unwrap(), "long enough pw").unwrap());
        folder(&s, "Later");
        s.close();
        let_go(None, &cfg, s);
        assert_eq!(unsaved(&cfg), Some(u));
        forget_unsaved(&cfg);
        assert_eq!(unsaved(&cfg), None);
    }

    #[test]
    fn a_save_that_works_the_second_time_loses_nothing() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path());
        let root = s.vault().root().to_path_buf();
        folder(&s, "New");
        let own = std::fs::read(root.join("vault.json")).unwrap();
        let other = t.path().join("other");
        std::fs::create_dir(&other).unwrap();
        drop(vault(&other));
        std::fs::copy(other.join("V/vault.json"), root.join("vault.json")).unwrap();
        std::thread::scope(|x| {
            x.spawn(|| {
                std::thread::sleep(Duration::from_millis(60));
                std::fs::write(root.join("vault.json"), &own).unwrap();
            });
            save_last(&s, &[Duration::from_millis(400), Duration::from_millis(400)]).unwrap();
        });
        assert!(!s.is_dirty() && s.save_trouble().is_none());
    }

    #[test]
    fn an_unlock_waits_for_the_vault_being_let_go() {
        static P: Pending = Pending { n: Mutex::new(0), changed: Condvar::new() };
        assert!(P.wait(Duration::ZERO), "nothing to wait for");
        let turn = P.begin();
        assert!(!P.wait(Duration::from_millis(20)), "not for ever");
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            drop(turn);
        });
        assert!(P.wait(Duration::from_secs(20)));
    }

    #[test]
    fn closing_asks_once_and_a_dead_window_can_always_be_closed() {
        let mut c = Closing::default();
        assert_eq!(verdict(&mut c, false), Verdict::Close, "nothing unsaved");
        assert_eq!(verdict(&mut c, true), Verdict::SaveFirst);
        assert_eq!(verdict(&mut c, true), Verdict::Wait, "pressed again while it saves");
        // The save failed and the window shows the question; pressing X again saves again.
        (c.saving, c.asked, c.shown) = (false, true, true);
        assert_eq!(verdict(&mut c, true), Verdict::SaveFirst);
        // The window never showed it: it is dead, and the next X closes.
        (c.saving, c.asked, c.shown) = (false, true, false);
        assert_eq!(verdict(&mut c, true), Verdict::Close);
        assert!(c.anyway);
    }
}
