//! Big files that arrive slowly (`Vault::incoming`): they never hold the
//! packs, nothing half-received stays, and a crash leaves nothing behind.

use std::cell::Cell;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use vault_core::vault::INCOMING_DIR;
use vault_core::stream::ObjectWriter;
use vault_core::{Access, KdfParams, ObjectId, ObjectKind, Vault, db};

const PW: &str = "incoming test password";
const SOON: Duration = Duration::from_secs(20);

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

    let (id, w) = v.add_incoming(inc, SOON, &|| false).unwrap();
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
    let stopped = v.add_incoming(inc, SOON, &|| {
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
    let (id, w) = v.add_incoming(inc, SOON, &|| false).unwrap();
    assert_eq!(w.plaintext_len, big.len() as u64);
    assert!(read(&v, &id) == big);
    assert!(fs::read(v.new_file_path(&id)).unwrap() == big, "an ordinary file");
    assert!(!root.join(INCOMING_DIR).exists());
}

/// The pack is busy (an import puts a very big file into it): what comes from
/// the phone is stored at once all the same, survives a crash, and goes into a
/// pack afterwards.
#[test]
fn a_busy_pack_doesnt_keep_the_phone_waiting() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    let (small, big) = (data(1, 30_000), data(2, 3_000_000));
    let ids = std::cell::RefCell::new(Vec::new());
    // Reading the import's file takes as long as it takes to store the two others.
    let import = std::io::Read::chain(&b"begin"[..], Meanwhile(Some(|| {
        let none = Duration::ZERO;
        let (a, w) = v.add_received(&small, none).unwrap();
        assert_eq!(w.sha256_hex, vault_core::stream::sha256_of(&small[..]).unwrap().0);
        let mut inc = v.incoming(ObjectKind::Media).unwrap();
        inc.write_all(&big).unwrap();
        // Stopped: nothing of it stays.
        let mut off = v.incoming(ObjectKind::Media).unwrap();
        off.write_all(&big).unwrap();
        assert!(v.add_incoming(off, none, &|| true).is_err());
        let (b, _) = v.add_incoming(inc, none, &|| false).unwrap();
        ids.borrow_mut().extend([a, b]);
    })));
    let (c, _) = v.add_object(ObjectKind::Media, import).unwrap();
    let (a, b) = (ids.borrow()[0], ids.borrow()[1]);
    assert_eq!(v.loose_objects(ObjectKind::Media).unwrap().len(), 2);
    assert!(v.is_apart(&a) && v.is_apart(&b) && !v.is_apart(&c));
    assert!(!root.join(INCOMING_DIR).exists());
    for (id, want) in [(&a, &small), (&b, &big)] {
        let on_disk = fs::read(v.object_path(ObjectKind::Media, id)).unwrap();
        assert!(!on_disk.windows(64).any(|w| w == &want[..64]), "no plain bytes on the disk");
        assert!(read(&v, id) == *want);
    }
    save(&v, &conn);
    drop(v);
    let (v, conn) = reopen(&root, true);
    assert!(read(&v, &a) == small && read(&v, &b) == big);
    // Stopped half way through: the file goes on counting, the pack doesn't.
    let asked = Cell::new(0);
    let stop = || {
        asked.set(asked.get() + 1);
        asked.get() > 0
    };
    assert!(!v.pack_loose_object(ObjectKind::Media, &b, &stop).unwrap());
    assert!(!v.is_packed(&b) && read(&v, &b) == big);
    assert_eq!(v.drop_packed_loose().unwrap(), 0);
    for id in [&a, &b] {
        assert!(v.pack_loose_object(ObjectKind::Media, id, &|| false).unwrap());
    }
    save(&v, &conn);
    assert_eq!(v.drop_packed_loose().unwrap(), 2);
    assert!(!root.join("media").exists());
    assert!(v.is_packed(&a) && read(&v, &a) == small && read(&v, &b) == big);
    // With the pack free it goes there at once.
    let (d, _) = v.add_received(&small, SOON).unwrap();
    v.flush_object(&d).unwrap();
    assert!(v.is_packed(&d) && read(&v, &d) == small);
}

