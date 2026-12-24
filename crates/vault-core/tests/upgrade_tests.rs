//! The upgrade to schema v23 (smaller fingerprints and look-alike graph,
//! nothing left of smart search) changes nothing else, and wherever it is cut
//! short the library on disk is a whole one: the old or the new.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use rusqlite::params;
use vault_core::db::{self, Connection};
use vault_core::open::{OpenLibrary, open_library, open_library_with};
use vault_core::prints::{self, SavedGraph};
use vault_core::vault::{BackupMade, is_before_upgrade};
use vault_core::{Access, Error, KdfParams, ObjectId, ObjectKind, Vault, known};

const PW: &str = "upgrade test password";

struct Dice(u64);
impl Dice {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32 - 0.5
    }
    fn print(&mut self, dim: usize) -> Vec<f32> {
        let v: Vec<f32> = (0..dim).map(|_| self.next() + self.next()).collect();
        let l = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        v.iter().map(|x| x / l).collect()
    }
}

fn floats(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

/// The saved look-alike graph as builds up to v22 wrote it.
fn old_graph(model: i64, dim: u32, faces: &[(i64, Vec<f32>)]) -> Vec<u8> {
    let mut b = b"MVFG\x01".to_vec();
    b.extend(model.to_le_bytes());
    b.extend(64u32.to_le_bytes());
    b.extend(0.28f32.to_le_bytes());
    b.extend(dim.to_le_bytes());
    b.extend((faces.len() as u32).to_le_bytes());
    for (i, (id, print)) in faces.iter().enumerate() {
        b.extend(id.to_le_bytes());
        b.extend(prints::check(print).to_le_bytes());
        let mut near: Vec<u32> = (1..=40).map(|j| ((i + j * 37) % faces.len()) as u32).filter(|j| *j as usize != i).collect();
        near.sort_unstable();
        near.dedup();
        b.extend((near.len() as u32).to_le_bytes());
        for n in near {
            b.extend(n.to_le_bytes());
            b.extend(0.5f32.to_le_bytes());
        }
    }
    b
}

/// Faces of the newer model (number, fingerprint), as [`old_library`] makes them.
fn prints_of(faces: i64) -> Vec<(i64, Vec<f32>)> {
    let mut d = Dice(0x2545_f491_4f6c_dd1d);
    (0..faces).map(|k| (k * 3 + 1, d.print(512))).collect()
}

/// A library as a build with schema v22 left it, with something in every table.
fn old_library(faces: i64) -> Connection {
    // (v23 added no table and no column: only what is in them differs, and one index.)
    let c = db::create_empty().unwrap();
    c.execute_batch(
        "INSERT INTO folders(id, parent_id, name, created_at, person, pinned, color, emoji, note) VALUES
            (1, NULL, 'Ümit', 5, 1, 0, NULL, NULL, 'a note'), (2, NULL, 'Trips', 6, 0, 1, '#fff', 'x', NULL), (3, 2, '2019', 7, 0, 0, NULL, NULL, NULL), (4, NULL, 'Bea', 8, 1, 0, NULL, NULL, NULL);
         INSERT INTO tags(id, name, color) VALUES (1, 'sea', NULL), (2, 'Şile', '#123');
         INSERT INTO folder_tags VALUES (2, 1);
         INSERT INTO presets(name, settings_json) VALUES ('p', '{}'); INSERT INTO layouts(name, settings_json) VALUES ('l', '{}');
         INSERT INTO free_layouts(name, settings_json) VALUES ('f', '{}'); INSERT INTO settings VALUES ('key', 'value');
         INSERT INTO face_not_same VALUES (1, 4);
         INSERT INTO plain_files VALUES ('00', 'a/b.jpg', NULL);
         INSERT INTO thumb_bundles VALUES ('b1', 2, 1, 1, 10, x'0102', 9);",
    )
    .unwrap();
    // (Tables other work adds at every opening: also here they have something in them.)
    if c.prepare("SELECT 1 FROM left_out").is_ok() {
        c.execute("INSERT INTO left_out(folder_id) VALUES (3)", []).unwrap();
    }
    if c.prepare("SELECT 1 FROM clips_sharp").is_ok() {
        c.execute("INSERT INTO clips_sharp(object_id) VALUES ('0a')", []).unwrap();
    }
    for i in 1..=200i64 {
        c.execute(
            "INSERT INTO media(id, object_id, thumb_object_id, folder_id, kind, original_name, ext, size, width, height, sha256, imported_at, favourite, weight, \
             deleted_at, taken_at, views, faces_state, faces_model, clip_state, phash, sketch, note) \
             VALUES (?1, lower(hex(randomblob(16))), lower(hex(randomblob(16))), ?2, ?3, ?4, 'jpg', ?5, 4000, 3000, 'h', ?1, ?6, 1.5, ?7, 99, ?1, 1, 1, ?8, ?1, '43', 'ö')",
            params![i, i % 3 + 1, ["image", "video", "gif", "file"][i as usize % 4], format!("Çay {i}.jpg"), i * 1000, i % 2, (i % 50 == 0).then_some(1234), i % 2],
        )
        .unwrap();
        c.execute("INSERT INTO clip(media_id, vec, f16) VALUES (?, randomblob(1024), 1)", [i]).unwrap();
        if i % 4 == 0 {
            c.execute("INSERT INTO media_tags VALUES (?, 2)", [i]).unwrap();
            c.execute("INSERT INTO bookmarks(media_id, position_ms, note, created_at) VALUES (?, 5, 'b', 1)", [i]).unwrap();
            for (kind, model) in [("depth", "v2-small@518~1"), ("outline", "birefnet@1024"), ("plate", "x")] {
                c.execute(
                    "INSERT INTO derived SELECT id, ?2, ?3, lower(hex(randomblob(16))), object_id, 268332, 77 FROM media WHERE id = ?1",
                    params![i, kind, model],
                )
                .unwrap();
            }
        }
    }
    let put = |id: i64, print: Vec<u8>, model: i64| {
        c.execute(
            "INSERT INTO faces(id, media_id, frame_ms, x, y, w, h, score, descriptor, person_id, model, auto, named_at, hidden, px, sharp, turn) \
             VALUES (?1, ?2, ?1, 0.1, 0.2, 0.3, 0.4, 0.9, ?3, ?4, ?5, ?6, ?1, ?7, 120.5, 33.25, 7)",
            params![id, id % 200 + 1, print, [None, Some(1), Some(4)][id as usize % 3], model, id % 2, (id % 11 == 0) as i64],
        )
        .unwrap();
        if id % 5 == 0 {
            c.execute("INSERT INTO face_rejects VALUES (?, 4)", [id]).unwrap();
        }
    };
    let new = prints_of(faces);
    for (id, v) in &new {
        put(*id, floats(v), 1);
    }
    let mut d = Dice(77);
    let far = 1_000_000;
    for k in 0..40 {
        put(far + k, floats(&d.print(128)), 0);
    }
    // One that doesn't suit the small form, one without any.
    let mut odd = d.print(512);
    odd[9] = 4.0;
    put(far + 100, floats(&odd), 1);
    put(far + 101, vec![0], 0);
    c.execute("INSERT INTO face_graph VALUES (1, ?)", [old_graph(1, 512, &new)]).unwrap();
    c.execute("INSERT INTO face_graph VALUES (0, x'4d56464701ff')", []).unwrap();
    c.execute_batch("CREATE INDEX media_need_smart ON media(id) WHERE clip_state = 0; PRAGMA user_version = 22;").unwrap();
    c
}

/// Every row of every table as text, except what v23 changes on purpose.
fn rows(c: &Connection) -> BTreeMap<String, Vec<String>> {
    let names = |sql: &str| -> Vec<String> { c.prepare(sql).unwrap().query_map([], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect() };
    let mut out = BTreeMap::new();
    for t in names("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite%'") {
        if t == "clip" || t == "face_graph" || t == "objects" {
            continue;
        }
        let cols = names(&format!("SELECT name FROM pragma_table_info('{t}')")).into_iter().filter(|n| n != "descriptor" && n != "clip_state").collect::<Vec<_>>();
        let mut list = names(&format!("SELECT {} FROM {t}", cols.iter().map(|n| format!("quote({n})")).collect::<Vec<_>>().join(" || '|' || ")));
        list.retain(|l| !l.starts_with("'packs:known'"));
        list.sort();
        out.insert(t, list);
    }
    out.insert("(what there is)".into(), names("SELECT type || ' ' || name || ' ' || IFNULL(sql, '') FROM sqlite_master WHERE name <> 'media_need_smart' ORDER BY 1"));
    out
}

fn stored(c: &Connection) -> Vec<(i64, Vec<u8>)> {
    c.prepare("SELECT id, descriptor FROM faces ORDER BY id").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|x| x.unwrap()).collect()
}

fn version(c: &Connection) -> i64 {
    c.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap()
}

fn save(v: &Vault, conn: &Connection) -> vault_core::Result<()> {
    let known = v.known_packs();
    db::apply_index_changes(conn, &v.drain_index_changes())?;
    if let Some(k) = known {
        known::store(conn, &k)?;
    }
    v.save_db(&db::serialize(conn)?)
}

fn open(root: &Path) -> (Vault, OpenLibrary) {
    let v = Vault::unlock(root, PW, Access::ReadWrite).unwrap();
    let lib = open_library(&v).unwrap();
    (v, lib)
}

/// A vault with that library in it (and one stored file).
fn vault(root: &Path, lib: &Connection) -> ObjectId {
    let (v, _) = Vault::create(root, PW, KdfParams::TEST_ONLY).unwrap();
    let id = v.add_object(ObjectKind::Media, &b"an original"[..]).unwrap().0;
    save(&v, lib).unwrap();
    id
}

#[test]
fn everything_is_there_after_the_upgrade_and_the_library_is_smaller() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let old = old_library(3000);
    let (before, prints_before, size) = (rows(&old), stored(&old), db::serialize(&old).unwrap().len());
    let original = vault(&root, &old);
    let file = fs::read(root.join("meta.db.enc")).unwrap();

    let v = Vault::unlock(&root, PW, Access::ReadWrite).unwrap();
    let told = Cell::new(Vec::new());
    let lib = open_library_with(&v, &|n| told.set([told.take(), vec![n]].concat())).unwrap();
    assert_eq!((told.take(), lib.bytes), (vec![size], size), "told once, before it starts");
    assert_eq!((lib.upgraded_from, version(&lib.conn)), (Some(22), db::SCHEMA_VERSION));
    let now = rows(&lib.conn);
    for (table, was) in &before {
        assert!(!was.is_empty(), "the test has something in {table}");
        assert!(now.get(table) == Some(was), "{table} differs");
    }
    assert_eq!(now.len(), before.len());

    // Fingerprints: the same faces, hardly different, a quarter of the size.
    let after = stored(&lib.conn);
    assert_eq!(after.len(), prints_before.len());
    for ((id, was), (id2, is)) in prints_before.iter().zip(&after) {
        assert_eq!(id, id2);
        let (a, b) = (prints::unpack(was), prints::unpack(is));
        assert_eq!(a.len(), b.len());
        match *id {
            1_000_100 | 1_000_101 => assert_eq!(was, is, "stays as it is"),
            _ => {
                assert_eq!(is.len(), a.len() + 5);
                let off = a.iter().zip(&b).map(|(x, y)| (x - y) * (x - y)).sum::<f32>().sqrt();
                assert!(off < 0.015, "face {id}: {off}");
            }
        }
    }
    // The graph knows every face by its new fingerprint, with the same look-alikes.
    let data: Vec<u8> = lib.conn.query_row("SELECT data FROM face_graph WHERE model = 1", [], |r| r.get(0)).unwrap();
    let g = SavedGraph::from_bytes(&data).unwrap();
    let was = SavedGraph::from_bytes(&old_graph(1, 512, &prints_of(3000))).unwrap();
    assert_eq!((g.model, g.keep, g.link, g.dim, g.faces.len()), (1, 64, 0.28, 512, 3000));
    let by_id: BTreeMap<i64, Vec<u8>> = after.into_iter().collect();
    for (f, w) in g.faces.iter().zip(&was.faces) {
        assert_eq!((f.id, &f.near), (w.id, &w.near));
        assert_eq!(f.check, prints::check(&prints::unpack(&by_id[&f.id])));
    }
    let one = |sql: &str| -> i64 { lib.conn.query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!(one("SELECT COUNT(*) FROM face_graph"), 1, "the one that can't be read is made again");
    assert_eq!(one("SELECT (SELECT COUNT(*) FROM clip) + (SELECT COUNT(*) FROM media WHERE clip_state <> 0)"), 0);
    assert_eq!(one("SELECT COUNT(*) FROM sqlite_master WHERE name = 'media_need_smart'"), 0);
    assert_eq!(one("PRAGMA freelist_count"), 0);
    let small = db::serialize(&lib.conn).unwrap().len();
    assert!(small * 3 < size, "{size} -> {small}");

    // The library as it was is kept, whole, and stays when the new one is saved.
    assert_eq!(lib.kept, BackupMade::Made);
    let kept = v.db_backups().unwrap().pop().unwrap();
    assert_eq!(fs::read(&kept).unwrap(), file);
    let back = db::load(&v.read_db_backup(&kept).unwrap()).unwrap();
    assert_eq!((version(&back), stored(&back) == prints_before, rows(&back) == before), (22, true, true));
    for _ in 0..6 {
        save(&v, &lib.conn).unwrap();
    }
    assert!(kept.is_file(), "later backups don't push it out");
    drop(v);
    let (v, lib) = open(&root);
    assert_eq!(lib.upgraded_from, None, "done once");
    assert!(lib.bytes * 3 < size);
    assert_eq!(rows(&lib.conn), before);
    assert_eq!(&v.read_object(ObjectKind::Media, &original).unwrap()[..], b"an original");
}

#[test]
fn an_upgrade_cut_short_leaves_the_old_library_whole() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let old = old_library(150);
    let before = rows(&old);
    vault(&root, &old);
    let path = root.join("meta.db.enc");
    let file = fs::read(&path).unwrap();
    let same = |lib: &OpenLibrary| {
        assert_eq!((lib.upgraded_from, lib.backup.is_none()), (Some(22), true));
        assert_eq!(rows(&lib.conn), before);
    };

    // The app is gone after the upgrade and before it was saved: the file wasn't touched.
    let (v, lib) = open(&root);
    same(&lib);
    drop((v, lib));
    assert_eq!(fs::read(&path).unwrap(), file);

    // Half of the new library was written.
    let tmp = root.join("meta.db.enc.tmp");
    let (v, lib) = open(&root);
    same(&lib);
    fs::write(&tmp, &file[..file.len() / 2]).unwrap();
    drop((v, lib));
    let (v, lib) = open(&root);
    same(&lib);
    assert_eq!(fs::read(&path).unwrap(), file);

    // It can't be written at all: an error, and the old one stays.
    let _ = fs::remove_file(&tmp);
    fs::create_dir(&tmp).unwrap();
    assert!(save(&v, &lib.conn).is_err());
    assert_eq!(fs::read(&path).unwrap(), file);
    fs::remove_dir(&tmp).unwrap();

    // Written: from then on it is the new one.
    save(&v, &lib.conn).unwrap();
    drop((v, lib));
    let (_v, lib) = open(&root);
    assert_eq!((lib.upgraded_from, rows(&lib.conn) == before), (None, true));
}

