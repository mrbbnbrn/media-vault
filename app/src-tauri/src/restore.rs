//! Putting a library backup back (Settings → Storage → Library backups).
//!
//! The vault keeps earlier copies of the library (meta-backups/; see
//! `vault_core::vault::backups_to_drop` for which).
//! Putting one back: the library as it is now is saved and kept as a backup
//! first (for [`KEEP_DAYS`]), the chosen copy is decrypted in memory only, and
//! it takes the open library's place. The encrypted files in the packs are
//! never touched: where every one of them is (the pack index) is carried over
//! from the library as it is now, so nothing goes missing and nothing is
//! deleted. What the backup lists and was deleted for good since is looked
//! for in the packs: its bytes stay there until that space is reclaimed, and
//! from here on it counts as used again. Files the older library doesn't know
//! are told and offered (strays.rs).

use std::collections::HashMap;
use std::path::PathBuf;

use serde::Serialize;
use tauri::State;
use vault_core::db::{self, Connection};
use vault_core::known;
use vault_core::pack::{self, IndexChange, Location, PackStore};
use vault_core::{ObjectId, ObjectKind};

use crate::session::{Session, friendly};
use crate::util::{now_ms, sql_err};
use crate::{Shared, blocking, sess, strays};

/// How long the library from just before stays as a backup, whatever the
/// backups' usual rule says (it would go after half an hour of use).
const KEEP_DAYS: u64 = 14;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LibraryBackup {
    /// The file's name in meta-backups/ (what to give back to put it back).
    pub name: String,
    /// When it was made (milliseconds since 1970).
    pub at_ms: u64,
    pub bytes: u64,
    /// Made right before the library was upgraded.
    pub before_upgrade: bool,
}

/// The library backups, newest first.
pub fn list(s: &Session) -> Result<Vec<LibraryBackup>, String> {
    let mut out: Vec<LibraryBackup> = s
        .vault()
        .db_backups()
        .map_err(friendly)?
        .iter()
        .filter_map(|p| {
            Some(LibraryBackup {
                name: p.file_name()?.to_str()?.to_string(),
                at_ms: vault_core::vault::backup_ms(p)?,
                bytes: std::fs::metadata(p).map(|m| m.len()).unwrap_or(0),
                before_upgrade: vault_core::vault::is_before_upgrade(p),
            })
        })
        .collect();
    out.reverse();
    Ok(out)
}

type Places = HashMap<ObjectId, Location>;

/// Every stored file this library points at: originals (the trash too), and
/// the thumbnails, previews and 3D data the app made.
fn stored_files(c: &Connection) -> Result<Vec<(ObjectKind, ObjectId)>, String> {
    let mut out = Vec::new();
    for (kind, from, column) in [
        (ObjectKind::Media, "media", "object_id"),
        (ObjectKind::Thumbnail, "media", "thumb_object_id"),
        (ObjectKind::Thumbnail, "media", "preview_object_id"),
        (ObjectKind::Thumbnail, "media", "tiny_object_id"),
        (ObjectKind::Thumbnail, "derived", "object_id"),
        (ObjectKind::Thumbnail, "thumb_bundles", "object_id"),
    ] {
        let mut st = c.prepare(&format!("SELECT DISTINCT {column} FROM {from} WHERE IFNULL({column}, '') <> ''")).map_err(sql_err)?;
        let ids = st.query_map([], |r| r.get::<_, String>(0)).map_err(sql_err)?.collect::<rusqlite::Result<Vec<_>>>().map_err(sql_err)?;
        out.extend(ids.iter().filter_map(|x| ObjectId::from_hex(x).ok()).map(|id| (kind, id)));
    }
    Ok(out)
}