/// An original in a file of its own, as from the phone while the pack was busy.
fn apart(v: &Vault, kind: ObjectKind, bytes: &[u8]) -> ObjectId {
    let id = ObjectId::random();
    let path = v.object_path(kind, &id);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut w = ObjectWriter::new(fs::File::create(&path).unwrap(), id, kind, 20).unwrap();
    w.write_all(bytes).unwrap();
    w.finish(v.test_master()).unwrap();
    id
}

fn change(path: &Path, f: impl FnOnce(&mut Vec<u8>)) {
    let mut b = fs::read(path).unwrap();
    f(&mut b);
    fs::write(path, b).unwrap();
}

/// After a power cut a pack can have an entry with the right id and length,
/// but not what belongs in it. The file of its own only goes when the drive
/// gives the packed copy back whole.
#[test]
fn a_packed_copy_that_isnt_on_the_drive_never_costs_the_file() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    let big = data(3, 2_500_000);
    let id = apart(&v, ObjectKind::Media, &big);
    let file = v.object_path(ObjectKind::Media, &id);
    // Its end, all of it, one byte, or the entry header in front of it.
    for lost in 0..4 {
        assert!(v.pack_loose_object(ObjectKind::Media, &id, &|| false).unwrap());
        assert_eq!(v.drop_packed_loose().unwrap(), 0, "not before it is saved");
        assert!(v.is_packed(&id) && file.is_file());
        save(&v, &conn);
        let at = v.packs().location(&id).unwrap();
        change(&v.packs().path(at.kind, at.pack), |b| {
            let (from, to) = (at.offset as usize, (at.offset + at.len) as usize);
            match lost {
                0 => b[to - 70_000..to].fill(0),
                1 => b[from..to].fill(0),
                2 => b[from + 1_500_000] ^= 1,
                _ => b[from - 28..from].fill(0),
            }
        });
        assert_eq!(v.drop_packed_loose().unwrap(), 0);
        assert!(!v.is_packed(&id) && file.is_file() && read(&v, &id) == big, "{lost}");
        save(&v, &conn);
    }
    assert!(v.pack_loose_object(ObjectKind::Media, &id, &|| false).unwrap());
    save(&v, &conn);
    assert_eq!(v.drop_packed_loose().unwrap(), 1);
    assert!(!file.exists() && read(&v, &id) == big);
    drop(v);
    let (v, _) = reopen(&root, true);
    assert!(read(&v, &id) == big);
}

