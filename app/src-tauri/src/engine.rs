//! The built-in web engine. The full package ships its own copy of
//! Microsoft's WebView2 engine in a `WebView2` folder next to the app, so a
//! Windows update can't change how the app plays things. When that folder is
//! there (and the setting is on) the app uses it; otherwise the engine that
//! comes with Windows.
//!
//! Safety net: a marker file is written before the window starts and removed
//! once the window reports in. If the marker is still there on the next start,
//! the built-in engine is skipped and the window says so.
//!
//! Privacy: the engine is a whole browser, with a browser's habits. Here it
//! is told not to remember typed text (names of folders and people), not to
//! download parts or updates of its own, and not to send crash reports; what
//! it had kept of those is deleted before the window opens.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;

const MARKER: &str = "engine-starting";
/// The shipped engine's profile folder, next to the settings.
const PROFILE: &str = "webview-builtin";

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EngineInfo {
    /// "builtin" (using the shipped engine), "system" (using Windows' own)
    /// or "fallback" (the shipped engine failed last time, so Windows' own).
    pub mode: String,
    /// A shipped engine is present next to the app.
    pub available: bool,
    /// Its version (the folder name it was copied from), if known.
    pub version: Option<String>,
    /// The app's own build number, for Settings → About ("117"; "dev" when it isn't a release).
    pub build: String,
}

impl EngineInfo {
    fn new(mode: &str, available: bool, version: Option<String>) -> EngineInfo {
        EngineInfo { mode: mode.into(), available, version, build: crate::diaglog::build().into() }
    }
}

pub fn engine_dir() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.join("WebView2");
    dir.join("msedgewebview2.exe").is_file().then_some(dir)
}

