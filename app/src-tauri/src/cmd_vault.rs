//! Commands for vaults themselves: the start screen's vault list, creating
//! and opening vaults, unlocking (with the password or the recovery words),
//! setting, changing and removing the password, locking, idle time, saving
//! now, and Settings. Also the vault's storage (pack files, reclaiming space,
//! the cache and saved data, the size by month) and checking for damage.

use std::sync::atomic::Ordering;
use std::time::Instant;

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use vault_core::Vault;

use crate::activity::Activity;
use crate::config::AppConfig;
use crate::session::{Session, SessionInfo, VaultEntry};
use crate::{Inner, Shared, begin_task, blocking, install_session, read_db, sess, with_session};
use crate::{access, closing, config, growth, headercopy, integrity, library, nocapture, poorfaces, session, storage, strays, throttle};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AppStateDto {
    config: AppConfig,
    vaults: Vec<VaultEntry>,
    session: Option<SessionInfo>,
    min_password_chars: usize,
    /// Saving the open library doesn't work at the moment.
    save_trouble: Option<session::SaveTrouble>,
    /// The last changes of a vault that couldn't be saved (until read).
    unsaved: Option<closing::Unsaved>,
}

#[tauri::command]
pub(crate) async fn get_state(state: State<'_, Shared>) -> Result<AppStateDto, String> {
    let inner = state.inner().clone();
    blocking(move || {
        // (Counting the library may wait for it. The settings are read after
        // that, so they are never older than what was saved meanwhile.)
        // (Two steps: the session's own lock isn't held meanwhile, so locking never waits here.)
        let open = inner.session.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let session = open.as_ref().map(|s| s.info());
        let config = inner.config.lock().unwrap_or_else(|e| e.into_inner()).clone();
        // Sizes take a while to add up: the window asks for them afterwards (vault_sizes).
        let vaults = config
            .vaults
            .iter()
            .map(|v| session::describe_quick(&v.path))
            .collect();
        Ok(AppStateDto {
            config,
            vaults,
            save_trouble: open.as_ref().and_then(|s| s.save_trouble()),
            session,
            min_password_chars: session::MIN_PASSWORD_CHARS,
            unsaved: closing::unsaved(&inner.config_dir),
        })
    })
    .await
}

/// The size of each vault in the list (adding up their files), for the
/// start screen after it has shown the list. Vaults that aren't there: none.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct VaultSize {
    path: String,
    size_bytes: Option<u64>,
}

#[tauri::command]
pub(crate) async fn vault_sizes(state: State<'_, Shared>) -> Result<Vec<VaultSize>, String> {
    let inner = state.inner().clone();
    blocking(move || {
        let paths: Vec<String> = inner.config.lock().unwrap_or_else(|e| e.into_inner()).vaults.iter().map(|v| v.path.clone()).collect();
        Ok(paths
            .into_iter()
            .map(|path| {
                let size_bytes = session::describe(&path).size_bytes;
                VaultSize { path, size_bytes }
            })
            .collect())
    })
    .await
}

/// Not on the app's main thread: it waits for the disk. (The window sends one at a time, prefs.ts.)
#[tauri::command]
pub(crate) async fn save_config(app: AppHandle, state: State<'_, Shared>, config: AppConfig) -> Result<AppConfig, String> {
    let inner = state.inner().clone();
    let (next, new_key) = blocking(move || {
        let mut cfg = inner.config.lock().unwrap_or_else(|e| e.into_inner());
        let mut next = config.sanitized();
        next.vaults = cfg.vaults.clone(); // vault list is only changed through its own commands
        next.last_vault = cfg.last_vault.clone();
        next.remembered = cfg.remembered.clone(); // (the same: `switches_set`)
        if next.engine_private && !cfg.engine_private {
            crate::engine::private_again(&inner.config_dir);
        }
        config::save(&inner.config_dir, &next).map_err(|e| format!("Couldn't save settings: {e}"))?;
        let new_key = next.lock.panic_key != cfg.lock.panic_key;
        *cfg = next.clone();
        Ok((next, new_key))
    })
    .await?;
    // After the settings are let go of: asking for a window may wait for the main thread, which may want them.
    nocapture::apply_all(&app, next.block_capture);
    poorfaces::set_rule(&next.poor_faces); // poor faces re-sorted at once
    if new_key {
        crate::panickey::set(&app, &next.lock.panic_key);
    }
    Ok(next)
}