#[test]
fn a_library_packed_half_way_is_finished_the_same() {
    let old = old_library(4500); // more than two steps' worth
    let bytes = db::serialize(&old).unwrap();
    let whole = db::deserialize(&bytes).unwrap();
    // As it would be had it stopped between two steps: some faces done, still v22.
    let half = db::load(&bytes).unwrap();
    for (id, b) in stored(&half).into_iter().take(2000) {
        half.execute("UPDATE faces SET descriptor = ?2 WHERE id = ?1", params![id, prints::smaller(&b).unwrap()]).unwrap();
    }
    assert_eq!(version(&half), 22);
    let done = db::upgrade(half).unwrap();
    assert!(stored(&done) == stored(&whole));
    assert_eq!(rows(&done), rows(&whole));
    // And again on a finished one: nothing changes.
    done.pragma_update(None, "user_version", 22).unwrap();
    let again = db::upgrade(done).unwrap();
    assert!(stored(&again) == stored(&whole));
    assert_eq!(rows(&again), rows(&whole));
}

#[test]
fn without_room_for_a_backup_the_upgraded_library_still_opens() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let old = old_library(20);
    vault(&root, &old);
    let _ = fs::remove_dir_all(root.join("meta-backups"));
    fs::write(root.join("meta-backups"), b"in the way").unwrap();
    let file = fs::read(root.join("meta.db.enc")).unwrap();
    let (v, lib) = open(&root);
    assert!(matches!(lib.kept, BackupMade::Failed(_)), "told, so nobody saves over the old one unasked");
    assert_eq!(rows(&lib.conn), rows(&old));
    // No way of saving gets past it.
    let bytes = db::serialize(&lib.conn).unwrap();
    assert!(matches!(v.save_db(&bytes), Err(Error::NoWayBack(_))));
    assert!(matches!(v.save_db_with(&bytes, None), Err(Error::NoWayBack(_))));
    assert!(v.misses_way_back());
    assert_eq!(fs::read(root.join("meta.db.enc")).unwrap(), file);
    // What is left to write of vault.json doesn't wait for that.
    let mut v = v;
    fs::create_dir(root.join("vault.json.bak.tmp")).unwrap();
    v.change_password("another long password").unwrap();
    assert!(v.header_is_behind());
    fs::remove_dir(root.join("vault.json.bak.tmp")).unwrap();
    assert!(matches!(v.save_db(&bytes), Err(Error::NoWayBack(_))));
    assert!(!v.header_is_behind());
    assert_eq!(fs::read(root.join("vault.json")).unwrap(), fs::read(root.join("vault.json.bak")).unwrap());
    // It can be made after all: first the copy, then the save.
    fs::remove_file(root.join("meta-backups")).unwrap();
    v.save_db_with(&bytes, None).unwrap();
    let kept = v.db_backups().unwrap();
    assert!(kept.len() == 1 && is_before_upgrade(&kept[0]) && !v.misses_way_back());
    assert_eq!(fs::read(&kept[0]).unwrap(), file);
    assert_ne!(fs::read(root.join("meta.db.enc")).unwrap(), file);
}

