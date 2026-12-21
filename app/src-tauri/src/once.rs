//! "Keep in every folder, store once": the same picture kept in several
//! folders on purpose takes its space only once. The extra items become free
//! copies (organize.rs): each keeps its own folder, name, tags, heart, note,
//! faces and dates; only the stored file they point to is shared from then on.
//!
//! Nothing is taken on trust: both stored files are read from beginning to
//! end, and only when they are the same, byte for byte (SHA-256 and size, and
//! the library says the same), do the items share one. The file nothing uses
//! any more goes like everything deleted for good: with a save of the library
//! that doesn't need it (`Session::delete_after_save`, which looks once more).

use std::collections::HashSet;
use std::io::Read;
use std::sync::{LazyLock, Mutex};

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, State};
use vault_core::{ObjectId, ObjectKind};

use crate::library::R;
use crate::session::Session;
use crate::util::{Step, sql_err as e};
use crate::{Shared, begin_task, blocking, cmd_library, diaglog, sess, storage, throttle};

const TASK: &str = "once";

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Once {
    /// Items that share another one's stored file now.
    pub items: usize,
    /// The space that frees.
    pub bytes: i64,
    /// Files left as they were: they couldn't be read, or weren't the same after all.
    pub left: usize,
    pub stopped: bool,
}

/// A stored file as the library lists it.
#[derive(Debug, Clone, PartialEq)]
struct Stored {
    object: String,
    size: i64,
    sha: String,
}

/// The stored files of these items (not in the trash), each once, in the order given.
fn files_of(conn: &Connection, ids: &[i64]) -> R<Vec<Stored>> {
    let mut st = conn.prepare_cached("SELECT object_id, size, sha256 FROM media WHERE id = ? AND deleted_at IS NULL").map_err(e)?;
    let mut out: Vec<Stored> = Vec::new();
    for id in ids {
        let f = st.query_row([id], |r| Ok(Stored { object: r.get(0)?, size: r.get(1)?, sha: r.get(2)? })).optional().map_err(e)?;
        if let Some(f) = f.filter(|f| !out.iter().any(|x| x.object == f.object)) {
            out.push(f);
        }
    }
    Ok(out)
}

/// Read a stored file from beginning to end: is it what the library says? None: stopped.
fn as_listed(s: &Session, f: &Stored, stop: &dyn Fn() -> bool, read: &mut dyn FnMut(i64)) -> Result<Option<bool>, String> {
    let id = ObjectId::from_hex(&f.object).map_err(|x| x.to_string())?;
    let mut r = s.vault().open_object(ObjectKind::Media, &id).map_err(|x| x.to_string())?;
    let (mut sha, mut size) = (Sha256::new(), 0i64);
    let mut buf = zeroize::Zeroizing::new(vec![0u8; 1 << 20]);
    loop {
        if stop() {
            return Ok(None);
        }
        let n = r.read(&mut buf[..]).map_err(|x| x.to_string())?;
        if n == 0 {
            return Ok(Some(size == f.size && hex::encode(sha.finalize()).eq_ignore_ascii_case(&f.sha)));
        }
        sha.update(&buf[..n]);
        size += n as i64;
        read(n as i64);
    }
}

/// Every item of the stored file `gone` (also those in the trash) uses `keep`
/// from now on, as free copies of its item. Both must still be in use. Returns
/// how many items that was.
fn share(conn: &Connection, keep: &str, gone: &str) -> R<usize> {
    let tx = Step::begin(conn).map_err(e)?;
    let used = |o: &str| -> R<bool> {
        tx.query_row("SELECT EXISTS(SELECT 1 FROM media WHERE object_id = ? AND deleted_at IS NULL)", [o], |r| r.get(0)).map_err(e)
    };
    if keep == gone || !used(keep)? || !used(gone)? {
        return Ok(0); // turned, or deleted for good, while they were compared
    }
    let original: i64 = tx
        .query_row(
            "SELECT id FROM media WHERE object_id = ? ORDER BY deleted_at IS NOT NULL, copy_of IS NOT NULL, id LIMIT 1",
            [keep],
            |r| r.get(0),
        )
        .map_err(e)?;
    // (What was made from the picture was made from the same bytes: it stays good.)
    tx.execute(
        "UPDATE derived SET source = ?1 WHERE source = ?2 AND media_id IN (SELECT id FROM media WHERE object_id = ?2)",
        params![keep, gone],
    )
    .map_err(e)?;
    let n = tx.execute("UPDATE media SET object_id = ?1 WHERE object_id = ?2", params![keep, gone]).map_err(e)?;
    tx.execute("UPDATE media SET copy_of = ?1 WHERE object_id = ?2 AND id <> ?1", params![original, keep]).map_err(e)?;
    tx.execute("UPDATE media SET copy_of = NULL WHERE id = ?", [original]).map_err(e)?;
    tx.commit().map_err(e)?;
    JOINED.lock().unwrap_or_else(|x| x.into_inner()).insert(keep.to_string());
    Ok(n)
}

