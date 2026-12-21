//! Nothing that is in the vault's files may get lost because the library is
//! an older one, because part of a pack is damaged, or because the drive went
//! away for a moment.

use std::cell::Cell;
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use vault_core::open::{OpenLibrary, open_library};
use vault_core::vault::{BackupMade, HeaderKey, misses_header};
use vault_core::{Access, Error, KdfParams, ObjectId, ObjectKind, Vault, db, known};

const PW: &str = "safety test password";

fn data(i: usize, len: usize) -> Vec<u8> {
    (0..len).map(|k| ((k * 31 + i * 7) % 251) as u8).collect()
}

/// Save the way the app does.
fn save(v: &Vault, conn: &db::Connection) {
    let known = v.known_packs();
    let ch = v.drain_index_changes();
    db::apply_index_changes(conn, &ch).unwrap();
    if let Some(k) = known {
        known::store(conn, &k).unwrap();
    }
    v.save_db(&db::serialize(conn).unwrap()).unwrap();
}

fn open(root: &Path) -> (Vault, OpenLibrary) {
    let v = Vault::unlock(root, PW, Access::ReadWrite).unwrap();
    let lib = open_library(&v).unwrap();
    (v, lib)
}

fn add(v: &Vault, i: usize) -> ObjectId {
    v.add_object(ObjectKind::Media, &data(i, 60_000)[..]).unwrap().0
}

fn reads(v: &Vault, id: &ObjectId, i: usize) -> bool {
    v.read_object(ObjectKind::Media, id).is_ok_and(|b| b[..] == data(i, 60_000)[..])
}

fn reclaim(v: &Vault, conn: &db::Connection) -> Vec<PathBuf> {
    let plan = v.compact(1e-9).unwrap();
    save(v, conn);
    v.finish_compact(&plan).unwrap()
}

/// Put an old copy of the library in place of the current one, as a sync app
/// or a person would (it keeps its old date).
fn put_back(root: &Path, old: &[u8], age: Duration) {
    let p = root.join("meta.db.enc");
    let part = root.join("meta.db.enc.old");
    fs::write(&part, old).unwrap();
    fs::OpenOptions::new().write(true).open(&part).unwrap().set_modified(SystemTime::now() - age).unwrap();
    fs::rename(&part, &p).unwrap();
}

// ---- an older library and newer packs ---------------------------------------------

/// What happened before this was looked after: the older library knows
/// nothing of the newer files, so their packs counted as "unused space".
#[test]
fn an_older_library_never_throws_away_newer_files() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (mut v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    v.set_pack_limit(200_000);
    let conn = db::create_empty().unwrap();
    let old: Vec<(ObjectId, usize)> = (0..6).map(|i| (add(&v, i), i)).collect();
    save(&v, &conn);
    let old_library = fs::read(root.join("meta.db.enc")).unwrap();
    // After that copy: some items go, space is reclaimed (files move to new packs), new ones come.
    for (id, i) in &old {
        if i % 2 == 0 {
            v.delete_object(ObjectKind::Media, id).unwrap();
        }
    }
    save(&v, &conn);
    reclaim(&v, &conn);
    let new: Vec<(ObjectId, usize)> = (10..16).map(|i| (add(&v, i), i)).collect();
    save(&v, &conn);
    drop(v);

    put_back(&root, &old_library, Duration::from_secs(60));
    let (mut v, lib) = open(&root);
    v.set_pack_limit(200_000);
    let conn = lib.conn;
    assert!(lib.index.older && lib.index.needs_mending && lib.index.broken > 0);
    assert!(v.compact(1e-9).is_err(), "no reclaiming before the packs were looked through");
    let m = v.packs().mend(&|| false).unwrap().unwrap();
    assert_eq!((m.moved, m.lost, m.strangers), (3, 3, 6), "three moved, three deleted for good, six never heard of");
    // Work goes on: something new, something deleted, space reclaimed, twice.
    let later = add(&v, 30);
    save(&v, &conn);
    v.delete_object(ObjectKind::Media, &old[1].0).unwrap();
    save(&v, &conn);
    reclaim(&v, &conn);
    reclaim(&v, &conn);
    drop(v);

    let (v, lib) = open(&root);
    assert!(!lib.index.needs_mending, "put right once, and noted: {:?}", lib.index);
    for (id, i) in &new {
        assert!(reads(&v, id, *i), "file {i}, newer than the library, is still there");
    }
    assert!(reads(&v, &later, 30));
    assert!(reads(&v, &old[3].0, 3) && reads(&v, &old[5].0, 5), "moved files were found again");
    assert!(!reads(&v, &old[1].0, 1), "what was really deleted is gone");
}