#[test]
fn somebody_who_was_asked_can_save_without_a_way_back() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let old = old_library(20);
    vault(&root, &old);
    let _ = fs::remove_dir_all(root.join("meta-backups"));
    fs::write(root.join("meta-backups"), b"in the way").unwrap();
    let (v, lib) = open(&root);
    assert!(save(&v, &lib.conn).is_err());
    v.go_on_without_way_back();
    save(&v, &lib.conn).unwrap();
    drop((v, lib));
    let (_v, lib) = open(&root);
    assert_eq!((lib.upgraded_from, rows(&lib.conn) == rows(&old)), (None, true));
}

#[test]
fn the_copy_leaves_room_for_the_saves_after_it() {
    static FREE: AtomicU64 = AtomicU64::new(0);
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    vault(&root, &old_library(300));
    let size = fs::metadata(root.join("meta.db.enc")).unwrap().len();
    let next = 1_000_000u64;
    let need = 2 * next + (64 << 20);
    for (links, needs) in [(true, need), (false, need + size)] {
        let mut v = Vault::unlock(&root, PW, Access::ReadWrite).unwrap();
        v.set_free_space(|_| Some(FREE.load(Ordering::SeqCst)));
        if !links {
            v.set_no_links();
        }
        let before = v.db_backups().unwrap().len();
        FREE.store(needs - 1, Ordering::SeqCst);
        assert!(matches!(v.keep_before_upgrade(None, next), BackupMade::Failed(_)), "links {links}");
        assert_eq!(v.db_backups().unwrap().len(), before);
        FREE.store(needs, Ordering::SeqCst);
        assert_eq!(v.try_way_back(next), BackupMade::Made);
        assert!(!v.misses_way_back());
    }
}