/// Small things the window remembers (switches.ts), a few at a time.
#[tauri::command]
pub(crate) async fn switches_set(state: State<'_, Shared>, values: std::collections::BTreeMap<String, String>) -> Result<(), String> {
    let inner = state.inner().clone();
    blocking(move || {
        let mut cfg = inner.config.lock().unwrap_or_else(|e| e.into_inner());
        let mut next = cfg.clone();
        next.remembered.extend(values.into_iter().filter(|(k, v)| config::may_remember(k, v)));
        if next.remembered != cfg.remembered {
            config::save(&inner.config_dir, &next).map_err(|e| format!("Couldn't save settings: {e}"))?;
            *cfg = next;
        }
        Ok(())
    })
    .await
}

#[tauri::command]
pub(crate) fn add_vault(state: State<'_, Shared>, path: String) -> Result<VaultEntry, String> {
    let entry = session::describe(&path);
    if entry.status != "ready" {
        return Err(format!(
            "{path} is not a Media Vault folder. Choose the folder that contains vault.json."
        ));
    }
    let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    cfg.add_vault(&path);
    config::save(&state.config_dir, &cfg).map_err(|e| e.to_string())?;
    Ok(entry)
}

#[tauri::command]
pub(crate) fn forget_vault(state: State<'_, Shared>, path: String) -> Result<(), String> {
    let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    cfg.forget_vault(&path);
    config::save(&state.config_dir, &cfg).map_err(|e| e.to_string())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Created {
    session: SessionInfo,
    words: Vec<String>,
}

#[tauri::command]
pub(crate) async fn create_vault(
    state: State<'_, Shared>,
    parent: String,
    name: String,
    // None = a vault without a password.
    password: Option<String>,
    // false = a vault without encryption (no password, ordinary files).
    encrypt: Option<bool>,
) -> Result<Created, String> {
    let inner = state.inner().clone();
    blocking(move || {
        closing::wait_for_locked();
        let (s, words) = match password {
            _ if encrypt == Some(false) => (session::create_plain(&parent, &name, inner.kdf)?, Vec::new()),
            Some(pw) => session::create(&parent, &name, &pw, inner.kdf)?,
            None => session::create_without_password(&parent, &name, inner.kdf)?,
        };
        Ok(Created {
            session: install_session(&inner, s),
            words,
        })
    })
    .await
}

/// A wrong password (or wrong recovery words) for a real vault is counted.
/// Nothing else is: a drive with an error, or a vault that is open elsewhere.
fn note_failure(path: &str, why: &str) {
    if session::was_wrong_key(why) {
        access::record_failure(std::path::Path::new(path));
    }
}

/// Unlock this vault. When the password isn't its own but another listed
/// vault's, that one is opened (and nothing counts as a wrong password).
fn unlock_or_other(inner: &Inner, path: &str, password: &str) -> Result<session::Session, String> {
    let why = match session::unlock(path, password) {
        Err(e) if session::was_wrong_key(&e) => e,
        r => return r,
    };
    let others: Vec<String> = inner.config.lock().unwrap_or_else(|e| e.into_inner()).vaults.iter().map(|v| v.path.clone()).filter(|p| !p.eq_ignore_ascii_case(path)).collect();
    match access::fits_another(&others, password) {
        Some(other) => session::unlock(&other, password)
            .map_err(|e| format!("That is the password of “{}”, which can't be opened now: {e}", session::folder_name(std::path::Path::new(&other)))),
        None => {
            note_failure(path, &why);
            Err(why)
        }
    }
}

#[tauri::command]
pub(crate) async fn unlock(
    state: State<'_, Shared>,
    path: String,
    password: String,
    // A second copy is to be a vault of its own from now on (all three ways to open).
    take_over: Option<bool>,
) -> Result<SessionInfo, String> {
    let inner = state.inner().clone();
    blocking(move || {
        closing::wait_for_locked();
        let s = match take_over {
            Some(true) => session::take_over(&path, session::Key::Password(&password)).inspect_err(|e| note_failure(&path, e))?,
            _ => unlock_or_other(&inner, &path, &password)?,
        };
        Ok(install_session(&inner, s))
    })
    .await
}

/// Open a vault that has no password (from the vault list, by hand).
#[tauri::command]
pub(crate) async fn open_vault(state: State<'_, Shared>, path: String, take_over: Option<bool>) -> Result<SessionInfo, String> {
    let inner = state.inner().clone();
    blocking(move || {
        closing::wait_for_locked();
        let s = match take_over {
            Some(true) => session::take_over(&path, session::Key::Nothing)?,
            _ => session::open_without_password(&path)?,
        };
        Ok(install_session(&inner, s))
    })
    .await
}

/// Settings → Security: are these this vault's recovery words? Nothing changes.
#[tauri::command]
pub(crate) async fn check_recovery(state: State<'_, Shared>, words: String) -> Result<bool, String> {
    let words = zeroize::Zeroizing::new(words);
    let s = sess(state.inner())?;
    blocking(move || Ok(s.vault().recovery_fits(&words))).await
}

#[tauri::command]
pub(crate) async fn unlock_with_recovery(
    state: State<'_, Shared>,
    path: String,
    words: String,
    take_over: Option<bool>,
) -> Result<SessionInfo, String> {
    let inner = state.inner().clone();
    blocking(move || {
        closing::wait_for_locked();
        let s = match take_over {
            Some(true) => session::take_over(&path, session::Key::Words(&words)),
            _ => session::unlock_with_recovery(&path, &words),
        }
        .inspect_err(|e| note_failure(&path, e))
        .map_err(|e| if e.contains("password doesn't match") { "Those words don't open this vault.".into() } else { e })?;
        Ok(install_session(&inner, s))
    })
    .await
}

/// Change vault.json. What may not have reached the drive is written again
/// with the next save, which is asked for then.
fn change_header<T>(inner: &Inner, s: &Session, f: impl FnOnce(&mut Vault) -> vault_core::Result<T>) -> Result<T, String> {
    let r = f(&mut s.vault_mut());
    if s.vault().header_is_behind() {
        s.mark_dirty();
    }
    let r = r.map_err(session::friendly)?;
    headercopy::keep(&inner.config_dir, s);
    Ok(r)
}

/// After unlocking with the recovery key: set a new password (no old one needed).
#[tauri::command]
pub(crate) async fn set_new_password(
    state: State<'_, Shared>,
    password: String,
) -> Result<SessionInfo, String> {
    let inner = state.inner().clone();
    blocking(move || {
        session::check_password(&password)?;
        with_session(&inner, |s| {
            if !s.needs_new_password() {
                return Err("Use “Change password” in Settings instead.".into());
            }
            change_header(&inner, s, |v| v.change_password(&password))?;
            s.set_needs_new_password(false);
            Ok(s.info())
        })
    })
    .await
}

#[tauri::command]
pub(crate) async fn change_password(
    state: State<'_, Shared>,
    current: String,
    password: String,
) -> Result<(), String> {
    let inner = state.inner().clone();
    blocking(move || {
        session::check_password(&password)?;
        let root = with_session(&inner, |s| Ok(s.vault().root().to_path_buf()))?;
        session::verify_password(&root, &current)?;
        with_session(&inner, |s| {
            change_header(&inner, s, |v| v.change_password(&password))
        })
    })
    .await
}

/// Remove the password (asks for the current one first). Only vault.json
/// changes: the vault then opens without asking, for anyone with the folder.
#[tauri::command]
pub(crate) async fn turn_password_off(state: State<'_, Shared>, current: String) -> Result<SessionInfo, String> {
    let inner = state.inner().clone();
    blocking(move || {
        let root = with_session(&inner, |s| {
            if !s.has_password() {
                return Err("This vault already has no password.".into());
            }
            Ok(s.vault().root().to_path_buf())
        })?;
        session::verify_password(&root, &current)?;
        with_session(&inner, |s| {
            change_header(&inner, s, |v| v.turn_password_off())?;
            s.set_needs_new_password(false);
            Ok(s.info())
        })
    })
    .await
}

/// Give a vault without a password one (the unprotected key is removed).
#[tauri::command]
pub(crate) async fn set_password(state: State<'_, Shared>, password: String) -> Result<SessionInfo, String> {
    let inner = state.inner().clone();
    blocking(move || {
        session::check_password(&password)?;
        with_session(&inner, |s| {
            if s.has_password() {
                return Err("This vault already has a password. Use “Change password” instead.".into());
            }
            change_header(&inner, s, |v| v.change_password(&password))?;
            // Idle time counts from now, not from when the vault was opened.
            *inner.activity.lock().unwrap_or_else(|e| e.into_inner()) = Activity::new(Instant::now());
            Ok(s.info())
        })
    })
    .await
}

/// New recovery words, to be shown once. Not `sure`: the drive stopped
/// answering while they were being saved, so the old ones may still count.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NewWords {
    words: Vec<String>,
    sure: bool,
}