/// Stored files that got items from elsewhere since the app started: undoing
/// a rotation would turn those items too, though nobody ever turned them.
static JOINED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

pub(crate) fn joined(object: &str) -> bool {
    JOINED.lock().unwrap_or_else(|x| x.into_inner()).contains(object)
}

/// Store the items of each group once. `progress`: bytes read, of how many.
pub fn store_once(s: &Session, groups: &[Vec<i64>], stop: &dyn Fn() -> bool, progress: &mut dyn FnMut(i64, i64)) -> Result<Once, String> {
    let mut sets: Vec<Vec<Stored>> = Vec::new();
    for g in groups {
        // Only what the library lists as the same is compared with each other.
        let mut same: Vec<Vec<Stored>> = Vec::new();
        for f in files_of(&s.db(), g)? {
            match same.iter_mut().find(|x| x[0].size == f.size && x[0].sha.eq_ignore_ascii_case(&f.sha)) {
                Some(x) => x.push(f),
                None => same.push(vec![f]),
            }
        }
        sets.extend(same.into_iter().filter(|x| x.len() > 1));
    }
    let total: i64 = sets.iter().flatten().map(|f| f.size).sum();
    let mut done = 0i64;
    let mut out = Once::default();
    let mut work = || -> Result<(), String> {
        for set in &sets {
            let mut keep: Option<&Stored> = None;
            for f in set {
                let good = as_listed(s, f, stop, &mut |n| {
                    done += n;
                    progress(done, total);
                });
                match (good, keep) {
                    (Ok(None), _) => {
                        out.stopped = true;
                        return Ok(());
                    }
                    (Ok(Some(true)), None) => keep = Some(f),
                    (Ok(Some(true)), Some(k)) => {
                        // Held in one go: a save in between can't find the file unused and not know that it goes.
                        let db = s.db();
                        let n = share(&db, &k.object, &f.object)?;
                        if n > 0 {
                            if let Ok(id) = ObjectId::from_hex(&f.object) {
                                s.delete_after_save(ObjectKind::Media, id);
                            }
                            drop(db);
                            s.mark_dirty();
                            out.items += n;
                            out.bytes += f.size;
                        }
                    }
                    (Ok(Some(false)) | Err(_), _) => out.left += 1,
                }
            }
        }
        Ok(())
    };
    let r = work();
    // (Also when it was stopped or went wrong part way: what was done is whole.)
    if out.items > 0 && !s.is_closed() {
        s.save()?;
    }
    r.map(|()| out)
}

/// An older library was put back (or opened): it lists files that went when
/// their items were stored once. Those items use the same picture's file that
/// is there. Returns how many items were helped.
pub fn mend(s: &Session) -> Result<usize, String> {
    let stop = || s.is_closed();
    let mut helped = 0;
    for (id, _) in storage::missing_originals(s, &stop)? {
        let Some(gone) = files_of(&s.db(), &[id])?.pop() else { continue };
        let twins: Vec<Stored> = {
            let db = s.db();
            let mut st = db
                .prepare_cached("SELECT DISTINCT object_id FROM media WHERE size = ?1 AND sha256 = ?2 AND object_id <> ?3 AND deleted_at IS NULL")
                .map_err(e)?;
            let rows = st.query_map(params![gone.size, gone.sha, gone.object], |r| r.get::<_, String>(0)).map_err(e)?;
            rows.map(|o| o.map(|object| Stored { object, ..gone.clone() })).collect::<rusqlite::Result<_>>().map_err(e)?
        };
        for t in twins {
            if storage::original_is_there(s, &t.object).unwrap_or(false) && matches!(as_listed(s, &t, &stop, &mut |_| {}), Ok(Some(true))) {
                helped += share(&s.db(), &t.object, &gone.object)?;
                break;
            }
        }
    }
    if helped > 0 {
        diaglog::note(&format!("{helped} items whose file is gone use the same picture's file in another folder"));
        s.mark_dirty_own();
    }
    Ok(helped)
}

