//! The second copy of a vault. Whatever happens to it (stopped or pulled out
//! at any moment, damage on either side, space reclaimed in between), it
//! opens, and every object its library names is there and good.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use vault_core::open::open_library;
use vault_core::pack::{Location, pack_file_name, parse_pack_name};
use vault_core::second::{self, Ask, How, Outcome, Updated, Why};
use vault_core::{Access, Error, KdfParams, ObjectId, ObjectKind, Vault, db, export, is_vault, known, read_header};

const PW: &str = "second copy password";
const OTHER_PW: &str = "another password";
const NEW_KEY_PW: &str = "the new password";
const PACK: u64 = 60_000;

fn data(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

/// A repeatable source of "random" choices.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n.max(1) as u64) as usize
    }
}

/// A vault that is used, and its second copy.
struct World {
    dir: tempfile::TempDir,
    v: Option<Vault>,
    conn: db::Connection,
    pw: String,
    /// What the vault holds: object, kind and what is in it.
    live: BTreeMap<ObjectId, (ObjectKind, Vec<u8>)>,
    /// What it ever held.
    ever: BTreeMap<ObjectId, (ObjectKind, Vec<u8>)>,
    copy_id: String,
    made: u64,
    /// Every question is answered with "go on".
    yes: bool,
    /// What the vault knows of the last update.
    token: RefCell<Option<String>>,
    /// An update was cut short: the next one may ask once, needlessly.
    cut: Cell<bool>,
}

impl World {
    fn new() -> World {
        let dir = tempfile::tempdir().unwrap();
        let (mut v, _) = Vault::create(&dir.path().join("v"), PW, KdfParams::TEST_ONLY).unwrap();
        v.set_pack_limit(PACK);
        let copy_id = second::begin(&dir.path().join("copy"), &v.header().vault_id).unwrap();
        World { dir, v: Some(v), conn: db::create_empty().unwrap(), pw: PW.into(), live: BTreeMap::new(), ever: BTreeMap::new(), copy_id, made: 0, yes: false, token: RefCell::default(), cut: Cell::new(false) }
    }

    fn root(&self) -> PathBuf {
        self.dir.path().join("v")
    }

    fn copy(&self) -> PathBuf {
        self.dir.path().join("copy")
    }

    fn v(&self) -> &Vault {
        self.v.as_ref().unwrap()
    }

    /// Like the app: how far the packs went, the index changes, the library.
    fn save(&self) {
        save(self.v(), &self.conn);
    }

    fn add(&mut self, kind: ObjectKind, len: usize) -> ObjectId {
        self.made += 1;
        let bytes = data(self.made, len);
        let (id, w) = self.v().add_object(kind, &bytes[..]).unwrap();
        if kind == ObjectKind::Media {
            row(&self.conn, &id, self.made, &w.sha256_hex, len);
        }
        self.ever.insert(id, (kind, bytes.clone()));
        self.live.insert(id, (kind, bytes));
        id
    }

    fn add_some(&mut self, n: usize) -> Vec<ObjectId> {
        (0..n)
            .map(|i| {
                let k = self.made as usize + i;
                if k % 5 == 4 { self.add(ObjectKind::Thumbnail, 300 + k * 37 % 2000) } else { self.add(ObjectKind::Media, 900 + k * 997 % 16_000) }
            })
            .collect()
    }

    fn delete(&mut self, id: &ObjectId) {
        let (kind, _) = self.live.remove(id).unwrap();
        self.conn.execute("DELETE FROM media WHERE object_id = ?", [id.to_hex()]).unwrap();
        self.v().delete_object(kind, id).unwrap();
    }

    fn originals(&self) -> Vec<ObjectId> {
        self.live.iter().filter(|(_, (k, _))| *k == ObjectKind::Media).map(|(id, _)| *id).collect()
    }

    fn reclaim(&self) {
        reclaim(self.v(), &self.conn);
    }

    fn reopen(&mut self) {
        self.v = None;
        let mut v = Vault::unlock(&self.root(), &self.pw, Access::ReadWrite).unwrap();
        v.set_pack_limit(PACK);
        let lib = open_library(&v).unwrap();
        if lib.index.needs_mending {
            v.packs().mend(&|| false).unwrap();
        }
        (self.v, self.conn) = (Some(v), lib.conn);
        // What wasn't saved before: deleted things are back, new ones were found again or are gone.
        let there: HashSet<ObjectId> = [ObjectKind::Media, ObjectKind::Thumbnail].into_iter().flat_map(|k| self.v().packs().ids(k)).collect();
        self.live = self.ever.iter().filter(|(id, _)| there.contains(id)).map(|(id, x)| (*id, x.clone())).collect();
    }

    fn update(&self, how: &How) -> Outcome {
        let token = self.token.borrow().clone();
        let out = second::update(&self.v().second_source().unwrap(), &self.copy(), &self.copy_id, &How { token: token.as_deref(), ..*how }).unwrap();
        if let Outcome::Done(u) = &out {
            *self.token.borrow_mut() = Some(u.token.clone());
            self.cut.set(false);
        }
        out
    }

    /// Questions are answered with yes when `yes` says so, or when an update was cut short just before it was noted.
    fn update_yes(&self, how: &How) -> Outcome {
        match self.update(how) {
            Outcome::Asks(a) if self.yes || (self.cut.get() && a.why == Why::Apart && a.gone.items == 0) => self.update(&How { answer: Some(&a), ..*how }),
            o => o,
        }
    }

    fn update_all(&self) -> Updated {
        match self.update_yes(&How::until(&|| false)) {
            Outcome::Done(u) => u,
            o => panic!("{o:?}"),
        }
    }

    /// An update that stops when it asks for the `at`th time. False: it was done before that.
    fn update_until(&self, at: usize) -> bool {
        let asked = Cell::new(0);
        let stop = || {
            asked.set(asked.get() + 1);
            asked.get() > at
        };
        match self.update_yes(&How::until(&stop)) {
            // (Only the tidying up was left out.)
            Outcome::Done(_) => asked.get() > at,
            Outcome::Stopped => {
                self.cut.set(true);
                true
            }
            o => panic!("{o:?}"),
        }
    }

    fn asks(&self) -> Ask {
        match self.update(&How::until(&|| false)) {
            Outcome::Asks(a) => a,
            o => panic!("not asked: {o:?}"),
        }
    }

    /// The copy holds exactly what the vault does.
    fn assert_same(&self) {
        let c = look(&self.copy(), &self.pw);
        assert!(c.bad.is_empty(), "damaged in the copy: {:?}", c.bad);
        assert_eq!(c.ids, self.live.keys().copied().collect::<BTreeSet<_>>());
        for (id, (kind, bytes)) in &self.live {
            assert!(c.v.read_object(*kind, id).unwrap()[..] == bytes[..]);
        }
    }
}

fn row(conn: &db::Connection, id: &ObjectId, n: u64, sha: &str, len: usize) {
    conn.execute(
        "INSERT INTO media(object_id, kind, original_name, ext, size, sha256, imported_at) VALUES (?1, 'image', ?2, 'jpg', ?3, ?4, 0)",
        rusqlite::params![id.to_hex(), format!("{n}.jpg"), len as i64, sha],
    )
    .unwrap();
}

fn save(v: &Vault, conn: &db::Connection) {
    let seen = v.known_packs();
    let ch = v.drain_index_changes();
    db::apply_index_changes(conn, &ch).unwrap();
    if let Some(k) = seen {
        known::store(conn, &k).unwrap();
    }
    v.save_db_with(&db::serialize(conn).unwrap(), None).unwrap();
}

fn reclaim(v: &Vault, conn: &db::Connection) {
    let plan = v.compact(1e-9).unwrap();
    save(v, conn);
    v.finish_compact(&plan).unwrap();
    save(v, conn);
}