#[tauri::command]
pub(crate) async fn reset_recovery(state: State<'_, Shared>, current: String) -> Result<NewWords, String> {
    let inner = state.inner().clone();
    blocking(move || {
        let (root, has_password) =
            with_session(&inner, |s| Ok((s.vault().root().to_path_buf(), s.has_password())))?;
        // A vault without a password has nothing to check (it opens for anyone).
        if has_password {
            session::verify_password(&root, &current)?;
        }
        with_session(&inner, |s| {
            let phrase = change_header(&inner, s, |v| v.reset_recovery())?;
            Ok(NewWords { words: phrase.words().iter().map(|w| w.to_string()).collect(), sure: !s.vault().header_is_behind() })
        })
    })
    .await
}

/// The UI calls this on mouse/keyboard use ("input") and every 10 s while
/// anything is playing ("playing").
#[tauri::command]
pub(crate) fn report_activity(state: State<'_, Shared>, kind: String) {
    let now = Instant::now();
    let mut a = state.activity.lock().unwrap_or_else(|e| e.into_inner());
    match kind.as_str() {
        "playing" => a.playing(now),
        _ => a.input(now),
    }
}

/// Ctrl+S: save everything now.
#[tauri::command]
pub(crate) async fn save_now(state: State<'_, Shared>) -> Result<(), String> {
    let s = sess(state.inner())?;
    blocking(move || if s.is_dirty() || s.save_trouble().is_some() { s.save() } else { Ok(()) }).await
}

