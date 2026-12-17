//! Big files that arrive slowly (`Vault::incoming`): they never hold the
//! packs, nothing half-received stays, and a crash leaves nothing behind.

use std::cell::Cell;
use std::fs;
use std::io::Write;
use std::path::Path;

use vault_core::vault::INCOMING_DIR;
use vault_core::{Access, KdfParams, ObjectId, ObjectKind, Vault, db};

const PW: &str = "incoming test password";

fn data(i: usize, len: usize) -> Vec<u8> {
    (0..len).map(|k| ((k * 31 + i * 7) % 251) as u8).collect()
}

fn save(v: &Vault, conn: &db::Connection) {
    let ch = v.drain_index_changes();
    db::apply_index_changes(conn, &ch).unwrap();
    v.save_db(&db::serialize(conn).unwrap()).unwrap();
}

fn reopen(root: &Path, load_index: bool) -> (Vault, db::Connection) {
    let v = Vault::unlock(root, PW, Access::ReadWrite).unwrap();
    let (bytes, _) = v.load_db().unwrap();
    let conn = db::deserialize(&bytes).unwrap();
    if load_index {
        v.load_index(db::load_index(&conn).unwrap());
    }
    (v, conn)
}

fn read(v: &Vault, id: &ObjectId) -> Vec<u8> {
    v.read_object(ObjectKind::Media, id).unwrap().to_vec()
}

#[test]
fn others_store_files_while_a_big_one_arrives() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    let big = data(1, 9_300_000);
    let mut inc = v.incoming(ObjectKind::Media).unwrap();
    let mut others = Vec::new();
    for (n, piece) in big.chunks(700_001).enumerate() {
        inc.write_all(piece).unwrap();
        // On the same thread: with the pack held by the big file this would never return.
        others.push((v.add_object(ObjectKind::Media, &data(n, 5000)[..]).unwrap().0, n));
    }
    // What waits on the disk is encrypted.
    let part = fs::read_dir(root.join(INCOMING_DIR)).unwrap().flatten().next().unwrap().path();
    let on_disk = fs::read(&part).unwrap();
    assert!(on_disk.len() > 1 << 20);
    assert!(!on_disk.windows(64).any(|w| w == &big[..64]), "no plain bytes on the disk");
    // A reclaim in between doesn't know it and doesn't touch it.
    v.delete_object(ObjectKind::Media, &others[0].0).unwrap();
    let plan = v.compact(0.0).unwrap();
    save(&v, &conn);
    v.finish_compact(&plan).unwrap();

    let (id, w) = v.add_incoming(inc, &|| false).unwrap();
    assert_eq!(w.plaintext_len, big.len() as u64);
    assert_eq!(w.sha256_hex, vault_core::stream::sha256_of(&big[..]).unwrap().0);
    assert!(read(&v, &id) == big, "the same bytes");
    assert!(v.is_stored_now(&id), "on its way in: not a file without an item while it has no row yet");
    assert!(!root.join(INCOMING_DIR).exists(), "its part is gone");
    save(&v, &conn);
    drop(v);
    // With the index, and found by walking the packs without it.
    for with_index in [true, false] {
        let (v, _) = reopen(&root, with_index);
        assert!(read(&v, &id) == big);
        for (o, n) in &others[1..] {
            assert_eq!(read(&v, o), data(*n, 5000));
        }
    }
}

#[test]
fn given_up_or_crashed_half_way_nothing_stays() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    let (a, _) = v.add_object(ObjectKind::Media, &data(1, 40_000)[..]).unwrap();
    save(&v, &conn);
    let pack = root.join("packs/media-000001.pack");
    let before = fs::read(&pack).unwrap();
    // Given up (the phone went away): the part goes, the pack never saw it.
    let mut inc = v.incoming(ObjectKind::Media).unwrap();
    inc.write_all(&data(2, 3_000_000)).unwrap();
    drop(inc);
    assert!(!root.join(INCOMING_DIR).exists());
    assert_eq!(fs::read(&pack).unwrap(), before);
    // Locked while it is being copied into the pack: the same.
    let mut inc = v.incoming(ObjectKind::Media).unwrap();
    inc.write_all(&data(2, 5_000_000)).unwrap();
    let asked = Cell::new(0);
    let stopped = v.add_incoming(inc, &|| {
        asked.set(asked.get() + 1);
        asked.get() > 3
    });
    assert!(stopped.is_err());
    assert_eq!(asked.get(), 4, "it stops at once, part way");
    assert!(!root.join(INCOMING_DIR).exists());
    assert_eq!(fs::read(&pack).unwrap(), before);
    // A crash: the part is still there the next time the vault is opened.
    let mut inc = v.incoming(ObjectKind::Media).unwrap();
    inc.write_all(&data(3, 3_000_000)).unwrap();
    std::mem::forget(inc);
    let dir = root.join(INCOMING_DIR);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    fs::write(dir.join("not ours.txt"), b"keep me").unwrap();
    drop(v);
    // Looking only (the export tool) changes nothing.
    drop(Vault::unlock(&root, PW, Access::ReadOnly).unwrap());
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    let (v, _) = reopen(&root, true);
    let left: Vec<_> = fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left, ["not ours.txt"], "only the part is removed");
    assert_eq!(read(&v, &a), data(1, 40_000));
    assert_eq!(fs::read(&pack).unwrap(), before);
}

#[test]
fn a_vault_without_encryption_gets_an_ordinary_file() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let v = Vault::create_plain(&root, KdfParams::TEST_ONLY).unwrap();
    let big = data(4, 2_500_000);
    let mut inc = v.incoming(ObjectKind::Media).unwrap();
    inc.write_all(&big).unwrap();
    let (id, w) = v.add_incoming(inc, &|| false).unwrap();
    assert_eq!(w.plaintext_len, big.len() as u64);
    assert!(read(&v, &id) == big);
    assert!(fs::read(v.new_file_path(&id)).unwrap() == big, "an ordinary file");
    assert!(!root.join(INCOMING_DIR).exists());
}