/// The last line of defence: whatever a caller forgot, a pack is looked at
/// before it is deleted.
#[test]
fn a_pack_with_files_the_library_does_not_list_is_not_deleted() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (mut v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    v.set_pack_limit(100_000);
    let conn = db::create_empty().unwrap();
    let a = add(&v, 1);
    save(&v, &conn);
    let without_b = db::load_index(&conn).unwrap();
    let b = add(&v, 2);
    let c = add(&v, 3);
    save(&v, &conn);
    drop(v);
    let v = Vault::unlock(&root, PW, Access::ReadWrite).unwrap();
    v.load_index(without_b); // an index that has never heard of b and c
    let left = {
        let plan = v.compact(1e-9).unwrap();
        assert!(!plan.retired.is_empty(), "b's pack looks unused");
        v.finish_compact(&plan).unwrap()
    };
    assert!(!left.is_empty(), "but it is kept");
    assert!(!v.packs().take_notes().is_empty(), "and it is told");
    assert!(reads(&v, &a, 1) && reads(&v, &b, 2) && reads(&v, &c, 3));
    assert!(v.packs().contains(&b), "b is listed from now on");
}

#[test]
fn a_crash_before_the_save_leaves_files_that_are_found_at_the_next_start() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    let a = add(&v, 1);
    save(&v, &conn);
    let b = add(&v, 2);
    v.add_object(ObjectKind::Thumbnail, &data(5, 900)[..]).unwrap();
    drop(v); // the app died: b was never saved

    let (v, lib) = open(&root);
    assert!(lib.index.grown && !lib.index.older, "{:?}", lib.index);
    let m = v.packs().mend(&|| false).unwrap().unwrap();
    assert_eq!((m.strangers, m.thumbs, m.moved, m.lost), (1, 0, 0, 0), "the thumbnail belongs to nothing and is made again");
    save(&v, &lib.conn);
    reclaim(&v, &lib.conn);
    drop(v);
    let (v, lib) = open(&root);
    assert!(!lib.index.needs_mending);
    assert!(reads(&v, &a, 1) && reads(&v, &b, 2));
    assert!(v.list_objects(ObjectKind::Media).unwrap().contains(&b), "listed, so it can be offered");
}

/// Two crashes in a row, the first in the middle of a write: what the second
/// one left is written over the first one's rest, and still counts as new.
#[test]
fn a_file_written_over_an_unfinished_one_is_not_mistaken_for_a_deleted_one() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    let a = add(&v, 1);
    save(&v, &conn);
    drop(v);
    let mut f = fs::OpenOptions::new().append(true).open(root.join("packs/media-000001.pack")).unwrap();
    f.write_all(b"MVPE").unwrap();
    f.write_all(&[7u8; 16]).unwrap();
    f.write_all(&9_000_000u64.to_le_bytes()).unwrap();
    f.write_all(&[1u8; 500_000]).unwrap();
    drop(f);

    let (v, lib) = open(&root);
    assert!(v.packs().mend(&|| false).unwrap().is_some());
    save(&v, &lib.conn); // how far the packs go is noted
    let b = add(&v, 2); // written in place of the unfinished one, and never saved
    drop(v);

    let (v, lib) = open(&root);
    assert!(lib.index.grown);
    assert_eq!(v.packs().mend(&|| false).unwrap().unwrap().strangers, 1);
    save(&v, &lib.conn);
    reclaim(&v, &lib.conn);
    assert!(reads(&v, &a, 1) && reads(&v, &b, 2));
}

#[test]
fn closing_before_the_packs_were_looked_through_does_not_forget_it() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    // A library from a build that noted nothing about the packs.
    let conn = db::create_empty().unwrap();
    v.save_db(&db::serialize(&conn).unwrap()).unwrap();
    let id = add(&v, 1);
    let newer = db::create_empty().unwrap();
    save(&v, &newer);
    drop(v);
    // The newest library is damaged: the backup, from before, is used.
    let main = root.join("meta.db.enc");
    fs::write(&main, b"not a library").unwrap();
    let (v, lib) = open(&root);
    assert!(lib.backup.is_some() && lib.index.needs_mending);
    save(&v, &lib.conn); // saved and closed before anything was looked through
    drop(v);
    let (v, lib) = open(&root);
    assert!(lib.backup.is_none());
    assert!(lib.index.needs_mending, "still to be done");
    assert_eq!(v.packs().mend(&|| false).unwrap().unwrap().strangers, 1);
    assert!(reads(&v, &id, 1));
}

#[test]
fn an_old_library_put_back_by_hand_is_noticed_by_its_date() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    add(&v, 1);
    save(&v, &conn);
    let old = fs::read(root.join("meta.db.enc")).unwrap();
    for i in 0..3 {
        conn.execute("INSERT INTO tags(name) VALUES (?)", [format!("t{i}")]).unwrap();
        save(&v, &conn);
    }
    drop(v);
    let (v, lib) = open(&root);
    assert!(!lib.index.older);
    drop((v, lib));
    put_back(&root, &old, Duration::from_secs(86_400));
    let (v, lib) = open(&root);
    assert!(lib.index.older, "older than its own backups");
    assert!(v.packs().is_older());
}

// ---- damage inside a pack ---------------------------------------------------------------

/// Overwrite a few bytes of the entry header in front of an object.
fn hurt_entry(v: &Vault, id: &ObjectId) {
    let (pack, offset, _) = v.object_location(ObjectKind::Media, id).unwrap();
    let mut f = fs::OpenOptions::new().read(true).write(true).open(pack).unwrap();
    f.seek(SeekFrom::Start(offset - 28)).unwrap();
    f.write_all(b"XXXX").unwrap();
}