/// Copy where every encrypted file is (and, for a vault without encryption,
/// where its ordinary files are) from the library now into the one put back.
/// `found`: where the files are that the one put back lists.
fn carry_over(now: &Connection, back: &Connection, packs: &PackStore, found: &Places) -> Result<(), String> {
    let index: Places = db::load_index(now).map_err(friendly)?.into_iter().collect();
    let sizes = packs.sizes().map_err(friendly)?;
    let again = found.iter().filter(|(id, _)| index.get(id).is_none_or(|l| !pack::fits(&sizes, l)));
    let puts: Vec<IndexChange> = index.iter().chain(again).map(|(id, l)| IndexChange::Put(*id, *l)).collect();
    back.execute("DELETE FROM objects WHERE kind IN (1, 2)", []).map_err(sql_err)?;
    db::apply_index_changes(back, &puts).map_err(friendly)?;
    let plain = db::load_plain_files(now).map_err(friendly)?;
    let has_plain = |c: &Connection| {
        c.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'plain_files'", [], |r| r.get::<_, i64>(0))
            .map(|n| n > 0)
    };
    if has_plain(back).map_err(sql_err)? {
        let tx = back.unchecked_transaction().map_err(sql_err)?;
        tx.execute("DELETE FROM plain_files", []).map_err(sql_err)?;
        for (id, f) in &plain {
            tx.execute(
                "INSERT OR REPLACE INTO plain_files(object_id, path, prev) VALUES (?1, ?2, ?3)",
                rusqlite::params![id.to_hex(), f.path, f.prev],
            )
            .map_err(sql_err)?;
        }
        tx.commit().map_err(sql_err)?;
    }
    Ok(())
}

/// Put the backup called `name` back in place of the open library.
pub fn restore(s: &Session, name: &str) -> Result<(), String> {
    if s.vault().conversion().is_some() {
        return Err("The vault's encryption is being changed. Try again once that has finished.".into());
    }
    let path: PathBuf = s
        .vault()
        .db_backups()
        .map_err(friendly)?
        .into_iter()
        .find(|p| p.file_name().and_then(|n| n.to_str()) == Some(name))
        .ok_or("That backup isn't there any more.")?;
    // Decrypted in memory only, and checked before anything changes.
    let bytes = s.vault().read_db_backup(&path).map_err(|_| "That backup is damaged, so it can't be put back.".to_string())?;
    let back = db::load(&bytes).map_err(|_| "That backup is damaged, so it can't be put back.".to_string())?;
    drop(bytes);
    let back = db::upgrade(back).map_err(friendly)?;

    // No other save may run meanwhile (or land afterwards with the old
    // library). Nothing leaves the vault's files meanwhile either: stored
    // files go with a save, and packs aren't deleted while this is held.
    let saves = s.hold_saves();
    // 1. What the backup lists: where it is now, or still is although it was deleted since.
    let packs = s.vault().packs();
    let mut listed = stored_files(&back)?;
    // None of it goes with the save below; should this fail, it waits again.
    struct Waiting<'a>(&'a Session, Vec<(ObjectKind, ObjectId)>);
    impl Drop for Waiting<'_> {
        fn drop(&mut self) {
            self.1.drain(..).for_each(|(kind, id)| self.0.delete_after_save(kind, id));
        }
    }
    let mut waiting = Waiting(s, s.keep_waiting(&listed.iter().map(|(_, id)| *id).collect()));
    // (Ordinary files, in a vault without encryption, aren't in the packs.)
    listed.retain(|(kind, id)| *kind != ObjectKind::Media || s.vault().media_file(id).is_none());
    let hints: Places = db::load_index(&back).map_err(friendly)?.into_iter().collect();
    let found = packs
        .look_for(&listed, &hints, &|| s.is_closed())
        .map_err(|e| format!("The vault's files can't be looked through right now, so nothing was changed: {}", friendly(e)))?;
    // 2. The library as it is now is saved, and stays as a backup for a while.
    let mut lib = s.save_and_hold(&saves).map_err(|e| format!("Nothing was changed, because the library as it is now couldn't be saved first. {e}"))?;
    let before = s
        .vault()
        .back_up_now()
        .map_err(|e| format!("Nothing was changed, because the library as it is now couldn't be kept as a backup first: {}", friendly(e)))?;
    // 3. The backup gets to know every encrypted file where it is now, how far
    //    the packs go, what the files it doesn't know were called; its trash
    //    stays for now.
    carry_over(&lib, &back, &packs, &found)?;
    known::store(&back, &known::load(&lib).unwrap_or_default()).map_err(friendly)?;
    strays::keep_names(&lib, &back)?;
    strays::hold_trash(&back);
    crate::second::carry_over(&lib, &back);
    let now = now_ms().max(0) as u64;
    let mut held = known::held_backups(&lib);
    held.retain(|(_, until)| now < *until);
    held.push((before, now + KEEP_DAYS * 86_400_000));
    known::hold_backups(&back, &held).map_err(friendly)?;
    let back_bytes = db::serialize(&back).map_err(friendly)?;
    // (Also what was only kept for undoing a rotation.)
    let mut had_items: Vec<ObjectId> = stored_files(&lib)?.into_iter().map(|(_, id)| id).collect();
    had_items.extend(crate::rotate::retired(&lib)?.media.iter().filter_map(|x| ObjectId::from_hex(x).ok()));
    // 4. Saved without a gap. After this nothing can fail any more.
    s.vault().save_db_with(&back_bytes, None).map_err(|err| format!("Couldn't put the backup back: {}", friendly(err)))?;
    waiting.1.clear();
    // 5. The open library is the backup from now on (the old one is closed by dropping it).
    packs.take_back(&listed, &found);
    s.vault().hold_backups(held);
    // (What had an item until now isn't on its way in: without one, it is offered.)
    s.vault().not_on_their_way(had_items);
    let old = std::mem::replace(&mut *lib, back);
    s.library_replaced();
    drop(lib);
    drop(old);
    drop(saves);
    // Work that follows changes looks again.
    s.mark_dirty();
    Ok(())
}