/// A copy as anyone would find it who opens it now.
struct Seen {
    v: Vault,
    conn: db::Connection,
    ids: BTreeSet<ObjectId>,
    /// Named by its library, and not good.
    bad: Vec<ObjectId>,
}

fn look(copy: &Path, pw: &str) -> Seen {
    try_look(copy, pw).unwrap_or_else(|e| panic!("the copy doesn't open: {e}"))
}

fn try_look(copy: &Path, pw: &str) -> Result<Seen, Error> {
    let v = Vault::unlock(copy, pw, Access::ReadOnly)?;
    let lib = open_library(&v)?;
    let mut ids = BTreeSet::new();
    let mut bad = Vec::new();
    for (id, l) in db::load_index(&lib.conn)? {
        ids.insert(id);
        if v.verify_object(l.kind, &id).is_err() {
            bad.push(id);
        }
    }
    // Every item's original is among them.
    let mut st = lib.conn.prepare("SELECT object_id FROM media")?;
    for hex in st.query_map([], |r| r.get::<_, String>(0))? {
        let id = ObjectId::from_hex(&hex?)?;
        if !ids.contains(&id) && v.verify_object(ObjectKind::Media, &id).is_err() {
            bad.push(id);
        }
    }
    drop(st);
    Ok(Seen { v, conn: lib.conn, ids, bad })
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap().flatten() {
        let (a, b) = (e.path(), to.join(e.file_name()));
        if a.is_dir() {
            copy_dir(&a, &b);
        } else if e.file_name() != "vault.lock" {
            fs::copy(&a, &b).unwrap();
        }
    }
}

fn state(copy: &Path) -> serde_json::Value {
    serde_json::from_slice(&fs::read(copy.join(second::STATE_FILE)).unwrap()).unwrap()
}

/// The cable was pulled: whatever wasn't flushed yet may be cut off or garbage.
fn lose_what_was_not_flushed(copy: &Path, dice: &mut Dice) {
    let noted = state(copy);
    let moved: HashSet<String> =
        noted["moved"].as_object().unwrap().iter().filter(|(_, to)| copy.join("packs").join(to.as_str().unwrap()).is_file()).map(|(name, _)| name.clone()).collect();
    let named: Vec<(ObjectId, Location)> = library_index(copy);
    for e in fs::read_dir(copy.join("packs")).unwrap().flatten() {
        let name = e.file_name().into_string().unwrap();
        let (new, Some((kind, n))) = (name.ends_with(".new"), parse_pack_name(name.trim_end_matches(".new"))) else { continue };
        if n > 900_000 || moved.contains(&name) {
            continue; // only renamed: whole before
        }
        let size = e.metadata().unwrap().len();
        let flushed = noted["packs"][&name]["end"].as_u64().unwrap_or(0);
        // What the library in the copy names was flushed before it was put there.
        let needed = named
            .iter()
            .filter(|(_, l)| !new && (l.kind, l.pack) == (kind, n))
            .map(|(_, l)| l.offset + l.len)
            .filter(|e| *e <= size)
            .max()
            .unwrap_or(0);
        // (A new pack is there with its header, or not at all.)
        let good = flushed.max(needed).max(16).min(size);
        if good == size {
            continue;
        }
        let mut f = fs::OpenOptions::new().read(true).write(true).open(e.path()).unwrap();
        let keep = good + dice.below((size - good) as usize + 1) as u64;
        f.set_len(keep).unwrap();
        if dice.below(2) == 0 {
            f.seek(SeekFrom::Start(good)).unwrap();
            f.write_all(&data(keep, (keep - good) as usize)).unwrap();
        }
    }
}

fn library_index(copy: &Path) -> Vec<(ObjectId, Location)> {
    if !is_vault(copy) {
        return Vec::new();
    }
    let v = [PW, OTHER_PW, NEW_KEY_PW].iter().find_map(|pw| Vault::unlock(copy, pw, Access::ReadOnly).ok()).unwrap();
    db::load_index(&open_library(&v).unwrap().conn).unwrap()
}

/// Change bytes in the middle of an object, in the vault or in its copy.
fn hurt(v: &Vault, kind: ObjectKind, id: &ObjectId) {
    let (path, offset, len) = v.object_location(kind, id).unwrap();
    flip(&path, offset + len / 2);
}

fn flip(path: &Path, at: u64) {
    let mut f = fs::OpenOptions::new().read(true).write(true).open(path).unwrap();
    let mut b = [0u8; 4];
    f.seek(SeekFrom::Start(at)).unwrap();
    f.read_exact(&mut b).unwrap();
    f.seek(SeekFrom::Start(at)).unwrap();
    f.write_all(&b.map(|x| !x)).unwrap();
}

// ---- cut short at every step ------------------------------------------------------------------------

/// Cut an update short at its 1st, 2nd, 3rd… step, each time from the same
/// state of the copy. After each: what `check` says; then, as if the cable
/// had been pulled; then the update is done after all.
fn at_every_step(w: &World, check: impl Fn(&Path)) -> usize {
    let before = w.dir.path().join("before");
    copy_dir(&w.copy(), &before);
    let token = w.token.borrow().clone();
    let mut dice = Dice(7);
    let mut at = 0;
    loop {
        fs::remove_dir_all(w.copy()).unwrap();
        copy_dir(&before, &w.copy());
        *w.token.borrow_mut() = token.clone();
        let stopped = w.update_until(at);
        check(&w.copy());
        if !stopped {
            w.assert_same();
            break;
        }
        lose_what_was_not_flushed(&w.copy(), &mut dice);
        check(&w.copy());
        if at % 3 == 0 {
            // Cut short once more, somewhere else.
            w.update_until(dice.below(40));
            check(&w.copy());
        }
        w.update_all();
        w.assert_same();
        at += 1;
    }
    fs::remove_dir_all(&before).unwrap();
    at
}

#[test]
fn the_first_copy_is_whole_or_not_a_vault_yet() {
    let mut w = World::new();
    w.add_some(30);
    w.save();
    let steps = at_every_step(&w, |copy| {
        if is_vault(copy) {
            assert!(look(copy, PW).bad.is_empty());
        }
        assert!(second::marks(copy).is_some_and(|m| m.copy_id == w.copy_id), "found again whatever happened");
    });
    assert!(steps > 60, "only {steps} steps were tried");
}

#[test]
fn an_update_cut_short_anywhere_leaves_a_whole_copy() {
    let mut w = World::new();
    let first = w.add_some(40);
    w.save();
    w.update_all();
    w.assert_same();
    let old: BTreeSet<ObjectId> = w.live.keys().copied().collect();
    // Some go, their space is reclaimed (the rest moves to other packs), new ones come, the password changes.
    for id in first.iter().step_by(3) {
        w.delete(id);
    }
    w.save();
    w.reclaim();
    w.add_some(15);
    w.save();
    w.v.as_mut().unwrap().change_password(OTHER_PW).unwrap();
    w.pw = OTHER_PW.into();
    let new: BTreeSet<ObjectId> = w.live.keys().copied().collect();
    let saw = RefCell::new(BTreeSet::new());
    let steps = at_every_step(&w, |copy| {
        // Until the very end the old password opens it, then the new one.
        let (seen, pw) = match try_look(copy, PW) {
            Ok(s) => (s, "old"),
            Err(Error::WrongKey) => (look(copy, OTHER_PW), "new"),
            Err(e) => panic!("{e}"),
        };
        assert!(seen.bad.is_empty(), "{:?}", seen.bad);
        let which = if seen.ids == old { "old" } else if seen.ids == new { "new" } else { panic!("neither the old library nor the new one") };
        assert!(pw == "old" || which == "new", "the header comes after the library");
        saw.borrow_mut().insert((which, pw));
    });
    assert!(steps > 60, "only {steps} steps were tried");
    assert!(saw.borrow().contains(&("old", "old")) && saw.borrow().contains(&("new", "new")), "{saw:?}");
    let packs = |dir: &Path| fs::read_dir(dir.join("packs")).unwrap().flatten().map(|e| e.file_name()).collect::<BTreeSet<_>>();
    assert!(packs(&w.copy()).is_subset(&packs(&w.root())), "packs the vault no longer has are gone from the copy");
}