#[test]
fn a_damaged_entry_header_costs_nothing() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    let ids: Vec<ObjectId> = (0..4).map(|i| add(&v, i)).collect();
    save(&v, &conn);
    hurt_entry(&v, &ids[1]);
    let pack = v.object_location(ObjectKind::Media, &ids[1]).unwrap().0;
    let size = fs::metadata(&pack).unwrap().len();
    drop(v);

    let (v, lib) = open(&root);
    let conn = lib.conn;
    for (i, id) in ids.iter().enumerate() {
        assert!(reads(&v, id, i), "file {i}: its own bytes are fine");
    }
    // The next import used to cut the pack off at the damage (files 1 to 3 gone).
    let later = add(&v, 9);
    save(&v, &conn);
    assert_eq!(fs::metadata(&pack).unwrap().len(), size, "left as it is");
    assert_ne!(v.object_location(ObjectKind::Media, &later).unwrap().0, pack, "a new pack was started");
    // Reclaiming moves what can be read, all of it.
    v.delete_object(ObjectKind::Media, &ids[0]).unwrap();
    save(&v, &conn);
    reclaim(&v, &conn);
    drop(v);
    let (v, _) = open(&root);
    for (i, id) in ids.iter().enumerate().skip(1) {
        assert!(reads(&v, id, i), "file {i} after reclaiming");
    }
    assert!(reads(&v, &later, 9));
}

/// Files behind the damage in a pack an older library never saw can't be
/// listed, so the pack must never count as empty: not now, not next time.
#[test]
fn a_pack_damaged_before_an_older_library_saw_it_is_never_deleted() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (mut v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    v.set_pack_limit(100_000); // two files in each pack
    let conn = db::create_empty().unwrap();
    let a = add(&v, 0);
    save(&v, &conn);
    let old_library = fs::read(root.join("meta.db.enc")).unwrap();
    let new: Vec<ObjectId> = (1..6).map(|i| add(&v, i)).collect();
    save(&v, &conn);
    hurt_entry(&v, &new[1]); // the first one in its pack; new[2] is behind it
    let pack = v.object_location(ObjectKind::Media, &new[2]).unwrap().0;
    drop(v);

    put_back(&root, &old_library, Duration::from_secs(60));
    for round in 0..2 {
        let (mut v, lib) = open(&root);
        v.set_pack_limit(100_000);
        let m = v.packs().mend(&|| false).unwrap();
        assert_eq!(m.map(|m| m.strangers), (round == 0).then_some(3));
        save(&v, &lib.conn);
        // Something of each pack goes, and space is reclaimed.
        v.delete_object(ObjectKind::Media, &new[if round == 0 { 0 } else { 3 }]).unwrap();
        save(&v, &lib.conn);
        reclaim(&v, &lib.conn);
        assert!(pack.is_file(), "round {round}");
        assert!(reads(&v, &a, 0) && reads(&v, &new[4], 5));
    }
}

/// The first unlock with a build that notes how far the packs go, and the
/// last pack ends in a write that never finished: what is written over it and
/// then isn't saved (a crash) is new, not deleted.
#[test]
fn a_library_that_noted_nothing_does_not_count_an_unfinished_write_as_known() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    let a = add(&v, 1);
    // Saved as an older build does: nothing noted.
    db::apply_index_changes(&conn, &v.drain_index_changes()).unwrap();
    v.save_db(&db::serialize(&conn).unwrap()).unwrap();
    drop(v);
    let mut f = fs::OpenOptions::new().append(true).open(root.join("packs/media-000001.pack")).unwrap();
    f.write_all(b"MVPE").unwrap();
    f.write_all(&[7u8; 16]).unwrap();
    f.write_all(&9_000_000u64.to_le_bytes()).unwrap();
    f.write_all(&[1u8; 500_000]).unwrap();
    drop(f);

    let (v, lib) = open(&root);
    assert!(!lib.index.needs_mending, "all it lists is there");
    save(&v, &lib.conn);
    let b = add(&v, 2);
    drop(v); // the app died
    let (v, lib) = open(&root);
    assert!(lib.index.grown);
    assert_eq!(v.packs().mend(&|| false).unwrap().unwrap().strangers, 1);
    save(&v, &lib.conn);
    reclaim(&v, &lib.conn);
    assert!(reads(&v, &a, 1) && reads(&v, &b, 2));
}

/// Mending while files are being added: a file that is just being written
/// isn't damage.
#[test]
fn a_pack_that_is_written_to_meanwhile_is_not_taken_for_a_damaged_one() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    save(&v, &conn);
    add(&v, 1);
    drop(v); // (never saved)
    let (v, lib) = open(&root);
    let packs = v.packs();
    std::thread::scope(|s| {
        let adding = s.spawn(|| (0..300).map(|i| v.add_object(ObjectKind::Media, &data(i, 3000)[..]).unwrap().0).collect::<Vec<_>>());
        assert!(packs.mend(&|| false).unwrap().is_some());
        for _ in 0..30 {
            packs.scan_all().unwrap();
        }
        adding.join().unwrap();
    });
    assert!(v.known_packs().unwrap().doubtful.is_empty());
    save(&v, &lib.conn);
    assert!(known::load(&lib.conn).unwrap().doubtful.is_empty());
}

