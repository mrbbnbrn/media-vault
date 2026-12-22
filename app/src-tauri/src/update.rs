//! Settings → About → "Install an update…": a zip downloaded from the app's
//! releases goes into the place of the running version without unzipping by
//! hand. The app itself downloads nothing and asks nobody.
//!
//! 1. The zip is looked into first (`look`), without writing anything: only
//!    files our releases contain, only a MediaVault.exe that is one.
//! 2. It is unpacked next to the app, into `update-files`, and checked (`prepare`).
//! 3. The library is saved, the vault locked, the app ends.
//! 4. A copy of the app (`update-files\swap.exe`) waits for that, renames the
//!    new files into place (update/swap.rs: every step, and what happens when
//!    the PC stops there) and starts the app again.
//!
//! The version from before stays as "MediaVault (previous).exe". "Go back"
//! takes the same way, with that file instead of a zip. Settings (`data`)
//! and vaults are never touched.

mod swap;
pub(crate) mod zip;

use std::collections::HashSet;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};

use crate::activity::LockReason;
use crate::{Inner, Shared, blocking, diaglog, diskspace, lock_now, selftest, throttle};
use swap::{APP_EXE, Disk, HELPER, Kind, Outcome, PREVIOUS_EXE, Plan, Unit, Version, work};

/// The one folder in every download.
const TOP: &str = "MediaVault/";
const ENGINE: &str = "WebView2";
/// What a release may put next to MediaVault.exe, besides the two folders. A
/// download with anything else is refused, so a new file here has to be in this
/// list one release before build.yml packs it.
const TOP_FILES: [&str; 6] = [APP_EXE, "vault-export.exe", "FORMAT.md", "README.txt", "reference_decrypt.py", BUILD_FILE];
const FOLDERS: [&str; 2] = ["tools", ENGINE];
/// "build 118" and "library 22" (the newest library format that version opens); made by build.yml.
const BUILD_FILE: &str = "build.txt";
/// Unpacked, all together. The biggest pack is well under 2 GB.
const MAX_BYTES: u64 = 12 << 30;
const MAX_EXE: u64 = 400 << 20;
/// Left free on the drive besides what is unpacked.
const SPARE: u64 = 300_000_000;

/// The process the copy has to wait for.
const AFTER: &str = "MV_UPDATE_AFTER";
/// How long it waits. The app saves before it starts the copy, and ends itself after `END_AFTER`.
const APP_ENDS: Duration = Duration::from_secs(75);
const END_AFTER: Duration = Duration::from_secs(50);
/// The web engine's processes close a little after the app.
const PATIENCE: Duration = Duration::from_secs(30);

const LIBRARY: i64 = vault_core::db::SCHEMA_VERSION;

/// This version.
fn running() -> Version {
    Version { build: diaglog::build().parse().ok(), library: Some(LIBRARY) }
}

fn disk<T>(patience: Duration, f: impl FnOnce(&mut Disk) -> T) -> T {
    f(&mut Disk { patience, before: &mut |_| Ok(()) })
}

// ---- looking into a zip ------------------------------------------------------------------------

/// A name Windows can have in a folder, and nothing with a meaning of its own.
fn plain_name(n: &str) -> bool {
    let base = n.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let device = matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || base.strip_prefix("COM").or(base.strip_prefix("LPT")).is_some_and(|n| matches!(n, "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"));
    !n.is_empty()
        && n.len() <= 200
        && !n.ends_with(['.', ' ']) // also "." and ".."
        && !n.starts_with(' ')
        && !n.chars().any(|c| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\\' | '/'))
        && !device
}

/// Whether our releases have this (`rel` is from the MediaVault folder).
fn ours(rel: &str, dir: bool) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    if rel.len() > 400 || !parts.iter().all(|p| plain_name(p)) {
        return false;
    }
    if parts.len() == 1 { if dir { FOLDERS.contains(&rel) } else { TOP_FILES.contains(&rel) } } else { FOLDERS.contains(&parts[0]) }
}

/// What a zip holds, once it was found good.
#[derive(Debug)]
struct Contents {
    /// Path from the app's folder, and the file in the zip.
    files: Vec<(String, zip::Entry)>,
    bytes: u64,
    app: bool,
    engine: bool,
    version: Version,
    what: Vec<String>,
}

const NOT_OURS: &str = "This isn't a Media Vault download: it has no “MediaVault” folder in it. Pick the zip as you downloaded it.";