/// "Keep in every folder, store once". "once-progress" [bytes read, of how many] while it works.
#[tauri::command]
pub(crate) async fn store_items_once(app: AppHandle, state: State<'_, Shared>, groups: Vec<Vec<i64>>) -> Result<Once, String> {
    let s = sess(state.inner())?;
    let inner = state.inner().clone();
    let cancel = begin_task(&inner, TASK)?;
    let s2 = s.clone();
    let r = blocking(move || {
        let mut t = throttle::Throttle::new();
        let stop = || cancel.load(std::sync::atomic::Ordering::SeqCst) || s2.is_closed();
        store_once(&s2, &groups, &stop, &mut |done, total| {
            if t.ready(done >= total) {
                let _ = app.emit("once-progress", (done, total));
            }
        })
    })
    .await;
    inner.tasks.lock().unwrap_or_else(|x| x.into_inner()).remove(TASK);
    if r.as_ref().is_ok_and(|x| x.items > 0) {
        cmd_library::reclaim_soon(inner, s);
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{import, library, rotate, session};

    fn vault() -> (tempfile::TempDir, Session) {
        let t = tempfile::tempdir().unwrap();
        let s = session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap().0;
        (t, s)
    }

    fn object(s: &Session, id: i64) -> String {
        s.db().query_row("SELECT object_id FROM media WHERE id = ?", [id], |r| r.get(0)).unwrap()
    }

    /// Everything about an item but which stored file it uses.
    fn all_of(s: &Session, id: i64) -> String {
        let db = s.db();
        let mut it = serde_json::to_value(library::get_item(&db, id).unwrap()).unwrap();
        for k in ["copyOf", "linked"] {
            it.as_object_mut().unwrap().remove(k);
        }
        let more: String = db
            .query_row(
                "SELECT sha256 || (SELECT GROUP_CONCAT(tag_id) FROM media_tags WHERE media_id = m.id) || '/' || (SELECT GROUP_CONCAT(id || ':' || IFNULL(person_id, '')) FROM faces WHERE media_id = m.id) \
                 || '/' || IFNULL(taken_at, '') || '/' || IFNULL(file_mtime, '') || '/' || faces_state FROM media m WHERE id = ?",
                [id],
                |r| r.get::<_, Option<String>>(0),
            )
            .unwrap()
            .unwrap();
        format!("{it} {more}")
    }

    fn once(s: &Session, groups: &[Vec<i64>]) -> Once {
        store_once(s, groups, &|| false, &mut |_, _| {}).unwrap()
    }

    #[test]
    fn every_item_keeps_everything_and_one_file_is_left() {
        let (_t, s) = vault();
        let bytes: Vec<u8> = (0..3_000_000u32).map(|x| (x * 7 % 251) as u8).collect();
        let ids: Vec<i64> = ["Autumn", "Trees", "Best"]
            .iter()
            .enumerate()
            .map(|(k, n)| {
                let f = library::create_folder(&s.db(), None, n).unwrap();
                let id = import::add_bytes(&s, Some(f), &format!("{n}.jpg"), &bytes).unwrap();
                let db = s.db();
                db.execute("UPDATE media SET favourite = ?1, note = ?2, taken_at = ?3, weight = ?3, faces_state = 1 WHERE id = ?4", params![(k == 1) as i64, format!("note {k}"), 100 + k as i64, id]).unwrap();
                db.execute("INSERT INTO tags(name) VALUES (?)", [n]).unwrap();
                db.execute("INSERT INTO media_tags(media_id, tag_id) VALUES (?1, (SELECT id FROM tags WHERE name = ?2))", params![id, n]).unwrap();
                db.execute("INSERT INTO faces(media_id, x, y, w, h, score, descriptor, person_id) VALUES (?1, 0, 0, 1, 1, 0.9, x'00', ?2)", params![id, f]).unwrap();
                id
            })
            .collect();
        // One more in the trash, a free copy of the second.
        let gone = crate::organize::free_copy(&s.db(), &ids[1..2], None).unwrap()[0];
        library::trash_items(&s.db(), &[gone]).unwrap();
        s.save().unwrap();
        let before: Vec<String> = ids.iter().map(|i| all_of(&s, *i)).collect();
        let files: Vec<String> = ids.iter().map(|i| object(&s, *i)).collect();
        assert_eq!(files.iter().collect::<HashSet<_>>().len(), 3);

        let r = once(&s, std::slice::from_ref(&ids));
        assert_eq!(r, Once { items: 3, bytes: 6_000_000, left: 0, stopped: false }, "two of them and the one in the trash");
        assert_eq!(ids.iter().map(|i| all_of(&s, *i)).collect::<Vec<_>>(), before);
        assert!(ids.iter().chain([&gone]).all(|i| object(&s, *i) == files[0]));
        let copies: Vec<Option<i64>> = ids.iter().chain([&gone]).map(|i| s.db().query_row("SELECT copy_of FROM media WHERE id = ?", [i], |r| r.get(0)).unwrap()).collect();
        assert_eq!(copies, vec![None, Some(ids[0]), Some(ids[0]), Some(ids[0])]);
        // The picture is there for all of them, the two files nobody uses are gone.
        assert!(ids.iter().all(|i| rotate::read_item(&s, *i).unwrap()[..] == bytes[..]));
        assert_eq!(files.iter().map(|f| storage::original_is_there(&s, f).unwrap()).collect::<Vec<_>>(), vec![true, false, false]);
        // Nothing left to do; deleting one for good leaves the picture to the others.
        assert_eq!(once(&s, std::slice::from_ref(&ids)), Once::default());
        library::trash_items(&s.db(), &ids[..1]).unwrap();
        cmd_library::delete_for_good(&s, |c| library::delete_forever(c, &ids[..1])).unwrap();
        assert!(rotate::read_item(&s, ids[2]).unwrap()[..] == bytes[..]);
    }

    #[test]
    fn a_file_that_isnt_what_the_library_says_is_left_alone() {
        let (_t, s) = vault();
        let good = vec![5u8; 40_000];
        let mut other = good.clone();
        other[39_999] = 6;
        let odd = import::add_bytes(&s, None, "odd.jpg", &other).unwrap();
        let a = import::add_bytes(&s, None, "a.jpg", &good).unwrap();
        let f = library::create_folder(&s.db(), None, "F").unwrap();
        let b = import::add_bytes(&s, Some(f), "b.jpg", &good).unwrap();
        // The library says all three are the same: the first isn't.
        s.db().execute("UPDATE media SET sha256 = (SELECT sha256 FROM media WHERE id = ?1) WHERE id = ?2", [a, odd]).unwrap();
        // …and an ordinary other picture in the same group is never even looked at.
        let c = import::add_bytes(&s, None, "c.jpg", &[9u8; 500]).unwrap();
        let (oo, oc) = (object(&s, odd), object(&s, c));
        let r = once(&s, &[vec![odd, a, b, c]]);
        assert_eq!((r.items, r.left), (1, 1));
        assert_eq!((object(&s, odd), object(&s, c)), (oo, oc));
        assert_eq!(object(&s, a), object(&s, b));
        assert_eq!(rotate::read_item(&s, odd).unwrap()[..], other[..]);
        assert_eq!(rotate::read_item(&s, b).unwrap()[..], good[..]);
        // Stopped before anything was read: nothing changed.
        assert!(store_once(&s, &[vec![a, b]], &|| true, &mut |_, _| {}).unwrap() == Once::default(), "nothing to compare any more");
        let d = import::add_bytes(&s, None, "d.jpg", &good).unwrap();
        let r = store_once(&s, &[vec![a, d]], &|| true, &mut |_, _| {}).unwrap();
        assert!(r.stopped && r.items == 0 && object(&s, d) != object(&s, a));
    }

    #[test]
    fn undoing_a_rotation_doesnt_turn_what_was_never_turned() {
        let (_t, s) = vault();
        let a = import::add_bytes(&s, None, "a.jpg", &[1u8; 9000]).unwrap();
        let turned = rotate::replace_from(&s, a, &[2u8; 9000][..], 1, true).unwrap();
        let f = library::create_folder(&s.db(), None, "F").unwrap();
        let b = import::add_bytes(&s, Some(f), "b.jpg", &[2u8; 9000]).unwrap();
        assert_eq!(once(&s, &[vec![a, b]]).items, 1);
        assert!(rotate::undo(&s, &turned).is_err());
        assert!([a, b].iter().all(|i| rotate::read_item(&s, *i).unwrap()[..] == [2u8; 9000]));
    }

    #[test]
    fn an_older_library_finds_the_file_it_misses_in_the_other_folder() {
        let (_t, s) = vault();
        import::add_bytes(&s, None, "a.jpg", &[3u8; 7000]).unwrap();
        let f = library::create_folder(&s.db(), None, "F").unwrap();
        let b = import::add_bytes(&s, Some(f), "b.jpg", &[3u8; 7000]).unwrap();
        let alone = import::add_bytes(&s, None, "alone.jpg", &[4u8; 7000]).unwrap();
        s.save().unwrap();
        // As in a library from before "store once": it lists files that went since.
        for (id, no) in [(b, "00112233445566778899aabbccddeeff"), (alone, "ffeeddccbbaa99887766554433221100")] {
            s.db().execute("UPDATE media SET object_id = ?1 WHERE id = ?2", params![no, id]).unwrap();
        }
        assert_eq!(mend(&s).unwrap(), 1);
        assert_eq!(rotate::read_item(&s, b).unwrap()[..], [3u8; 7000]);
        assert_eq!(storage::missing_originals(&s, &|| false).unwrap().iter().map(|m| m.0).collect::<Vec<_>>(), vec![alone], "nothing is made up for the other one");
    }
}