#[test]
fn a_pack_whose_first_bytes_are_damaged_is_left_alone() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    let id = add(&v, 1);
    save(&v, &conn);
    let pack = v.object_location(ObjectKind::Media, &id).unwrap().0;
    drop(v);
    let mut f = fs::OpenOptions::new().write(true).open(&pack).unwrap();
    f.write_all(b"????????").unwrap();
    drop(f);
    let (v, lib) = open(&root);
    let later = add(&v, 2);
    save(&v, &lib.conn);
    assert!(reads(&v, &id, 1) && reads(&v, &later, 2));
    assert_ne!(v.object_location(ObjectKind::Media, &later).unwrap().0, pack);
}

// ---- reclaiming, stopped and disturbed -----------------------------------------------------

#[test]
fn a_file_deleted_while_it_is_copied_stays_deleted_and_stopping_leaves_everything_readable() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (mut v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    v.set_pack_limit(250_000);
    let conn = db::create_empty().unwrap();
    let ids: Vec<ObjectId> = (0..12).map(|i| add(&v, i)).collect();
    save(&v, &conn);
    for i in [0, 4, 8] {
        v.delete_object(ObjectKind::Media, &ids[i]).unwrap();
    }
    save(&v, &conn);
    // Object 1 is deleted in the middle of being copied (asked inside the copy).
    let asked = Cell::new(0);
    let plan = v
        .compact_until(1e-9, &|| {
            asked.set(asked.get() + 1);
            if asked.get() == 3 {
                v.delete_object(ObjectKind::Media, &ids[1]).unwrap();
            }
            asked.get() > 8
        })
        .unwrap();
    save(&v, &conn);
    v.finish_compact(&plan).unwrap();
    drop(v);
    let (v, lib) = open(&root);
    assert!(!lib.index.needs_mending, "{:?}", lib.index);
    for (i, id) in ids.iter().enumerate() {
        let kept = ![0, 1, 4, 8].contains(&i);
        assert_eq!(v.packs().contains(id), kept, "file {i}");
        assert!(!kept || reads(&v, id, i), "file {i}");
    }
}

#[test]
fn a_vault_that_was_let_go_is_not_written_to_by_a_job_that_still_runs() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (mut v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    let id = add(&v, 1);
    save(&v, &conn);
    let packs = v.packs();
    v.release();
    assert!(packs.append_raw(ObjectKind::Media, ObjectId::random(), &data(1, 100)[..]).is_err());
    assert!(reads(&v, &id, 1), "reading still works");
}

// ---- the copies made while reclaiming --------------------------------------------------------

/// Change one byte of a file on the drive.
fn flip(path: &Path, at: u64) {
    let mut f = fs::OpenOptions::new().read(true).write(true).open(path).unwrap();
    let mut b = [0u8; 1];
    f.seek(SeekFrom::Start(at)).unwrap();
    f.read_exact(&mut b).unwrap();
    f.seek(SeekFrom::Start(at)).unwrap();
    f.write_all(&[!b[0]]).unwrap();
}

/// The drive doesn't keep a copy as it was written: what it was made from stays.
#[test]
fn a_copy_that_went_wrong_never_costs_the_good_one() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    let ids: Vec<ObjectId> = (0..3).map(|i| add(&v, i)).collect();
    save(&v, &conn);
    v.delete_object(ObjectKind::Media, &ids[0]).unwrap();
    save(&v, &conn);
    let old = v.object_location(ObjectKind::Media, &ids[1]).unwrap().0;
    let new = root.join("packs").join("media-000002.pack");
    // Both are copied, and not looked at yet.
    let hurt = Cell::new(false);
    let plan = v
        .compact_until(1e-9, &|| {
            if !hurt.get() && fs::metadata(&new).is_ok_and(|m| m.len() > 120_000) {
                flip(&new, 40_000);
                hurt.set(true);
            }
            false
        })
        .unwrap();
    assert!(hurt.get());
    assert_eq!((plan.bad_copies, plan.moved, plan.retired.len()), (1, 0, 0));
    assert!(v.packs().take_notes().iter().any(|n| n.contains("something else than was written")));
    save(&v, &conn);
    v.finish_compact(&plan).unwrap();
    assert!(old.is_file());
    drop(v);
    let (v, lib) = open(&root);
    assert!(reads(&v, &ids[1], 1) && reads(&v, &ids[2], 2));
    // The next time it works, and the copy that went wrong goes with the rest.
    let conn = lib.conn;
    reclaim(&v, &conn);
    assert!(!old.is_file() && !new.is_file());
    assert!(reads(&v, &ids[1], 1) && reads(&v, &ids[2], 2));
}