#[test]
fn a_backup_used_for_a_damaged_library_is_kept_before_it_is_upgraded() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let old = old_library(20);
    vault(&root, &old);
    {
        let v = Vault::unlock(&root, PW, Access::ReadWrite).unwrap();
        save(&v, &old).unwrap(); // (the one before is a backup now)
    }
    fs::write(root.join("meta.db.enc"), b"damaged").unwrap();
    let (v, lib) = open(&root);
    let used = fs::read(lib.backup.as_ref().unwrap()).unwrap();
    assert_eq!((lib.upgraded_from, &lib.kept), (Some(22), &BackupMade::Made));
    for _ in 0..6 {
        save(&v, &lib.conn).unwrap();
    }
    let kept = v.db_backups().unwrap().into_iter().find(|p| is_before_upgrade(p)).unwrap();
    assert_eq!(fs::read(kept).unwrap(), used);
}

#[test]
fn a_build_from_before_refuses_it_by_its_version() {
    // Every build asks for the version before it reads any table; what it looks at is the saved file's bytes 60..64.
    let c = db::create_empty().unwrap();
    let bytes = db::serialize(&c).unwrap();
    assert_eq!(u32::from_be_bytes(bytes[60..64].try_into().unwrap()), 23);
    let text = Error::UnsupportedVersion(23).to_string();
    assert!(text.contains("format version 23"), "{text}");
}