/// Both went on from the same point: packs of the same name, with something
/// else in them. Nothing goes from the copy unasked.
#[test]
fn a_vault_put_back_from_an_older_folder_is_asked_about_first() {
    let mut w = World::new();
    w.add_some(12);
    w.save();
    w.v = None;
    let older = w.dir.path().join("older");
    copy_dir(&w.root(), &older);
    let known_then = w.live.clone();
    w.reopen();
    w.add_some(12);
    w.save();
    w.update_all();
    let theirs: BTreeSet<ObjectId> = w.live.keys().copied().collect();
    // The older folder takes the vault's place, and is used.
    w.v = None;
    fs::remove_dir_all(w.root()).unwrap();
    copy_dir(&older, &w.root());
    w.live = known_then;
    w.token.take(); // (its library is from before the first copy)
    w.reopen();
    let before = tree(&w.copy());
    let a = w.asks();
    assert_eq!((a.why, a.new, a.vault_items), (Why::Apart, 0, w.originals().len()));
    assert!(a.gone.items > 5 && a.gone.items < 20 && a.copy_items == Some(a.gone.of) && a.copy_at.is_some() && a.vault_at.is_some());
    w.add_some(14);
    w.save();
    let b = w.asks();
    assert!(b.gone == a.gone && b.new > 8, "also when both have gone on");
    // A yes to something else isn't one to this.
    let Outcome::Asks(_) = w.update(&How { answer: Some(&Ask { why: Why::Fewer, ..b.clone() }), ..How::until(&|| false) }) else { panic!() };
    assert!(tree(&w.copy()) == before, "nothing at all was changed there");
    w.yes = true;
    let ours: BTreeSet<ObjectId> = w.live.keys().copied().collect();
    at_every_step(&w, |copy| {
        let s = look(copy, PW);
        assert!(s.bad.is_empty(), "{:?}", s.bad);
        assert!(s.ids == theirs || s.ids == ours);
    });
    let names = |dir: &Path| fs::read_dir(dir.join("packs")).unwrap().flatten().map(|e| e.file_name()).collect::<BTreeSet<_>>();
    assert!(names(&w.copy()).is_subset(&names(&w.root())), "nothing is left under another name");
}

fn tree(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    for e in fs::read_dir(dir).unwrap().flatten() {
        if e.path().is_dir() {
            out.extend(tree(&e.path()));
        } else if e.file_name() != "vault.lock" {
            out.insert(e.path(), fs::read(e.path()).unwrap());
        }
    }
    out
}

/// What only the copy has can be brought into the vault, and then nothing would go.
#[test]
fn originals_only_the_copy_has_come_back_into_an_older_vault() {
    let mut w = World::new();
    w.add_some(10);
    w.save();
    w.v = None;
    let older = w.dir.path().join("older");
    copy_dir(&w.root(), &older);
    w.reopen();
    w.add_some(10);
    w.save();
    w.update_all();
    let all = w.originals();
    w.v = None;
    fs::remove_dir_all(w.root()).unwrap();
    copy_dir(&older, &w.root());
    w.token.take();
    w.reopen();
    assert!(w.asks().gone.items > 5);
    let src = w.v().second_source().unwrap();
    assert_eq!(second::has(&src, &w.copy(), &w.copy_id, &[all[0], ObjectId::random()]).unwrap(), [all[0]]);
    let gone: Vec<ObjectId> = all.iter().filter(|id| !w.v().packs().contains(id)).copied().collect();
    let r = second::repair(&src, &w.copy(), &gone, &How::until(&|| false)).unwrap();
    assert_eq!(r.put_right, gone);
    w.save();
    let a = w.asks();
    assert_eq!((a.why, a.gone.items), (Why::Apart, 0), "still another vault state, but nothing would go");
    for id in all {
        assert!(w.v().read_object(ObjectKind::Media, &id).unwrap()[..] == w.ever[&id].1[..]);
    }
}

/// Two PCs, each with the vault, and one copy between them.
#[test]
fn two_copies_of_the_vault_never_undo_each_others_updates() {
    let mut w = World::new();
    w.add_some(8);
    w.save();
    w.update_all();
    let first = w.token.borrow().clone();
    w.v = None;
    let other = w.dir.path().join("other");
    copy_dir(&w.root(), &other);
    w.reopen();
    w.add(ObjectKind::Media, 3000);
    w.save();
    w.update_all();
    let v = Vault::unlock(&other, PW, Access::ReadWrite).unwrap();
    let conn = open_library(&v).unwrap().conn;
    save(&v, &conn);
    let out = second::update(&v.second_source().unwrap(), &w.copy(), &w.copy_id, &How { token: first.as_deref(), ..How::until(&|| false) }).unwrap();
    assert!(matches!(out, Outcome::Asks(a) if a.why == Why::Apart && a.gone.items == 1));
    w.assert_same();
}

/// The vault didn't hear of the last update (a crash right after it): one question, then all goes on.
#[test]
fn an_update_the_vault_never_heard_of_is_asked_about_once() {
    let mut w = World::new();
    w.add_some(8);
    w.save();
    w.update_all();
    let before = w.token.borrow().clone();
    w.add_some(3);
    w.save();
    w.update_all();
    *w.token.borrow_mut() = before;
    let a = w.asks();
    assert_eq!((a.why, a.gone.items, a.new), (Why::Apart, 0, 0));
    assert!(matches!(w.update(&How { answer: Some(&a), ..How::until(&|| false) }), Outcome::Done(_)));
    w.add_some(2);
    w.save();
    assert!(matches!(w.update(&How::until(&|| false)), Outcome::Done(_)));
    w.assert_same();
    // Opened with an older library: asked about, whatever the token says.
    let out = w.update(&How { older: true, ..How::until(&|| false) });
    assert!(matches!(out, Outcome::Asks(a) if a.why == Why::Apart));
}

/// Cut short right after the new library took its place, and then something is
/// deleted in the vault: asked, and one yes is enough.
#[test]
fn a_yes_helps_also_when_the_last_update_was_cut_at_its_very_end() {
    let mut w = World::new();
    let ids = w.add_some(12);
    w.save();
    w.update_all();
    w.add_some(2);
    w.save();
    let (before, token) = (w.dir.path().join("before"), w.token.borrow().clone());
    copy_dir(&w.copy(), &before);
    let cut = (0..1000).any(|at| {
        fs::remove_dir_all(w.copy()).unwrap();
        copy_dir(&before, &w.copy());
        *w.token.borrow_mut() = token.clone();
        w.update_until(at);
        state(&w.copy())["next"].as_str() == Some(&head(&w.copy()))
    });
    assert!(cut, "cut where it was meant to be");
    w.delete(&ids[0]);
    w.save();
    let a = w.asks();
    assert_eq!((a.why, a.gone.items), (Why::Apart, 1));
    assert!(matches!(w.update(&How { answer: Some(&a), ..How::until(&|| false) }), Outcome::Done(_)));
    w.assert_same();
}

/// What the notes call a library: the header of its file.
fn head(copy: &Path) -> String {
    fs::read(copy.join("meta.db.enc")).unwrap()[..83].iter().map(|b| format!("{b:02x}")).collect()
}