#[test]
fn what_is_damaged_already_is_carried_over_as_it_is() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    let ids: Vec<ObjectId> = (0..4).map(|i| add(&v, i)).collect();
    save(&v, &conn);
    let stored = |id: &ObjectId| {
        let (path, at, len) = v.object_location(ObjectKind::Media, id).unwrap();
        fs::read(&path).unwrap()[at as usize..(at + len) as usize].to_vec()
    };
    let old = v.object_location(ObjectKind::Media, &ids[1]).unwrap();
    // One inside, one at its first bytes.
    flip(&old.0, old.1 + 30_000);
    flip(&old.0, v.object_location(ObjectKind::Media, &ids[2]).unwrap().1);
    let before = [stored(&ids[1]), stored(&ids[2])];
    v.delete_object(ObjectKind::Media, &ids[0]).unwrap();
    save(&v, &conn);
    let plan = v.compact(1e-9).unwrap();
    assert_eq!((plan.damaged, plan.moved, plan.bad_copies), (2, 3, 0));
    assert!(v.packs().take_notes().iter().any(|n| n.contains("2 files in it were damaged already")));
    save(&v, &conn);
    v.finish_compact(&plan).unwrap();
    assert!(!old.0.is_file());
    assert!([stored(&ids[1]), stored(&ids[2])] == before, "byte for byte");
    assert!(reads(&v, &ids[3], 3) && !reads(&v, &ids[1], 1));
}

// ---- the clock was wrong for a while ---------------------------------------------------------

#[test]
fn a_backup_from_the_future_does_not_stop_new_ones_nor_make_the_library_an_old_one() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    add(&v, 1);
    save(&v, &conn);
    let year = Duration::from_secs(365 * 86_400);
    let ahead = SystemTime::now() + year;
    let ms = ahead.duration_since(SystemTime::UNIX_EPOCH).unwrap().as_millis();
    let future = root.join("meta-backups").join(format!("meta-{ms:015}.db.enc"));
    fs::copy(root.join("meta.db.enc"), &future).unwrap();
    fs::OpenOptions::new().write(true).open(&future).unwrap().set_modified(ahead).unwrap();
    drop(v);
    let (v, lib) = open(&root);
    assert!(!lib.index.older && !v.packs().is_older());
    // Backups go on, dated now, and the newest one is really the newest.
    for b in v.db_backups().unwrap().iter().filter(|b| **b != future) {
        fs::remove_file(b).unwrap();
    }
    tag(&lib.conn, "new");
    let bytes = db::serialize(&lib.conn).unwrap();
    assert_eq!(v.save_db_with(&bytes, Some(Duration::from_secs(600))).unwrap(), BackupMade::Made);
    assert_eq!(v.save_db_with(&bytes, Some(Duration::from_secs(600))).unwrap(), BackupMade::NotDue);
    let list = v.db_backups().unwrap();
    assert_eq!((list.len(), &list[0]), (2, &future));
    assert!(u128::from(vault_core::vault::backup_ms(&list[1]).unwrap()) < ms - 86_400_000);
    let made = v.back_up_now().unwrap();
    assert!(u128::from(made) < ms - 86_400_000);
    assert!(future.is_file(), "it goes when its time has come, not before");
}

#[test]
fn thinning_out_backups_for_room_keeps_the_way_back_and_the_held_ones() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_millis() as u64;
    let day = 86_400_000;
    let dir = root.join("meta-backups");
    let file = |back: u64, what: &str| dir.join(format!("meta-{:015}{what}.db.enc", now - back * day));
    let way_back = file(20, "-before-upgrade");
    let held = file(12, "");
    let old: Vec<PathBuf> = [9, 8, 6, 5, 4, 3].into_iter().map(|d| file(d, "")).collect();
    for p in old.iter().chain([&way_back, &held]) {
        fs::copy(root.join("meta.db.enc"), p).unwrap();
    }
    v.hold_backups(vec![(now - 12 * day, now + day)]);
    let before = v.db_backups().unwrap();
    let gone = v.thin_backups();
    assert!(gone >= 3, "{gone}");
    let left = v.db_backups().unwrap();
    assert_eq!(left.len(), before.len() - gone);
    assert!(way_back.is_file() && held.is_file());
    assert_eq!(left[left.len() - 2..], before[before.len() - 2..], "the newest two");
    assert_eq!(v.thin_backups(), 0, "once is enough");
}

// ---- the library file and its backups --------------------------------------------------------

fn tag(conn: &db::Connection, name: &str) {
    conn.execute("INSERT INTO tags(name) VALUES (?)", [name]).unwrap();
}