fn version_of(dir: &Path) -> Option<String> {
    std::fs::read_to_string(dir.join("VERSION.txt")).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Decide before any window exists. Sets the WebView2 environment variables
/// when the shipped engine is used.
pub fn prepare(config_dir: &Path, enabled: bool) -> EngineInfo {
    let Some(dir) = engine_dir() else {
        return EngineInfo::new("system", false, None);
    };
    let version = version_of(&dir);
    let marker = config_dir.join(MARKER);
    if !enabled {
        return EngineInfo::new("system", true, version);
    }
    if marker.exists() {
        return EngineInfo::new("fallback", true, version);
    }
    let _ = std::fs::write(&marker, b"1");
    // SAFETY: called at start-up before any other thread exists.
    unsafe {
        std::env::set_var("WEBVIEW2_BROWSER_EXECUTABLE_FOLDER", &dir);
        // A separate profile folder: one engine version's profile may not open in another.
        std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", config_dir.join(PROFILE));
    }
    EngineInfo::new("builtin", true, version)
}

/// The window is up: the shipped engine works.
pub fn started(config_dir: &Path, info: &EngineInfo) {
    if info.mode == "builtin" {
        let _ = std::fs::remove_file(config_dir.join(MARKER));
    }
    let _ = std::fs::remove_file(config_dir.join(PRIVATE_MARKER));
}

/// Try the shipped engine again on the next start.
pub fn retry(config_dir: &Path) {
    let _ = std::fs::remove_file(config_dir.join(MARKER));
}

// ---- keeping nothing on the disk (Settings → Security) -------------------------------------------
//
// The window is then an InPrivate one: the engine has its caches, and what
// it moves aside when memory is short, in memory only. The app's own store
// for the window's small switches is config.json (switches.ts), so nothing is
// lost by it. As with the shipped engine, a marker tells the next start when
// the window never came up this way; then it is opened as usual.

/// Written before such a window is opened, removed when it is up.
const PRIVATE_MARKER: &str = "engine-private-starting";
/// What the ordinary window had left on the disk was deleted.
const PRIVATE_CLEARED: &str = "engine-private-cleared";

static PRIVATE: Mutex<Option<bool>> = Mutex::new(None);

fn set_private(v: Option<bool>) {
    *PRIVATE.lock().unwrap_or_else(|e| e.into_inner()) = v;
}

pub fn private_now() -> Option<bool> {
    *PRIVATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The switch was just turned on: tried again, also after it didn't work.
pub fn private_again(config_dir: &Path) {
    let _ = std::fs::remove_file(config_dir.join(PRIVATE_MARKER));
}

/// Before [`prepare`], and before any engine runs: whether the window is to be
/// opened that way. `alone`: no other copy of the app has the profile open.
pub fn prepare_private(config_dir: &Path, wanted: bool, alone: bool, profiles: &[PathBuf]) {
    let (marker, cleared) = (config_dir.join(PRIVATE_MARKER), config_dir.join(PRIVATE_CLEARED));
    if !wanted {
        // (An ordinary window leaves things behind again.)
        let _ = std::fs::remove_file(&cleared);
        return set_private(None);
    }
    if marker.exists() {
        // It is this that didn't work, not the shipped engine.
        retry(config_dir);
        return set_private(Some(false));
    }
    let _ = std::fs::write(&marker, b"1");
    if alone && !cleared.exists() && clear_leftovers(profiles) {
        let _ = std::fs::write(&cleared, b"1");
    }
    set_private(Some(true));
}

/// Where an ordinary window keeps copies of what it showed or worked out:
/// caches only, all of which it can do without. The settings of the profile
/// and its small store (an older build may need it) stay.
const CACHES: [&str; 9] = [
    "Default/blob_storage",
    "Default/Cache",
    "Default/Code Cache",
    "Default/GPUCache",
    "Default/DawnGraphiteCache",
    "Default/DawnWebGPUCache",
    "GrShaderCache",
    "GraphiteDawnCache",
    "ShaderCache",
];

/// Delete them. Each folder gets another name first, which Windows refuses
/// while anything in it is open: an engine that is still closing (or runs)
/// keeps its files whole. False: some are left for the next start.
fn clear_leftovers(profiles: &[PathBuf]) -> bool {
    let mut all = true;
    for p in profiles {
        for c in CACHES {
            let dir = p.join("EBWebView").join(c);
            let going = dir.with_file_name(format!("{}.going", dir.file_name().unwrap_or_default().to_string_lossy()));
            if going.exists() && std::fs::remove_dir_all(&going).is_err() {
                all = false;
                continue;
            }
            if !dir.is_dir() {
                continue;
            }
            all &= std::fs::rename(&dir, &going).is_ok() && std::fs::remove_dir_all(&going).is_ok();
        }
    }
    crate::diaglog::note(if all { "web engine: what it had kept on the disk is deleted" } else { "web engine: some of what it had kept on the disk is still in use (tried again next time)" });
    all
}

// ---- what the engine kept on disk --------------------------------------------------------------

/// The places the engine keeps a profile: the shipped one's, and the folder
/// Windows' own engine uses (%LOCALAPPDATA%\app.mediavault.desktop).
pub fn profiles(config_dir: &Path) -> Vec<PathBuf> {
    let mut v = vec![config_dir.join(PROFILE)];
    if cfg!(windows)
        && let Some(local) = std::env::var_os("LOCALAPPDATA")
    {
        v.push(PathBuf::from(local).join("app.mediavault.desktop"));
    }
    v
}

/// The engine's store of typed text (form suggestions): one SQLite file and its helpers.
const FORM_DATA: [&str; 4] = ["Web Data", "Web Data-journal", "Web Data-wal", "Web Data-shm"];
/// Written once the typed text is gone; from then on nothing new is remembered.
const FORM_MARKER: &str = "typed-text-forgotten";

/// Older builds let the engine remember what was typed into the app's name
/// boxes (folders, people, tags, vaults), unencrypted. That store is deleted
/// once, before the window opens: only those files, nothing else of the
/// profile. If one couldn't be deleted (the engine is still closing from
/// last time), it is tried again at the next start.
pub fn forget_typed_text(config_dir: &Path, profiles: &[PathBuf]) {
    let marker = config_dir.join(FORM_MARKER);
    if marker.exists() {
        return;
    }
    let (mut gone, mut left) = (0, 0);
    for p in profiles {
        for f in FORM_DATA {
            let file = p.join("EBWebView").join("Default").join(f);
            if !file.is_file() {
                continue;
            }
            match std::fs::remove_file(&file) {
                Ok(()) => gone += 1,
                Err(_) => left += 1,
            }
        }
    }
    if left == 0 {
        let _ = std::fs::write(&marker, b"1");
    }
    if gone + left > 0 {
        crate::diaglog::note(&format!("typed text the web engine had kept: {gone} files deleted, {left} still in use (tried again next time)"));
    }
}

/// Crash dumps of the engine's processes can hold pieces of the pictures that
/// were on screen: deleted at every start, and soon after a crash (crashguard.rs).
pub fn delete_crash_dumps(profiles: &[PathBuf]) -> usize {
    let mut n = 0;
    for p in profiles {
        let Ok(dir) = std::fs::read_dir(p.join("EBWebView").join("Crashpad").join("reports")) else { continue };
        for f in dir.flatten() {
            if f.file_type().is_ok_and(|t| t.is_file()) && std::fs::remove_file(f.path()).is_ok() {
                n += 1;
            }
        }
    }
    if n > 0 {
        crate::diaglog::note(&format!("{n} crash dumps of the web engine deleted"));
    }
    n
}

/// Short of memory, the engine moves parts of what the page holds (pictures
/// being shown) into files of its own, and takes them away when it closes.
/// What a hard end left of them goes before it starts again.
pub fn delete_blob_files(profiles: &[PathBuf]) {
    for p in profiles {
        let dir = p.join("EBWebView").join("Default").join("blob_storage");
        if dir.is_dir() && std::fs::remove_dir_all(&dir).is_err() {
            crate::diaglog::note("the web engine's files for big pictures couldn't be deleted (tried again next time)");
        }
    }
}

// ---- opening the window -------------------------------------------------------------------------

/// Opens the main window (tauri.conf.json describes it; `create: false` there,
/// because crash reports can only be switched off while the engine is started).
/// Should that fail, the window is opened the ordinary way, with the same arguments.
pub fn open_window(app: &tauri::AppHandle) -> tauri::Result<()> {
    if private_now() == Some(true) {
        match open_windows(app, true) {
            Ok(()) => return Ok(()),
            Err(e) => {
                crate::diaglog::note(&format!("web engine: it can't be opened so that it keeps nothing on the disk ({e}); opened as usual"));
                set_private(Some(false));
            }
        }
    }
    open_windows(app, false)
}

fn open_windows(app: &tauri::AppHandle, private: bool) -> tauri::Result<()> {
    let windows = app.config().app.windows.clone();
    for w in windows.iter().filter(|w| !w.create) {
        let b = tauri::WebviewWindowBuilder::from_config(app, w)?;
        #[cfg(windows)]
        let b = match private_engine(app, w.additional_browser_args.as_deref().unwrap_or_default()) {
            Ok(env) => {
                crate::diaglog::note("web engine: crash reports are off");
                b.with_environment(env)
            }
            Err(e) => {
                crate::diaglog::note(&format!("web engine: couldn't switch its crash reports off ({e})"));
                b
            }
        };
        b.incognito(private).build()?;
    }
    Ok(())
}

/// The engine, started as wry starts it (the same arguments, language and
/// profile folder; wry 0.57 webview2/mod.rs `create_environment`), and with its
/// crash reports to Microsoft off.
#[cfg(windows)]
fn private_engine(app: &tauri::AppHandle, args: &str) -> Result<webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment, String> {
    use tauri::Manager;
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::{CoreWebView2EnvironmentOptions, CreateCoreWebView2EnvironmentCompletedHandler};
    use windows::Win32::Foundation::{E_POINTER, E_UNEXPECTED};
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
    use windows::Win32::Globalization::{GetUserDefaultUILanguage, LCIDToLocaleName, LOCALE_ALLOW_NEUTRAL_NAMES, MAX_LOCALE_NAME};
    use windows::core::{HSTRING, PCWSTR};

    // (The WEBVIEW2_USER_DATA_FOLDER set in `prepare` goes before this one.)
    let profile = app.path().app_local_data_dir().map_err(|e| e.to_string())?;
    let profile = HSTRING::from(profile.as_path());
    let options = CoreWebView2EnvironmentOptions::default();
    let (tx, rx) = std::sync::mpsc::channel();
    // SAFETY: the calls wry itself makes to start the engine, on the window's thread;
    // the strings live until the call returns.
    unsafe {
        // (Already done on this thread: fine too.)
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        options.set_additional_browser_arguments(args.to_string());
        options.set_is_custom_crash_reporting_enabled(true);
        let mut lang = [0u16; MAX_LOCALE_NAME as usize];
        let n = LCIDToLocaleName(GetUserDefaultUILanguage() as u32, Some(&mut lang), LOCALE_ALLOW_NEUTRAL_NAMES);
        if n > 1 {
            options.set_language(String::from_utf16_lossy(&lang[..n as usize - 1]));
        }
        let done = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |error, env| {
            let r = error.and_then(|()| env.ok_or_else(|| windows::core::Error::from(E_POINTER)));
            tx.send(r).map_err(|_| windows::core::Error::from(E_UNEXPECTED))
        }));
        CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &profile, &ICoreWebView2EnvironmentOptions::from(options), &done).map_err(|e| e.to_string())?;
    }
    webview2_com::wait_with_pump(rx).map_err(|e| format!("{e:?}"))?.map_err(|e| e.to_string())
}

