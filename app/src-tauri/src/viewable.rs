//! Viewable copies of files added on the PC that the window can't show itself
//! (HEIC, TIFF; MOV, MKV, AVI…), the same as for files from the phone: the
//! original is kept as it is, and a JPEG / MP4 copy is made next to it by the
//! video tool (transfer/playable.rs `make_copies`).
//!
//! An import puts the new items that need one on a list, each together with the
//! item itself, and one background job makes their copies after it (in the jobs
//! ring, with Stop). The list is
//! kept in the library's settings table, so what a lock or a closed app cut
//! short goes on after the next unlock. Stop empties it. "Make a viewable
//! copy" in an item's menu adds items to the same list, and turns files stored
//! before the app knew their kind into pictures and videos first.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use vault_core::{ObjectId, ObjectKind};

use crate::library::R;
use crate::session::Session;
use crate::transfer::playable;
use crate::util::{quietly, sql_err as e};
use crate::{Shared, import, videotool};

/// The job's name (its Stop button, its events).
const TASK: &str = "viewable";
/// Free space that has to be left on the vault's drive to make another copy.
const SPARE: u64 = 200 << 20;
/// Settings key: the items still to get a copy (a JSON list of ids).
const PENDING: &str = "viewable:pending";

static APP: OnceLock<AppHandle> = OnceLock::new();

/// Called once at startup.
pub fn set_app(app: AppHandle) {
    let _ = APP.set(app);
}

// ---- the list -------------------------------------------------------------------------------

/// The items still to get a copy, in the order they were added.
fn pending(conn: &Connection) -> Vec<i64> {
    conn.query_row("SELECT value FROM settings WHERE key = ?", [PENDING], |r| r.get::<_, String>(0))
        .optional()
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_str(&v).ok())
        .unwrap_or_default()
}

fn set_pending(conn: &Connection, ids: &[i64]) -> R<()> {
    quietly(conn, |c| {
        if ids.is_empty() {
            c.execute("DELETE FROM settings WHERE key = ?", [PENDING])
        } else {
            c.execute(
                "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![PENDING, format!("[{}]", crate::util::id_list(ids))],
            )
        }
    })
    .map_err(e)?;
    Ok(())
}

fn add_pending(conn: &Connection, ids: &[i64]) -> R<()> {
    let mut all = pending(conn);
    let have: HashSet<i64> = all.iter().copied().collect();
    all.extend(ids.iter().copied().filter(|id| !have.contains(id)));
    set_pending(conn, &all)
}

/// An item was added, or found to be there already (import.rs): on the list
/// with it, if the window can't show it and it has no copy.
pub(crate) fn note(conn: &Connection, id: i64) -> R<bool> {
    let row: Option<(String, String)> =
        conn.query_row("SELECT ext, kind FROM media WHERE id = ?", [id], |r| Ok((r.get(0)?, r.get(1)?))).optional().map_err(e)?;
    let Some((ext, kind)) = row else { return Ok(false) };
    if !playable::window_cant_show(&ext, &kind) || playable::copy_for(conn, id).map_err(e)?.is_some() {
        return Ok(false);
    }
    add_pending(conn, &[id])?;
    Ok(true)
}

// ---- the job ---------------------------------------------------------------------------------

/// "viewable-progress"
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub done: usize,
    pub total: usize,
    /// Everything together, 0…1.
    pub fraction: f64,
    /// Copies made so far.
    pub made: usize,
}

/// "viewable-done"
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Done {
    pub made: usize,
    /// (name, what went wrong)
    pub failed: Vec<(String, String)>,
    /// Stopped with the Stop button (not by locking).
    pub cancelled: bool,
    pub error: Option<String>,
}