fn tags(conn: &db::Connection) -> Vec<String> {
    conn.prepare("SELECT name FROM tags ORDER BY id").unwrap().query_map([], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect()
}

#[test]
fn a_library_damaged_inside_falls_back_and_is_put_aside_not_backed_up() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    tag(&conn, "good");
    save(&v, &conn);
    // Decrypts fine, but isn't a sound library any more.
    let mut broken = db::serialize(&conn).unwrap().to_vec();
    for b in &mut broken[4096..] {
        *b = 0x5a;
    }
    v.save_db(&broken).unwrap();
    let bad_file = fs::read(root.join("meta.db.enc")).unwrap();
    drop(v);

    let (v, lib) = open(&root);
    assert!(lib.backup.is_some() && lib.why.is_some());
    assert_eq!(tags(&lib.conn), ["good"]);
    tag(&lib.conn, "after");
    save(&v, &lib.conn);
    assert_eq!(fs::read(root.join("meta.db.enc.damaged")).unwrap(), bad_file, "kept under another name");
    for b in v.db_backups().unwrap() {
        assert_ne!(fs::read(&b).unwrap(), bad_file, "a damaged library is never a backup");
    }
    drop(v);
    let (_v, lib) = open(&root);
    assert!(lib.backup.is_none());
    assert_eq!(tags(&lib.conn), ["good", "after"]);
}

#[test]
fn a_library_from_a_newer_version_stops_instead_of_going_back() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    save(&v, &conn);
    conn.pragma_update(None, "user_version", 999).unwrap();
    save(&v, &conn);
    drop(v);
    let v = Vault::unlock(&root, PW, Access::ReadWrite).unwrap();
    assert!(matches!(open_library(&v), Err(Error::UnsupportedVersion(999))));
    assert!(!v.fell_back());
}

#[test]
fn the_library_is_kept_as_it_was_before_an_upgrade_reaches_the_disk() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    tag(&conn, "x");
    save(&v, &conn);
    save(&v, &conn);
    let on_disk = fs::read(root.join("meta.db.enc")).unwrap();
    drop(v);
    let (v, lib) = open(&root);
    assert_eq!(lib.upgraded_from, None);
    assert_eq!(lib.kept, BackupMade::NotDue, "the newest backup is from a moment ago");
    // As for an upgrade: made whatever the age of the newest one.
    assert_eq!(v.keep_before_upgrade(None, 0), BackupMade::Made);
    let newest = v.db_backups().unwrap().pop().unwrap();
    assert_eq!(fs::read(&newest).unwrap(), on_disk);
    tag(&lib.conn, "y");
    save(&v, &lib.conn);
    assert_eq!(fs::read(&newest).unwrap(), on_disk, "saving doesn't touch the copy");
    // It stays when many more are made the same day (the others make room), and it has a time like any other.
    for _ in 0..8 {
        save(&v, &lib.conn);
    }
    assert_eq!(fs::read(&newest).unwrap(), on_disk);
    assert!(vault_core::vault::backup_ms(&newest).is_some());
    assert!(v.db_backups().unwrap().len() <= 3 + 2 + 1, "{:?}", v.db_backups());
    assert_ne!(fs::read(root.join("meta.db.enc")).unwrap(), on_disk);
}

#[test]
fn a_backup_that_cannot_be_made_is_told_and_the_save_goes_on() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    v.save_db(&db::serialize(&conn).unwrap()).unwrap();
    fs::remove_dir_all(root.join("meta-backups")).unwrap();
    fs::write(root.join("meta-backups"), b"in the way").unwrap();
    tag(&conn, "saved anyway");
    let made = v.save_db_with(&db::serialize(&conn).unwrap(), Some(Duration::ZERO)).unwrap();
    assert!(matches!(made, BackupMade::Failed(_)), "{made:?}");
    fs::remove_file(root.join("meta-backups")).unwrap();
    let (bytes, _) = v.load_db().unwrap();
    assert_eq!(tags(&db::deserialize(&bytes).unwrap()), ["saved anyway"]);
}

#[test]
fn half_made_backups_and_an_old_format_description_are_tidied_at_unlock() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    save(&v, &conn);
    save(&v, &conn);
    let n = v.db_backups().unwrap().len();
    drop(v);
    let part = root.join("meta-backups/meta-000000000000001.db.enc.part");
    fs::write(&part, b"half").unwrap();
    let doc = fs::read_dir(&root).unwrap().flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "md" || e == "txt")).unwrap();
    let text = fs::read(&doc).unwrap();
    fs::write(&doc, b"an older description").unwrap();
    let (v, _) = open(&root);
    assert!(!part.exists());
    assert_eq!(v.db_backups().unwrap().len(), n, "real backups stay");
    assert_eq!(fs::read(&doc).unwrap(), text);
}

#[test]
fn a_held_backup_stays_until_its_time() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    save(&v, &conn);
    v.back_up_now().unwrap();
    let held = v.back_up_now().unwrap();
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_millis() as u64;
    let more = |v: &Vault| {
        for _ in 0..6 {
            v.back_up_now().unwrap();
        }
    };
    let there = |v: &Vault| v.db_backups().unwrap().iter().any(|p| vault_core::vault::backup_ms(p) == Some(held));
    // Told by the library, so also after locking.
    known::hold_backups(&conn, &[(held, now + 600_000)]).unwrap();
    save(&v, &conn);
    v.hold_backups(known::held_backups(&conn));
    more(&v);
    assert!(there(&v));
    drop(v);
    let (v, _) = open(&root);
    more(&v);
    assert!(there(&v));
    v.hold_backups(vec![(held, now)]);
    more(&v);
    assert!(!there(&v), "its time is over");
}