/// The window's engine keeps nothing typed and no passwords (besides
/// `generalAutofillEnabled: false` in tauri.conf.json), and says its version in the log.
#[cfg(windows)]
pub fn keep_nothing(win: &tauri::WebviewWindow) {
    let _ = win.with_webview(|wv| {
        use webview2_com::Microsoft::Web::WebView2::Win32::*;
        use windows::core::{Interface, PWSTR};
        // SAFETY: reads and sets properties of the live window's engine, on its own thread.
        unsafe {
            let Ok(core) = wv.controller().CoreWebView2() else { return };
            let off = core.Settings().and_then(|s| s.cast::<ICoreWebView2Settings4>()).and_then(|s| {
                s.SetIsGeneralAutofillEnabled(false)?;
                s.SetIsPasswordAutosaveEnabled(false)
            });
            if let Err(e) = off {
                crate::diaglog::note(&format!("web engine: remembering typed text couldn't be switched off ({e})"));
            }
            // Not taken on trust: an older engine opens an ordinary window without a word.
            if private_now() == Some(true) {
                let mut really = windows::core::BOOL::default();
                let asked = core.cast::<ICoreWebView2_13>().and_then(|c| c.Profile()).and_then(|p| p.IsInPrivateModeEnabled(&mut really));
                let on = asked.is_ok() && really.as_bool();
                crate::diaglog::note(if on { "web engine: keeps nothing on the disk" } else { "web engine: asked to keep nothing on the disk, but it does" });
                set_private(Some(on));
            }
            let mut v = PWSTR::null();
            if wv.environment().BrowserVersionString(&mut v).is_ok() {
                crate::diaglog::note(&format!("web engine {} is running", webview2_com::take_pwstr(v)));
            }
        }
    });
}