/// One that is damaged already goes into the pack as it is, byte for byte.
#[test]
fn a_damaged_file_goes_into_the_pack_as_it_is() {
    let t = tempfile::tempdir().unwrap();
    let (v, _) = Vault::create(&t.path().join("v"), PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    let ids = [100_000, 90_000, 80_000].map(|len| apart(&v, ObjectKind::Media, &data(5, len)));
    let files = ids.map(|id| v.object_path(ObjectKind::Media, &id));
    change(&files[0], |b| b[50_000] ^= 1); // a part of it
    change(&files[1], |b| b[..100].fill(0)); // its header
    change(&files[2], |b| b.truncate(30_000));
    let were = files.clone().map(|f| fs::read(f).unwrap());
    for (id, file) in ids.iter().zip(&files) {
        assert_eq!(v.packs().take_in(ObjectKind::Media, *id, file, &|| false).unwrap(), Some(true));
    }
    save(&v, &conn);
    assert_eq!(v.drop_packed_loose().unwrap(), 3);
    for (id, was) in ids.iter().zip(&were) {
        let at = v.packs().location(id).unwrap();
        let pack = fs::read(v.packs().path(at.kind, at.pack)).unwrap();
        assert!(pack[at.offset as usize..(at.offset + at.len) as usize] == was[..]);
        assert!(v.verify_object(ObjectKind::Media, id).is_err());
    }
    assert!(v.second_source().is_ok());
}

/// Its file is looked for before every pack is, so a pack that is damaged
/// part way isn't doubted because of it.
#[test]
fn a_file_of_its_own_is_found_without_a_look_through_the_packs() {
    let t = tempfile::tempdir().unwrap();
    let (v, _) = Vault::create(&t.path().join("v"), PW, KdfParams::TEST_ONLY).unwrap();
    v.add_object(ObjectKind::Media, &data(1, 20_000)[..]).unwrap();
    let (second, _) = v.add_object(ObjectKind::Media, &data(2, 20_000)[..]).unwrap();
    let at = v.packs().location(&second).unwrap();
    change(&v.packs().path(at.kind, at.pack), |b| b[at.offset as usize - 28..at.offset as usize].fill(0xAA));
    let id = apart(&v, ObjectKind::Media, &data(3, 30_000));
    assert!(read(&v, &id) == data(3, 30_000));
    assert_eq!(v.object_location(ObjectKind::Media, &id).unwrap().0, v.object_path(ObjectKind::Media, &id));
    assert_eq!(v.packs().take_notes(), Vec::<String>::new());
    // (One that is nowhere has to be looked for everywhere.)
    assert!(v.read_object(ObjectKind::Media, &ObjectId::random()).is_err());
    assert!(!v.packs().take_notes().is_empty());
}

#[test]
fn a_password_leaves_a_vault_with_packs_one_with_packs() {
    let t = tempfile::tempdir().unwrap();
    let (mut v, _) = Vault::create(&t.path().join("v"), PW, KdfParams::TEST_ONLY).unwrap();
    apart(&v, ObjectKind::Media, &data(1, 5000));
    v.turn_password_off().unwrap();
    v.change_password("another long password").unwrap();
    assert_eq!(v.header().version, 2);
    assert!(!v.is_first_version().unwrap() && v.second_source().is_ok());
    // One the first version made has its thumbnails in files too.
    apart(&v, ObjectKind::Thumbnail, &data(2, 5000));
    v.turn_password_off().unwrap();
    assert!(v.is_first_version().unwrap() && v.second_source().is_err());
    v.change_password("another long password").unwrap();
    assert_eq!(v.header().version, 1);
}

/// Runs something the first time it is read, and is empty.
struct Meanwhile<F: FnOnce()>(Option<F>);

impl<F: FnOnce()> std::io::Read for Meanwhile<F> {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        if let Some(f) = self.0.take() {
            f();
        }
        Ok(0)
    }
}

#[test]
fn notes_about_received_files_stay_until_the_library_is_saved() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let notes = root.join(INCOMING_DIR).join("received.notes");
    let (v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    assert_eq!(v.notes_so_far(), None);
    let turn = v.note_received(b"summer in the mountains").unwrap();
    v.flush_notes().unwrap();
    assert!(!fs::read(&notes).unwrap().windows(6).any(|w| w == b"summer"), "sealed");
    assert_eq!(v.notes_so_far(), None, "its item isn't in the library yet");
    drop(turn);
    let so_far = v.notes_so_far().unwrap();
    drop(v.note_received(b"two").unwrap());
    v.forget_notes(so_far);
    assert!(notes.is_file(), "one came after the library was copied");
    drop(v); // the app died

    // Cut off in the middle of a third one.
    let mut b = fs::read(&notes).unwrap();
    let whole = b.len();
    b.extend_from_slice(&b.clone()[..20]);
    fs::write(&notes, &b).unwrap();
    let texts = |v: &Vault| v.unread_notes().unwrap().iter().map(|n| String::from_utf8(n.to_vec()).unwrap()).collect::<Vec<_>>();
    let (v, _) = reopen(&root, true);
    assert_eq!(texts(&v), ["summer in the mountains", "two"]);
    assert_eq!(v.notes_so_far(), None, "not read yet: a save doesn't remove them");
    // A new one goes behind the last whole one.
    drop(v.note_received(b"three").unwrap());
    assert!(fs::read(&notes).unwrap().len() > whole);
    assert_eq!(texts(&v), ["summer in the mountains", "two", "three"]);
    v.notes_are_read();
    v.forget_notes(v.notes_so_far().unwrap());
    assert!(!root.join(INCOMING_DIR).exists());
    assert_eq!(v.notes_so_far(), None);
    drop(v.note_received(b"four").unwrap());
    drop(v);
    assert_eq!(texts(&reopen(&root, true).0), ["four"]);
}