#[tauri::command]
pub async fn library_backups(state: State<'_, Shared>) -> Result<Vec<LibraryBackup>, String> {
    let s = sess(&state)?;
    blocking(move || list(&s)).await
}

#[tauri::command]
pub async fn restore_library_backup(state: State<'_, Shared>, name: String) -> Result<(), String> {
    let s = sess(&state)?;
    blocking(move || {
        // Nothing worked out from the library now stays in memory (faces, pictures).
        crate::analyse::stop();
        crate::faces::forget_cache();
        crate::facecrops::forget();
        crate::protocol::forget_cache();
        restore(&s, &name)?;
        crate::protocol::forget_cache();
        // Folder cards and person covers kept from the library before.
        crate::library::forget_cache();
        crate::transfer::library_replaced();
        // Read again in the background, like after unlocking.
        let s2 = s.clone();
        std::thread::spawn(move || {
            if !s2.is_closed() {
                strays::tell(&s2);
                let _ = crate::faces::warm(&*s2);
            }
        });
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{import, library, session, storage};
    use std::sync::atomic::AtomicBool;

    fn names(s: &Session) -> Vec<String> {
        s.db().prepare("SELECT name FROM folders ORDER BY name").unwrap().query_map([], |r| r.get(0)).unwrap().flatten().collect()
    }

    /// A vault without encryption: what is deleted there can't be found again.
    #[test]
    fn what_waits_to_be_deleted_stays_when_the_backup_lists_it() {
        let t = tempfile::tempdir().unwrap();
        let s = session::create_plain(t.path().to_str().unwrap(), "V", vault_core::KdfParams::TEST_ONLY).unwrap();
        let id = import::add_bytes(&s, None, "a.jpg", &[7; 5000]).unwrap();
        let object: String = s.db().query_row("SELECT object_id FROM media", [], |r| r.get(0)).unwrap();
        s.save().unwrap();
        let ms = s.vault().back_up_now().unwrap();
        let in_the_way = s.vault().root().join("meta.db.enc.tmp");
        std::fs::create_dir(&in_the_way).unwrap();
        library::trash_items(&s.db(), &[id]).unwrap();
        assert!(crate::cmd_library::delete_for_good(&s, library::empty_trash).is_err());
        let name = list(&s).unwrap().into_iter().find(|b| b.at_ms == ms).unwrap().name;
        assert!(restore(&s, &name).is_err());
        let object = ObjectId::from_hex(&object).unwrap();
        assert!(s.is_retired(&object), "it waits again");
        std::fs::remove_dir(&in_the_way).unwrap();
        restore(&s, &name).unwrap();
        s.save().unwrap();
        assert_eq!(s.vault().read_object(ObjectKind::Media, &object).unwrap()[..], [7u8; 5000][..]);
    }

    /// A backup from before an upgrade that lists a file deleted for good since.
    #[test]
    fn an_older_builds_library_finds_what_was_deleted_since() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        let id = import::add_bytes(&s, None, "a.jpg", &[7; 5000]).unwrap();
        let object: String = s.db().query_row("SELECT object_id FROM media", [], |r| r.get(0)).unwrap();
        s.db().pragma_update(None, "user_version", 22).unwrap();
        s.save().unwrap();
        let root = s.vault().root().to_path_buf();
        s.close();
        s.release();
        let s = session::unlock(root.to_str().unwrap(), "long enough pw").unwrap();
        library::trash_items(&s.db(), &[id]).unwrap();
        crate::cmd_library::delete_for_good(&s, library::empty_trash).unwrap();
        let name = list(&s).unwrap().into_iter().find(|b| b.before_upgrade).unwrap().name;
        restore(&s, &name).unwrap();
        let version: i64 = s.db().pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(version, db::SCHEMA_VERSION);
        let object = ObjectId::from_hex(&object).unwrap();
        assert_eq!(s.vault().read_object(ObjectKind::Media, &object).unwrap()[..], [7u8; 5000][..]);
        assert!(list(&s).unwrap().iter().any(|b| b.name == name), "both stay");
    }

    #[test]
    fn a_backup_can_be_put_back_and_the_library_now_is_kept() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        s.db().execute("INSERT INTO folders(id, name, created_at) VALUES (1, 'Old', 0)", []).unwrap();
        s.save().unwrap();
        // A backup with "Old" in it (saved without waiting the usual 10 minutes).
        let b = db::serialize(&s.db()).unwrap();
        s.vault().save_db(&b).unwrap();
        let first = list(&s).unwrap();
        assert!(!first.is_empty());
        let chosen = first[0].name.clone();

        // Changes since then: a new folder, and a new encrypted file.
        s.db().execute("INSERT INTO folders(id, name, created_at) VALUES (2, 'New', 0)", []).unwrap();
        let (obj, _) = s.vault().add_object(ObjectKind::Media, &[7u8; 5000][..]).unwrap();
        s.mark_dirty();

        restore(&s, &chosen).unwrap();
        assert_eq!(names(&s), vec!["Old".to_string()], "the library is back to how it was");
        // The library as it was just before is kept as the newest backup.
        let after = list(&s).unwrap();
        let newest = s.vault().read_db_backup(&s.vault().root().join(vault_core::vault::BACKUP_DIR).join(&after[0].name)).unwrap();
        let kept = db::deserialize(&newest).unwrap();
        let n: i64 = kept.query_row("SELECT COUNT(*) FROM folders WHERE name = 'New'", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
        // The new encrypted file is still there and still found (and nothing reclaims it).
        assert_eq!(&s.vault().read_object(ObjectKind::Media, &obj).unwrap()[..], &[7u8; 5000][..]);

        // Saved for good: opening the vault again shows the restored library.
        s.save().unwrap();
        let root = s.vault().root().to_path_buf();
        s.close();
        s.release();
        drop(s);
        let s = session::unlock(root.to_str().unwrap(), "long enough pw").unwrap();
        assert_eq!(names(&s), vec!["Old".to_string()]);
        assert_eq!(&s.vault().read_object(ObjectKind::Media, &obj).unwrap()[..], &[7u8; 5000][..]);

        // Only a backup's own name works.
        assert!(restore(&s, "../vault.json").is_err());
        assert!(restore(&s, "meta-000000000000001.db.enc").is_err());
    }

    const PW: &str = "long enough pw";

    /// A vault with `n` items of 60 kB ("0.jpg", "1.jpg"…).
    fn vault_with(dir: &std::path::Path, n: usize) -> Session {
        let (s, _) = session::create(dir.to_str().unwrap(), "V", PW, vault_core::KdfParams::TEST_ONLY).unwrap();
        for i in 0..n {
            import::add_bytes(&s, None, &format!("{i}.jpg"), &vec![i as u8 + 1; 60_000]).unwrap();
        }
        s.save().unwrap();
        s
    }

    fn reopen(s: Session) -> Session {
        let root = s.vault().root().to_path_buf();
        s.close();
        s.release();
        drop(s);
        let s = std::sync::Arc::new(session::unlock(root.to_str().unwrap(), PW).unwrap());
        strays::after_unlock(&s);
        std::sync::Arc::into_inner(s).unwrap()
    }

    fn ids(s: &Session, names: &[&str]) -> Vec<i64> {
        names.iter().map(|n| s.db().query_row("SELECT id FROM media WHERE original_name = ?", [n], |r| r.get(0)).unwrap()).collect()
    }

    fn trash(s: &Session, names: &[&str]) {
        let ids = ids(s, names);
        library::trash_items(&s.db(), &ids).unwrap();
        s.mark_dirty();
        s.save().unwrap();
    }

    fn delete_for_good(s: &Session, names: &[&str]) -> Result<(usize, bool), String> {
        let ids = ids(s, names);
        crate::cmd_library::delete_for_good(s, |c| library::delete_forever(c, &ids))
    }

    /// A backup of the library as it is now; its name.
    fn backup(s: &Session) -> String {
        s.save().unwrap();
        let ms = s.vault().back_up_now().unwrap();
        list(s).unwrap().into_iter().find(|b| b.at_ms == ms).unwrap().name
    }

    /// Every item, in the trash or not, opens and holds what it did. Returns how many there are.
    fn all_open(s: &Session, when: &str) -> usize {
        let rows: Vec<(String, String)> =
            s.db().prepare("SELECT original_name, object_id FROM media").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().flatten().collect();
        for (name, object) in &rows {
            let i: u8 = name.trim_end_matches(".jpg").parse().unwrap();
            let got = s.vault().read_object(ObjectKind::Media, &ObjectId::from_hex(object).unwrap());
            assert!(got.is_ok_and(|b| b[..] == vec![i + 1; 60_000][..]), "{when}: {name} opens");
        }
        rows.len()
    }

    /// Files deleted for good after a backup was made, the backup put back
    /// while their bytes are still there: they are whole again, and stay.
    #[test]
    fn what_was_deleted_for_good_since_comes_back_with_the_backup_and_stays() {
        let gone = ["0.jpg", "1.jpg", "2.jpg"];
        for in_trash in [false, true] {
            for relock in [false, true] {
                for reclaimed in [false, true] {
                    let when = format!("in the trash of the backup: {in_trash}, locked since: {relock}, space reclaimed: {reclaimed}");
                    let t = tempfile::tempdir().unwrap();
                    let mut s = vault_with(t.path(), 10);
                    if in_trash {
                        trash(&s, &gone);
                    }
                    let name = backup(&s);
                    if !in_trash {
                        trash(&s, &gone);
                    }
                    delete_for_good(&s, &gone).unwrap();
                    restore(&s, &name).unwrap();
                    if relock {
                        s = reopen(s);
                    }
                    if reclaimed {
                        trash(&s, &["9.jpg"]);
                        delete_for_good(&s, &["9.jpg"]).unwrap();
                        assert!(storage::reclaim_until(&s, &AtomicBool::new(false)).unwrap().packs_removed > 0, "{when}");
                    }
                    let n = if reclaimed { 9 } else { 10 };
                    assert_eq!(all_open(&s, &when), n, "{when}");
                    s = reopen(s);
                    assert_eq!(all_open(&s, &when), n, "{when}");
                    let trashed: i64 = s.db().query_row("SELECT COUNT(*) FROM media WHERE deleted_at IS NOT NULL", [], |r| r.get(0)).unwrap();
                    assert_eq!(trashed, if in_trash { 3 } else { 0 }, "{when}");
                    assert_eq!(strays::look(&s).unwrap().missing, 0, "{when}");
                }
            }
        }
    }

    /// The same, but they were moved by a reclaim before they were deleted: where the backup says they are is nothing any more.
    #[test]
    fn a_deleted_file_is_found_at_the_place_it_was_moved_to() {
        let t = tempfile::tempdir().unwrap();
        let s = vault_with(t.path(), 6);
        let name = backup(&s);
        trash(&s, &["5.jpg"]);
        delete_for_good(&s, &["5.jpg"]).unwrap();
        assert!(storage::reclaim_until(&s, &AtomicBool::new(false)).unwrap().packs_removed > 0);
        trash(&s, &["0.jpg"]);
        delete_for_good(&s, &["0.jpg"]).unwrap();
        restore(&s, &name).unwrap();
        // 5.jpg is really gone, and it is told; 0.jpg was only moved.
        assert_eq!(strays::look(&s).unwrap().missing, 1);
        assert_eq!(strays::missing_to_trash(&s).unwrap(), 1);
        let gone = ids(&s, &["5.jpg"]);
        library::delete_forever(&s.db(), &gone).unwrap();
        assert_eq!(all_open(&s, "moved"), 5);
        storage::reclaim_until(&s, &AtomicBool::new(false)).unwrap();
        assert_eq!(all_open(&s, "after reclaiming"), 5);
    }

    /// A reclaim has emptied a pack and is about to delete it; the backup put
    /// back at that moment lists files in it.
    #[test]
    fn a_pack_about_to_be_deleted_stays_when_the_backup_needs_it() {
        for saved in [false, true] {
            let t = tempfile::tempdir().unwrap();
            let s = vault_with(t.path(), 8);
            let name = backup(&s);
            trash(&s, &["1.jpg", "2.jpg"]);
            delete_for_good(&s, &["1.jpg", "2.jpg"]).unwrap();
            let plan = s.vault().compact(1e-9).unwrap();
            assert!(!plan.retired.is_empty());
            if saved {
                s.save().unwrap();
            }
            restore(&s, &name).unwrap();
            s.save().unwrap();
            storage::delete_emptied(&s, &plan).unwrap();
            assert_eq!(all_open(&s, "half way through a reclaim"), 8);
            let s = reopen(s);
            assert_eq!(all_open(&s, "opened again"), 8);
        }
    }

    /// Files wait to be deleted with the next save (the 30-day clean-up, or a
    /// deletion whose save failed), and a backup that lists them is put back first.
    #[test]
    fn files_waiting_to_be_deleted_stay_when_the_backup_lists_them() {
        let t = tempfile::tempdir().unwrap();
        let s = vault_with(t.path(), 5);
        trash(&s, &["3.jpg"]);
        let name = backup(&s);
        s.db().execute("UPDATE media SET deleted_at = 1000 WHERE deleted_at IS NOT NULL", []).unwrap();
        // The save of the clean-up fails.
        let in_the_way = s.vault().root().join("meta.db.enc.tmp");
        std::fs::create_dir(&in_the_way).unwrap();
        assert!(crate::cmd_library::purge_old_trash(&s).is_err());
        assert_eq!(all_open(&s, "the row is gone"), 4);
        std::fs::remove_dir(&in_the_way).unwrap();
        restore(&s, &name).unwrap();
        s.save().unwrap();
        s.save().unwrap();
        assert_eq!(all_open(&s, "after the next saves"), 5);
        trash(&s, &["0.jpg"]);
        delete_for_good(&s, &["0.jpg"]).unwrap();
        storage::reclaim_until(&s, &AtomicBool::new(false)).unwrap();
        assert_eq!(all_open(&s, "after reclaiming"), 4);
    }

    /// The library from just before another one was put back stays for days,
    /// also when many saves follow and the vault was locked in between.
    #[test]
    fn the_library_from_just_before_stays() {
        let t = tempfile::tempdir().unwrap();
        let s = vault_with(t.path(), 1);
        let name = backup(&s);
        s.db().execute("INSERT INTO folders(id, name, created_at) VALUES (1, 'Work of today', 0)", []).unwrap();
        s.mark_dirty();
        restore(&s, &name).unwrap();
        let before = list(&s).unwrap()[0].name.clone();
        for _ in 0..6 {
            backup(&s);
        }
        let s = reopen(s);
        for _ in 0..6 {
            backup(&s);
        }
        assert!(list(&s).unwrap().iter().any(|b| b.name == before), "still there after twelve more");
        assert!(names(&s).is_empty());
        restore(&s, &before).unwrap();
        assert_eq!(names(&s), ["Work of today"]);
    }

    /// Files added since the backup was made, in the same session: offered at once, not only after the next crash.
    #[test]
    fn files_the_backup_does_not_know_are_offered() {
        let t = tempfile::tempdir().unwrap();
        let s = vault_with(t.path(), 1);
        let name = backup(&s);
        import::add_bytes(&s, None, "7.jpg", &vec![8; 60_000]).unwrap();
        restore(&s, &name).unwrap();
        assert_eq!(strays::look(&s).unwrap().count, 1);
        assert_eq!(strays::recover(&s, &AtomicBool::new(false), &mut |_, _| {}).unwrap(), (1, 0));
        assert_eq!(all_open(&s, "recovered"), 2);
    }
}