/// The name of the copy's library was lost (a drive without safe renames), or
/// all of its libraries were.
#[test]
fn a_copy_without_its_library_is_never_taken_for_a_first_copy() {
    let mut w = World::new();
    let ids = w.add_some(40);
    w.save();
    w.update_all();
    w.add_some(3);
    w.save();
    w.update_all();
    w.add_some(1);
    w.save();
    w.update_all();
    // Everything is stored anew in other packs, and one is gone.
    w.delete(&ids[0]);
    w.save();
    w.reclaim();
    fs::remove_file(w.copy().join("meta.db.enc")).unwrap();
    at_every_step(&w, |copy| {
        let s = look(copy, PW);
        assert!(s.bad.is_empty(), "{:?}", s.bad);
    });
    // Half of it goes from the vault: asked about as ever.
    fs::remove_file(w.copy().join("meta.db.enc")).unwrap();
    for id in &w.originals()[..20] {
        w.delete(id);
    }
    w.save();
    assert_eq!(w.asks().why, Why::Fewer);
    for b in fs::read_dir(w.copy().join("meta-backups")).unwrap().flatten() {
        fs::remove_file(b.path()).unwrap();
    }
    let a = w.asks();
    assert!(a.why == Why::Unreadable && a.copy_items.is_some());
    assert!(matches!(w.update(&How { answer: Some(&a), ..How::until(&|| false) }), Outcome::Done(_)));
    w.assert_same();
}

/// No room for the new copy beside the old one: said, and only when asked for is the old one deleted first.
#[test]
fn the_copy_is_started_over_when_only_that_helps() {
    let mut w = World::new();
    let ids = w.add_some(40);
    w.save();
    w.update_all();
    for id in ids.iter().step_by(9) {
        w.delete(id);
    }
    w.save();
    w.reclaim();
    let token = w.token.borrow().clone();
    let src = w.v().second_source().unwrap();
    let before = tree(&w.copy());
    let little = |_: &Path| Some(1000u64);
    for start_over in [false, true] {
        let r = second::update(&src, &w.copy(), &w.copy_id, &How { token: token.as_deref(), free: &little, start_over, ..How::until(&|| false) });
        assert!(matches!(r, Err(Error::NoSpace { .. })), "that wouldn't help either: {r:?}");
        assert!(tree(&w.copy()) == before, "nothing was changed");
    }
    let snap = w.dir.path().join("snap");
    copy_dir(&w.copy(), &snap);
    // Too little beside the old copy, enough without it.
    let packs = |d: &Path| fs::read_dir(d.join("packs")).unwrap().flatten().map(|e| e.metadata().unwrap().len()).sum::<u64>();
    let library = fs::metadata(w.root().join("meta.db.enc")).unwrap().len();
    let all = (16 << 20) + 2 * library + 60_000 + packs(&snap);
    let at_copy = w.copy();
    let free = |_: &Path| Some(all - packs(&at_copy));
    w.yes = true;
    for at in 0.. {
        fs::remove_dir_all(w.copy()).unwrap();
        copy_dir(&snap, &w.copy());
        *w.token.borrow_mut() = token.clone();
        let asked = Cell::new(0);
        let stop = || {
            asked.set(asked.get() + 1);
            asked.get() > at
        };
        if at == 0 {
            assert!(second::update(&src, &w.copy(), &w.copy_id, &How { token: token.as_deref(), free: &free, ..How::until(&|| false) }).is_err());
        }
        let r = w.update_yes(&How { free: &free, start_over: true, ..How::until(&stop) });
        assert!(second::marks(&w.copy()).is_some_and(|m| m.copy_id == w.copy_id), "found again whatever happened");
        if matches!(r, Outcome::Done(_)) {
            break;
        }
        w.update_all();
        w.assert_same();
    }
    w.assert_same();
}

/// Unused space inside the packs is copied too: it counts before the old copy goes.
#[test]
fn starting_over_counts_the_unused_space_in_packs() {
    let mut w = World::new();
    let ids: Vec<ObjectId> = (0..24).map(|_| w.add(ObjectKind::Media, 5000)).collect();
    w.save();
    w.update_all();
    for (_, id) in ids.iter().enumerate().filter(|(i, _)| i % 4 != 3) {
        w.delete(id);
    }
    w.add(ObjectKind::Media, 5000);
    w.save();
    let token = w.token.borrow().clone();
    let src = w.v().second_source().unwrap();
    let library = fs::metadata(w.root().join("meta.db.enc")).unwrap().len();
    let there: u64 = fs::read_dir(w.copy().join("packs")).unwrap().flatten().map(|e| e.metadata().unwrap().len()).sum();
    // Enough for what is used, too little for the packs as they are.
    let all = (16 << 20) + 2 * library + 60_000;
    let free = |_: &Path| Some(all - there);
    let before = tree(&w.copy());
    let r = second::update(&src, &w.copy(), &w.copy_id, &How { token: token.as_deref(), free: &free, start_over: true, ..How::until(&|| false) });
    assert!(matches!(r, Err(Error::NoSpace { .. })), "{r:?}");
    assert!(tree(&w.copy()) == before, "the only copy is still there");
}

/// A file that went bad in the vault unnoticed, good in the copy only: the copy isn't deleted.
#[test]
fn starting_over_looks_for_damage_first() {
    let mut w = World::new();
    let ids: Vec<ObjectId> = (0..6).map(|_| w.add(ObjectKind::Media, 40_000)).collect();
    w.save();
    w.update_all();
    hurt(w.v(), ObjectKind::Media, &ids[1]);
    // (Enough room without the old copy, too little beside it.)
    w.delete(&ids[5]);
    w.add(ObjectKind::Media, 40_000);
    w.save();
    let token = w.token.borrow().clone();
    let src = w.v().second_source().unwrap();
    let library = fs::metadata(w.root().join("meta.db.enc")).unwrap().len();
    let free = |_: &Path| Some((16 << 20) + 2 * library + 20_000);
    let before = tree(&w.copy());
    let r = second::update(&src, &w.copy(), &w.copy_id, &How { token: token.as_deref(), free: &free, start_over: true, ..How::until(&|| false) });
    assert!(matches!(&r, Err(Error::Invalid(m)) if m.contains("damaged in the vault")), "{r:?}");
    assert!(tree(&w.copy()) == before, "the good one is still there");
}

/// A file from the phone that isn't in a pack yet is in the vault all the same: it is told as what it is.
#[test]
fn starting_over_waits_for_files_beside_the_packs() {
    let mut w = World::new();
    let ids: Vec<ObjectId> = (0..6).map(|_| w.add(ObjectKind::Media, 40_000)).collect();
    w.save();
    w.update_all();
    let late = w.add(ObjectKind::Media, 40_000);
    w.add(ObjectKind::Media, 40_000);
    let at = w.v().packs().location(&late).unwrap();
    let pack = fs::read(w.v().packs().path(at.kind, at.pack)).unwrap();
    let file = w.v().object_path(ObjectKind::Media, &late);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, &pack[at.offset as usize..(at.offset + at.len) as usize]).unwrap();
    w.v().packs().remove(&late);
    w.save();
    let token = w.token.borrow().clone();
    let src = w.v().second_source().unwrap();
    let library = fs::metadata(w.root().join("meta.db.enc")).unwrap().len();
    let free = |_: &Path| Some((16 << 20) + 2 * library + 20_000);
    let before = tree(&w.copy());
    let over = || second::update(&src, &w.copy(), &w.copy_id, &How { token: token.as_deref(), free: &free, start_over: true, ..How::until(&|| false) });
    let r = over();
    assert!(matches!(r, Err(Error::Waiting(1))), "{r:?}");
    // One that really is gone is another matter.
    fs::remove_file(&file).unwrap();
    let r = over();
    assert!(matches!(&r, Err(Error::Invalid(m)) if m.contains("misses files")), "{r:?}");
    assert!(tree(&w.copy()) == before && ids.len() == 6, "the old copy is still there");
}

