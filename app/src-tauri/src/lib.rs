//! Media Vault desktop app: the bridge between the window (React UI) and the
//! vault core. All crypto happens here in Rust; the UI never sees keys.

mod access;
mod away; // what the vault does for itself while nobody is at the PC
mod closing; // locking, closing the window, ending the app
mod dbguard; // the open library, and who holds it
mod headercopy; // a copy of vault.json outside the vault
mod previewsoff; // "Don't make preview clips here" (folders)
mod encryption; // turning a vault's encryption off or on
mod plainfiles; // vaults without encryption: ordinary files in folders
mod activity;
mod banner; // folder banners
// The native analysis pass: decode each picture once for its thumbnail,
// fingerprint and faces (picture.rs).
mod analyse;
mod picture;
// Beat detection from the computer's own sound (analysis is plain Rust; the
// capture side is Windows-only).
#[cfg_attr(not(windows), allow(dead_code))]
mod beats;
mod beatlisten;
#[cfg_attr(not(windows), allow(dead_code))]
mod beatloop;
#[cfg(test)]
mod beats_music_tests;
#[cfg(test)]
mod bench_tests;
mod binbody;
#[cfg(windows)]
mod loopback_win;
// Hiding the windows from screenshots and screen sharing.
mod nocapture;
mod config;
// "3D photos": depth maps for gentle parallax in slideshows (the optional depth pack).
mod depth;
// "Subject outlines": a mask of the picture's subject (the optional BiRefNet packs).
mod subject;
mod sharp; // an experiment: a picture as a scene of 3D blobs
// "Background fill": paints in behind a moving subject (the optional MI-GAN / LaMa packs).
mod inpaint;
// One loaded model per kind (depth, subject, fill), each in its own slot, freed when idle.
mod modelslot;
mod onnxmodel; // what the depth, subject and fill models share: loading on the best device, the graphics card's turn
// Saved depth maps and outlines of still pictures, encrypted in the vault (schema v18).
mod derived;
// Duel mode: pick the better of two; Elo ratings set the slideshow weights.
mod duel;
mod engine;
mod exporter;
mod extras;
mod faces;
mod facecrops; // a person's faces cut out: face wall, best faces, time-lapse
mod focus;
// Native face recognition (optional pack: tools/faces): InsightFace buffalo_l.
mod faceid;
mod faceid_math;
mod facescan; // the face scan as you see it: what you asked for first, one progress line, what it found
mod facegraph;
// Poor faces: too small, blurry or turned to be trusted (judged from Settings → Faces).
mod poorfaces;
// The vault's size by month (Statistics chart, Settings sparkline).
mod growth;
mod import;
mod integrity;
mod library;
mod narrow; // the library's Filter button
mod leftout; // folders left out of the river, picks and memories
mod mappack;
mod mp4box; // exact changes to MP4 files: a rotation in place, the index of one written to a pipe
mod foldertrash; // deleting folders but keeping their favourites and free copies
mod meta;
mod protocol;
mod rotate;
mod riverfaces; // the faces river
mod selftest;
mod session;
mod share7z;
mod organize;
mod once; // the same picture in several folders: every item stays, the file is stored once
mod onecopy; // starting the app twice: the window that is open comes to the front
mod panickey; // the key that locks from anywhere
mod outside; // what was written outside the vault (an export, an archive), shown in Explorer
mod similar;
mod sketch;
mod storage;
mod strays; // originals in the vault that no item points to
mod restore; // putting a library backup back
mod second; // the second copy of the vault on another drive
mod throttle;
mod diskspace; // free space on the vault's drive (one clear message when it is full)
mod util; // small helpers shared by many modules
mod userbusy; // background work waits while you use the window
mod update; // Settings → About: installing a downloaded zip
mod diaglog; // diagnostics.log: steps and sizes only, written straight to disk
mod crashguard; // the window's processes ending (a black window): load the page again
mod cardturn; // whose turn it is on the graphics card: 3D, the upscaler, and a fair share for the face scan
mod gpuroom; // the 3D models share the graphics card: one at a time, make room, back to the card
// Thumbnail pages: a folder's thumbnails in a few encrypted objects (derived, a cache).
mod thumbpages;
// Removing camera info, location and dates from files that leave the vault.
mod stripmeta;
mod videotool;
mod video3d; // prepared 3D for videos: frames decoded for the window
// The offline AI upscaler in the viewer (optional pack: tools/upscaler).
mod upscale;
mod upscale_img;
mod winshell;
mod transfer; // Wi-Fi transfer with the phone (MVTP/1)
mod takeplace; // "Convert and replace the original": the new item takes its place, with undo
mod unzip; // .zip archives, unpacked straight into the vault
mod unfinished; // imports cut short by a lock: offered again after the next unlock
mod viewable; // viewable copies of MOV, HEIC… files added on the PC
mod windowstate;
// "Why is this here?" for search results, and the slot machine's data.
mod explain;
mod slots;
// The window's commands, by area (lib.rs keeps the shared parts and the list).
mod cmd_faces;
mod cmd_library;
mod cmd_media;
mod cmd_misc;
mod cmd_similar;
mod cmd_vault;
#[cfg(test)]
mod folder_order_tests;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use tauri::{AppHandle, Emitter, Manager, WindowEvent};
use tauri_plugin_global_shortcut::ShortcutState;
use vault_core::KdfParams;