/// Make the copies on the list, one by one. Ends when the list is empty, on
/// Stop (the list is emptied then) and when the vault locks (it stays).
fn run(s: &Arc<Session>, cancel: &AtomicBool, progress: &mut dyn FnMut(&Progress)) -> Done {
    let mut d = Done::default();
    let mut done = 0;
    loop {
        if s.is_closed() {
            break;
        }
        if cancel.load(Ordering::SeqCst) {
            d.cancelled = true;
            let _ = set_pending(&s.db(), &[]);
            s.mark_dirty_bg();
            break;
        }
        let list = pending(&s.db());
        let Some(&id) = list.first() else { break };
        // A full drive: said once, instead of trying every one of them. They stay on the list.
        let root = s.vault().root().to_path_buf();
        if !crate::diskspace::has_room(&root, 0, SPARE) {
            d.error = Some("The vault's drive is full, so the viewable copies stopped. The originals are kept; the rest is made after the next unlock.".into());
            break;
        }
        let total = done + list.len();
        let made = d.made;
        let mut tell = |part: f64| progress(&Progress { done, total, fraction: (done as f64 + part) / total as f64, made });
        tell(0.0);
        let (n, failed) = playable::make_copies_telling(s, &[id], cancel, &mut |_, _, part| tell(part));
        if cancel.load(Ordering::SeqCst) || s.is_closed() {
            d.made += n;
            continue; // stopped in the middle of it: see above
        }
        if let Some((_, why)) = failed.iter().find(|(name, _)| name == playable::TOOL_FAILED) {
            // The video tool is missing or can't start: the same for all of them. They stay on the list.
            d.error = Some(why.clone());
            break;
        }
        d.made += n;
        d.failed.extend(failed);
        done += 1;
        let rest = {
            // (More may have been added meanwhile.)
            let db = s.db();
            let rest: Vec<i64> = pending(&db).into_iter().filter(|x| *x != id).collect();
            set_pending(&db, &rest)
        };
        if let Err(why) = rest {
            d.error = Some(why); // (never the same one for ever)
            break;
        }
        s.mark_dirty_bg();
        // While you use the window, the next one waits a little (userbusy.rs).
        crate::userbusy::give_way(&|| cancel.load(Ordering::SeqCst) || s.is_closed());
    }
    d
}

/// Start the job if there is anything on the list and it isn't running yet.
fn start(inner: &Shared, s: &Arc<Session>) {
    let Some(app) = APP.get().cloned() else { return };
    if s.is_closed() || pending(&s.db()).is_empty() {
        return;
    }
    // Already running: it takes what was added too.
    let Ok(cancel) = crate::begin_task(inner, TASK) else { return };
    let (inner, s) = (inner.clone(), s.clone());
    std::thread::spawn(move || {
        crate::analyse::polite_thread();
        let mut t = crate::throttle::Throttle::new();
        let done = run(&s, &cancel, &mut |p| {
            if t.ready(false) {
                let _ = app.emit("viewable-progress", p);
            }
        });
        inner.tasks.lock().unwrap_or_else(|x| x.into_inner()).remove(TASK);
        let again = done.error.is_none() && !done.cancelled;
        let _ = app.emit("viewable-done", done);
        // Something added just as it ended.
        if again {
            start(&inner, &s);
        }
    });
}

/// After an import that put something on the list ([`note`]; the setting "Make
/// viewable copies of MOV, HEIC and similar files").
pub(crate) fn after_import(inner: &Shared, s: &Arc<Session>) {
    if inner.config.lock().unwrap_or_else(|x| x.into_inner()).viewable_copies {
        start(inner, s);
    }
}

/// After an unlock: go on with what was cut short (quietly nothing without the video tool).
pub(crate) fn resume(inner: &Shared, s: &Arc<Session>) {
    let on = inner.config.lock().unwrap_or_else(|x| x.into_inner()).viewable_copies;
    if on && videotool::tool_path().is_some() {
        start(inner, s);
    }
}

// ---- asked for in the menu ---------------------------------------------------------------------

/// What "Make a viewable copy" did with the chosen items.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Asked {
    /// Copies of these are being made now.
    pub copying: usize,
    /// Stored as plain files before; the window shows them itself, so they are ordinary pictures now.
    pub shown: usize,
    /// They have a viewable copy already.
    pub already: usize,
    /// There is no video tool, so no copies can be made.
    pub no_tool: bool,
}

/// The kind an item kept as a plain file would get today (None: a file it stays).
fn kind_today(s: &Session, object: &str, name: &str) -> Option<&'static str> {
    if import::stored_kind(name) == "file" {
        return None;
    }
    // Its first bytes say whether a .ts file really is a video.
    let mut head = vec![0u8; 1024];
    let mut n = 0;
    if let Ok(oid) = ObjectId::from_hex(object)
        && let Ok(mut r) = s.vault().open_object(ObjectKind::Media, &oid)
    {
        while n < head.len() {
            match std::io::Read::read(&mut r, &mut head[n..]) {
                Ok(0) | Err(_) => break,
                Ok(k) => n += k,
            }
        }
    }
    Some(import::kind_for(name, &head[..n])).filter(|k| matches!(*k, "image" | "gif" | "video"))
}