/// The encryption was taken off and put on again: another key, every object
/// anew. The copy opens with the old password until it is whole again.
#[test]
fn a_vault_with_a_new_key_is_copied_again_without_a_gap() {
    let mut w = World::new();
    w.add_some(14);
    w.save();
    w.update_all();
    let convert = |v: &mut Vault, conn: &db::Connection| {
        let mut later = Vec::new();
        for (k, id) in v.conversion_todo().unwrap() {
            later.extend(v.convert_one(k, &id).unwrap().remove_after_save);
        }
        save(v, conn);
        for p in later {
            v.remove_converted(&p).unwrap();
        }
        reclaim(v, conn);
        v.finish_conversion().unwrap();
        save(v, conn);
    };
    let mut v = w.v.take().unwrap();
    v.begin_plain().unwrap();
    assert!(v.second_source().is_err(), "not while it is being changed");
    convert(&mut v, &w.conn);
    assert!(v.second_source().is_err(), "a vault without encryption has ordinary files");
    drop(v);
    let mut v = Vault::open_without_password(&w.root(), Access::ReadWrite).unwrap();
    v.set_pack_limit(PACK);
    w.conn = open_library(&v).unwrap().conn;
    v.begin_encrypted(Some(NEW_KEY_PW)).unwrap();
    convert(&mut v, &w.conn);
    (w.v, w.pw) = (Some(v), NEW_KEY_PW.into());

    let before = w.dir.path().join("before");
    copy_dir(&w.copy(), &before);
    let mut at = 0; // (An update that is cut short leaves the token as it is.)
    loop {
        fs::remove_dir_all(w.copy()).unwrap();
        copy_dir(&before, &w.copy());
        let asked = Cell::new(0);
        let stop = || {
            asked.set(asked.get() + 1);
            asked.get() > at
        };
        let out = w.update(&How::until(&stop));
        let seen = match try_look(&w.copy(), PW) {
            Err(Error::WrongKey) => look(&w.copy(), NEW_KEY_PW),
            r => r.unwrap(),
        };
        assert!(seen.bad.is_empty(), "after {at} steps: {:?}", seen.bad);
        assert_eq!(seen.ids.len(), w.live.len());
        if matches!(out, Outcome::Done(_)) {
            break;
        }
        at += 1;
    }
    assert!(at > 40, "{at}");
    w.assert_same();
    assert_eq!(w.update_all().copied, 0, "and it goes on as usual");
}

// ---- a long life ---------------------------------------------------------------------------------------

/// Anything, in any order. After each step the copy opens and has every object its library names.
#[test]
fn whatever_happens_the_copy_opens_and_has_all_it_names() {
    for seed in 1..=8u64 {
        let mut w = World::new();
        let mut dice = Dice(seed * 7919);
        w.yes = true;
        w.add_some(10);
        w.save();
        let mut finished = false;
        let mut token_then = None;
        for step in 0..60 {
            match dice.below(16) {
                0..=2 => {
                    let n = 1 + dice.below(6);
                    w.add_some(n);
                }
                3 | 4 => {
                    for _ in 0..1 + dice.below(5) {
                        let all: Vec<ObjectId> = w.live.keys().copied().collect();
                        if all.len() > 6 {
                            w.delete(&all[dice.below(all.len())]);
                        }
                    }
                }
                5 => w.reclaim(),
                6 => {
                    w.save();
                    w.reopen();
                }
                7 => w.reopen(), // the app died: what wasn't saved is found again, or was never there
                8 => w.save(),
                9 => {
                    w.save();
                    w.update_all();
                    w.assert_same();
                }
                10 => {
                    // The vault folder is kept as it is now, or put back as it was then.
                    w.save();
                    w.v = None;
                    let older = w.dir.path().join("older");
                    let (from, to) = if older.exists() && dice.below(3) > 0 { (older, w.root()) } else { (w.root(), older) };
                    let _ = fs::remove_dir_all(&to);
                    copy_dir(&from, &to);
                    if to == w.root() {
                        *w.token.borrow_mut() = token_then.clone();
                    } else {
                        token_then = w.token.borrow().clone();
                    }
                    w.reopen();
                }
                _ => {
                    w.save();
                    if w.update_until(dice.below(90)) && dice.below(2) == 0 {
                        lose_what_was_not_flushed(&w.copy(), &mut dice);
                    }
                }
            }
            if is_vault(&w.copy()) {
                let s = look(&w.copy(), PW);
                assert!(s.bad.is_empty(), "seed {seed}, step {step}: {:?}", s.bad);
                finished = true;
            } else {
                assert!(!finished, "seed {seed}, step {step}: the copy is gone");
            }
        }
        w.save();
        w.update_all();
        let s = look(&w.copy(), PW);
        let names: BTreeSet<ObjectId> = db::load_index(&w.conn).unwrap().into_iter().map(|(id, _)| id).collect();
        assert!(s.bad.is_empty() && s.ids == names, "seed {seed}");
    }
}

/// The app goes on while the copy is made: files come and go, and space is
/// reclaimed, at any moment.
#[test]
fn reclaiming_while_a_copy_is_made_takes_nothing_away_from_it() {
    for at in [1, 5, 20, 45, 70] {
        let mut w = World::new();
        let ids = w.add_some(40);
        w.save();
        let src = w.v().second_source().unwrap();
        let before: BTreeSet<ObjectId> = w.live.keys().copied().collect();
        let files = || fs::read_dir(w.root().join("packs")).unwrap().count();
        let asked = Cell::new(0);
        let stop = || {
            asked.set(asked.get() + 1);
            if asked.get() == at {
                for id in ids.iter().step_by(2) {
                    w.v().delete_object(w.live[id].0, id).unwrap();
                    w.conn.execute("DELETE FROM media WHERE object_id = ?", [id.to_hex()]).unwrap();
                }
                let (id, done) = w.v().add_object(ObjectKind::Media, &data(999, 5000)[..]).unwrap();
                row(&w.conn, &id, 999, &done.sha256_hex, 5000);
                let there = files();
                w.reclaim();
                assert!(files() >= there, "no pack goes while the copy is made");
            }
            false
        };
        let out = second::update(&src, &w.copy(), &w.copy_id, &How::until(&stop)).unwrap();
        assert!(matches!(&out, Outcome::Done(_)) && asked.get() > at);
        let Outcome::Done(u) = out else { panic!() };
        *w.token.borrow_mut() = Some(u.token);
        let s = look(&w.copy(), PW);
        assert!(s.bad.is_empty());
        assert!(s.ids == before || (at == 1 && s.ids.len() == before.len() - 19), "as it was when the copy was begun");
        // Afterwards the space is given back, and the copy follows.
        assert!(w.v().packs().take_held_back() && !w.v().packs().is_pinned());
        let there = files();
        w.reclaim();
        assert!(files() < there);
        w.update_all();
        let names: BTreeSet<ObjectId> = db::load_index(&w.conn).unwrap().into_iter().map(|(id, _)| id).collect();
        let s = look(&w.copy(), PW);
        assert!(s.bad.is_empty() && s.ids == names);
    }
}

// ---- only what is new -------------------------------------------------------------------------------------

#[test]
fn only_new_parts_are_copied_and_the_first_copy_goes_on_where_it_stopped() {
    let mut w = World::new();
    w.add_some(50);
    w.save();
    let total: u64 = w.live.values().map(|(_, b)| b.len() as u64).sum();
    assert!(w.v().second_source().unwrap().size().unwrap().bytes > total);
    assert!(w.update_until(100));
    assert!(!is_vault(&w.copy()));
    let rest = w.update_all();
    assert!(rest.copied > 0 && rest.copied < total * 3 / 4, "{} of {total}", rest.copied);
    assert_eq!(rest.items, w.originals().len());
    w.assert_same();
    let u = w.update_all();
    assert!(u.token != rest.token);
    assert_eq!(Updated { token: rest.token.clone(), ..u }, Updated { copied: 0, ..rest.clone() }, "nothing new");
    let one = w.add(ObjectKind::Media, 3000);
    w.save();
    let u = w.update_all();
    assert!((3000..3400).contains(&u.copied), "{}", u.copied);
    // The last one of a pack goes, another takes its place behind it.
    w.delete(&one);
    w.add(ObjectKind::Media, 2000);
    w.save();
    assert!(w.update_all().copied < 2400);
    w.assert_same();
    // The notes are lost: found out again, nothing is copied twice.
    fs::remove_file(w.copy().join(second::STATE_FILE)).unwrap();
    let a = w.asks();
    assert_eq!((a.why, a.gone.items), (Why::Changed, 0));
    let Outcome::Done(u) = w.update(&How { answer: Some(&a), ..How::until(&|| false) }) else { panic!() };
    assert_eq!(u.copied, 0);
    w.assert_same();
}

