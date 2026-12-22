//! Turning a vault's encryption off or on (Settings → Vault & password).
//!
//! The vault core does the work object by object ([`vault_core::Vault::convert_one`]);
//! this runs it in the background with progress, saves the library every
//! batch (so a crash or a stop never loses anything: the vault reads both
//! kinds while it's half done, and the job carries on when asked again), then
//! reclaims the space of the old copies and finishes. Removing encryption
//! asks for the current password (when there is one); adding it asks for a
//! new password, or none, and shows a new recovery key once.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::OptionalExtension;
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use vault_core::{ObjectId, ObjectKind};

use crate::integrity::{self, Damaged};
use crate::session::{self, Session, SessionInfo};
use crate::{import, library};

/// One conversion at a time.
static RUNNING: AtomicBool = AtomicBool::new(false);
/// Asked to stop (it pauses; the vault stays readable and carries on later).
static STOP: AtomicBool = AtomicBool::new(false);

/// Objects converted between two saves of the library (and at most this many bytes).
const BATCH: usize = 64;
const BATCH_BYTES: u64 = 512 << 20;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Progress {
    to: String,
    done: usize,
    total: usize,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Done {
    to: String,
    ok: bool,
    /// Stopped by hand (it carries on next time).
    stopped: bool,
    message: String,
    left: Left,
}

/// Originals that can't be read, so they can't be changed either. All the
/// rest is done; it isn't finished before the person said what to do with these.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Left {
    /// What to give back to finish without them.
    pub objects: Vec<String>,
    /// The items that have them (free copies share one; a file no item points to has none).
    pub items: Vec<Damaged>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Started {
    pub session: SessionInfo,
    /// The new recovery key (adding encryption only), shown once.
    pub words: Vec<String>,
}

/// Convert everything still to be converted, then finish. Stops early (and
/// returns Ok(None)) when asked to; otherwise how many files in Files/ weren't
/// the vault's (left there when encrypting).
///
/// Every batch runs with `gate` held (imports and reclaiming space wait), and
/// the list of what's left is worked out again until nothing is: an object
/// written in the old format meanwhile (an import that had started) is
/// converted too before the vault is finished.
///
/// An original that can't be read is passed over and the rest is done, but
/// then nothing is finished (Ok(None), with those in `left`): that takes the
/// key away, and with it the last chance to repair them. Only the ones in
/// `without` are deleted for good on the way, should they still be unreadable.
pub fn run(s: &Session, gate: &std::sync::Mutex<()>, without: &HashSet<ObjectId>, left: &mut Left, mut progress: impl FnMut(usize, usize)) -> Result<Option<usize>, String> {
    let to = s.vault().conversion().map(str::to_string);
    let Some(to) = to else { return Ok(Some(0)) };
    if s.waits_for_yes() {
        // Nothing can be saved yet, and finishing removes the library backups: not before that is settled.
        s.save()?;
    }
    crate::storage::packing_ends();
    let mut done_before = 0;
    // Originals that can't be read, and why; what the app made itself and can't be read is made again.
    let mut bad: HashMap<ObjectId, &'static str> = HashMap::new();
    let mut made_again: HashSet<ObjectId> = HashSet::new();
    let still_to_do = |bad: &HashMap<ObjectId, &'static str>, made_again: &HashSet<ObjectId>| -> Result<Vec<(ObjectKind, ObjectId)>, String> {
        let mut todo = s.vault().conversion_todo().map_err(session::friendly)?;
        todo.retain(|(_, id)| !bad.contains_key(id) && !made_again.contains(id));
        Ok(todo)
    };
    loop {
        let turn = gate.lock().unwrap_or_else(|e| e.into_inner());
        let todo = still_to_do(&bad, &made_again)?;
        if todo.is_empty() && !bad.is_empty() {
            // One that was deleted for good since needs no answer.
            if bad.keys().any(|id| s.is_retired(id)) {
                s.save()?;
            }
            let ids: Vec<ObjectId> = bad.keys().copied().collect();
            for id in ids {
                if is_gone(s, &id)? {
                    bad.remove(&id);
                }
            }
        }
        if todo.is_empty() && !bad.is_empty() {
            left.items = integrity::items_of(s, &bad)?;
            left.objects = bad.keys().map(|id| id.to_hex()).collect();
            return Ok(None);
        }
        if todo.is_empty() {
            // Everything converted: the old copies' space is reclaimed, then it's final (still holding the gate).
            let freed = crate::storage::reclaim_all_deleted(s)?;
            if !still_to_do(&bad, &made_again)?.is_empty() {
                continue; // files nobody knew turned up in an old pack: converted too
            }
            if freed.bad_copies > 0 {
                return Err("The vault's drive gave back something else than was written to it. Check the drive or its cable first.".into());
            }
            if to == "encrypted" && (freed.packs_left > 0 || freed.unreadable > 0) {
                return Err("Some pack files with unencrypted copies couldn't be deleted yet (another program has them open, e.g. a sync app, or the drive can't read them).".into());
            }
            let left = s.vault_mut().finish_conversion().map_err(session::friendly)?;
            if to == "encrypted" {
                let _ = s.db().execute("DELETE FROM plain_files", []);
            }
            s.mark_dirty();
            s.save()?;
            drop(turn);
            if to == "plain" {
                crate::plainfiles::arrange(s)?;
                s.save()?;
            }
            return Ok(Some(left.len()));
        }
        drop(turn);
        let total = done_before + todo.len();
        progress(done_before, total);
        let mut i = 0;
        while i < todo.len() {
            if STOP.load(Ordering::SeqCst) || s.is_closed() {
                return Ok(None);
            }
            let _turn = gate.lock().unwrap_or_else(|e| e.into_inner());
            let mut later = Vec::new();
            let mut redo: HashSet<String> = HashSet::new();
            let mut converted_files = Vec::new();
            let mut bytes = 0u64;
            let start = i;
            while i < todo.len() && i - start < BATCH && bytes < BATCH_BYTES {
                let (kind, id) = todo[i];
                bytes += s.vault().object_location(kind, &id).map(|l| l.2).unwrap_or(0);
                i += 1;
                let r = s.vault().convert_one(kind, &id);
                let r = match r {
                    Ok(r) => r,
                    Err(e) => {
                        if kind == ObjectKind::Media && is_gone(s, &id)? {
                            continue; // deleted for good since the list was made
                        }
                        // What it is made from can't be read, or something else (a full drive)?
                        let Some(why) = integrity::why_unreadable(s, kind, &id)? else {
                            s.mark_dirty(); // (what was done until here counts)
                            if s.is_closed() {
                                return Ok(None);
                            }
                            return Err(session::friendly(e));
                        };
                        if kind == ObjectKind::Thumbnail {
                            made_again.insert(id);
                            redo.insert(id.to_hex());
                        } else if !without.contains(&id) || !leave_out(s, &id)? {
                            bad.insert(id, why);
                        }
                        continue;
                    }
                };
                if let Some(p) = r.remove_after_save {
                    later.push((p, id, r.sha256));
                }
                if kind == ObjectKind::Media && to == "encrypted" {
                    converted_files.push(id);
                }
            }
            if !redo.is_empty() {
                integrity::make_again(s, &redo, &mut integrity::Report::default())?;
            }
            // The new copies are recorded before the old ones go.
            s.mark_dirty();
            s.save()?;
            {
                for (p, id, sum) in &later {
                    if s.is_closed() {
                        return Ok(None); // (the files are still there: done again next time)
                    }
                    if sum.is_some() && is_gone(s, id)? {
                        s.vault().remove_converted(p).map_err(session::friendly)?;
                        continue; // deleted for good with that save
                    }
                    if let Some(sum) = sum {
                        let hex = id.to_hex();
                        let known: Option<String> = s.db().query_row("SELECT sha256 FROM media WHERE object_id = ? LIMIT 1", [&hex], |r| r.get(0)).optional().map_err(|e| e.to_string())?;
                        s.vault().check_converted(id, p, sum, known.as_deref()).map_err(session::friendly)?;
                    }
                    s.vault().remove_converted(p).map_err(session::friendly)?;
                }
            }
            // Packs emptied by now go at once (the space isn't needed twice over).
            if to == "plain" {
                crate::storage::reclaim_emptied(s)?;
            }
            if !converted_files.is_empty() {
                let db = s.db();
                for id in &converted_files {
                    let _ = db.execute("DELETE FROM plain_files WHERE object_id = ?", [id.to_hex()]);
                    s.vault().set_media_file(*id, None);
                }
                drop(db);
                s.mark_dirty();
            }
            progress(done_before + i, total);
        }
        done_before += todo.len();
    }
}