use activity::{Activity, LockReason, SleepDetector};
use config::AppConfig;
use session::{Session, SessionInfo};

pub struct Inner {
    config_dir: PathBuf,
    config: Mutex<AppConfig>,
    session: Mutex<Option<Arc<Session>>>,
    activity: Mutex<Activity>,
    kdf: KdfParams,
    /// Folders the user dropped onto a player (outside-vault playback).
    local: protocol::LocalAccess,
    /// Cancel flags of queued/running import jobs.
    imports: Mutex<HashMap<u64, Arc<AtomicBool>>>,
    /// Imports run one at a time; later drops wait their turn.
    import_gate: Mutex<()>,
    next_job: AtomicU64,
    selftest: Mutex<Option<selftest::SelfTestInfo>>,
    /// Cancel flags of running background tasks ("check", "export").
    tasks: Mutex<HashMap<&'static str, Arc<AtomicBool>>>,
    engine: engine::EngineInfo,
}

type Shared = Arc<Inner>;

/// Lock the open vault (see closing.rs). Safe to call any time, never waits.
fn lock_now(app: &AppHandle, inner: &Inner, reason: LockReason) {
    closing::lock(app, inner, reason);
}

fn sess(inner: &Inner) -> Result<Arc<Session>, String> {
    inner
        .session
        .lock()
        .unwrap()
        .clone()
        .filter(|s| !s.is_closed())
        .ok_or_else(|| "The vault is locked.".to_string())
}

fn with_session<T>(
    inner: &Inner,
    f: impl FnOnce(&Session) -> Result<T, String>,
) -> Result<T, String> {
    let s = sess(inner)?;
    f(&s)
}

fn install_session(inner: &Shared, s: Session) -> SessionInfo {
    let mut info = s.info();
    info.login = Some(access::on_unlock(&s));
    *inner.activity.lock().unwrap_or_else(|e| e.into_inner()) = Activity::new(Instant::now());
    let s = Arc::new(s);
    if let Some(old) = inner.session.lock().unwrap_or_else(|e| e.into_inner()).replace(s.clone()) {
        closing::replace(&inner.config_dir, old);
    }
    closing::opened();
    headercopy::keep(&inner.config_dir, &s);
    // Nothing decrypted from another vault stays in memory.
    protocol::forget_cache();
    library::forget_cache();
    // Before the background work: it reads the paired phones, and nothing holds the library yet.
    transfer::start(inner, s.clone());
    start_background(inner.clone(), s);
    if !selftest::enabled() {
        // The throwaway self-test vault is never remembered.
        let mut cfg = inner.config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.add_vault(&info.path);
        cfg.last_vault = Some(info.path.clone());
        let _ = config::save(&inner.config_dir, &cfg);
    }
    info
}