/// Look at the chosen items: plain files of a kind that is shown today become
/// that kind; returns the ones that need a copy made.
fn ask(s: &Session, ids: &[i64], tool: bool) -> R<(Asked, Vec<i64>)> {
    let mut out = Asked::default();
    let mut todo = Vec::new();
    for &id in ids {
        let row: Option<(String, String, String, String)> = s
            .db()
            .query_row("SELECT object_id, original_name, ext, kind FROM media WHERE id = ? AND deleted_at IS NULL", [id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .optional()
            .map_err(e)?;
        let Some((object, name, ext, mut kind)) = row else { continue };
        if kind == "file" {
            let Some(k) = kind_today(s, &object, &name) else { continue };
            // As if it were added now: its date, thumbnail, faces and look-alikes are found in the background.
            let db = s.db();
            db.execute(
                "UPDATE media SET kind = ?2, taken_at = NULL, thumb_object_id = NULL, preview_object_id = NULL, tiny_object_id = NULL, sketch = NULL, \
                 faces_state = 0, faces_model = 0, phash_state = 0, clip_state = 0 WHERE id = ?1 AND kind = 'file'",
                params![id, k],
            )
            .map_err(e)?;
            crate::facescan::look_again();
            if playable::window_cant_show(&ext, k) {
                let _ = playable::mark_unshowable(&db, id);
            } else {
                out.shown += 1;
            }
            kind = k.to_string();
        }
        if playable::needs_copy(&ext, &kind).is_none() || (!playable::window_cant_show(&ext, &kind) && !unshowable(&s.db(), id)) {
            continue; // the window shows it
        }
        if playable::copy_for(&s.db(), id).map_err(e)?.is_some() {
            out.already += 1;
        } else if tool {
            todo.push(id);
        } else {
            out.no_tool = true;
        }
    }
    out.copying = todo.len();
    Ok((out, todo))
}

/// Its thumbnail couldn't be made, or it was marked as one the window can't show.
fn unshowable(conn: &Connection, id: i64) -> bool {
    conn.query_row("SELECT thumb_object_id = '' FROM media WHERE id = ?", [id], |r| r.get::<_, Option<bool>>(0)).ok().flatten().unwrap_or(false)
}

/// "Make a viewable copy" (right-click) for items that can't be shown as they are.
#[tauri::command]
pub(crate) async fn make_viewable(state: State<'_, Shared>, ids: Vec<i64>) -> Result<Asked, String> {
    let s = crate::sess(state.inner())?;
    let inner = state.inner().clone();
    crate::blocking(move || {
        let (asked, todo) = ask(&s, &ids, videotool::tool_path().is_some())?;
        if !todo.is_empty() {
            add_pending(&s.db(), &todo)?;
        }
        if asked.shown > 0 || !todo.is_empty() {
            s.mark_dirty();
            s.save_soon();
        }
        start(&inner, &s);
        Ok(asked)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{library, session};

    fn vault(t: &tempfile::TempDir) -> Arc<Session> {
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        Arc::new(s)
    }

    /// An item as a build that didn't know its kind stored it.
    fn as_file(s: &Session, name: &str, bytes: &[u8]) -> i64 {
        import::add_bytes_as(s, None, name, bytes, "file").unwrap()
    }

    fn row(s: &Session, id: i64) -> (String, Option<String>, i64) {
        s.db().query_row("SELECT kind, thumb_object_id, phash_state FROM media WHERE id = ?", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap()
    }

    #[test]
    fn the_list_is_kept_in_order_without_doubles() {
        let c = vault_core::db::create_empty().unwrap();
        assert!(pending(&c).is_empty());
        add_pending(&c, &[5, 3]).unwrap();
        add_pending(&c, &[3, 9]).unwrap();
        assert_eq!(pending(&c), vec![5, 3, 9]);
        set_pending(&c, &[]).unwrap();
        assert!(pending(&c).is_empty());
        let n: i64 = c.query_row("SELECT COUNT(*) FROM settings", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn files_stored_before_become_pictures_and_videos() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(&t);
        let mut ts = vec![0u8; 600];
        for k in [0, 188, 376, 564] {
            ts[k] = 0x47;
        }
        let jfif = as_file(&s, "a.jfif", b"\xff\xd8\xff\xe0");
        let bmp = as_file(&s, "b.BMP", b"BM");
        let mov = as_file(&s, "c.mov", b"\0\0\0\x14ftypqt  ");
        let heic = as_file(&s, "d.heic", b"heic");
        let source = as_file(&s, "main.ts", b"export const a = 1;");
        let stream = as_file(&s, "tv.ts", &ts);
        let zip = as_file(&s, "e.zip", b"PK");
        let jpg = import::add_bytes(&s, None, "f.jpg", b"\xff\xd8\xff").unwrap();
        let copied = playable::add_original(&s, None, "g.heic", b"other heic").unwrap();
        import::add_bytes(&s, None, "g.jpg", b"\xff\xd8\xff copy").unwrap();
        let all = [jfif, bmp, mov, heic, source, stream, zip, jpg, copied, 999];
        let (asked, todo) = ask(&s, &all, true).unwrap();
        assert_eq!(asked, Asked { copying: 3, shown: 2, already: 1, no_tool: false });
        assert_eq!(todo, vec![mov, heic, stream]);
        // Shown by the window itself: an ordinary picture waiting for its thumbnail.
        for id in [jfif, bmp] {
            assert_eq!(row(&s, id), ("image".into(), None, 0));
        }
        // The others are left alone by background work.
        assert_eq!(row(&s, mov), ("video".into(), Some(String::new()), -1));
        assert_eq!(row(&s, heic), ("image".into(), Some(String::new()), -1));
        for id in [source, zip] {
            assert_eq!(row(&s, id).0, "file");
        }
        // Asked again: nothing to turn any more. Without the video tool it says so.
        let (asked, todo) = ask(&s, &all, false).unwrap();
        assert_eq!((asked, todo.len()), (Asked { copying: 0, shown: 0, already: 1, no_tool: true }, 0));
    }

    #[test]
    fn stop_empties_the_list_and_locking_keeps_it() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(&t);
        let png = import::add_bytes(&s, None, "a.png", b"\x89PNG\r\n\x1a\n0000IHDRfake").unwrap();
        // Nothing on it needs the tool: passed over, and off the list.
        add_pending(&s.db(), &[png, 12345]).unwrap();
        let mut seen = Vec::new();
        let d = run(&s, &AtomicBool::new(false), &mut |p| seen.push((p.done, p.total)));
        assert_eq!((d, seen), (Done::default(), vec![(0, 2), (1, 2)]));
        assert!(pending(&s.db()).is_empty());
        // The drive is full: it stops at once and says so, and nothing is forgotten.
        add_pending(&s.db(), &[png]).unwrap();
        {
            let _turn = crate::diskspace::TEST_TURN.lock().unwrap_or_else(|x| x.into_inner());
            let root = s.vault().root().to_path_buf();
            crate::diskspace::set_test_free(&root, Some(1 << 20));
            let d = run(&s, &AtomicBool::new(false), &mut |_| {});
            crate::diskspace::set_test_free(&root, None);
            assert!(d.error.unwrap().contains("full"));
        }
        assert_eq!(pending(&s.db()), vec![png]);
        set_pending(&s.db(), &[]).unwrap();
        // Stop.
        let heic = playable::add_original(&s, None, "b.heic", b"heic").unwrap();
        add_pending(&s.db(), &[heic]).unwrap();
        let d = run(&s, &AtomicBool::new(true), &mut |_| {});
        assert!(d.cancelled && pending(&s.db()).is_empty());
        // Locked: still there for the next unlock.
        add_pending(&s.db(), &[heic]).unwrap();
        s.close();
        assert_eq!(run(&s, &AtomicBool::new(false), &mut |_| {}), Done::default());
        assert_eq!(pending(&s.db()), vec![heic]);
        assert_eq!(library::get_item(&s.db(), heic).unwrap().thumb, "failed");
    }
}