/// Deleted for good meanwhile: neither the vault nor any item has this original any more.
fn is_gone(s: &Session, id: &ObjectId) -> Result<bool, String> {
    {
        let v = s.vault();
        if v.is_packed(id) || v.is_apart(id) || v.media_file(id).is_some() {
            return Ok(false);
        }
    }
    let used: bool = s.db().query_row("SELECT EXISTS(SELECT 1 FROM media WHERE object_id = ?)", [id.to_hex()], |r| r.get(0)).map_err(|e| e.to_string())?;
    Ok(!used)
}

/// Delete this original, and the items that have it, for good (the person
/// said so). False: something else still needs it.
fn leave_out(s: &Session, id: &ObjectId) -> Result<bool, String> {
    let hex = id.to_hex();
    let mut gone = {
        let db = s.db();
        let items: Vec<i64> = db
            .prepare("SELECT id FROM media WHERE object_id = ?")
            .and_then(|mut st| st.query_map([&hex], |r| r.get(0))?.collect())
            .map_err(|e| e.to_string())?;
        library::trash_items(&db, &items)?;
        library::delete_forever(&db, &items)?
    };
    if gone.media.is_empty() {
        gone.media.push(hex); // no item pointed to it
    }
    import::remove_objects(s, &gone)?;
    is_gone(s, id)
}