/// The first backup of a day is made when the vault is opened: a held one
/// isn't pushed out by that either.
#[test]
fn a_held_backup_stays_when_the_next_one_is_made_at_unlock() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    let hour = 3_600_000u64;
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_millis() as u64;
    // Yesterday's, all within a moment: only the first one and the newest are kept by the usual rule.
    let day = (now / (24 * hour) - 1) * 24 * hour + 12 * hour;
    let held = day + 1;
    known::hold_backups(&conn, &[(held, now + 24 * hour)]).unwrap();
    save(&v, &conn);
    let dir = root.join("meta-backups");
    let file = |ms: u64| dir.join(format!("meta-{ms:015}.db.enc"));
    for p in v.db_backups().unwrap() {
        fs::remove_file(p).unwrap();
    }
    for i in 0..6 {
        fs::copy(root.join("meta.db.enc"), file(day + i)).unwrap();
    }
    drop(v);
    let (v, lib) = open(&root);
    assert_eq!(lib.kept, BackupMade::Made);
    assert!(!file(day + 2).exists(), "the usual rule");
    assert!(file(held).exists());
    drop(v);
}

// ---- vault.json ------------------------------------------------------------------------------

fn opens(root: &Path, password: &str) -> bool {
    Vault::unlock(root, password, Access::ReadOnly).is_ok()
}

fn opens_with(root: &Path, words: &str) -> bool {
    Vault::unlock_with_recovery(root, words, Access::ReadOnly).is_ok()
}

/// A change of the password or the words that couldn't be written never comes
/// into effect later, whatever is written afterwards.
#[test]
fn a_header_change_that_failed_stays_failed() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (mut v, words) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    save(&v, &conn);
    let in_the_way = root.join("vault.json.tmp");
    fs::create_dir(&in_the_way).unwrap();
    assert!(v.change_password("another password").is_err());
    assert!(v.turn_password_off().is_err());
    assert!(v.reset_recovery().is_err());
    assert!(v.begin_plain().is_err() && v.conversion().is_none());
    fs::remove_dir(&in_the_way).unwrap();
    // What writes it again: "Check for damage", and a save that finds it gone.
    assert_eq!(v.mend_header_files().unwrap(), 0);
    fs::remove_file(root.join("vault.json")).unwrap();
    fs::remove_file(root.join("vault.json.bak")).unwrap();
    save(&v, &conn);
    drop(v);
    assert!(opens(&root, PW) && opens_with(&root, words.as_str()));
    assert!(!opens(&root, "another password"));
    assert!(Vault::open_without_password(&root, Access::ReadOnly).is_err());
}

/// Only the copy of vault.json can't be written: the change counts (so the
/// words are shown), and the copy follows with the next save.
#[test]
fn new_words_are_shown_when_only_the_copy_failed() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (mut v, old) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    save(&v, &conn);
    let in_the_way = root.join("vault.json.bak.tmp");
    fs::create_dir(&in_the_way).unwrap();
    let new = v.reset_recovery().unwrap();
    assert!(v.header_is_behind());
    assert!(opens_with(&root, new.as_str()) && !opens_with(&root, old.as_str()));
    fs::remove_dir(&in_the_way).unwrap();
    save(&v, &conn);
    assert!(!v.header_is_behind());
    assert_eq!(fs::read(root.join("vault.json")).unwrap(), fs::read(root.join("vault.json.bak")).unwrap());
}

/// The drive stops answering in the middle of it: it can't be told which
/// header is there. New words are shown then, and the next save decides it.
#[test]
fn when_it_cannot_be_told_whether_the_words_arrived_they_are_shown() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (mut v, old) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    save(&v, &conn);
    // Neither replaced nor read: as good as a drive that doesn't answer.
    let main = root.join("vault.json");
    let stuck = |yes: bool| {
        if yes {
            fs::remove_file(&main).unwrap();
            fs::create_dir(&main).unwrap();
            fs::write(main.join("x"), b"").unwrap();
        } else {
            fs::remove_dir_all(&main).unwrap();
        }
    };
    stuck(true);
    let new = v.reset_recovery().unwrap();
    assert!(v.header_is_behind());
    stuck(false);
    save(&v, &conn);
    assert!(!v.header_is_behind());
    assert!(opens_with(&root, new.as_str()) && !opens_with(&root, old.as_str()));
    // A password is known to whoever chose it: it doesn't count, and that is settled too.
    stuck(true);
    assert!(matches!(v.change_password("another password"), Err(Error::HeaderUnsure(_))));
    stuck(false);
    save(&v, &conn);
    drop(v);
    assert!(opens(&root, PW) && !opens(&root, "another password"));
}

// ---- the vault's folder ------------------------------------------------------------------------