/// Look into the zip without writing anything. Err: why it can't be used.
fn look(f: &mut File) -> Result<Contents, String> {
    let all = zip::entries(f)?;
    if !all.iter().any(|e| e.name.starts_with(TOP)) {
        return Err(NOT_OURS.into());
    }
    let (mut files, mut bytes) = (Vec::new(), 0u64);
    let mut names = HashSet::new();
    for e in all {
        let rel = match e.name.strip_prefix(TOP) {
            Some("") => continue, // the folder itself
            Some(r) => r.trim_end_matches('/').to_string(),
            None => return Err(format!("“{}” in this zip isn't part of Media Vault, so nothing of it was used.", e.name)),
        };
        if !ours(&rel, e.dir) || e.name.ends_with("//") {
            return Err(format!("“{rel}” in this zip isn't part of Media Vault, so nothing of it was used."));
        }
        if e.dir {
            continue;
        }
        // Windows takes "A" and "a" for the same file.
        if !names.insert(rel.to_lowercase()) {
            return Err(format!("“{rel}” is in this zip twice."));
        }
        bytes = bytes.saturating_add(e.size);
        files.push((rel, e));
    }
    if files.is_empty() {
        return Err("There is nothing in this zip.".into());
    }
    // A file can't be a folder as well.
    if files.iter().any(|(p, _)| p.match_indices('/').any(|(i, _)| names.contains(&p[..i].to_lowercase()))) {
        return Err(zip::NOT_WHOLE.into());
    }
    if bytes > MAX_BYTES {
        return Err("This zip is too big to be a Media Vault download.".into());
    }
    let find = |p: &str| files.iter().find(|(n, _)| n == p).map(|(_, e)| e.clone());
    let exe = find(APP_EXE);
    if files.iter().any(|(p, _)| !p.contains('/')) && exe.is_none() {
        return Err("MediaVault.exe is missing in this zip.".into());
    }
    if let Some(e) = &exe {
        our_program(&zip::read(f, e, MAX_EXE)?)?;
    }
    let engine = files.iter().any(|(p, _)| p.starts_with("WebView2/"));
    if engine && find("WebView2/msedgewebview2.exe").is_none() {
        return Err("The web engine in this zip isn't complete.".into());
    }
    let mut text = |p: &str| find(p).and_then(|e| zip::read(f, &e, 4096).ok()).and_then(|b| String::from_utf8(b).ok());
    let version = if exe.is_some() { text(BUILD_FILE).map(|t| read_version(&t)).unwrap_or_default() } else { Version::default() };
    let engine_version = text("WebView2/VERSION.txt").map(|t| t.trim().chars().filter(|c| c.is_ascii_digit() || *c == '.').take(24).collect::<String>());
    let what = describe(files.iter().map(|(p, _)| p.as_str()), engine_version.as_deref());
    Ok(Contents { bytes, app: exe.is_some(), engine, version, what, files })
}

/// build.txt: one "name number" per line; anything else is skipped.
fn read_version(text: &str) -> Version {
    let mut v = Version::default();
    for l in text.lines() {
        match l.split_once(' ') {
            Some(("build", n)) => v.build = n.trim().parse().ok(),
            Some(("library", n)) => v.library = n.trim().parse().ok(),
            _ => {}
        }
    }
    v
}

/// What the files are, for people, each once.
fn describe<'a>(files: impl Iterator<Item = &'a str>, engine_version: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in files {
        let name = match p.split_once('/') {
            None => "Media Vault".to_string(),
            Some((ENGINE, _)) => match engine_version {
                Some(v) if !v.is_empty() => format!("Web engine {v}"),
                _ => "Web engine".into(),
            },
            Some((_, rest)) => match rest.split_once('/').map(|(d, _)| d) {
                None => "Video tool (ffmpeg)".into(),
                Some("faces") => "Face recognition".into(),
                Some("upscaler") => "AI upscaler".into(),
                Some("depth") => "3D photos".into(),
                Some("runtime") => "AI runtime".into(),
                Some("sharp") => "SHARP (real 3D)".into(),
                Some(d) => match d.split_once('-') {
                    Some(("depth", m)) => format!("3D depth model “{m}”"),
                    Some(("subject", m)) => format!("Outline model “{m}”"),
                    Some(("inpaint", m)) => format!("Background fill model “{m}”"),
                    _ => format!("tools\\{d}"),
                },
            },
        };
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// A 64-bit Windows program with a window whose version information says
/// "Media Vault" (tauri-build writes it into every build of ours).
fn our_program(b: &[u8]) -> Result<(), String> {
    let u16_at = |i: usize| b.get(i..i + 2).map(|x| u16::from_le_bytes([x[0], x[1]]));
    let pe = b.get(0x3c..0x40).map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]) as usize).filter(|p| *p < b.len());
    let windows = b.starts_with(b"MZ")
        && pe.is_some_and(|p| {
            b[p..].starts_with(b"PE\0\0")
                && u16_at(p + 4) == Some(0x8664) // x64
                && u16_at(p + 22).is_some_and(|c| c & 0x0002 != 0 && c & 0x2000 == 0) // a program, not a DLL
                && u16_at(p + 24) == Some(0x20b)
                && u16_at(p + 24 + 68) == Some(2) // with a window
        });
    if !windows {
        return Err("The MediaVault.exe in this zip isn't a Windows program that can run here.".into());
    }
    let wide = |s: &str| s.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
    let (key, value) = (wide("ProductName\0"), wide("Media Vault\0"));
    let named = b.windows(key.len()).enumerate().filter(|(_, w)| w[0] == b'P' && *w == key.as_slice()).any(|(i, _)| {
        // The value starts at the next multiple of four bytes.
        let rest = &b[i + key.len()..];
        rest.starts_with(&value) || rest.get(2..).is_some_and(|r| rest[..2] == [0, 0] && r.starts_with(&value))
    });
    if named { Ok(()) } else { Err("The MediaVault.exe in this zip isn't Media Vault.".into()) }
}

/// How the version in the zip stands to the running one.
fn step(current: Option<u32>, zip: Option<u32>) -> &'static str {
    match (current, zip) {
        (Some(c), Some(z)) if z > c => "newer",
        (Some(c), Some(z)) if z == c => "same",
        // Releases without a number are from before there was this way of updating.
        (Some(_), _) => "older",
        (None, _) => "unknown",
    }
}

/// What the window shows before anything is installed.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    /// The zip's own name.
    file: String,
    what: Vec<String>,
    /// It brings a version of the app (else only parts beside it).
    app: bool,
    build: Option<u32>,
    current: Option<u32>,
    /// "newer", "same", "older" or "unknown"; "parts" without a version of the app.
    step: &'static str,
    /// It may not open vaults this version has opened.
    old_library: bool,
    bytes: u64,
}