fn files_text(n: usize) -> String {
    if n == 1 { "1 file".into() } else { format!("{n} files") }
}

fn start(app: AppHandle, inner: crate::Shared, s: Arc<Session>, without: HashSet<ObjectId>) {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    STOP.store(false, Ordering::SeqCst);
    std::thread::spawn(move || {
        let to = s.vault().conversion().unwrap_or("").to_string();
        let mut last = std::time::Instant::now() - std::time::Duration::from_secs(1);
        let mut left = Left::default();
        let r = run(&s, &inner.import_gate, &without, &mut left, |done, total| {
            if done == 0 || done == total || last.elapsed().as_millis() >= 250 {
                last = std::time::Instant::now();
                let _ = app.emit("encryption-progress", Progress { to: to.clone(), done, total });
            }
        });
        RUNNING.store(false, Ordering::SeqCst);
        crate::headercopy::keep(&inner.config_dir, &s);
        let count = left.objects.len();
        let done = match r {
            Ok(Some(strangers)) => Done {
                to: to.clone(),
                ok: true,
                stopped: false,
                message: if to == "plain" {
                    "The vault isn't encrypted any more: your files are ordinary files in its Files folder.".into()
                } else if strangers > 0 {
                    format!("The vault is encrypted now. {strangers} file(s) in its Files folder weren't the vault's own (put there by hand?), so they were left there, unencrypted.")
                } else {
                    "The vault is encrypted now.".into()
                },
                left,
            },
            Ok(None) if count > 0 => Done {
                to: to.clone(),
                ok: false,
                stopped: false,
                message: format!("{} can't be read, so it isn't finished yet. Everything else is done, and nothing was deleted.", files_text(count)),
                left,
            },
            Ok(None) => Done { to: to.clone(), ok: false, stopped: true, message: "Paused. It carries on when you press Continue (or next time the vault opens).".into(), left },
            Err(e) => Done { to: to.clone(), ok: false, stopped: false, message: format!("It stopped: {e} Nothing is lost; press Continue to try again."), left },
        };
        let _ = app.emit("encryption-done", done);
    });
}