#[test]
fn the_copy_is_the_vault_for_every_other_program_too() {
    let mut w = World::new();
    w.add_some(12);
    w.save();
    w.update_all();
    let out = |root: &Path, name: &str| {
        let s = look(root, PW);
        let dir = w.dir.path().join(name);
        let items = export::list_items(&s.conn, None).unwrap();
        let r = export::export_items(&s.v, &s.conn, &items, &dir, |_, _, _| {}).unwrap();
        assert!(r.failed.is_empty());
        let mut files: Vec<(String, Vec<u8>)> =
            fs::read_dir(&dir).unwrap().flatten().map(|e| (e.file_name().into_string().unwrap(), fs::read(e.path()).unwrap())).collect();
        files.sort();
        files
    };
    let (a, b) = (out(&w.root(), "from the vault"), out(&w.copy(), "from the copy"));
    assert!(!a.is_empty() && a == b);
    // FORMAT.md says what its marks are.
    let doc = fs::read_to_string(w.copy().join("FORMAT.md")).unwrap();
    assert!(doc.contains("second_copy") && doc.contains(second::STATE_FILE));
}

// ---- damage --------------------------------------------------------------------------------------------------

#[test]
fn damage_in_the_vault_never_reaches_a_good_copy_and_is_repaired_from_it() {
    let mut w = World::new();
    let ids: Vec<ObjectId> = (0..12).map(|i| w.add(ObjectKind::Media, 4000 + i * 100)).collect();
    w.save();
    w.update_all();
    // One is damaged; reclaiming then carries the damaged bytes to another pack.
    hurt(w.v(), ObjectKind::Media, &ids[3]);
    for id in [0, 1, 2, 5, 8] {
        w.delete(&ids[id]);
    }
    w.save();
    w.reclaim();
    assert!(w.v().verify_object(ObjectKind::Media, &ids[3]).is_err());
    let u = w.update_all();
    assert_eq!((u.healed, u.lost), (vec![ids[3]], vec![]));
    let s = look(&w.copy(), PW);
    assert!(s.bad.is_empty(), "good in the copy");
    assert!(s.v.read_object(ObjectKind::Media, &ids[3]).unwrap()[..] == w.live[&ids[3]].1[..]);

    // Another one is missing altogether: its pack is cut short.
    let (pack, offset, _) = w.v().object_location(ObjectKind::Media, &ids[11]).unwrap();
    drop(s);
    w.v = None;
    fs::OpenOptions::new().write(true).open(&pack).unwrap().set_len(offset + 10).unwrap();
    w.reopen();
    assert!(w.v().verify_object(ObjectKind::Media, &ids[11]).is_err());
    let u = w.update_all();
    assert_eq!(u.copied, 0);
    assert!(u.healed.contains(&ids[11]), "missing in the vault, and there in the copy: told");
    assert!(look(&w.copy(), PW).bad.is_empty(), "the copy keeps what it has");

    let r = second::repair(&w.v().second_source().unwrap(), &w.copy(), &[ids[3], ids[11], ids[4], ObjectId::random()], &How::until(&|| false)).unwrap();
    assert_eq!((r.put_right, r.fine, r.not.len(), r.stopped), (vec![ids[3], ids[11]], vec![ids[4]], 1, false));
    w.save();
    w.reopen();
    for id in w.originals() {
        assert!(w.v().read_object(ObjectKind::Media, &id).unwrap()[..] == w.live[&id].1[..]);
    }
    let u = w.update_all();
    assert!(u.healed.is_empty() && u.lost.is_empty());
    w.assert_same();
}

#[test]
fn what_is_damaged_before_the_first_copy_is_told_and_tried_again() {
    let mut w = World::new();
    let ids: Vec<ObjectId> = (0..8).map(|_| w.add(ObjectKind::Media, 5000)).collect();
    w.save();
    let (pack, offset, len) = w.v().object_location(ObjectKind::Media, &ids[2]).unwrap();
    flip(&pack, offset + len / 2);
    let u = w.update_all();
    assert_eq!(u.lost, [ids[2]]);
    assert_eq!(look(&w.copy(), PW).bad, [ids[2]], "the others are all there");
    let u = w.update_all();
    assert_eq!((u.copied, u.lost), (0, vec![ids[2]]), "still told");
    // It was the cable: the vault's file is fine after all.
    flip(&pack, offset + len / 2);
    let u = w.update_all();
    assert!(u.lost.is_empty());
    w.assert_same();
}

#[test]
fn the_check_finds_damage_in_the_copy_and_puts_it_right() {
    let mut w = World::new();
    let ids = w.add_some(40);
    w.save();
    w.update_all();
    let (src, dir, id) = (w.v().second_source().unwrap(), w.copy(), w.copy_id.clone());
    let check = || second::check(&src, &dir, &id, &How::until(&|| false)).unwrap();
    let c = check();
    assert_eq!((c.objects, c.mended, c.needs_update), (40, 0, false));
    assert!(c.damaged.is_empty() && !c.stopped);

    // Two in the copy (one of them in the vault too), a header, one copy of the key file.
    let copy = look(&w.copy(), PW);
    let kind = |id: &ObjectId| w.live[id].0;
    let (a, b) = (w.originals()[1], w.originals()[4]);
    hurt(&copy.v, ObjectKind::Media, &a);
    hurt(&copy.v, ObjectKind::Media, &b);
    hurt(w.v(), ObjectKind::Media, &b);
    let third = ids.iter().find(|id| kind(id) == ObjectKind::Thumbnail).unwrap();
    hurt(&copy.v, ObjectKind::Thumbnail, third);
    fs::write(w.copy().join("vault.json"), b"{").unwrap();
    drop(copy);
    let c = check();
    assert_eq!((c.mended, c.damaged, c.made_damaged), (2, vec![b], 0));
    assert_eq!(look(&w.copy(), PW).bad, [b]);
    assert_eq!(fs::read(w.copy().join("vault.json")).unwrap(), fs::read(w.copy().join("vault.json.bak")).unwrap());

    // A whole pack is gone, another one is cut short: the next update fills them.
    let packs: Vec<PathBuf> = fs::read_dir(w.copy().join("packs")).unwrap().flatten().map(|e| e.path()).filter(|p| p.metadata().unwrap().len() > 9000).collect();
    fs::remove_file(&packs[0]).unwrap();
    fs::OpenOptions::new().write(true).open(&packs[1]).unwrap().set_len(5000).unwrap();
    let c = check();
    assert!(c.needs_update && c.drive.is_none());
    let u = w.update_all();
    assert!(u.copied > 0);
    let bad = look(&w.copy(), PW).bad;
    assert!(bad.is_empty() || bad == [b], "{bad:?}");

    // Its library is damaged: said, and written again.
    flip(&w.copy().join("meta.db.enc"), 5000);
    assert!(check().needs_update);
    let added = w.add(ObjectKind::Media, 1000);
    w.save();
    w.update_all();
    assert!(!check().needs_update);
    assert!(look(&w.copy(), PW).ids.contains(&added));
    // Damaged, and the vault suddenly holds nothing: that is asked about.
    flip(&w.copy().join("meta.db.enc"), 5000);
    for b in fs::read_dir(w.copy().join("meta-backups")).unwrap().flatten() {
        fs::remove_file(b.path()).unwrap();
    }
    for id in w.originals() {
        w.delete(&id);
    }
    w.save();
    assert_eq!(w.asks().why, Why::Unreadable);
}