fn info(path: &Path, c: &Contents) -> UpdateInfo {
    let now = running();
    UpdateInfo {
        file: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        what: c.what.clone(),
        app: c.app,
        build: c.version.build,
        current: now.build,
        step: if c.app { step(now.build, c.version.build) } else { "parts" },
        old_library: c.app && c.version.library.is_none_or(|l| l < LIBRARY),
        bytes: c.bytes,
    }
}

// ---- unpacking -------------------------------------------------------------------------------------

enum Source {
    Zip(PathBuf),
    /// "MediaVault (previous).exe", and what is known about it.
    Previous(Version),
}

/// Only one process works in `update-files`. None: another one does.
fn take_lock(app: &Path) -> std::io::Result<Option<File>> {
    let f = fs::OpenOptions::new().create(true).write(true).truncate(false).open(work(app).join("lock"))?;
    match f.try_lock() {
        Ok(()) => Ok(Some(f)),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(e)) => Err(e),
    }
}

/// Unpack and check everything next to the app; nothing in use is touched.
/// The plan is not written yet. On an error, `update-files` is gone again.
fn prepare(app: &Path, source: &Source, own_exe: &Path, stop: &AtomicBool, step: &mut dyn FnMut(u64, u64)) -> Result<(File, Plan), String> {
    let no_folder = |e: std::io::Error| format!("The app can't write into its own folder ({e}). Close it and unzip the download over the folder by hand.");
    fs::create_dir_all(work(app)).map_err(no_folder)?;
    let Some(lock) = take_lock(app).map_err(no_folder)? else {
        return Err("Another Media Vault window is installing something. Close it first.".into());
    };
    if swap::read_plan(app).is_some() || work(app).join("old").exists() {
        return Err("An earlier update isn't finished yet. Close every Media Vault window, start it again, and then try this once more.".into());
    }
    match unpack(app, source, own_exe, stop, step) {
        Ok(plan) => Ok((lock, plan)),
        Err(e) => {
            disk(Duration::ZERO, |d| swap::discard(app, d));
            Err(e)
        }
    }
}

fn unpack(app: &Path, source: &Source, own_exe: &Path, stop: &AtomicBool, step: &mut dyn FnMut(u64, u64)) -> Result<Plan, String> {
    let room = |need: u64| {
        let need = need + fs::metadata(own_exe).map(|m| m.len()).unwrap_or(0);
        if diskspace::has_room(app, need, SPARE) {
            return Ok(());
        }
        Err(format!("There isn't enough room on the app's drive: this needs about {} for a moment.", diskspace::size_text(need + SPARE)))
    };
    let to = |rel: &str| -> Result<(PathBuf, File), String> {
        let p = swap::staged(app, rel);
        let made = fs::create_dir_all(p.parent().unwrap_or(app)).and_then(|()| File::create(&p));
        made.map(|f| (p, f)).map_err(|e| format!("Couldn't unpack “{rel}”: {e}"))
    };
    let mut units = Vec::new();
    let (kind, what, version) = match source {
        Source::Zip(path) => {
            let mut z = File::open(path).map_err(|e| format!("Couldn't open the zip: {e}"))?;
            let c = look(&mut z)?;
            room(c.bytes)?;
            let mut done = 0;
            for (rel, e) in &c.files {
                let (_, mut f) = to(rel)?;
                zip::unpack(&mut z, e, &mut f, stop, &mut |n| {
                    done += n;
                    step(done, c.bytes);
                })?;
                // On the disk, not only on its way there, before it can replace anything.
                f.sync_all().map_err(|x| format!("Couldn't unpack “{rel}”: {x}"))?;
                if !rel.starts_with("WebView2/") {
                    units.push(Unit { path: rel.clone(), dir: false, size: e.size, had_old: false });
                }
            }
            if c.engine {
                // As a whole, so nothing of an older engine stays in between.
                units.push(Unit { path: ENGINE.into(), dir: true, size: 0, had_old: false });
            }
            (if c.app { Kind::App } else { Kind::Parts }, c.what, c.version)
        }
        Source::Previous(v) => {
            let from = app.join(PREVIOUS_EXE);
            let bytes = fs::read(&from).map_err(|e| format!("Couldn't read “{PREVIOUS_EXE}”: {e}"))?;
            our_program(&bytes)?;
            room(bytes.len() as u64)?;
            let (p, _) = to(APP_EXE)?;
            let size = swap::copy_whole(&from, &p).map_err(|e| format!("Couldn't copy “{PREVIOUS_EXE}”: {e}"))?;
            units.push(Unit { path: APP_EXE.into(), dir: false, size, had_old: false });
            (Kind::Back, vec!["Media Vault".into()], *v)
        }
    };
    swap::copy_whole(own_exe, &work(app).join(HELPER)).map_err(|e| format!("Couldn't keep a copy of this version: {e}"))?;
    Ok(Plan { state: swap::State::Ready, kind, units, what, from: running(), to: version, why: None, kept: false })
}

// ---- installing -----------------------------------------------------------------------------------

/// Held from unpacking until the app has ended, so nobody else touches `update-files`.
static HELD: Mutex<Option<File>> = Mutex::new(None);

#[derive(Clone, Serialize)]
struct Progress {
    done: u64,
    total: u64,
}