#[cfg(not(windows))]
pub fn keep_nothing(_win: &tauri::WebviewWindow) {}

/// The graphics cards and their memory, for the log.
pub fn graphics_cards() -> String {
    #[cfg(windows)]
    // SAFETY: plain DXGI queries; everything is released when dropped.
    unsafe {
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1};
        let mut out = Vec::new();
        if let Ok(f) = CreateDXGIFactory1::<IDXGIFactory1>() {
            for i in 0..8 {
                let Ok(a) = f.EnumAdapters1(i) else { break };
                let Ok(d) = a.GetDesc1() else { continue };
                if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                    continue;
                }
                let name = String::from_utf16_lossy(&d.Description);
                out.push(format!("{} ({} MB)", name.trim_end_matches('\0').trim(), d.DedicatedVideoMemory >> 20));
            }
        }
        if !out.is_empty() {
            return out.join(", ");
        }
    }
    "unknown".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(p: &Path) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b"x").unwrap();
    }

    #[test]
    fn typed_text_is_forgotten_once_and_nothing_else() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (t.path().join("webview-builtin"), t.path().join("other"));
        let of = |p: &Path, f: &str| p.join("EBWebView").join("Default").join(f);
        for p in [&a, &b] {
            put(&of(p, "Web Data"));
            put(&of(p, "Web Data-journal"));
            put(&of(p, "Preferences"));
            put(&of(p, "Local Storage/leveldb/000003.log"));
        }
        let all = [a.clone(), b.clone(), t.path().join("not there")];
        forget_typed_text(t.path(), &all);
        for p in [&a, &b] {
            assert!(!of(p, "Web Data").exists() && !of(p, "Web Data-journal").exists());
            assert!(of(p, "Preferences").exists() && of(p, "Local Storage/leveldb/000003.log").exists(), "the rest of the profile stays");
        }
        // Once: the (now empty) store the engine makes again is left alone.
        put(&of(&a, "Web Data"));
        forget_typed_text(t.path(), &all);
        assert!(of(&a, "Web Data").exists());
    }

    #[test]
    fn what_the_engine_moved_out_of_memory_goes_and_nothing_else() {
        let t = tempfile::tempdir().unwrap();
        let of = |f: &str| t.path().join("EBWebView").join("Default").join(f);
        put(&of("blob_storage/0b1c/3"));
        put(&of("Local Storage/leveldb/000003.log"));
        put(&of("Preferences"));
        delete_blob_files(&[t.path().to_path_buf(), t.path().join("none")]);
        assert!(!of("blob_storage").exists());
        assert!(of("Local Storage/leveldb/000003.log").exists() && of("Preferences").exists());
    }

    #[test]
    fn keeping_nothing_clears_the_caches_once_and_gives_up_when_the_window_never_came() {
        let t = tempfile::tempdir().unwrap();
        let (conf, prof) = (t.path().join("conf"), t.path().join("prof"));
        std::fs::create_dir_all(&conf).unwrap();
        let of = |f: &str| prof.join("EBWebView").join(f);
        let fill = || {
            for f in ["Default/Cache/Cache_Data/f_1", "Default/blob_storage/1/2", "ShaderCache/data", "Default/Local Storage/leveldb/3.log", "Default/Preferences"] {
                put(&of(f));
            }
        };
        let profiles = [prof.clone(), t.path().join("none")];
        fill();
        // Off (the usual): nothing is touched.
        prepare_private(&conf, false, true, &profiles);
        assert_eq!((private_now(), of("Default/Cache").exists()), (None, true));
        // Another copy may be using them: left alone, and done at the next start.
        prepare_private(&conf, true, false, &profiles);
        assert_eq!((private_now(), of("Default/Cache").exists()), (Some(true), true));
        let up = EngineInfo::new("system", false, None);
        started(&conf, &up);
        prepare_private(&conf, true, true, &profiles);
        assert!(!of("Default/Cache").exists() && !of("Default/blob_storage").exists() && !of("ShaderCache").exists());
        assert!(of("Default/Local Storage/leveldb/3.log").exists() && of("Default/Preferences").exists());
        started(&conf, &up);
        // Once.
        fill();
        prepare_private(&conf, true, true, &profiles);
        assert!(of("Default/Cache").exists());
        // The window never came up: as usual from now on, and the shipped engine isn't to blame.
        put(&conf.join(MARKER));
        prepare_private(&conf, true, true, &profiles);
        assert_eq!((private_now(), conf.join(MARKER).exists()), (Some(false), false));
        private_again(&conf);
        prepare_private(&conf, true, true, &profiles);
        assert_eq!(private_now(), Some(true));
        set_private(None);
    }

    #[test]
    fn crash_dumps_go_at_every_start() {
        let t = tempfile::tempdir().unwrap();
        let pad = t.path().join("EBWebView").join("Crashpad");
        put(&pad.join("reports").join("1.dmp"));
        put(&pad.join("reports").join("2.dmp"));
        put(&pad.join("settings.dat"));
        let p = [t.path().to_path_buf(), t.path().join("none")];
        assert_eq!(delete_crash_dumps(&p), 2);
        assert_eq!(delete_crash_dumps(&p), 0);
        assert!(pad.join("settings.dat").exists());
    }

    /// Setting our own arguments replaces the ones wry (0.57) would pass, so those are in the list too.
    #[test]
    fn the_engines_arguments_keep_wrys_own_and_stay_offline() {
        let conf: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let w = &conf["app"]["windows"][0];
        let args: Vec<&str> = w["additionalBrowserArgs"].as_str().unwrap().split(' ').collect();
        for a in [
            // wry's own.
            "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection",
            "--autoplay-policy=no-user-gesture-required",
            // No downloads, no reports.
            "--disable-component-update",
            "--disable-background-networking",
            "--disable-domain-reliability",
            "--no-pings",
            "--disable-breakpad",
        ] {
            assert!(args.contains(&a), "{a}");
        }
        assert_eq!(w["generalAutofillEnabled"], false);
        assert_eq!(w["create"], false, "engine.rs opens it");
        assert_eq!(w["label"], "main");
    }
}