/// The drive is unplugged: a save fails, and no new folder with half a vault
/// in it appears. Plugged in again, everything goes on.
#[cfg(unix)] // Windows doesn't rename a folder with an open file in it
#[test]
fn a_drive_that_went_away_gets_no_new_half_vault() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let away = t.path().join("unplugged");
    let (v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    let a = add(&v, 1);
    save(&v, &conn);
    let b = add(&v, 2);
    fs::rename(&root, &away).unwrap();
    let ch = v.drain_index_changes();
    db::apply_index_changes(&conn, &ch).unwrap();
    assert!(v.save_db(&db::serialize(&conn).unwrap()).is_err());
    assert!(matches!(v.open_object(ObjectKind::Media, &a), Err(Error::Io(_))), "out of reach, not missing");
    assert!(!root.exists(), "nothing is made where the vault used to be");
    fs::rename(&away, &root).unwrap();
    let c = add(&v, 3);
    save(&v, &conn);
    drop(v);
    let (v, _) = open(&root);
    assert!(reads(&v, &a, 1) && reads(&v, &b, 2) && reads(&v, &c, 3));
}

#[test]
fn another_vault_in_the_same_place_is_never_saved_over() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    save(&v, &conn);
    let (other, _) = Vault::create(&t.path().join("o"), PW, KdfParams::TEST_ONLY).unwrap();
    drop(other);
    let own = fs::read(root.join("vault.json")).unwrap();
    fs::copy(t.path().join("o/vault.json"), root.join("vault.json")).unwrap();
    assert!(v.save_db(&db::serialize(&conn).unwrap()).is_err());
    // Its own header lost while it is open: written again with the next save.
    fs::remove_file(root.join("vault.json")).unwrap();
    fs::remove_file(root.join("vault.json.bak")).unwrap();
    v.save_db(&db::serialize(&conn).unwrap()).unwrap();
    assert_eq!(fs::read(root.join("vault.json")).unwrap(), own);
}

#[test]
fn a_lost_header_is_put_back_from_a_copy_that_really_fits() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (v, phrase) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    let id = add(&v, 1);
    save(&v, &conn);
    let copy = v.header().clone();
    drop(v);
    let (o, _) = Vault::create(&t.path().join("o"), PW, KdfParams::TEST_ONLY).unwrap();
    let other = o.header().clone();
    assert!(!misses_header(&root));
    assert!(Vault::restore_header(&root, &copy, &HeaderKey::Password(PW)).is_err(), "nothing to put back");

    fs::remove_file(root.join("vault.json.bak")).unwrap();
    fs::write(root.join("vault.json"), b"{ damaged").unwrap();
    assert!(misses_header(&root));
    assert!(!Vault::restore_header(&root, &copy, &HeaderKey::Password("wrong")).unwrap());
    assert!(!Vault::restore_header(&root, &other, &HeaderKey::Password(PW)).unwrap(), "another vault's header with the same password");
    assert!(misses_header(&root), "nothing was written");
    assert!(Vault::restore_header(&root, &copy, &HeaderKey::Password(PW)).unwrap());
    assert_eq!(fs::read(root.join("vault.json.damaged")).unwrap(), b"{ damaged");
    let (v, _) = open(&root);
    assert!(reads(&v, &id, 1));
    drop(v);
    // With the 24 words too.
    fs::remove_file(root.join("vault.json")).unwrap();
    fs::remove_file(root.join("vault.json.bak")).unwrap();
    assert!(Vault::restore_header(&root, &copy, &HeaderKey::Words(phrase.as_str())).unwrap());
    let (v, _) = open(&root);
    assert!(reads(&v, &id, 1));
}

#[test]
fn checking_an_object_can_be_stopped_and_tells_damage_from_a_drive_that_does_not_answer() {
    /// Stops answering when told to.
    struct Drive<'a>(std::io::Cursor<Vec<u8>>, &'a Cell<bool>);
    impl Read for Drive<'_> {
        fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
            if self.1.get() {
                return Err(std::io::Error::other("the device is not ready"));
            }
            self.0.read(b)
        }
    }
    impl Seek for Drive<'_> {
        fn seek(&mut self, p: SeekFrom) -> std::io::Result<u64> {
            self.0.seek(p)
        }
    }
    let key = vault_core::crypto::random_key();
    let id = ObjectId::random();
    let mut w = vault_core::stream::ObjectWriter::new(std::io::Cursor::new(Vec::new()), id, ObjectKind::Media, 12).unwrap();
    w.write_all(&data(1, 50_000)).unwrap();
    let bytes = w.finish(&key).unwrap().0.into_inner();
    let gone = Cell::new(false);
    let open = |b: &[u8]| vault_core::ObjectReader::open(Drive(std::io::Cursor::new(b.to_vec()), &gone), &key, id, None).unwrap();
    assert!(open(&bytes).verify_until(&|| false).unwrap());
    assert!(!open(&bytes).verify_until(&|| true).unwrap(), "stopped");
    let mut hurt = bytes.clone();
    hurt[30_000] ^= 1;
    assert!(matches!(open(&hurt).verify_until(&|| false), Err(Error::Corrupt(_))));
    let mut r = open(&bytes);
    gone.set(true);
    assert!(matches!(r.verify_until(&|| false), Err(Error::Io(_))), "not damage");
}