fn own_folder() -> Result<(PathBuf, PathBuf), String> {
    if !cfg!(windows) {
        return Err("Updating from a zip only works in the Windows app.".into());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("The app's folder can't be found.")?.to_path_buf();
    Ok((dir, exe))
}

/// Unpack, save, lock, and end the app; the copy does the rest. An error
/// means that nothing was changed and the vault is still open.
fn install(app: &AppHandle, inner: &Inner, source: &Source, stop: &AtomicBool) -> Result<(), String> {
    let (dir, exe) = own_folder()?;
    let mut t = throttle::Throttle::new();
    let (lock, plan) = prepare(&dir, source, &exe, stop, &mut |done, total| {
        if t.ready(done == total) {
            let _ = app.emit("update-progress", Progress { done, total });
        }
    })?;
    let ready = || -> Result<(), String> {
        let open = inner.session.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(s) = open
            && s.is_dirty()
        {
            s.save().map_err(|e| format!("Your last changes couldn't be saved, so nothing was installed: {e}"))?;
        }
        if stop.load(Ordering::SeqCst) {
            return Err(zip::STOPPED.into());
        }
        disk(Duration::from_secs(5), |d| d.write_plan(&dir, &plan)).map_err(|e| format!("The app can't write into its own folder: {e}"))?;
        start_copy(&dir).map_err(|e| format!("Windows didn't let the update start ({e})."))
    };
    if let Err(e) = ready() {
        disk(Duration::from_secs(5), |d| swap::discard(&dir, d));
        return Err(e);
    }
    *HELD.lock().unwrap_or_else(|e| e.into_inner()) = Some(lock);
    diaglog::note(&format!("update: {:?} from build {} to {}, {} parts unpacked; closing to swap them in", plan.kind, number(plan.from), number(plan.to), plan.units.len()));
    // The copy is waiting: whatever hangs while closing, this process ends.
    std::thread::spawn(|| {
        std::thread::sleep(END_AFTER);
        diaglog::note("update: closing took too long, ending");
        std::process::exit(0);
    });
    lock_now(app, inner, LockReason::Manual);
    let (app, config_dir) = (app.clone(), inner.config_dir.clone());
    std::thread::spawn(move || {
        // The window says "starting again" first.
        std::thread::sleep(Duration::from_millis(600));
        // It comes back where it was.
        crate::windowstate::save_now(&app, &config_dir);
        app.exit(0);
    });
    Ok(())
}

fn number(v: Version) -> String {
    v.build.map_or("?".into(), |b| b.to_string())
}

/// Start `swap.exe`; it outlives this process on purpose.
#[allow(clippy::zombie_processes)]
fn start_copy(app: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        // (Not from inside `update-files`: that folder has to go afterwards.)
        let r = std::process::Command::new(work(app).join(HELPER)).current_dir(app).env(AFTER, std::process::id().to_string()).spawn();
        match r {
            Ok(_) => return Ok(()),
            // A virus scanner still reading the new file.
            Err(_) if tries < 10 => std::thread::sleep(Duration::from_millis(300)),
            Err(e) => return Err(e),
        }
        tries += 1;
    }
}

// ---- the copy at work ----------------------------------------------------------------------------

/// Wait until a process has ended. False: it is still there.
#[cfg(windows)]
fn wait_for_end(pid: u32, most: Duration) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    // SAFETY: plain calls with a handle that is checked, used and closed here.
    unsafe {
        let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if h.is_null() {
            return true; // it has ended already
        }
        let r = WaitForSingleObject(h, most.as_millis() as u32);
        CloseHandle(h);
        r == WAIT_OBJECT_0
    }
}

#[cfg(not(windows))]
fn wait_for_end(pid: u32, most: Duration) -> bool {
    let end = Instant::now() + most;
    while Path::new(&format!("/proc/{pid}")).exists() {
        if Instant::now() > end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

/// `swap.exe`: wait for the app to end, swap, start the app. It always comes to an end.
fn work_as_copy(app: &Path) {
    let gone = std::env::var(AFTER).ok().and_then(|p| p.parse().ok()).is_none_or(|pid| wait_for_end(pid, APP_ENDS));
    let end = Instant::now() + Duration::from_secs(10);
    let lock = loop {
        match take_lock(app) {
            Ok(Some(f)) => break f,
            // Another window of the app was faster: it has tidied up, and it is open.
            _ if Instant::now() > end => return,
            _ => std::thread::sleep(Duration::from_millis(200)),
        }
    };
    let Some(mut plan) = swap::read_plan(app) else { return };
    disk(PATIENCE, |d| {
        if gone {
            swap::swap(app, &mut plan, d);
        }
        // (Not gone: the plan stays "ready", and the app takes it back when it starts.)
        drop(lock);
        if !runs(start_app(app)) && plan.state == swap::State::Done && plan.has_app() {
            let why = "The new version didn't start, so the one from before is back.".to_string();
            if swap::bring_back(app, &mut plan, why, d).is_ok() {
                let _ = start_app(app);
            }
        }
    });
}

#[allow(clippy::zombie_processes)] // the app outlives this process on purpose
fn start_app(app: &Path) -> std::io::Result<std::process::Child> {
    std::process::Command::new(app.join(APP_EXE))
        .current_dir(app)
        .env_remove(AFTER)
        // Set by the app for its own web engine (engine.rs); the new one decides for itself.
        .env_remove("WEBVIEW2_BROWSER_EXECUTABLE_FOLDER")
        .env_remove("WEBVIEW2_USER_DATA_FOLDER")
        .spawn()
}

/// Whether the app started and didn't fall over in its first seconds.
fn runs(child: std::io::Result<std::process::Child>) -> bool {
    let Ok(mut c) = child else { return false };
    let end = Instant::now() + Duration::from_secs(6);
    while Instant::now() < end {
        if let Ok(Some(status)) = c.try_wait() {
            return status.success();
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    true
}

// ---- at the start of the app ----------------------------------------------------------------------

/// What the window says about an update after the start.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct News {
    ok: bool,
    text: String,
}

static NEWS: Mutex<Option<News>> = Mutex::new(None);
static TOLD: AtomicBool = AtomicBool::new(false);
static OUTCOME: Mutex<Option<Outcome>> = Mutex::new(None);

/// The very first thing the program does. True: this process has nothing more to do.
pub fn at_start() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let Some(dir) = exe.parent() else { return false };
    if dir.file_name().is_some_and(|n| n == swap::WORK) {
        if let Some(app) = dir.parent() {
            work_as_copy(app);
        }
        return true;
    }
    if !work(dir).is_dir() {
        return false;
    }
    let lock = match take_lock(dir) {
        Ok(f @ Some(_)) => f,
        // The copy is swapping files right now and starts the app when it is
        // done. (Without a plan another window is only unpacking.)
        Ok(None) => return swap::read_plan(dir).is_some_and(|p| matches!(p.state, swap::State::Ready | swap::State::Swapping)),
        Err(_) => None,
    };
    let outcome = disk(Duration::from_secs(10), |d| swap::settle(dir, d));
    drop(lock);
    *OUTCOME.lock().unwrap_or_else(|e| e.into_inner()) = outcome;
    // The copy that started this one still runs for a few seconds: then it can be deleted.
    let dir = dir.to_path_buf();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(12));
        if work(&dir).is_dir()
            && let Ok(Some(lock)) = take_lock(&dir)
            && swap::read_plan(&dir).is_none()
            && !work(&dir).join("old").exists()
        {
            disk(Duration::from_secs(5), |d| swap::discard(&dir, d));
            drop(lock);
            let _ = fs::remove_dir(work(&dir));
        }
    });
    false
}