#[test]
fn data_the_app_made_can_be_stored_again_smaller() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    let big = vec![7u8; 300_000];
    let map = v.add_object(ObjectKind::Thumbnail, &big[..]).unwrap().0;
    let other = v.add_object(ObjectKind::Thumbnail, &b"another"[..]).unwrap().0;
    let photo = v.add_object(ObjectKind::Media, &b"original"[..]).unwrap().0;
    save(&v, &conn).unwrap();
    let read = |v: &Vault, id: &ObjectId| v.read_object(ObjectKind::Thumbnail, id).unwrap().to_vec();

    v.replace_object(ObjectKind::Thumbnail, &map, b"small").unwrap();
    assert_eq!(read(&v, &map), b"small");
    // The app is gone before that was saved: the old bytes are found, and nothing is in the way of reclaiming.
    drop(v);
    let (v, lib) = open(&root);
    assert_eq!(read(&v, &map), big);
    v.packs().mend(&|| false).unwrap();
    assert_eq!(read(&v, &map), big);
    assert_eq!(v.packs().index_len(), 3, "nothing nobody knows of is left over");

    // Saved: the new ones, and the old bytes' space comes back.
    v.replace_object(ObjectKind::Thumbnail, &map, b"smaller").unwrap();
    save(&v, &lib.conn).unwrap();
    drop(v);
    let (v, lib) = open(&root);
    assert_eq!(read(&v, &map), b"smaller");
    let plan = v.compact(1e-9).unwrap();
    save(&v, &lib.conn).unwrap();
    v.finish_compact(&plan).unwrap();
    assert!(v.pack_usage().unwrap().iter().map(|u| u.size).sum::<u64>() < 5_000);
    assert_eq!((read(&v, &map), read(&v, &other)), (b"smaller".to_vec(), b"another".to_vec()));

    // Never an original, and nothing that isn't there (any more).
    assert!(v.replace_object(ObjectKind::Media, &photo, b"x").is_err());
    v.delete_object(ObjectKind::Thumbnail, &map).unwrap();
    assert!(v.replace_object(ObjectKind::Thumbnail, &map, b"x").is_err());
    assert_eq!(&v.read_object(ObjectKind::Media, &photo).unwrap()[..], b"original");
    let reading = Vault::unlock(&root, PW, Access::ReadOnly).unwrap();
    assert!(reading.replace_object(ObjectKind::Thumbnail, &other, b"x").is_err());
}