/// Work that runs while a vault is open: empty old trash, find dates taken.
fn start_background(inner: Shared, s: Arc<Session>) {
    second::start(inner.clone(), s.clone());
    let (s2, inner2) = (s.clone(), inner.clone());
    std::thread::spawn(move || {
        // Does the library fit the pack files? (An older one, or a crash:
        // what it doesn't know is kept and told.) Before anything is deleted.
        strays::after_unlock(&s2);
        if s2.is_closed() {
            return;
        }
        storage::pack_apart_soon(s2.clone());
        let purged = cmd_library::purge_old_trash(&s2).unwrap_or_else(|x| {
            diaglog::note(&format!("the 30-day trash clean-up stopped: {x}"));
            false
        });
        // Thumbnails and preview clips that failed in older builds: one more try, once per library.
        match cmd_media::retry_failed_once(&s2) {
            Ok(Some(n)) if n > 0 => diaglog::note(&format!("{n} items whose thumbnail or preview clip had failed are tried again")),
            Err(x) => diaglog::note(&format!("failed thumbnails couldn't be queued again: {x}")),
            _ => {}
        }
        let _ = cmd_media::tidy_clips(&s2);
        // Files kept for undoing rotations last time (the undo list is new now).
        let _ = rotate::clean_retired(&s2);
        // More layers was removed (2026-11-27): its saved layers go, once per library.
        match derived::clear_more_layers_once(&s2) {
            Ok(Some(n)) => {
                diaglog::note(&format!("removed look More layers: {n} saved layers deleted"));
            }
            Ok(None) => {}
            Err(x) => diaglog::note(&format!("removed look More layers: couldn't delete its saved layers: {x}")),
        }
        // Space left in the packs by anything (deleted items, replaced thumbnails,
        // previews and 3D data, an interrupted reclaim): reclaimed after each
        // unlock when worth it (cheap when not; logged in diagnostics.log).
        // It waits a while for a moment when nobody is at the PC.
        storage::reclaim_after_unlock(inner2.clone(), s2.clone(), purged);
        // The kept folder counts are checked once per unlock (put right if ever wrong).
        if let Ok(false) = vault_core::db::check_folder_stats(&s2.db()) {
            s2.mark_dirty();
        }
        // Viewable copies the last lock cut short.
        viewable::resume(&inner2, &s2);
    });
    // The grid comes first: the heavy part (the face look-alike graphs) is
    // read just after, in the background, a batch at a time so the library
    // stays free for the window.
    let s3 = s.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(400));
        if !s3.is_closed() {
            let _ = faces::warm(&*s3);
        }
    });
    sketch::backfill(s.clone());
    thumbpages::start(s.clone());
    away::start(inner.clone(), s.clone());
    mappack::start(inner, s.clone());
    meta::backfill(s);
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?
}

// ---- library (the helpers every command module uses) ----------------------------------

/// Run `f` on the library, noting in diagnostics.log when the command
/// waited long for it (another part of the app held it) or ran long.
fn timed_db<F: FnOnce(&rusqlite::Connection) -> R, R>(s: &Session, f: F) -> R {
    timed_db_as(diaglog::command_name::<F>(), s, f)
}

fn timed_db_as<F: FnOnce(&rusqlite::Connection) -> R, R>(command: &str, s: &Session, f: F) -> R {
    let t0 = Instant::now();
    let db = s.db();
    let waited = t0.elapsed();
    let t1 = Instant::now();
    let out = f(&db);
    drop(db);
    diaglog::library_time(command, waited, t1.elapsed());
    out
}

/// Run a read-only library query off the UI thread.
async fn read_db<T: Send + 'static>(
    inner: &Shared,
    f: impl FnOnce(&rusqlite::Connection) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let s = sess(inner)?;
    blocking(move || timed_db(&s, f)).await
}

/// Run a library edit made by you; it is saved (encrypted) right away.
async fn edit_db<T: Send + 'static>(
    inner: &Shared,
    f: impl FnOnce(&rusqlite::Connection) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let s = sess(inner)?;
    blocking(move || {
        let out = timed_db(&s, f)?;
        s.mark_dirty();
        s.save_soon();
        Ok(out)
    })
    .await
}

/// A note about what was looked at (nothing shown depends on it; see
/// `Session::mark_dirty_soft`): nothing worked out from the library is
/// thrown away for it, and the library isn't written just for this.
async fn note_db<T: Send + 'static, F: FnOnce(&rusqlite::Connection) -> Result<T, String> + Send + 'static>(inner: &Shared, f: F) -> Result<T, String> {
    let s = sess(inner)?;
    blocking(move || {
        let out = timed_db_as(diaglog::command_name::<F>(), &s, |c| util::quietly(c, f))?;
        s.mark_dirty_soft();
        Ok(out)
    })
    .await
}

/// A library change from background work (analysis, scans):
/// saved with the next regular save (within a few seconds).
async fn edit_db_bg<T: Send + 'static>(
    inner: &Shared,
    f: impl FnOnce(&rusqlite::Connection) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let s = sess(inner)?;
    blocking(move || {
        let out = timed_db(&s, f)?;
        s.mark_dirty();
        Ok(out)
    })
    .await
}

/// A change from background work that can always be made again (thumbnail
/// failures, fingerprints, face scans): saved with your
/// next edit, or within a few minutes (session::BACKGROUND_SAVE_EVERY).
async fn edit_db_derived<T: Send + 'static>(
    inner: &Shared,
    f: impl FnOnce(&rusqlite::Connection) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let s = sess(inner)?;
    blocking(move || {
        let out = timed_db(&s, f)?;
        s.mark_dirty_bg();
        Ok(out)
    })
    .await
}

// ---- background tasks ----------------------------------------------------------------

/// Start the background task `name` (one of each at a time): its cancel flag.
fn begin_task(inner: &Inner, name: &'static str) -> Result<Arc<AtomicBool>, String> {
    let mut t = inner.tasks.lock().unwrap_or_else(|e| e.into_inner());
    if t.contains_key(name) {
        return Err("That is already running.".into());
    }
    let c = Arc::new(AtomicBool::new(false));
    t.insert(name, c.clone());
    Ok(c)
}