/// Remove the encryption (asks for the current password, when there is one).
#[tauri::command]
pub async fn encryption_off(app: AppHandle, state: State<'_, crate::Shared>, current: Option<String>) -> Result<SessionInfo, String> {
    let inner = state.inner().clone();
    crate::blocking(move || {
        let s = crate::sess(&inner)?;
        if s.vault().conversion().is_some() || RUNNING.load(Ordering::SeqCst) {
            return Err("The vault is already being changed.".into());
        }
        if s.vault().header().is_plain() {
            return Err("This vault isn't encrypted.".into());
        }
        if s.has_password() {
            let root = s.vault().root().to_path_buf();
            session::verify_password(&root, current.as_deref().unwrap_or(""))?;
        }
        crate::second::stop_and_wait(&inner, &s);
        s.save()?;
        {
            // Not while an import is storing files (it would store them the old way after the list is made).
            let _turn = inner.import_gate.lock().unwrap_or_else(|e| e.into_inner());
            s.vault_mut().begin_plain().map_err(session::friendly)?;
        }
        crate::headercopy::keep(&inner.config_dir, &s);
        let info = s.info();
        start(app, inner.clone(), s, HashSet::new());
        Ok(info)
    })
    .await
}

/// Encrypt a vault without encryption: with a new password, or none. Returns the new recovery key (shown once).
#[tauri::command]
pub async fn encryption_on(app: AppHandle, state: State<'_, crate::Shared>, password: Option<String>) -> Result<Started, String> {
    let inner = state.inner().clone();
    crate::blocking(move || {
        let s = crate::sess(&inner)?;
        if s.vault().conversion().is_some() || RUNNING.load(Ordering::SeqCst) {
            return Err("The vault is already being changed.".into());
        }
        if !s.vault().header().is_plain() {
            return Err("This vault is already encrypted.".into());
        }
        if let Some(pw) = &password {
            session::check_password(pw)?;
        }
        s.save()?;
        let phrase = {
            let _turn = inner.import_gate.lock().unwrap_or_else(|e| e.into_inner());
            s.vault_mut().begin_encrypted(password.as_deref()).map_err(session::friendly)?
        };
        let words = phrase.words().iter().map(|w| w.to_string()).collect();
        let info = s.info();
        crate::headercopy::keep(&inner.config_dir, &s);
        start(app, inner.clone(), s, HashSet::new());
        Ok(Started { session: info, words })
    })
    .await
}

/// Carry on with a change that was paused or interrupted. `without`: originals
/// that can't be read ([`Left`]) to delete for good, so it can be finished.
#[tauri::command]
pub async fn encryption_continue(app: AppHandle, state: State<'_, crate::Shared>, without: Option<Vec<String>>) -> Result<bool, String> {
    let inner = state.inner().clone();
    crate::blocking(move || {
        let s = crate::sess(&inner)?;
        if s.vault().conversion().is_none() {
            return Ok(false);
        }
        let without = without.unwrap_or_default().iter().filter_map(|x| ObjectId::from_hex(x).ok()).collect();
        start(app, inner.clone(), s, without);
        Ok(true)
    })
    .await
}

/// Removing the encryption is given up (some files can't be read): everything
/// is encrypted again. The password and the recovery key stay as they are.
#[tauri::command]
pub async fn encryption_back(app: AppHandle, state: State<'_, crate::Shared>) -> Result<SessionInfo, String> {
    let inner = state.inner().clone();
    crate::blocking(move || {
        let s = crate::sess(&inner)?;
        if RUNNING.load(Ordering::SeqCst) {
            return Err("The vault is being changed. Pause that first.".into());
        }
        s.save()?;
        {
            let _turn = inner.import_gate.lock().unwrap_or_else(|e| e.into_inner());
            s.vault_mut().back_to_encrypted().map_err(session::friendly)?;
        }
        crate::headercopy::keep(&inner.config_dir, &s);
        let info = s.info();
        start(app, inner.clone(), s, HashSet::new());
        Ok(info)
    })
    .await
}

/// Pause the change (it carries on later).
#[tauri::command]
pub fn encryption_stop() {
    STOP.store(true, Ordering::SeqCst);
}

/// Open the vault's Files folder (a vault without encryption) in Explorer.
#[tauri::command]
pub fn open_files_folder(state: State<'_, crate::Shared>) -> Result<(), String> {
    let s = crate::sess(&state)?;
    let dir = s.vault().files_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    #[cfg(windows)]
    {
        std::process::Command::new("explorer").arg(&dir).spawn().map_err(|e| e.to_string())?;
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
    }
    Ok(())
}