/// The library from before the upgrade can't be kept, and the person said to go on without it.
#[tauri::command]
pub(crate) async fn save_without_way_back(state: State<'_, Shared>) -> Result<(), String> {
    let s = sess(state.inner())?;
    blocking(move || s.save_without_way_back()).await
}

#[tauri::command]
pub(crate) async fn cache_info(state: State<'_, Shared>) -> Result<storage::CacheInfo, String> {
    let s = sess(state.inner())?;
    blocking(move || storage::cache_info(&s)).await
}

#[tauri::command]
pub(crate) async fn data_info(state: State<'_, Shared>) -> Result<storage::DataInfo, String> {
    let s = sess(state.inner())?;
    blocking(move || storage::data_info(&s)).await
}

#[tauri::command]
pub(crate) async fn delete_data(state: State<'_, Shared>, what: String) -> Result<String, String> {
    let s = sess(state.inner())?;
    blocking(move || storage::delete_data(&s, &what)).await
}

/// Settings → Free up space → "Left over from smart search": the analysis
/// smart search left in the library (it no longer exists in the app).
/// Returns the bytes freed.
#[tauri::command]
pub(crate) async fn smart_data_delete(state: State<'_, Shared>) -> Result<u64, String> {
    let s = sess(state.inner())?;
    blocking(move || storage::smart_data_delete(&s)).await
}

// ---- storage ------------------------------------------------------------------------