// ---- background watcher ---------------------------------------------------------

#[cfg(windows)]
fn windows_session_locked() -> bool {
    use windows_sys::Win32::System::StationsAndDesktops::{
        CloseDesktop, DESKTOP_SWITCHDESKTOP, OpenInputDesktop,
    };
    // When the workstation is locked, the input desktop can't be opened.
    unsafe {
        let h = OpenInputDesktop(0, 0, DESKTOP_SWITCHDESKTOP);
        if h.is_null() {
            true
        } else {
            CloseDesktop(h);
            false
        }
    }
}

#[cfg(not(windows))]
fn windows_session_locked() -> bool {
    false
}

fn start_watcher(app: AppHandle, inner: Shared) {
    std::thread::spawn(move || {
        let mut sleep = SleepDetector::new(SystemTime::now());
        let mut backoff = session::SaveBackoff::default();
        // What the window was last told about saving.
        let mut told: Option<session::SaveTrouble> = None;
        loop {
            std::thread::sleep(Duration::from_secs(2));
            panickey::look_again(&app);
            let slept = sleep.tick(SystemTime::now());
            let Some(open) = inner.session.lock().unwrap_or_else(|e| e.into_inner()).clone() else {
                told = None;
                continue;
            };
            // Save your library edits shortly after they happen: once they
            // settle for a second, and at the latest 5 s after the first one.
            // While you are using the window, at the latest after 20 s: saving
            // holds the library for a moment, and thumbnails would wait for it.
            // What background work alone changed (all of which can be made
            // again) is saved every few minutes, or with your next edit.
            let max_wait = if userbusy::busy() { 20 } else { 5 };
            // After a failed save, the next try waits longer each time (2 s, 5 s, 15 s, then a minute).
            let tried = backoff
                .due(Instant::now())
                .then(|| open.save_if_settled(Duration::from_secs(1), Duration::from_secs(max_wait), session::BACKGROUND_SAVE_EVERY));
            match tried {
                None => {} // waiting for the next try
                Some(Ok(())) => {
                    backoff.ok();
                    // A vault without encryption: files follow their items (moves, renames, the trash).
                    if let Err(e) = plainfiles::arrange_if_changed(&open) {
                        eprintln!("Couldn't put files in their folders: {e}");
                    }
                }
                Some(Err(_)) => {
                    backoff.failed(Instant::now());
                }
            }
            // A failed save (the watcher's or any other) stays visible in the
            // window until one works again.
            let trouble = open.save_trouble();
            if trouble != told {
                let _ = app.emit("save-state", &trouble);
                told = trouble;
            }
            // A vault without a password never locks by itself (opening it
            // again asks nothing); closing it by hand and the panic key still work.
            let auto_lock = open.has_password();
            drop(open);
            if !auto_lock {
                continue;
            }
            let lock = inner.config.lock().unwrap_or_else(|e| e.into_inner()).lock.clone();
            let reason = if lock.on_system_lock && slept {
                Some(LockReason::Sleep)
            } else if lock.on_system_lock && windows_session_locked() {
                Some(LockReason::SystemLocked)
            } else {
                let mut a = inner.activity.lock().unwrap_or_else(|e| e.into_inner());
                if lock.idle_whole_pc
                    && let Some(ago) = userbusy::pc_idle()
                {
                    a.pc_input(Instant::now(), ago);
                }
                a.check(Instant::now(), &lock)
            };
            if let Some(r) = reason {
                lock_now(&app, &inner, r);
            }
        }
    });
}

/// Save the open library now (the window is closing or has died).
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn save_open(app: &AppHandle) {
    let inner = app.state::<Shared>().inner().clone();
    let open = inner.session.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(s) = open {
        for _ in 0..2 {
            if s.is_dirty() {
                let _ = s.save();
            }
        }
    }
}

/// Windows writes a memory dump of a program that crashes (when that is
/// switched on: some graphics drivers do) and may send a report. A dump of
/// this app can hold pictures and keys, so Windows is asked not to make one,
/// neither of it nor of the programs it starts (the video tool), which take
/// the first of these over from it. Its own lines in diagnostics.log stay.
///
/// Two things are asked: no error report after an ordinary crash, and none
/// when a library of the graphics runtime gives up by itself (C `abort`).
/// Not covered: a "fail fast" end (damaged memory found by Windows, Rust's own
/// abort). Windows documents no way for a program to turn dumps off for those,
/// only settings of the whole PC, which this app leaves alone.
fn no_crash_dumps() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode};
        const CALL_REPORTFAULT: u32 = 2;
        unsafe extern "C" {
            /// Of the C runtime, which the app and the AI runtime share.
            fn _set_abort_behavior(flags: u32, mask: u32) -> u32;
        }
        // SAFETY: both only set flags of this process.
        unsafe {
            SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
            _set_abort_behavior(0, CALL_REPORTFAULT);
        }
    }
}