#[test]
fn a_check_goes_on_where_it_stopped_as_long_as_the_copy_is_the_same() {
    let mut w = World::new();
    let mut order: Vec<ObjectId> = (0..30).map(|_| w.add(ObjectKind::Media, 5000)).collect();
    w.save();
    w.update_all();
    let at = |id: &ObjectId| {
        let copy = look(&w.copy(), PW);
        copy.v.object_location(ObjectKind::Media, id).unwrap()
    };
    // In the order they are stored.
    order.sort_by_key(at);
    let (early, late) = (order[0], order[29]);
    let spoil = |id: &ObjectId| {
        let (path, offset, len) = at(id);
        flip(&path, offset + len / 2);
    };
    let go = |place: &mut second::CheckPlace, most: u64| {
        second::check_on(&w.v().second_source().unwrap(), &w.copy(), &w.copy_id, &How::until(&|| false), place, Some(most), &|_| {}).unwrap()
    };
    let mut place = second::CheckPlace::default();
    let c = go(&mut place, 12_000); // three of them
    assert!(c.more && c.objects == 3 && place.is_begun());
    // It is kept as text between two parts.
    let kept = serde_json::to_string(&place).unwrap();
    let mut place: second::CheckPlace = serde_json::from_str(&kept).unwrap();
    // One that was read already, and one that wasn't.
    spoil(&early);
    spoil(&late);
    let mut parts = 0;
    let c = loop {
        let c = go(&mut place, 20_000);
        parts += 1;
        assert!(parts < 20);
        if !c.more {
            break c;
        }
    };
    assert_eq!((c.mended, c.objects), (1, 30), "only the one after the place");
    assert!(!place.is_begun(), "it got to the end");
    // Another copy: from the start.
    let mut other: second::CheckPlace = serde_json::from_str(&kept.replace(&w.copy_id, "another")).unwrap();
    assert_eq!(go(&mut other, u64::MAX).mended, 1, "found there");
    w.assert_same();

    // Stopped part way; then the pack that was read has other objects: read again.
    let mut place = second::CheckPlace::default();
    go(&mut place, 12_000);
    spoil(&early);
    w.delete(&order[1]);
    w.save();
    w.update_all();
    let c = second::check_on(&w.v().second_source().unwrap(), &w.copy(), &w.copy_id, &How::until(&|| false), &mut place, None, &|_| {}).unwrap();
    assert!(!c.more && c.damaged.is_empty() && !c.needs_update);
    assert!(look(&w.copy(), PW).bad.is_empty(), "whatever was read before, nothing damaged is left");
}

/// The copy's packs of originals, in order.
fn copys_packs(w: &World) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = fs::read_dir(w.copy().join("packs")).unwrap().flatten().map(|e| e.path()).collect();
    all.sort();
    all
}

/// Small parts of a check until it got to the end (it does): the last one's answer.
fn check_in_parts(w: &World) -> second::Checked {
    let mut place = second::CheckPlace::default();
    for _ in 0..60 {
        let c = second::check_on(&w.v().second_source().unwrap(), &w.copy(), &w.copy_id, &How::until(&|| false), &mut place, Some(1), &|_| {}).unwrap();
        if !c.more {
            return c;
        }
    }
    panic!("it never gets to the end");
}

#[test]
fn a_check_in_parts_gets_past_what_is_missing_and_never_calls_it_good() {
    let mut w = World::new();
    for _ in 0..30 {
        w.add(ObjectKind::Media, 5000);
    }
    w.save();
    w.update_all();
    let packs = copys_packs(&w);
    assert!(packs.len() > 2);
    // The first pack is gone, and something is damaged in the last one.
    let first = fs::read(&packs[0]).unwrap();
    fs::remove_file(&packs[0]).unwrap();
    flip(packs.last().unwrap(), 3000);
    let c = check_in_parts(&w);
    assert!(c.needs_update && c.mended == 1 && c.objects < 30, "{c:?}");
    // It is there, with something else in it, and the notes don't say what it was.
    let state = w.copy().join(second::STATE_FILE);
    let mut notes: serde_json::Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    notes["packs"] = serde_json::json!({});
    fs::write(&state, serde_json::to_vec(&notes).unwrap()).unwrap();
    fs::copy(&packs[1], &packs[0]).unwrap();
    let c = check_in_parts(&w);
    assert!(c.needs_update && c.objects < 30, "{c:?}");
    fs::write(&packs[0], first).unwrap();
    assert!(!check_in_parts(&w).needs_update);
    w.assert_same();
}

/// Another drive gets the letter while a check runs: nothing is written there.
#[test]
fn a_check_does_not_write_into_another_copy() {
    let mut w = World::new();
    for _ in 0..6 {
        w.add(ObjectKind::Media, 5000);
    }
    w.save();
    w.update_all();
    let pack = copys_packs(&w).remove(0);
    flip(&pack, 3000);
    let damaged = fs::read(&pack).unwrap();
    let names = ["vault.json", "vault.json.bak", second::STATE_FILE].map(|n| w.copy().join(n));
    let rename = |from: &str, to: &str| {
        for p in &names {
            fs::write(p, fs::read_to_string(p).unwrap().replace(from, to)).unwrap();
        }
    };
    let swapped = Cell::new(false);
    let stop = || {
        if !swapped.replace(true) {
            rename(&w.copy_id, "another copy");
        }
        false
    };
    let r = second::check(&w.v().second_source().unwrap(), &w.copy(), &w.copy_id, &How::until(&stop));
    assert!(matches!(r, Err(Error::Io(_))), "{r:?}");
    assert!(fs::read(&pack).unwrap() == damaged);
    rename("another copy", &w.copy_id);
    assert_eq!(second::check(&w.v().second_source().unwrap(), &w.copy(), &w.copy_id, &How::until(&|| false)).unwrap().mended, 1);
    w.assert_same();
}

#[test]
fn a_damaged_object_is_put_right_where_it_is() {
    let mut w = World::new();
    let id = w.add(ObjectKind::Media, 3_000_000); // three chunks
    w.add_some(5);
    w.save();
    w.update_all();
    let copy = look(&w.copy(), PW);
    let (path, offset, len) = copy.v.object_location(ObjectKind::Media, &id).unwrap();
    drop(copy);
    for at in [offset - 20, offset + 3, offset + 50, offset + len - 4] {
        flip(&path, at);
    }
    let before = fs::metadata(&path).unwrap().len();
    let c = second::check(&w.v().second_source().unwrap(), &w.copy(), &w.copy_id, &How::until(&|| false)).unwrap();
    assert_eq!((c.mended, c.damaged.len()), (1, 0));
    assert_eq!(fs::metadata(&path).unwrap().len(), before);
    w.assert_same();
    // Stopped at any time, the check changes nothing for the worse.
    for at in 0..12 {
        let asked = Cell::new(0);
        let stop = || {
            asked.set(asked.get() + 1);
            asked.get() > at
        };
        let c = second::check(&w.v().second_source().unwrap(), &w.copy(), &w.copy_id, &How::until(&stop)).unwrap();
        assert!(c.stopped || at > 5);
        w.assert_same();
    }
}

// ---- questions -------------------------------------------------------------------------------------------------