#[tauri::command]
pub(crate) async fn storage_info(state: State<'_, Shared>) -> Result<storage::StorageInfo, String> {
    let s = sess(state.inner())?;
    blocking(move || storage::info(&s)).await
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct StorageProgress {
    task: &'static str,
    done: usize,
    total: usize,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct StorageDone {
    task: &'static str,
    ok: bool,
    message: String,
}

/// Convert separate files into packs, or reclaim space. Runs in the
/// background (never at the same time as an import) and reports progress.
#[tauri::command]
pub(crate) fn storage_task(app: AppHandle, state: State<'_, Shared>, task: String) -> Result<(), String> {
    let s = sess(&state)?;
    let inner = state.inner().clone();
    let task: &'static str = match task.as_str() {
        "convert" => "convert",
        "reclaim" => "reclaim",
        "deleteThumbs" => "deleteThumbs",
        "deletePreviews" => "deletePreviews",
        // Originals no item points to: into the folder "Recovered" (strays.rs).
        "recover" => "recover",
        "missingToTrash" => "missingToTrash",
        _ => return Err("Unknown task.".into()),
    };
    if task == "reclaim" && s.vault().packs().is_pinned() {
        return Err("The second copy is being worked on, which needs the pack files as they are. Reclaim space when that is done.".into());
    }
    // One at a time; cancel_task("storage") stops moving files into packs or
    // reclaiming space (safely, between files), as does locking the vault.
    let cancel = begin_task(&inner, "storage")?;
    std::thread::spawn(move || {
        // (Reclaiming takes the gate a round at a time, so an import can go first.)
        let _turn = (task != "reclaim").then(|| storage::take_turn(&inner.import_gate));
        let result = if s.is_closed() || cancel.load(Ordering::SeqCst) {
            Err("Stopped.".to_string())
        } else if task == "deleteThumbs" || task == "deletePreviews" {
            storage::delete_cache(&s, task == "deleteThumbs")
        } else if task == "recover" {
            let mut t = throttle::Throttle::new();
            strays::recover(&s, &cancel, &mut |done, total| {
                if t.ready(done >= total) {
                    let _ = app.emit("storage-progress", StorageProgress { task, done, total });
                }
            })
            .map(|(back, damaged)| {
                let mut m = format!("{back} {} in the folder “Recovered” now.", if back == 1 { "file is" } else { "files are" });
                if damaged > 0 {
                    m.push_str(&format!(" {damaged} can't be read and stayed where they are."));
                }
                m
            })
        } else if task == "missingToTrash" {
            strays::missing_to_trash(&s).map(|n| format!("{n} {} in the trash now.", if n == 1 { "item is" } else { "items are" }))
        } else if task == "convert" {
            let mut t = throttle::Throttle::new();
            storage::convert(&s, &mut |done, total| {
                if t.ready(done >= total) {
                    let _ = app.emit("storage-progress", StorageProgress { task, done, total });
                }
            }, &cancel)
            .and_then(|p| storage::tidied(&p))
        } else {
            let waiting = || !inner.imports.lock().unwrap_or_else(|e| e.into_inner()).is_empty();
            let _first = storage::go_first(); // the one by itself waits until this is done
            storage::reclaim_button(&s, &cancel, &inner.import_gate, &waiting).map(|r| {
                let mut m = format!(
                    "Freed {:.1} MB ({} items moved, {} pack files removed).",
                    r.reclaimed_bytes as f64 / 1e6,
                    r.moved,
                    r.packs_removed
                );
                if r.skipped_for_space > 0 {
                    m.push_str(&format!(" {} pack files were left: the drive is too full to copy them. Free some space there and try again.", r.skipped_for_space));
                }
                if r.unreadable > 0 {
                    m.push_str(&format!(" {} pack files were left as they are: a file in them can't be read. Run “Check for damage”.", r.unreadable));
                }
                if r.damaged > 0 {
                    m.push_str(&format!(" {} stored files were damaged already and were kept as they are. Run “Check for damage”.", r.damaged));
                }
                if r.bad_copies > 0 {
                    m.push_str(" Then it stopped: the drive gave back something else than was written to it. Nothing was lost (the old files stay), but have a look at that drive or its cable.");
                }
                if r.packs_left > 0 {
                    m.push_str(&format!(" {} unused pack files couldn't be deleted yet (another program has them open, e.g. OneDrive syncing); they go next time.", r.packs_left));
                }
                m
            })
        };
        inner.tasks.lock().unwrap_or_else(|e| e.into_inner()).remove("storage");
        let (ok, message) = match result {
            Ok(m) => (true, m),
            Err(e) => (false, e),
        };
        let _ = app.emit("storage-done", StorageDone { task, ok, message });
    });
    Ok(())
}

// ---- check for damage, stopping a task ----------------------------------------------------

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TaskProgress {
    task: &'static str,
    done: usize,
    total: usize,
}

/// Read every item in full to find damage. Reports "check-progress" and
/// finally "check-done" with the report. `go_on`: from where the last one
/// stopped. Imports don't wait for it: it only reads, one file at a time.
#[tauri::command]
pub(crate) fn check_damage(app: AppHandle, state: State<'_, Shared>, go_on: Option<bool>) -> Result<(), String> {
    let s = sess(&state)?;
    let inner = state.inner().clone();
    let cancel = begin_task(&inner, "check")?;
    std::thread::spawn(move || {
        let _turn = integrity::turn(true);
        let mut t = throttle::Throttle::new();
        let r = integrity::run(&s, go_on == Some(true), &cancel, &mut |done, total| {
            if t.ready(done == total) {
                let _ = app.emit("check-progress", TaskProgress { task: "check", done, total });
            }
        });
        if let Ok(r) = &r
            && !s.is_closed()
        {
            crate::away::seen(&s, r);
        }
        inner.tasks.lock().unwrap_or_else(|e| e.into_inner()).remove("check");
        let _ = app.emit("check-done", r.map_err(|e| e.to_string()));
    });
    Ok(())
}

#[tauri::command]
pub(crate) fn cancel_task(state: State<'_, Shared>, task: String) {
    if let Some(c) = state.tasks.lock().unwrap_or_else(|e| e.into_inner()).get(task.as_str()) {
        c.store(true, Ordering::SeqCst);
    }
}

// ---- vault growth ------------------------------------------------------------------

/// Stored size by the month things were added (growth.rs).
#[tauri::command]
pub(crate) async fn vault_growth(state: State<'_, Shared>) -> Result<growth::Growth, String> {
    read_db(state.inner(), |c| growth::growth(c, library::now_secs())).await
}