// ---- entry point -----------------------------------------------------------------

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    no_crash_dumps();
    // An update being swapped in, or one that was interrupted: before anything else.
    if update::at_start() {
        return;
    }
    let config_dir = config::config_dir();
    // One copy at a time: a second start shows the window that is open. (Kept until the app has ended.)
    let _only = match onecopy::start(&config_dir, selftest::enabled()) {
        onecopy::Start::Shown => return,
        onecopy::Start::Silent if selftest::enabled() => {
            std::process::exit(selftest::finish(false, "another copy of the app is open"))
        }
        only => only,
    };
    let cfg = config::load(&config_dir);
    diaglog::init(&config_dir);
    diaglog::watch_panics();
    update::started(&config_dir);
    headercopy::init(&config_dir);
    gpuroom::load_store(&config_dir);
    poorfaces::set_rule(&cfg.poor_faces);
    let profiles = engine::profiles(&config_dir);
    engine::prepare_private(&config_dir, cfg.engine_private, !matches!(_only, onecopy::Start::Silent), &profiles);
    let engine = engine::prepare(&config_dir, cfg.builtin_engine);
    diaglog::note(&format!("web engine: {} · built-in {}", engine.mode, engine.version.as_deref().unwrap_or("none")));
    // Before the window (and with it the web engine) starts: what the engine had kept of typed text and crashes.
    engine::forget_typed_text(&config_dir, &profiles);
    engine::delete_crash_dumps(&profiles);
    engine::delete_blob_files(&profiles);
    std::thread::spawn(|| diaglog::note(&format!("graphics card: {}", engine::graphics_cards())));
    let inner: Shared = Arc::new(Inner {
        config_dir,
        config: Mutex::new(cfg),
        session: Mutex::new(None),
        activity: Mutex::new(Activity::new(Instant::now())),
        kdf: KdfParams::STANDARD,
        local: protocol::LocalAccess::default(),
        imports: Mutex::new(HashMap::new()),
        import_gate: Mutex::new(()),
        next_job: AtomicU64::new(0),
        selftest: Mutex::new(None),
        tasks: Mutex::new(HashMap::new()),
        engine,
    });

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        // Local "job finished" toasts (no network).
        .plugin(tauri_plugin_notification::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(move |app, _, event| {
                    // (The panic key is the only one there is, see panickey.rs.)
                    if event.state() == ShortcutState::Pressed {
                        let inner = app.state::<Shared>().inner().clone();
                        lock_now(app, &inner, LockReason::PanicKey);
                    }
                })
                .build(),
        )
        .manage(inner.clone())
        .manage(beatlisten::BeatListener::default())
        // Every window (the main one and any opened later) is hidden from
        // screenshots and screen sharing when the setting is on.
        .on_page_load(|webview, _| {
            let app = webview.app_handle();
            if webview.label() == "main" {
                nocapture::release();
            }
            nocapture::apply(&webview.window(), nocapture::enabled(app));
        })
        .register_asynchronous_uri_scheme_protocol("vault", |ctx, req, responder| {
            let inner = ctx.app_handle().state::<Shared>().inner().clone();
            // A few worker threads answer them all (protocol::run).
            protocol::run(protocol::lane(&req), move || {
                let s = inner.session.lock().unwrap_or_else(|e| e.into_inner()).clone();
                responder.respond(protocol::serve_vault(s.as_deref(), &req));
            });
        })
        .register_asynchronous_uri_scheme_protocol("local", |ctx, req, responder| {
            let inner = ctx.app_handle().state::<Shared>().inner().clone();
            std::thread::spawn(move || {
                responder.respond(protocol::serve_local(&inner.local, &req))
            });
        })
        .setup(move |app| {
            transfer::set_app(app.handle().clone());
            viewable::set_app(app.handle().clone());
            closing::set_app(app.handle().clone());
            engine::open_window(app.handle())?;
            // The window starts hidden: put it back where it was, then show it.
            windowstate::restore(app.handle(), &inner.config_dir);
            onecopy::listen(app.handle(), &inner.config_dir);
            let key = inner.config.lock().unwrap_or_else(|e| e.into_inner()).lock.panic_key.clone();
            panickey::ask_for(app.handle(), &key);
            if selftest::enabled() {
                match selftest::prepare(&inner.local) {
                    Ok((s, info)) => {
                        install_session(&inner, s);
                        *inner.selftest.lock().unwrap_or_else(|e| e.into_inner()) = Some(info);
                    }
                    Err(e) => {
                        std::process::exit(selftest::finish(false, &format!("setup failed: {e}")))
                    }
                }
                std::thread::spawn(|| {
                    std::thread::sleep(Duration::from_secs(480));
                    std::process::exit(selftest::finish(
                        false,
                        "timed out: the window never reported back",
                    ));
                });
            }
            start_watcher(app.handle().clone(), inner.clone());
            for (_, w) in app.webview_windows() {
                crashguard::watch(app.handle(), &w);
                engine::keep_nothing(&w);
            }
            let block = inner.config.lock().unwrap_or_else(|e| e.into_inner()).block_capture;
            nocapture::apply_all(app.handle(), block);
            Ok(())
        })
        .on_window_event(|window, event| {
            // Remember the window's size, place and maximised state.
            let dir = window.app_handle().state::<Shared>().inner().config_dir.clone();
            windowstate::on_event(window, event, &dir);
            if let WindowEvent::CloseRequested { .. } | WindowEvent::Destroyed = event {
                diaglog::note(&format!("window '{}': {}", window.label(), if matches!(event, WindowEvent::Destroyed) { "destroyed" } else { "closing" }));
            }
            // Closing the window: the library is saved first, behind a hidden
            // window, so it never freezes; it only comes back if that fails.
            if let WindowEvent::CloseRequested { api, .. } = event
                && window.label() == "main"
                && closing::close_requested(window)
            {
                api.prevent_close();
            }
            if let WindowEvent::Resized(_) = event {
                let app = window.app_handle();
                let inner = app.state::<Shared>().inner().clone();
                let on_min = inner.config.lock().unwrap_or_else(|e| e.into_inner()).lock.on_minimize;
                let has_password = inner.session.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|s| s.has_password());
                if on_min && has_password && window.is_minimized().unwrap_or(false) {
                    lock_now(app, &inner, LockReason::Minimized);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            transfer::transfer_status,
            transfer::transfer_pair_start,
            transfer::transfer_pair_confirm,
            transfer::transfer_pair_cancel,
            transfer::transfer_forget,
            transfer::transfer_send,
            transfer::transfer_cancel,
            transfer::transfer_copies_stop,
            nocapture::capture_hold,
            panickey::panic_key,
            panickey::panic_key_pressed,
            cmd_vault::get_state,
            cmd_vault::vault_sizes,
            cmd_vault::save_config,
            cmd_vault::switches_set,
            cmd_vault::add_vault,
            cmd_vault::forget_vault,
            cmd_vault::create_vault,
            cmd_vault::unlock,
            cmd_vault::unlock_with_recovery,
            cmd_vault::check_recovery,
            cmd_vault::open_vault,
            cmd_vault::turn_password_off,
            cmd_vault::set_password,
            cmd_vault::set_new_password,
            cmd_vault::change_password,
            cmd_vault::reset_recovery,
            closing::lock_vault,
            closing::unsaved_seen,
            closing::close_question_shown,
            closing::close_answer,
            closing::close_work,
            closing::close_work_answer,
            cmd_vault::report_activity,
            userbusy::set_user_busy,
            userbusy::may_prepare_quietly,
            userbusy::keep_awake,
            gpuroom::models_log,
            gpuroom::models_fit,
            gpuroom::models_rest,
            diaglog::diag_note,
            cmd_library::library_folders,
            cmd_library::library_page,
            cmd_library::move_folders,
            cmd_library::delete_folders,
            cmd_library::restore_folders,
            foldertrash::folders_protected,
            foldertrash::delete_folders_keeping,
            foldertrash::restore_trashed,
            cmd_library::folder_view,
            cmd_library::query_items,
            cmd_library::count_items,
            cmd_library::get_item,
            cmd_library::items_by_ids,
            cmd_library::create_folder,
            cmd_library::rename_folder,
            cmd_library::rename_many,
            cmd_library::move_folder,
            cmd_library::delete_folder,
            cmd_library::delete_items,
            cmd_library::restore_items,
            cmd_library::restore_folder,
            cmd_library::trash_view,
            cmd_library::delete_forever,
            cmd_library::delete_folder_forever,
            cmd_library::trash_folder_items,
            cmd_library::empty_trash,
            cmd_library::set_pinned,
            cmd_library::set_folder_look,
            cmd_library::library_stats,
            cmd_library::mark_viewed,
            cmd_library::viewed_forget,
            cmd_library::viewed_restore,
            cmd_library::leave_out_folders,
            cmd_library::random_journey,
            cmd_library::todays_pick,
            cmd_library::folder_samples,
            cmd_library::bookmarks,
            cmd_library::add_bookmark,
            cmd_library::update_bookmark,
            cmd_library::delete_bookmark,
            cmd_media::add_file_bytes,
            cmd_library::move_items,
            cmd_library::set_favourite,
            cmd_library::set_weight,
            cmd_library::set_cover,
            cmd_library::set_cover_frame,
            cmd_library::folder_banner,
            cmd_library::set_banner,
            cmd_faces::river_faces,
            cmd_library::all_tags,
            cmd_library::tags_of_items,
            cmd_library::tag_items,
            cmd_library::untag_items,
            cmd_library::tag_folder,
            cmd_library::untag_folder,
            cmd_library::list_named,
            cmd_library::save_named,
            cmd_library::delete_named,
            cmd_media::thumbs_needed,
            cmd_media::thumbs_to_sharpen,
            cmd_media::thumbs_to_webp,
            cmd_media::count_to_sharpen,
            cmd_media::newest_item_id,
            cmd_media::save_thumb,
            cmd_media::thumb_failed,
            cmd_media::make_thumb_with_tool,
            cmd_media::thumbs_again,
            cmd_media::previews_needed,
            cmd_media::save_preview,
            cmd_media::preview_failed,
            cmd_media::save_tiny,
            cmd_media::tiny_failed,
            cmd_media::make_previews_with_tool,
            cmd_vault::cache_info,
            cmd_misc::ui_get,
            transfer::playable::playable_copy,
            viewable::make_viewable,
            cmd_vault::save_now,
            cmd_vault::save_without_way_back,
            cmd_vault::data_info,
            cmd_vault::delete_data,
            cmd_vault::smart_data_delete,
            restore::library_backups,
            restore::restore_library_backup,
            second::second_status,
            second::second_look,
            second::second_set,
            second::second_update,
            second::second_check,
            second::second_repair,
            second::second_bring,
            second::second_leave,
            second::second_missing,
            second::second_settings,
            second::second_forget,
            strays::strays_info,
            strays::strays_leave,
            integrity::last_check,
            integrity::check_left,
            storage::old_models,
            storage::old_models_delete,
            cmd_library::extract_folder,
            cmd_library::unextract_folder,
            cmd_misc::ui_set,
            cmd_media::inspect_drop,
            cmd_media::check_archive_password,
            cmd_media::start_import,
            cmd_media::cancel_import,
            cmd_media::import_undo,
            unfinished::imports_unfinished,
            unfinished::imports_forget,
            cmd_media::scan_local,
            cmd_misc::selftest_info,
            cmd_vault::storage_info,
            cmd_vault::storage_task,
            cmd_misc::selftest_done,
            cmd_vault::check_damage,
            cmd_vault::cancel_task,
            cmd_media::export_start,
            cmd_media::share_7z_start,
            outside::show_made,
            cmd_misc::engine_info,
            cmd_misc::engine_private,
            cmd_misc::engine_started,
            cmd_misc::engine_retry,
            update::update_status,
            update::update_news,
            update::update_look,
            update::update_install,
            cmd_faces::set_person_folder,
            cmd_faces::faces_queue,
            cmd_faces::faces_unreadable,
            cmd_faces::faces_needed,
            cmd_faces::faces_left,
            cmd_faces::faces_save,
            cmd_faces::faces_failed,
            cmd_faces::faces_status,
            cmd_faces::faces_review,
            cmd_faces::faces_accept,
            cmd_faces::faces_reject,
            cmd_faces::faces_new_person,
            cmd_faces::faces_of,
            cmd_faces::faces_reset,
            cmd_faces::faces_reset_undo,
            cmd_faces::faces_group,
            cmd_faces::faces_accept_all,
            cmd_faces::faces_folder_off,
            cmd_faces::faces_off_folders,
            cmd_faces::faces_stop,
            cmd_faces::faces_delete_folder,
            cmd_faces::faces_delete_items,
            cmd_faces::faces_matches,
            cmd_faces::faces_unsure,
            cmd_faces::faces_of_many,
            cmd_faces::faces_auto,
            cmd_faces::faces_engine,
            cmd_faces::faces_upgrade,
            cmd_faces::faces_find_owner,
            cmd_faces::faces_hide,
            cmd_faces::faces_merge_people,
            cmd_faces::faces_part_people,
            cmd_faces::faces_named_elsewhere,
            cmd_faces::faces_waiting,
            cmd_faces::faces_said,
            cmd_faces::faces_put_back,
            cmd_faces::faces_not_same,
            cmd_faces::faces_after_import,
            cmd_faces::faces_sort_offers,
            cmd_faces::faces_sort_all,
            faceid::faces_detect,
            faceid::faces_engine_check,
            faceid::faces_points,
            // a person's faces cut out (facecrops.rs)
            facecrops::face_crops_list,
            facecrops::face_crops_measure,
            facecrops::face_crops_stop,
            // the native analysis pass (analyse.rs)
            analyse::analyse_start,
            analyse::analyse_status,
            analyse::analyse_kick,
            analyse::analyse_thumb,
            analyse::analyse_now,
            cmd_library::set_resume,
            cmd_similar::set_focus,
            cmd_faces::person_item_ids,
            cmd_similar::similar_needed,
            cmd_similar::similar_save,
            cmd_similar::similar_failed,
            cmd_similar::similar_status,
            cmd_similar::similar_groups,
            cmd_similar::similar_to,
            cmd_library::free_copy,
            cmd_library::item_copies,
            cmd_library::free_copies_of,
            cmd_library::promote_copy,
            cmd_library::restore_links,
            cmd_library::copy_into,
            cmd_library::merge_plan,
            cmd_library::merge_folders,
            cmd_library::unmerge_folders,
            cmd_library::set_folder_order,
            cmd_library::restore_folder_order,
            cmd_library::tag_list,
            cmd_library::rename_tag,
            cmd_library::delete_tag,
            cmd_library::restore_tag,
            cmd_library::set_tag_color,
            cmd_library::set_note,
            cmd_library::folder_note,
            cmd_library::continue_watching,
            cmd_library::suggest_folders,
            cmd_similar::exact_groups,
            once::store_items_once,
            // video tool
            cmd_media::video_tool_info,
            cmd_media::convert_start,
            cmd_media::convert_undo,
            cmd_media::convert_redo,
            cmd_media::animation_start,
            cmd_media::cut_start,
            cmd_media::add_copy_bytes,
            beatlisten::beats_supported,
            beatlisten::beats_start,
            beatlisten::beats_stop,
            beatlisten::beats_status,
            // Windows Explorer: drag out, copy/paste (winshell.rs)
            winshell::drag_out,
            winshell::clipboard_put_files,
            winshell::clipboard_clear_ours,
            winshell::clipboard_read,
            winshell::clipboard_number,
            // duel mode (duel.rs)
            cmd_misc::duel_ratings,
            cmd_misc::duel_result,
            cmd_misc::duel_restore,
            // why is this here? (explain.rs) and the slot machine (slots.rs)
            explain::explain_match,
            slots::slot_machine_data,
            // background jobs, vault growth
            cmd_media::background_left,
            cmd_media::previews_folder_off,
            cmd_media::previews_off_folders,
            cmd_media::previews_delete_folders,
            cmd_vault::vault_growth,
            // offline AI upscaler (upscale.rs)
            upscale::upscale_info,
            upscale::upscale_start,
            upscale::upscale_cancel,
            upscale::upscale_save,
            cmd_media::rotate_picture,
            cmd_media::rotate_replace,
            cmd_media::rotate_video,
            cmd_media::rotate_undo,
            upscale::upscale_forget,
            // 3D photos (depth.rs)
            depth::depth_info,
            depth::depth_models,
            depth::depth_estimate,
            depth::depth_estimate_many,
            depth::depth_benchmark,
            depth::depth_forget,
            sharp::sharp_info,
            sharp::sharp_estimate,
            sharp::sharp_cancel,
            // Subject outlines (subject.rs)
            subject::subject_info,
            subject::subject_models,
            subject::subject_estimate,
            subject::subject_estimate_many,
            subject::subject_benchmark,
            subject::subject_forget,
            // Background fill (inpaint.rs)
            inpaint::inpaint_info,
            inpaint::inpaint_models,
            inpaint::inpaint_estimate,
            inpaint::inpaint_benchmark,
            inpaint::inpaint_forget,
            // Saved depth maps and outlines (derived.rs)
            derived::derived_get,
            derived::derived_put,
            derived::derived_clear,
            derived::derived_stats,
            derived::derived_have,
            derived::derived_pieces,
            derived::derived_drop_pieces,
            derived::derived_summary,
            derived::derived_remove,
            video3d::video3d_open,
            video3d::video3d_read,
            video3d::video3d_close,
            derived::faces_split,
            encryption::encryption_off,
            encryption::encryption_on,
            encryption::encryption_continue,
            encryption::encryption_back,
            encryption::encryption_stop,
            encryption::encryption_running,
            encryption::open_files_folder,
        ])
        .build(tauri::generate_context!())
        .expect("Media Vault failed to start")
        .run(|app, event| {
            // However the app ends, unsaved library changes are written first.
            if let tauri::RunEvent::Exit = event {
                winshell::on_exit();
            }
            if let tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit = event {
                beatlisten::stop(app);
                closing::finish(app);
            }
        });
}