/// True while a change is running.
#[tauri::command]
pub fn encryption_running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Convert everything; nothing may be left over.
    fn change(s: &Session, gate: &std::sync::Mutex<()>) -> Result<Option<usize>, String> {
        let mut left = Left::default();
        let r = run(s, gate, &HashSet::new(), &mut left, |_, _| {});
        assert_eq!(left, Left::default());
        r
    }

    fn job(path: &std::path::Path) -> import::Job {
        import::Job { id: 1, paths: vec![path.display().to_string()], target: None, password: None, archive_folder: true, keep_archives: false }
    }

    fn files_under(dir: &std::path::Path) -> Vec<String> {
        let mut out = Vec::new();
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    out.extend(files_under(&p).into_iter().map(|x| format!("{}/{x}", e.file_name().to_string_lossy())));
                } else {
                    out.push(e.file_name().to_string_lossy().into_owned());
                }
            }
        }
        out.sort();
        out
    }

    #[test]
    fn a_vault_is_made_plain_arranged_into_folders_and_encrypted_again() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        let src = t.path().join("Holiday");
        std::fs::create_dir_all(src.join("Day 1")).unwrap();
        std::fs::write(src.join("a.jpg"), vec![1u8; 50_000]).unwrap();
        std::fs::write(src.join("Day 1").join("b.png"), vec![2u8; 60_000]).unwrap();
        std::fs::write(src.join("Day 1").join("c.png"), vec![3u8; 70_000]).unwrap();
        let r = import::run(&s, &job(&src), &AtomicBool::new(false), &mut |_| {});
        assert_eq!(r.imported, 3);
        s.save().unwrap();
        let gate = std::sync::Mutex::new(());
        // Off.
        s.vault_mut().begin_plain().unwrap();
        assert_eq!(change(&s, &gate).unwrap(), Some(0));
        assert!(s.vault().header().is_plain());
        let files = s.vault().files_dir();
        assert_eq!(files_under(&files), vec!["Holiday/Day 1/b.png", "Holiday/Day 1/c.png", "Holiday/a.jpg"]);
        assert_eq!(std::fs::read(files.join("Holiday").join("a.jpg")).unwrap(), vec![1u8; 50_000]);
        // Renamed, moved and trashed items follow; a name clash gets a number.
        let items = library::query_items(&s.db(), &library::ItemFilter::default()).unwrap();
        let id_of = |n: &str| items.iter().find(|i| i.name == n).unwrap().id;
        s.db().execute("UPDATE media SET original_name = 'b.png' WHERE id = ?", [id_of("c.png")]).unwrap();
        library::trash_items(&s.db(), &[id_of("a.jpg")]).unwrap();
        crate::plainfiles::arrange(&s).unwrap();
        assert_eq!(files_under(&files), vec![".trash/a.jpg", "Holiday/Day 1/b (2).png", "Holiday/Day 1/b.png"]);
        // Arranging again changes nothing.
        assert_eq!(crate::plainfiles::arrange(&s).unwrap(), 0);
        // Reopened: still found.
        s.save().unwrap();
        let path = s.vault().root().display().to_string();
        let obj: String = s.db().query_row("SELECT object_id FROM media WHERE id = ?", [id_of("c.png")], |r| r.get(0)).unwrap();
        drop(s);
        let s = session::open_without_password(&path).unwrap();
        assert_eq!(s.vault().read_object(ObjectKind::Media, &ObjectId::from_hex(&obj).unwrap()).unwrap()[..], vec![3u8; 70_000][..]);
        // Deleted for good: its file goes.
        let o = library::delete_forever(&s.db(), &[id_of("a.jpg")]).unwrap();
        crate::import::remove_objects(&s, &o).unwrap();
        crate::plainfiles::arrange(&s).unwrap();
        assert_eq!(files_under(&files), vec!["Holiday/Day 1/b (2).png", "Holiday/Day 1/b.png"]);
        // On again, without a password.
        let phrase = s.vault_mut().begin_encrypted(None).unwrap();
        assert_eq!(phrase.words().len(), 24);
        assert_eq!(change(&s, &gate).unwrap(), Some(0));
        assert!(!files.exists());
        assert!(!s.vault().header().plain);
        assert_eq!(s.vault().read_object(ObjectKind::Media, &ObjectId::from_hex(&obj).unwrap()).unwrap()[..], vec![3u8; 70_000][..]);
        let n: i64 = s.db().query_row("SELECT COUNT(*) FROM plain_files", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
    }

    /// Finishing removes the library backups, so it waits until the library
    /// from before an upgrade is kept (or nobody wants it).
    #[test]
    fn nothing_is_finished_while_the_library_before_an_upgrade_is_not_kept() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        s.db().pragma_update(None, "user_version", 22).unwrap();
        s.save().unwrap();
        let root = s.vault().root().to_path_buf();
        s.vault_mut().begin_plain().unwrap();
        s.close();
        s.release();
        crate::diskspace::set_test_free(&root, Some(50 << 20));
        let s = session::unlock(root.to_str().unwrap(), "long enough pw").unwrap();
        let gate = std::sync::Mutex::new(());
        let before = s.vault().db_backups().unwrap();
        let r = change(&s, &gate);
        let after = s.vault().db_backups().unwrap();
        crate::diskspace::set_test_free(&root, None);
        assert!(r.is_err() && s.vault().conversion().is_some());
        assert_eq!((before.is_empty(), &after), (false, &before));
        assert_eq!(change(&s, &gate), Ok(Some(0)));
        assert!(s.vault().header().is_plain());
    }

    /// Three pictures, the second one damaged in the vault, and a damaged thumbnail.
    fn with_damage(t: &std::path::Path) -> (Session, ObjectId) {
        let (s, _) = session::create(t.to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        for i in 0..3u8 {
            import::add_bytes(&s, None, &format!("{i}.jpg"), &vec![i + 1; 50_000]).unwrap();
        }
        let (thumb, _) = s.vault().add_object(ObjectKind::Thumbnail, &[7u8; 4000][..]).unwrap();
        s.db().execute("UPDATE media SET thumb_object_id = ? WHERE original_name = '0.jpg'", [thumb.to_hex()]).unwrap();
        // A free copy of the damaged one, in the trash.
        let second: i64 = s.db().query_row("SELECT id FROM media WHERE original_name = '1.jpg'", [], |r| r.get(0)).unwrap();
        let copy = crate::organize::free_copy(&s.db(), &[second], None).unwrap()[0];
        library::trash_items(&s.db(), &[copy]).unwrap();
        s.save().unwrap();
        let object: String = s.db().query_row("SELECT object_id FROM media WHERE id = ?", [second], |r| r.get(0)).unwrap();
        let object = ObjectId::from_hex(&object).unwrap();
        for (kind, id) in [(ObjectKind::Media, object), (ObjectKind::Thumbnail, thumb)] {
            let (path, at, len) = s.vault().object_location(kind, &id).unwrap();
            let mut raw = std::fs::read(&path).unwrap();
            raw[(at + len / 2) as usize] ^= 1;
            std::fs::write(&path, raw).unwrap();
        }
        (s, object)
    }

    fn names(s: &Session) -> Vec<String> {
        s.db().prepare("SELECT original_name FROM media ORDER BY id").unwrap().query_map([], |r| r.get(0)).unwrap().flatten().collect()
    }

    #[test]
    fn a_damaged_file_does_not_stop_the_rest_and_is_named() {
        let t = tempfile::tempdir().unwrap();
        let (s, object) = with_damage(t.path());
        let gate = std::sync::Mutex::new(());
        s.vault_mut().begin_plain().unwrap();
        let none = HashSet::new();
        for _ in 0..2 {
            let mut left = Left::default();
            assert_eq!(run(&s, &gate, &none, &mut left, |_, _| {}), Ok(None), "not finished");
            assert_eq!(left.objects, [object.to_hex()]);
            assert_eq!(left.items.iter().map(|d| (d.name.as_str(), d.in_trash)).collect::<Vec<_>>(), [("1.jpg", false), ("1.jpg", true)]);
        }
        assert_eq!(s.vault().conversion_todo().unwrap(), [(ObjectKind::Media, object)], "everything else is done");
        assert!(s.vault().header().password_slot.is_some() && s.vault().is_packed(&object), "nothing of it is gone");
        let thumbs: i64 = s.db().query_row("SELECT COUNT(*) FROM media WHERE IFNULL(thumb_object_id, '') <> ''", [], |r| r.get(0)).unwrap();
        assert_eq!(thumbs, 0, "the damaged thumbnail is made again");
        // Another one named by mistake is never deleted: it can be read.
        let good: String = s.db().query_row("SELECT object_id FROM media WHERE original_name = '2.jpg'", [], |r| r.get(0)).unwrap();
        // Finish without it.
        let without = HashSet::from([object, ObjectId::from_hex(&good).unwrap()]);
        let mut left = Left::default();
        assert_eq!(run(&s, &gate, &without, &mut left, |_, _| {}), Ok(Some(0)));
        assert_eq!(left, Left::default());
        assert!(s.vault().header().is_plain());
        assert_eq!(names(&s), ["0.jpg", "2.jpg"]);
        for (name, byte) in [("0.jpg", 1u8), ("2.jpg", 3)] {
            assert_eq!(std::fs::read(s.vault().files_dir().join(name)).unwrap(), vec![byte; 50_000]);
        }
    }

    /// Deleted for good while the encryption is changed: not a file that can't be read.
    #[test]
    fn what_is_deleted_meanwhile_stops_nothing() {
        let t = tempfile::tempdir().unwrap();
        let (s, object) = with_damage(t.path());
        let gate = std::sync::Mutex::new(());
        // `now`: its file goes at once, else with the next save.
        let delete = |name: &str, now: bool| {
            let db = s.db();
            let hex: String = db.query_row("SELECT object_id FROM media WHERE original_name = ? LIMIT 1", [name], |r| r.get(0)).unwrap();
            let ids: Vec<i64> = db.prepare("SELECT id FROM media WHERE object_id = ?").unwrap().query_map([&hex], |r| r.get(0)).unwrap().flatten().collect();
            library::trash_items(&db, &ids).unwrap();
            library::delete_forever(&db, &ids).unwrap();
            drop(db);
            s.delete_after_save(ObjectKind::Media, ObjectId::from_hex(&hex).unwrap());
            s.mark_dirty();
            if now {
                s.save().unwrap();
            }
        };
        // A good one before its turn, and the damaged one after it was found.
        s.vault_mut().begin_plain().unwrap();
        let mut left = Left::default();
        let (mut first, mut last) = (true, true);
        let r = run(&s, &gate, &HashSet::new(), &mut left, |done, total| {
            if done == 0 && std::mem::take(&mut first) {
                delete("2.jpg", true);
            }
            if done == total && std::mem::take(&mut last) {
                delete("1.jpg", false);
            }
        });
        assert_eq!((r, &left), (Ok(Some(0)), &Left::default()));
        assert!(s.vault().header().is_plain() && !s.vault().is_packed(&object));
        assert_eq!(names(&s), ["0.jpg"]);

        // The other way: deleted while it is being encrypted, so its file goes with the save after that.
        import::add_bytes(&s, None, "3.jpg", &[4; 50_000]).unwrap();
        s.save().unwrap();
        s.vault_mut().begin_encrypted(None).unwrap();
        let mut first = true;
        let r = run(&s, &gate, &HashSet::new(), &mut left, |_, _| {
            if std::mem::take(&mut first) {
                delete("3.jpg", false);
            }
        });
        assert_eq!((r, &left), (Ok(Some(0)), &Left::default()));
        assert_eq!(names(&s), ["0.jpg"]);
        assert!(!s.vault().header().plain && !s.vault().files_dir().exists());
    }

    #[test]
    fn with_a_damaged_file_the_vault_can_stay_encrypted() {
        let t = tempfile::tempdir().unwrap();
        let (s, object) = with_damage(t.path());
        let gate = std::sync::Mutex::new(());
        s.vault_mut().begin_plain().unwrap();
        assert_eq!(run(&s, &gate, &HashSet::new(), &mut Left::default(), |_, _| {}), Ok(None));
        assert!(s.is_converting());
        s.vault_mut().back_to_encrypted().unwrap();
        assert!(s.is_converting());
        assert_eq!(change(&s, &gate), Ok(Some(0)));
        assert!(!s.is_converting());
        assert!(!s.vault().header().plain && s.has_password() && !s.vault().files_dir().exists());
        assert!(s.vault().is_packed(&object), "still there, for a repair");
        assert!(s.vault().second_source().is_ok(), "a second copy can be used again");
        let path = s.info().path;
        drop(s);
        let s = session::unlock(&path, "long enough pw").unwrap();
        assert_eq!(names(&s).len(), 4);
        let good: String = s.db().query_row("SELECT object_id FROM media WHERE original_name = '2.jpg'", [], |r| r.get(0)).unwrap();
        assert_eq!(s.vault().read_object(ObjectKind::Media, &ObjectId::from_hex(&good).unwrap()).unwrap()[..], [3u8; 50_000][..]);
    }

    #[test]
    fn unused_files_stay_findable_and_occupied_names_are_never_taken() {
        let t = tempfile::tempdir().unwrap();
        let s = session::create_plain(t.path().to_str().unwrap(), "P", vault_core::KdfParams::TEST_ONLY).unwrap();
        let src = t.path().join("Cats");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("tom.jpg"), b"tom").unwrap();
        std::fs::write(src.join("kit.jpg"), b"kit").unwrap();
        // Something that isn't the vault's is already where "kit.jpg" would go.
        let files = s.vault().files_dir();
        std::fs::create_dir_all(files.join("Cats")).unwrap();
        std::fs::write(files.join("Cats").join("kit.jpg"), b"someone else's").unwrap();
        import::run(&s, &job(&src), &AtomicBool::new(false), &mut |_| {});
        crate::plainfiles::arrange(&s).unwrap();
        assert_eq!(std::fs::read(files.join("Cats").join("kit (2).jpg")).unwrap(), b"kit");
        assert_eq!(std::fs::read(files.join("Cats").join("kit.jpg")).unwrap(), b"someone else's", "left alone");
        // An object no item uses any more (as a rotation keeps the old file for undoing it): back in .new, still readable.
        let obj: String = s.db().query_row("SELECT object_id FROM media WHERE original_name = 'tom.jpg'", [], |r| r.get(0)).unwrap();
        s.db().execute("UPDATE media SET object_id = 'something else' WHERE original_name = 'tom.jpg'", []).unwrap();
        crate::plainfiles::arrange(&s).unwrap();
        let id = ObjectId::from_hex(&obj).unwrap();
        assert!(s.vault().media_file(&id).unwrap().starts_with(files.join(".new")));
        assert_eq!(&s.vault().read_object(ObjectKind::Media, &id).unwrap()[..], b"tom");
        // Encrypting: the vault's files all go; the stranger's file is left (and counted).
        s.db().execute("UPDATE media SET object_id = ? WHERE original_name = 'tom.jpg'", [&obj]).unwrap();
        s.vault_mut().begin_encrypted(Some("long enough pw")).unwrap();
        let gate = std::sync::Mutex::new(());
        assert_eq!(change(&s, &gate).unwrap(), Some(1));
        assert_eq!(std::fs::read(files.join("Cats").join("kit.jpg")).unwrap(), b"someone else's");
        assert!(!files.join("Cats").join("kit (2).jpg").exists() && !files.join(".new").exists());
        assert_eq!(&s.vault().read_object(ObjectKind::Media, &id).unwrap()[..], b"tom");
    }

    #[test]
    fn a_vault_made_without_encryption_imports_ordinary_files() {
        let t = tempfile::tempdir().unwrap();
        let s = session::create_plain(t.path().to_str().unwrap(), "P", vault_core::KdfParams::TEST_ONLY).unwrap();
        assert!(!s.info().encrypted && !s.info().has_password);
        let src = t.path().join("Cats");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("tom.jpg"), b"not really a cat").unwrap();
        import::run(&s, &job(&src), &AtomicBool::new(false), &mut |_| {});
        crate::plainfiles::arrange(&s).unwrap();
        assert_eq!(std::fs::read(s.vault().files_dir().join("Cats").join("tom.jpg")).unwrap(), b"not really a cat");
    }
}