/// What is remembered about "MediaVault (previous).exe" (`update.json` next to the settings).
#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
struct Kept {
    previous: Version,
}

const KEPT_FILE: &str = "update.json";

fn kept(config_dir: &Path) -> Kept {
    fs::read(config_dir.join(KEPT_FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// The log and the settings' folder are there: write down what happened, and keep it for the window.
pub fn started(config_dir: &Path) {
    let Some(o) = OUTCOME.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    let (how, plan) = match &o {
        Outcome::Installed(p) => ("installed", p),
        Outcome::Undone(p) => ("not installed, everything is as before", p),
        Outcome::Stuck(p) => ("stopped half way, and not everything could be put back yet", p),
    };
    diaglog::note(&format!("update: {how} ({:?}, build {} to {}){}", plan.kind, number(plan.from), number(plan.to), plan.why.as_ref().map(|w| format!(": {w}")).unwrap_or_default()));
    if plan.kept
        && let Ok(json) = serde_json::to_vec(&Kept { previous: plan.from })
    {
        let _ = fs::write(config_dir.join(KEPT_FILE), json);
    }
    if !stale(&o, running().build) {
        *NEWS.lock().unwrap_or_else(|e| e.into_inner()) = Some(news(&o));
    }
}

/// An update to a build from before there was this way of updating was never
/// told about: by now another one runs (unzipped by hand).
fn stale(o: &Outcome, now: Option<u32>) -> bool {
    matches!(o, Outcome::Installed(p) if p.kind == Kind::App && now.is_some() && p.to.build != now)
}

fn news(o: &Outcome) -> News {
    let text = match o {
        Outcome::Installed(p) => match (p.kind, p.to.build, p.from.build) {
            (Kind::Parts, ..) => format!("Installed: {}.", p.what.join(", ")),
            (Kind::Back, Some(b), Some(a)) if a == b => format!("This is build {b} again."),
            (Kind::Back, Some(b), _) => format!("This is build {b} again. The other one is kept too (Settings → About)."),
            (Kind::Back, None, _) => "The version from before is back. The other one is kept too (Settings → About).".into(),
            (Kind::App, Some(b), Some(a)) if a != b => format!("Updated: this is build {b} now (it was {a})."),
            (Kind::App, Some(b), _) => format!("Installed: this is build {b}."),
            (Kind::App, None, _) => "The other version is installed.".into(),
        },
        // It was in, and gave way again: files beside MediaVault.exe may be the new ones.
        Outcome::Undone(p) if p.kept => p.why.clone().unwrap_or_default(),
        Outcome::Undone(p) => format!("The update was not installed, and nothing was changed. {}", p.why.as_deref().unwrap_or_default()).trim_end().to_string(),
        Outcome::Stuck(_) => "An update stopped half way, and a few files couldn't be put back yet. Close every Media Vault window and start it again.".into(),
    };
    News { ok: matches!(o, Outcome::Installed(_)), text }
}

// ---- commands ---------------------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Previous {
    build: Option<u32>,
    /// It may not open vaults this version has opened.
    old_library: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    /// This version's number (None: not made by the release workflow).
    build: Option<u32>,
    /// "MediaVault (previous).exe" is there.
    previous: Option<Previous>,
    /// That file is the one running now (the newer one didn't open?).
    runs_previous: bool,
}

fn previous(app: &Path, config_dir: &Path) -> Option<Version> {
    app.join(PREVIOUS_EXE).is_file().then(|| kept(config_dir).previous)
}

/// Settings → About: which version this is, and whether the one before is still there.
#[tauri::command]
pub fn update_status(state: State<'_, Shared>) -> UpdateStatus {
    let now = running();
    let exe = std::env::current_exe().unwrap_or_default();
    let runs_previous = exe.file_name().is_some_and(|n| n.eq_ignore_ascii_case(PREVIOUS_EXE));
    let before = if runs_previous { Some(now) } else { exe.parent().and_then(|d| previous(d, &state.config_dir)) };
    UpdateStatus {
        build: now.build,
        runs_previous,
        // (The same build twice, after one that didn't start: nothing to go back to.)
        previous: before.filter(|v| runs_previous || v.build.is_none() || v.build != now.build).map(|v| Previous { build: v.build, old_library: v.library.is_none_or(|l| l < LIBRARY) }),
    }
}

/// What became of an update, once after the start.
#[tauri::command]
pub fn update_news() -> Option<News> {
    let n = NEWS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    n.filter(|_| !TOLD.swap(true, Ordering::SeqCst))
}

/// Look into a zip: what it is, or why it can't be used. Writes nothing.
#[tauri::command]
pub async fn update_look(path: String) -> Result<UpdateInfo, String> {
    blocking(move || {
        let path = PathBuf::from(path);
        let mut f = File::open(&path).map_err(|e| format!("Couldn't open the zip: {e}"))?;
        Ok(info(&path, &look(&mut f)?))
    })
    .await
}

/// Install a zip (`path`), or go back to the version before (no path). When it
/// returns without an error, the app is about to close and start again.
/// Progress: "update-progress"; `cancel_task("update")` stops the unpacking.
#[tauri::command]
pub async fn update_install(app: AppHandle, state: State<'_, Shared>, path: Option<String>) -> Result<(), String> {
    let inner = state.inner().clone();
    let stop = crate::begin_task(&inner, "update")?;
    blocking(move || {
        let source = match path {
            Some(p) => Source::Zip(p.into()),
            None => Source::Previous(kept(&inner.config_dir).previous),
        };
        let r = install(&app, &inner, &source, &stop);
        if let Err(e) = &r {
            // (No names from inside a zip that may not be ours.)
            diaglog::note(&format!("update: not installed: {}", if e.contains('“') { "a file can't be used" } else { e }));
            inner.tasks.lock().unwrap_or_else(|e| e.into_inner()).remove("update");
        }
        r
    })
    .await
}

/// The build check on GitHub lets the real app install its own zip
/// (MV_SELFTEST_UPDATE; "previous" = go back): after the first self-test the app installs it and
/// starts again, and the run after that gives the report. None: not finished yet.
pub fn selftest_step(app: &AppHandle, inner: &Shared, ok: bool, report: String) -> Option<(bool, String)> {
    let Some(zip) = std::env::var_os("MV_SELFTEST_UPDATE").filter(|_| ok) else { return Some((ok, report)) };
    if let Some(n) = NEWS.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return Some((n.ok, format!("{report}\nupdate: {}", n.text)));
    }
    let source = if zip == "previous" { Source::Previous(kept(&inner.config_dir).previous) } else { Source::Zip(zip.into()) };
    let (app, inner) = (app.clone(), inner.clone());
    std::thread::spawn(move || {
        if let Err(e) = install(&app, &inner, &source, &AtomicBool::new(false)) {
            std::process::exit(selftest::finish(false, &format!("{report}\nupdate: {e}")));
        }
    });
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Just enough of a Windows program named `product`.
    fn exe(product: &str, text: &str) -> Vec<u8> {
        let mut b = vec![0u8; 0x200];
        b[..2].copy_from_slice(b"MZ");
        b[0x3c] = 0x80;
        b[0x80..0x84].copy_from_slice(b"PE\0\0");
        b[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
        b[0x80 + 22] = 0x22;
        b[0x80 + 24..0x80 + 26].copy_from_slice(&0x20bu16.to_le_bytes());
        b[0x80 + 24 + 68] = 2;
        // As in a version resource: the name, padding to four bytes, the value.
        for s in ["FileVersion\0", "0.1.0\0", "ProductName\0", "\0", product, "\0\0"] {
            b.extend(s.encode_utf16().flat_map(u16::to_le_bytes));
        }
        b.extend(text.as_bytes());
        b
    }

    fn put_zip(dir: &Path, files: &[(&str, &[u8], bool)]) -> PathBuf {
        let p = dir.join("MediaVault-app-windows.zip");
        fs::write(&p, zip::make(files)).unwrap();
        p
    }

    fn look_at(files: &[(&str, &[u8], bool)]) -> Result<Contents, String> {
        let t = tempfile::tempdir().unwrap();
        look(&mut File::open(put_zip(t.path(), files)).unwrap())
    }

    #[test]
    fn says_what_is_in_a_download() {
        let e = exe("Media Vault", "new");
        let app = look_at(&[
            ("MediaVault/", b"", false),
            ("MediaVault/MediaVault.exe", &e, true),
            ("MediaVault/vault-export.exe", b"MZ", true),
            ("MediaVault/FORMAT.md", b"#", false),
            ("MediaVault/README.txt", b"r", false),
            ("MediaVault/reference_decrypt.py", b"p", false),
            ("MediaVault/build.txt", b"build 118\r\nlibrary 22\r\nsomething else\r\n", false),
        ])
        .unwrap();
        assert!(app.app && !app.engine && app.files.len() == 6);
        assert_eq!(app.version, Version { build: Some(118), library: Some(22) });
        assert_eq!(app.what, ["Media Vault"]);

        let parts = look_at(&[
            ("MediaVault/tools/", b"", false),
            ("MediaVault/tools/ffmpeg.exe", b"f", false),
            ("MediaVault/tools/VERSION.txt", b"v", false),
            ("MediaVault/tools/faces/model.onnx", b"m", true),
            ("MediaVault/tools/depth-v2-small-fp16/model.onnx", b"m", true),
            ("MediaVault/tools/runtime/onnxruntime.dll", b"d", true),
            ("MediaVault/WebView2/msedgewebview2.exe", b"e", false),
            ("MediaVault/WebView2/VERSION.txt", b"143.0.1.2\r\n", false),
            ("MediaVault/WebView2/Trust Protection Lists/Mu/LICENSE", b"l", false),
        ])
        .unwrap();
        assert!(!parts.app && parts.engine);
        assert_eq!(parts.version, Version::default());
        assert_eq!(parts.what, ["Video tool (ffmpeg)", "Face recognition", "3D depth model “v2-small-fp16”", "AI runtime", "Web engine 143.0.1.2"]);
        let i = info(Path::new("x/MediaVault-faces-windows.zip"), &parts);
        assert_eq!((i.step, i.old_library, i.file.as_str()), ("parts", false, "MediaVault-faces-windows.zip"));
    }

    #[test]
    fn anything_our_releases_do_not_have_is_refused() {
        let e = exe("Media Vault", "");
        let base = |extra: &str| look_at(&[("MediaVault/MediaVault.exe", &e, true), (extra, b"x", false)]);
        assert!(base("MediaVault/README.txt").is_ok());
        for bad in [
            "MediaVault/data/config.json",
            "MediaVault/../evil.exe",
            "MediaVault/tools/../../evil.exe",
            "MediaVault/tools/../MediaVault (previous).exe",
            "MediaVault/./README.txt",
            "MediaVault//README.txt",
            "/MediaVault/README.txt",
            "C:/Windows/evil.dll",
            "MediaVault/tools/C:/evil.dll",
            "MediaVault/tools\\evil.dll",
            "MediaVault/tools/faces/evil.dll:stream",
            "MediaVault/tools/NUL",
            "MediaVault/tools/com1.txt",
            "MediaVault/tools/name.",
            "MediaVault/tools/name ",
            "MediaVault/version.dll", // Windows would load it into the app
            "MediaVault/webview2/x.dll",
            "MediaVault/update-files/plan.json",
            "evil.exe",
            "mediavault/README.txt",
        ] {
            assert!(base(bad).unwrap_err().contains("isn't part of Media Vault"), "{bad}");
        }
        assert!(base("MediaVault/mediavault.EXE").is_err());
        assert!(look_at(&[("MediaVault/tools/a/x", b"1", false), ("MediaVault/tools/A/X", b"2", false)]).unwrap_err().contains("twice"));
        assert!(look_at(&[("MediaVault/tools/a", b"1", false), ("MediaVault/tools/A/x", b"2", false)]).is_err());
        assert_eq!(look_at(&[("pictures/one.jpg", b"1", false)]).unwrap_err(), NOT_OURS);
        assert!(look_at(&[("MediaVault/", b"", false)]).unwrap_err().contains("nothing"));
        assert!(look_at(&[("MediaVault/README.txt", b"r", false)]).unwrap_err().contains("missing"));
        assert!(look_at(&[("MediaVault/WebView2/x.dll", b"r", false)]).unwrap_err().contains("complete"));
    }

    #[test]
    fn only_a_media_vault_program_passes() {
        assert_eq!(our_program(&exe("Media Vault", "")), Ok(()));
        for (other, why) in [(exe("Media Vaults", ""), "isn't Media Vault"), (exe("Something", "Media Vault"), "isn't Media Vault"), (b"MZ".to_vec(), "Windows"), (b"#!/bin/sh".to_vec(), "Windows")] {
            assert!(our_program(&other).unwrap_err().contains(why));
        }
        // 32-bit, a DLL, a console program.
        for (at, v) in [(0x84, 0x4c), (0x80 + 23, 0x20), (0x80 + 24 + 68, 3)] {
            let mut b = exe("Media Vault", "");
            b[at] = v;
            assert!(our_program(&b).unwrap_err().contains("Windows"));
        }
        let mut b = exe("Media Vault", "");
        b[0x3c..0x40].copy_from_slice(&[0xff; 4]);
        assert!(our_program(&b).is_err());
    }

    #[test]
    fn knows_newer_from_older() {
        assert_eq!(step(Some(117), Some(118)), "newer");
        assert_eq!(step(Some(117), Some(117)), "same");
        assert_eq!(step(Some(117), Some(116)), "older");
        assert_eq!(step(Some(117), None), "older");
        assert_eq!(step(None, Some(118)), "unknown");
        assert_eq!(read_version("build x\nlibrary\n"), Version::default());
    }

    fn folder(dir: &Path) -> PathBuf {
        let app = dir.join("MediaVault");
        fs::create_dir_all(app.join("data")).unwrap();
        fs::create_dir_all(app.join("tools")).unwrap();
        fs::write(app.join(APP_EXE), exe("Media Vault", "old")).unwrap();
        fs::write(app.join("tools/ffmpeg.exe"), "old").unwrap();
        fs::write(app.join("data/config.json"), "settings").unwrap();
        app
    }

    #[test]
    fn a_zip_goes_in_and_back_out() {
        let t = tempfile::tempdir().unwrap();
        let app = folder(t.path());
        let (old, new) = (exe("Media Vault", "old"), exe("Media Vault", "new"));
        let zip = put_zip(
            t.path(),
            &[("MediaVault/MediaVault.exe", &new, true), ("MediaVault/build.txt", b"build 9\nlibrary 1\n", false), ("MediaVault/tools/ffmpeg.exe", b"newer", true), ("MediaVault/WebView2/msedgewebview2.exe", b"e", false)],
        );
        let mut told = (0, 0);
        let (lock, mut plan) = prepare(&app, &Source::Zip(zip), &app.join(APP_EXE), &AtomicBool::new(false), &mut |d, t| told = (d, t)).unwrap();
        assert!(told.0 == told.1 && told.1 > new.len() as u64);
        assert_eq!((plan.kind, plan.to.build, plan.units.len()), (Kind::App, Some(9), 4));
        assert!(plan.units.iter().any(|u| u.path == ENGINE && u.dir));
        // Nothing in use was touched, and nobody else can start now.
        assert!(fs::read(app.join(APP_EXE)).unwrap() == old);
        assert!(take_lock(&app).unwrap().is_none());
        disk(Duration::ZERO, |d| {
            d.write_plan(&app, &plan).unwrap();
            swap::swap(&app, &mut plan, d);
        });
        drop(lock);
        assert!(fs::read(app.join(APP_EXE)).unwrap() == new && fs::read(app.join(PREVIOUS_EXE)).unwrap() == old);
        assert_eq!(fs::read_to_string(app.join("tools/ffmpeg.exe")).unwrap(), "newer");
        assert_eq!(fs::read_to_string(app.join("data/config.json")).unwrap(), "settings");
        // Not before the last one is told and cleared away.
        let again = prepare(&app, &Source::Previous(plan.from), &app.join(APP_EXE), &AtomicBool::new(false), &mut |_, _| {});
        assert!(again.unwrap_err().contains("isn't finished"));
        assert!(disk(Duration::ZERO, |d| swap::settle(&app, d)).is_some_and(|o| news(&o).ok));

        // And back: the two change places.
        let (lock, mut plan) = prepare(&app, &Source::Previous(plan.from), &app.join(APP_EXE), &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        disk(Duration::ZERO, |d| {
            d.write_plan(&app, &plan).unwrap();
            swap::swap(&app, &mut plan, d);
            swap::settle(&app, d);
        });
        drop(lock);
        assert!(fs::read(app.join(APP_EXE)).unwrap() == old && fs::read(app.join(PREVIOUS_EXE)).unwrap() == new);
        assert!(!work(&app).exists());
    }

    #[test]
    fn a_bad_download_or_a_stop_leaves_nothing_behind() {
        let t = tempfile::tempdir().unwrap();
        let app = folder(t.path());
        let list = |d: &Path| {
            let mut v: Vec<_> = fs::read_dir(d).unwrap().flatten().map(|e| e.file_name()).collect();
            v.sort();
            v
        };
        let before = list(&app);
        let e = exe("Media Vault", "new");
        let mut bytes = zip::make(&[("MediaVault/MediaVault.exe", &e, true), ("MediaVault/vault-export.exe", &[5u8; 300], false)]);
        let zip = t.path().join("a.zip");
        fs::write(&zip, &bytes).unwrap();
        let go = |stop: bool| prepare(&app, &Source::Zip(zip.clone()), &app.join(APP_EXE), &AtomicBool::new(stop), &mut |_, _| {}).map(|_| ()).unwrap_err();
        assert_eq!(go(true), zip::STOPPED);
        assert_eq!(list(&app), before);
        // One byte of the second file is wrong: found while unpacking.
        let at = bytes.windows(50).position(|w| w == [5u8; 50]).unwrap();
        bytes[at + 20] = 6;
        fs::write(&zip, &bytes).unwrap();
        assert!(go(false).contains("damaged"));
        assert_eq!(list(&app), before);
        // No room on the drive.
        bytes[at + 20] = 5;
        fs::write(&zip, &bytes).unwrap();
        {
            let _turn = diskspace::TEST_TURN.lock().unwrap_or_else(|e| e.into_inner());
            diskspace::set_test_free(&app, Some(1_000_000));
            let r = go(false);
            diskspace::set_test_free(&app, None);
            assert!(r.contains("enough room"), "{r}");
        }
        assert_eq!(list(&app), before);
    }

    #[test]
    fn says_what_became_of_it() {
        let v = |b| Version { build: b, library: None };
        let p = |kind, from, to| Plan { state: swap::State::Done, kind, units: vec![], what: vec!["Face recognition".into(), "AI upscaler".into()], from: v(from), to: v(to), why: Some("Because.".into()), kept: kind != Kind::Parts };
        assert_eq!(news(&Outcome::Installed(p(Kind::App, Some(117), Some(118)))).text, "Updated: this is build 118 now (it was 117).");
        assert_eq!(news(&Outcome::Installed(p(Kind::Parts, None, None))).text, "Installed: Face recognition, AI upscaler.");
        assert_eq!(news(&Outcome::Undone(p(Kind::Parts, None, None))), News { ok: false, text: "The update was not installed, and nothing was changed. Because.".into() });
        assert_eq!(news(&Outcome::Undone(p(Kind::App, None, None))), News { ok: false, text: "Because.".into() });
        assert_eq!(news(&Outcome::Installed(p(Kind::Back, Some(117), Some(117)))).text, "This is build 117 again.");
        // Installed by this one, told by the next one that knows how.
        let o = Outcome::Installed(p(Kind::App, Some(118), None));
        assert!(stale(&o, Some(119)) && !stale(&o, None));
        assert!(!stale(&Outcome::Installed(p(Kind::App, Some(117), Some(118))), Some(118)));
        // The version that was kept is remembered for "Go back".
        let t = tempfile::tempdir().unwrap();
        assert_eq!(kept(t.path()), Kept::default());
        *OUTCOME.lock().unwrap() = Some(Outcome::Installed(p(Kind::App, Some(117), running().build)));
        started(t.path());
        assert_eq!(kept(t.path()).previous.build, Some(117));
        assert!(previous(t.path(), t.path()).is_none(), "only when the file is there");
        assert!(update_news().is_some_and(|n| n.ok));
        assert_eq!(update_news(), None, "told once");
    }

    #[test]
    fn waits_for_a_process_to_end() {
        let mut c = std::process::Command::new(if cfg!(windows) { "ping" } else { "sleep" })
            .args(if cfg!(windows) { &["-n", "30", "127.0.0.1"][..] } else { &["30"][..] })
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        assert!(!wait_for_end(c.id(), Duration::from_millis(100)), "still running");
        c.kill().unwrap();
        c.wait().unwrap();
        assert!(wait_for_end(c.id(), Duration::from_secs(5)));
    }
}