#[test]
fn a_vault_that_lost_a_lot_is_asked_about_and_the_copy_is_left_alone() {
    let mut w = World::new();
    w.add_some(60);
    w.save();
    w.update_all();
    let all = w.originals();
    for id in &all[..30] {
        w.delete(id);
    }
    w.save();
    w.reclaim();
    let a = w.asks();
    assert_eq!((a.why, a.gone.items, a.gone.of), (Why::Fewer, 30, all.len()));
    let s = look(&w.copy(), PW);
    assert!(s.bad.is_empty() && all.iter().all(|id| s.ids.contains(id)));
    drop(s);
    // One more goes after the question was asked: that yes isn't enough.
    w.delete(&all[30]);
    w.save();
    let Outcome::Asks(a) = w.update(&How { answer: Some(&a), ..How::until(&|| false) }) else { panic!("not asked again") };
    assert_eq!(a.gone.items, 31);
    let Outcome::Done(u) = w.update(&How { answer: Some(&a), ..How::until(&|| false) }) else { panic!() };
    assert!(u.packs_removed > 0);
    w.assert_same();
    // A newly made, empty library in the vault's place.
    for id in w.originals() {
        w.delete(&id);
    }
    w.save();
    assert_eq!(w.asks().why, Why::Fewer);
}

#[test]
fn a_copy_is_not_opened_as_a_vault_by_accident() {
    let mut w = World::new();
    w.add_some(10);
    w.save();
    w.update_all();
    let copy = w.copy();
    assert_eq!(read_header(&copy).unwrap().vault_id, read_header(&w.root()).unwrap().vault_id);
    assert!(read_header(&w.root()).unwrap().second_copy.is_none());
    assert!(matches!(Vault::unlock(&copy, PW, Access::ReadWrite), Err(Error::SecondCopy(_))));
    assert!(matches!(Vault::unlock_with_recovery(&copy, "x", Access::ReadWrite), Err(Error::SecondCopy(_))));
    drop(look(&copy, PW)); // reading is fine

    // Changed as a vault by a program that doesn't know the mark: asked about.
    let v = Vault::unlock(&copy, PW, Access::TakeOver).unwrap();
    let lib = open_library(&v).unwrap();
    assert!(!lib.index.needs_mending, "{:?}", lib.index);
    let (theirs, _) = v.add_object(ObjectKind::Media, &data(5, 4000)[..]).unwrap();
    save(&v, &lib.conn);
    // Nobody writes to a copy that is open.
    assert!(second::update(&w.v().second_source().unwrap(), &copy, &w.copy_id, &How::until(&|| false)).is_err());
    drop(v);
    let a = w.asks();
    assert_eq!((a.why, a.gone.items), (Why::Changed, 1));
    assert!(look(&copy, PW).ids.contains(&theirs), "and left as it is");
    w.add_some(3);
    w.save();
    // Made like the vault again when that is wanted, whole all the time as ever.
    for at in 0.. {
        let asked = Cell::new(0);
        let stop = || {
            asked.set(asked.get() + 1);
            asked.get() > at
        };
        let out = w.update(&How { answer: Some(&a), ..How::until(&stop) });
        let s = look(&copy, PW);
        assert!(s.bad.is_empty(), "after {at} steps: {:?}", s.bad);
        if matches!(out, Outcome::Done(_)) {
            break;
        }
        assert!(s.ids.contains(&theirs) || s.ids.len() == w.live.len());
    }
    w.assert_same();

    // Taken over for good: an ordinary vault, which the first one leaves alone.
    let mut v = Vault::unlock(&copy, PW, Access::TakeOver).unwrap();
    v.end_second_copy().unwrap();
    drop(v);
    drop(Vault::unlock(&copy, PW, Access::ReadWrite).unwrap());
    assert!(second::marks(&copy).is_none() && !copy.join(second::STATE_FILE).exists());
    let r = second::update(&w.v().second_source().unwrap(), &copy, &w.copy_id, &How { answer: Some(&a), ..How::until(&|| false) });
    assert!(matches!(r, Err(Error::NotItsCopy(_))));
    assert!(second::begin(&copy, &w.v().header().vault_id).is_err(), "not made a copy again without being emptied");
}

/// The vault's drive died in the middle of an update: what is there of the
/// copy becomes the vault, and goes on as one.
#[test]
fn a_copy_taken_over_in_the_middle_of_an_update_loses_nothing() {
    let mut w = World::new();
    w.add_some(12);
    w.save();
    w.v = None;
    let older = w.dir.path().join("older");
    copy_dir(&w.root(), &older);
    let then = w.live.clone();
    w.reopen();
    w.add_some(12);
    w.save();
    w.update_all();
    let theirs = w.live.clone();
    // (Packs of the same name with something else in them: they are moved aside.)
    w.v = None;
    fs::remove_dir_all(w.root()).unwrap();
    copy_dir(&older, &w.root());
    w.live = then;
    w.reopen();
    w.add_some(14);
    w.save();
    let before = w.dir.path().join("before");
    copy_dir(&w.copy(), &before);
    let mut moved = 0;
    w.yes = true;
    let token = w.token.borrow().clone();
    for at in 0.. {
        fs::remove_dir_all(w.copy()).unwrap();
        copy_dir(&before, &w.copy());
        *w.token.borrow_mut() = token.clone();
        let stopped = w.update_until(at);
        moved += state(&w.copy())["moved"].as_object().unwrap().len();
        let mut v = Vault::unlock(&w.copy(), PW, Access::TakeOver).unwrap();
        v.set_pack_limit(PACK);
        let lib = open_library(&v).unwrap();
        if lib.index.needs_mending {
            v.packs().mend(&|| false).unwrap();
        }
        v.end_second_copy().unwrap();
        let names: BTreeSet<ObjectId> = db::load_index(&lib.conn).unwrap().into_iter().map(|(id, _)| id).collect();
        let all = if names.iter().all(|id| theirs.contains_key(id)) { &theirs } else { &w.live };
        save(&v, &lib.conn);
        // Space is reclaimed, new things come: every old one is still there.
        let gone = *all.keys().next().unwrap();
        v.delete_object(all[&gone].0, &gone).unwrap();
        save(&v, &lib.conn);
        reclaim(&v, &lib.conn);
        reclaim(&v, &lib.conn);
        v.add_object(ObjectKind::Media, &data(1, 2000)[..]).unwrap();
        save(&v, &lib.conn);
        drop(v);
        let v = Vault::unlock(&w.copy(), PW, Access::ReadWrite).unwrap();
        open_library(&v).unwrap();
        for (id, (kind, bytes)) in all.iter().filter(|(id, _)| **id != gone) {
            assert!(v.read_object(*kind, id).is_ok_and(|b| b[..] == bytes[..]), "after {at} steps");
        }
        if !stopped {
            break;
        }
    }
    assert!(moved > 0, "a pack was under another name some of the time");
}

#[test]
fn a_full_drive_and_one_that_takes_no_big_files_are_told_before_anything_is_copied() {
    let mut w = World::new();
    w.add_some(30);
    w.save();
    let src = w.v().second_source().unwrap();
    let free = |_: &Path| Some(100_000u64);
    let r = second::update(&src, &w.copy(), &w.copy_id, &How { free: &free, ..How::until(&|| false) });
    assert!(matches!(r, Err(Error::NoSpace { free: 100_000, need }) if need > 100_000));
    let r = second::update(&src, &w.copy(), &w.copy_id, &How { max_file: Some(20_000), ..How::until(&|| false) });
    assert!(matches!(r, Err(Error::FileTooBig(_))));
    assert_eq!(fs::read_dir(w.copy().join("packs")).unwrap().count(), 0);
    w.update_all();
    w.assert_same();
    // Somewhere else, or nowhere.
    assert!(second::update(&src, &w.dir.path().join("nowhere"), &w.copy_id, &How::until(&|| false)).is_err());
    assert!(!w.dir.path().join("nowhere").exists());
    assert!(matches!(second::begin(&w.copy(), "another vault"), Err(Error::NotItsCopy(_))));
    let busy = w.dir.path().join("busy");
    fs::create_dir(&busy).unwrap();
    fs::write(busy.join("letter.txt"), b"x").unwrap();
    assert!(second::begin(&busy, "any").is_err());
    assert_eq!(second::begin(&w.copy(), src.vault_id()).unwrap(), w.copy_id, "found again");
    assert_eq!(pack_file_name(ObjectKind::Media, 1), "media-000001.pack");
}
