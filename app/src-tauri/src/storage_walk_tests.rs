//! A small vault used at random for a long time: files added, turned, put in
//! the trash, taken out again, deleted for good; saves that fail; library
//! backups put back; space reclaimed (also with something else happening half
//! way); locking; crashes; an older library in place of the newest one; and,
//! in some stories, a library from before an upgrade while the drive is nearly
//! full, so that it can't be kept.
//!
//! After every step:
//! - every original the library lists (its trash too) opens, when its bytes
//!   are anywhere in the pack files;
//! - no original went from the pack files unless it was deleted for good in a
//!   library that was saved, and neither the open nor the saved one lists it;
//! - what nothing lists and nobody deleted is offered ("Recovered");
//! - the library from before an upgrade isn't saved over until it is kept.
//!
//! The same seed is always the same story; a failure prints its last steps.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use rusqlite::Connection;
use vault_core::{db, pack};

use super::*;
use crate::{cmd_library, import, library, restore, rotate, session, strays};

const PW: &str = "long enough pw";
/// So small that a few files fill a pack.
const PACK: u64 = 60_000;
/// The schema before the last upgrade.
const OLDER: i64 = 22;
const NO_LIBRARY: &[u8] = b"not a library";

struct Rng(u64);

impl Rng {
    fn roll(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.roll() % n.max(1) as u64) as usize
    }
    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
    /// Some of these.
    fn some<T: Clone>(&mut self, from: &[T]) -> Vec<T> {
        let part = 1 + self.below(4);
        from.iter().filter(|_| self.below(5) < part).cloned().collect()
    }
}

/// How the vault was closed before it is opened again.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Closed {
    Saved,
    /// The app died: what wasn't saved is gone.
    Crashed,
    /// An older copy of the library took the place of the newest one.
    Older,
    /// The library file can't be read: the newest backup is used.
    Damaged,
}

struct Row {
    id: i64,
    object: String,
    trashed: bool,
}

fn rows(c: &Connection) -> Vec<Row> {
    c.prepare("SELECT id, object_id, deleted_at IS NOT NULL FROM media ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok(Row { id: r.get(0)?, object: r.get(1)?, trashed: r.get(2)? }))
        .unwrap()
        .map(|r| r.unwrap())
        .collect()
}

fn listed(c: &Connection) -> HashSet<String> {
    rows(c).into_iter().map(|r| r.object).collect()
}

struct Walk {
    seed: u64,
    rng: Rng,
    root: PathBuf,
    s: Option<Arc<Session>>,
    /// What every original holds.
    bytes: HashMap<String, Vec<u8>>,
    /// Deleted for good, and the library without them was saved.
    dead: HashSet<String>,
    /// Deleted for good in the open library only, so far.
    dying: HashSet<String>,
    /// Everything that was ever deleted for good (it may have come back with a backup since).
    once_deleted: HashSet<String>,
    /// The originals in the pack files after the last step.
    there: HashSet<String>,
    /// A file that was turned → the file that took its place.
    turned: HashMap<String, String>,
    undo: Vec<rotate::Turned>,
    /// Copies of the library file from earlier.
    old: Vec<Vec<u8>>,
    /// Saving fails at the moment.
    blocked: bool,
    /// The library is one of an older build now and then, and the drive nearly full.
    upgrades: bool,
    /// The library file while it waits to be kept (None: it doesn't, or somebody said to go on).
    waits: Option<Vec<u8>>,
    /// How often that happened.
    waited: usize,
    story: Vec<String>,
}

impl Walk {
    fn new(dir: &Path, seed: u64, upgrades: bool) -> Walk {
        let (s, _) = session::create(dir.to_str().unwrap(), "V", PW, vault_core::KdfParams::TEST_ONLY).unwrap();
        s.vault_mut().set_pack_limit(PACK);
        let root = s.vault().root().to_path_buf();
        Walk {
            seed,
            rng: Rng(seed),
            root,
            s: Some(Arc::new(s)),
            bytes: HashMap::new(),
            dead: HashSet::new(),
            dying: HashSet::new(),
            once_deleted: HashSet::new(),
            there: HashSet::new(),
            turned: HashMap::new(),
            undo: Vec::new(),
            old: Vec::new(),
            blocked: false,
            upgrades,
            waits: None,
            waited: 0,
            story: Vec::new(),
        }
    }

    fn s(&self) -> Arc<Session> {
        self.s.clone().unwrap()
    }

    fn tell(&mut self, what: impl Into<String>) {
        self.story.push(what.into());
    }

    fn no(&self, why: String) -> ! {
        let last = self.story.len().saturating_sub(40);
        panic!("seed {}, after {} steps: {why}\n{}", self.seed, self.story.len(), self.story[last..].join("\n"));
    }

    /// Short names for the story.
    fn name(x: &str) -> &str {
        &x[..6]
    }

    /// The originals in the pack files, read without the app's help.
    fn on_disk(&self) -> HashSet<String> {
        let mut out = HashSet::new();
        for e in std::fs::read_dir(self.root.join("packs")).unwrap().flatten() {
            if e.file_name().to_string_lossy().starts_with("media-") {
                out.extend(pack::scan_pack(&e.path()).unwrap().2.into_iter().map(|(id, _)| id.to_hex()));
            }
        }
        out
    }

    /// Do `f`; what the library doesn't list any more after it was deleted for good.
    fn deleting<T>(&mut self, f: impl FnOnce(&Arc<Session>) -> T) -> T {
        let s = self.s();
        let before = listed(&s.db());
        let out = f(&s);
        let after = listed(&s.db());
        let gone: Vec<String> = before.difference(&after).cloned().collect();
        if !gone.is_empty() {
            let names: Vec<&str> = gone.iter().map(|x| Self::name(x)).collect();
            self.story.push(format!("  deleted for good: {}", names.join(" ")));
        }
        self.once_deleted.extend(gone.iter().cloned());
        self.dying.extend(gone);
        out
    }

    fn check(&mut self) {
        let s = self.s();
        if let Some(was) = &self.waits {
            if s.waits_for_yes() {
                if std::fs::read(self.root.join("meta.db.enc")).ok().as_ref() != Some(was) {
                    self.no("the library from before the upgrade was saved over".into());
                }
            } else {
                self.check_way_back(&s);
                self.waits = None;
            }
        }
        let rows = rows(&s.db());
        let now: HashSet<&str> = rows.iter().map(|r| r.object.as_str()).collect();
        let saved = {
            let (bytes, _) = s.vault().load_db().unwrap();
            listed(&db::deserialize(&bytes).unwrap())
        };
        // (Deleting saves at once. When that failed, what was deleted isn't gone yet.)
        let works = s.save_trouble().is_none();
        let gone: Vec<String> = self.dying.iter().filter(|x| works && !saved.contains(*x) && !now.contains(x.as_str())).cloned().collect();
        for x in gone {
            self.dying.remove(&x);
            self.dead.insert(x);
        }
        let there = self.on_disk();
        for x in self.there.difference(&there) {
            let n = Self::name(x);
            if now.contains(x.as_str()) {
                self.no(format!("{n} is listed, and went from the pack files"));
            }
            if saved.contains(x) {
                self.no(format!("{n} is listed by the saved library, and went from the pack files"));
            }
            if !self.dead.contains(x) {
                self.no(format!("{n} was never deleted for good, and went from the pack files"));
            }
        }
        for r in &rows {
            if there.contains(&r.object) {
                let id = ObjectId::from_hex(&r.object).unwrap();
                let n = Self::name(&r.object);
                match s.vault().read_object(ObjectKind::Media, &id) {
                    Ok(b) if b[..] == self.bytes[&r.object][..] => {}
                    Ok(_) => self.no(format!("{n} holds something else")),
                    Err(e) => self.no(format!("{n} ({}) is in the pack files and can't be opened: {e}", if r.trashed { "in the trash" } else { "an item" })),
                }
                self.dead.remove(&r.object);
                self.dying.remove(&r.object);
            }
        }
        self.there = there;
    }

    /// The newest copy from before an upgrade is there, and it is one an older build can open.
    fn check_way_back(&self, s: &Session) {
        let list = s.vault().db_backups().unwrap();
        let Some(p) = list.iter().rev().find(|p| vault_core::vault::is_before_upgrade(p)) else { self.no("no library from before the upgrade is kept".into()) };
        let c = db::load(&s.vault().read_db_backup(p).unwrap());
        let version = |c: &Connection| c.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)).unwrap();
        if !c.is_ok_and(|c| version(&c) == OLDER) {
            self.no("what is kept isn't the library from before the upgrade".into());
        }
    }

    /// Saving can't work right now.
    fn stuck(&self) -> bool {
        self.blocked || self.s().waits_for_yes()
    }

    /// Nearly full: the library fits, a copy of the one before doesn't.
    fn tight(&self, yes: bool) {
        crate::diskspace::set_test_free(&self.root, yes.then_some(50 << 20));
    }

    /// The drive fills up or gets room again, or somebody goes on without a way back.
    fn drive(&mut self) {
        let what = self.rng.below(5);
        if what < 4 {
            self.tell(if what < 2 { "the drive is nearly full" } else { "there is room on the drive" });
            self.tight(what < 2);
        } else if self.s().waits_for_yes() {
            let r = self.s().save_without_way_back();
            self.waits = None;
            self.tell(format!("go on without the library from before the upgrade: {r:?}"));
        }
    }

    /// After opening the vault or putting a backup back: whatever nobody
    /// deleted has an item or is offered, and what was deleted for good isn't.
    fn check_offered(&mut self, newest: bool) {
        let s = self.s();
        let offered: HashSet<String> = strays::unused(&s).unwrap().iter().map(|id| id.to_hex()).collect();
        let now = listed(&s.db());
        let kept: HashSet<String> = rotate::retired(&s.db()).unwrap().media.into_iter().collect();
        if let Some(x) = offered.difference(&self.there).next() {
            self.no(format!("{} is offered, and isn't in the pack files", Self::name(x)));
        }
        for x in &self.there {
            if !now.contains(x) && !self.dead.contains(x) && !self.dying.contains(x) && !offered.contains(x) {
                if !newest && self.once_deleted.contains(x) {
                    // (Deleted for good when that library was saved: it can't know that a backup brought it back later.)
                    self.dead.insert(x.clone());
                    continue;
                }
                if kept.contains(x) {
                    continue;
                }
                self.no(format!("{} has no item, nobody deleted it, and it isn't offered", Self::name(x)));
            }
        }
        if !newest {
            // (An older library can't know what was deleted after it.)
            self.dead.retain(|x| !offered.contains(x));
        }
        if let Some(x) = self.dead.iter().find(|x| offered.contains(*x)) {
            self.no(format!("{} was deleted for good, and is offered again", Self::name(x)));
        }
    }

    fn open(&mut self, closed: Closed) {
        if closed == Closed::Saved {
            // The saved library is without them, whatever becomes of the next saves.
            self.dead.extend(self.dying.drain());
        }
        self.dying.clear();
        let s = Arc::new(session::unlock(self.root.to_str().unwrap(), PW).unwrap_or_else(|e| self.no(format!("it doesn't open: {e}"))));
        s.vault_mut().set_pack_limit(PACK);
        self.s = Some(s.clone());
        self.undo.clear();
        self.waits = s.waits_for_yes().then(|| std::fs::read(self.root.join("meta.db.enc")).unwrap());
        if self.waits.is_some() {
            self.waited += 1;
            self.tell("  (the library from before the upgrade can't be kept)");
        }
        self.check();
        // As the app does right after unlocking.
        strays::after_unlock(&s);
        let newest = matches!(closed, Closed::Saved | Closed::Crashed);
        self.check_offered(newest);
        let before = listed(&s.db());
        let purged = self.deleting(|s| cmd_library::purge_old_trash(s));
        if let Err(e) = purged
            && !self.stuck()
        {
            self.no(format!("the trash wasn't emptied: {e}"));
        }
        if !newest && listed(&s.db()) != before {
            self.no("an older library's trash was emptied by itself".into());
        }
        let kept = rotate::retired(&s.db()).unwrap().media;
        rotate::clean_retired(&s).unwrap();
        let still = rotate::retired(&s.db()).unwrap().media;
        let now = listed(&s.db());
        for x in kept.into_iter().filter(|x| !still.contains(x) && !now.contains(x) && self.there.contains(x)) {
            if let Some(new) = self.turned.get(&x)
                && now.contains(new)
                && !self.there.contains(new)
            {
                self.no(format!("{} is given up, the only copy of a file turned and turned back", Self::name(&x)));
            }
            self.story.push(format!("  no longer kept for undo: {}", Self::name(&x)));
            self.once_deleted.insert(x.clone());
            self.dying.insert(x);
        }
        self.check();
    }

    fn close(&mut self) {
        let s = self.s.take().unwrap();
        s.close();
        s.release();
    }

    /// Another program puts this in the library file's place. (A new file: the
    /// old one may be a backup as well, under another name.)
    fn replace_library(&self, with: &[u8]) -> PathBuf {
        let main = self.root.join("meta.db.enc");
        let _ = std::fs::remove_file(&main); // (it may be put aside)
        std::fs::write(&main, with).unwrap();
        main
    }

    /// Close the vault and open it again.
    fn reopen(&mut self) {
        // An older build used the vault in between (its library has everything, in the older form).
        let older = self.upgrades && !self.stuck() && self.rng.one_in(2);
        if older {
            self.s().db().pragma_update(None, "user_version", OLDER).unwrap();
            self.s().mark_dirty();
        }
        let mut closed = if (older || self.rng.one_in(2)) && self.s().save().is_ok() { Closed::Saved } else { Closed::Crashed };
        self.close();
        self.unblock();
        if older && closed != Closed::Saved {
            self.no("saving failed".into());
        }
        if self.upgrades {
            let full = self.rng.one_in(2);
            self.tight(full);
            self.tell(format!("{}{}", if older { "an older build used it; " } else { "" }, if full { "the drive is nearly full" } else { "there is room" }));
            // (None: a damaged one was put aside, and the save after that failed.)
            let now = std::fs::read(self.root.join("meta.db.enc")).ok();
            if older && self.rng.one_in(3) {
                self.old.push(now.unwrap());
            } else if now.is_none_or(|b| b == NO_LIBRARY) {
                closed = Closed::Damaged; // still
            }
        }
        if self.rng.one_in(5) {
            let backups = std::fs::read_dir(self.root.join("meta-backups")).unwrap().count();
            if self.rng.one_in(3) && backups > 0 {
                self.replace_library(NO_LIBRARY);
                closed = Closed::Damaged;
            } else if !self.old.is_empty() && backups > 0 {
                let i = self.rng.below(self.old.len());
                let main = self.replace_library(&self.old[i]);
                std::fs::OpenOptions::new().write(true).open(&main).unwrap().set_modified(SystemTime::now() - Duration::from_secs(86_400)).unwrap();
                closed = Closed::Older;
            }
        }
        if closed == Closed::Crashed && self.rng.one_in(3) {
            self.half_a_file();
        }
        self.tell(format!("closed ({closed:?}) and opened again"));
        self.open(closed);
    }

    /// What a power cut in the middle of adding a file leaves.
    fn half_a_file(&mut self) {
        use std::io::Write;
        let mut packs: Vec<PathBuf> = std::fs::read_dir(self.root.join("packs")).unwrap().flatten().map(|e| e.path()).collect();
        packs.retain(|p| p.file_name().unwrap().to_string_lossy().starts_with("media-"));
        packs.sort();
        if let Some(p) = packs.last() {
            let mut f = std::fs::OpenOptions::new().append(true).open(p).unwrap();
            f.write_all(b"MVPE").unwrap();
            f.write_all(&[self.rng.below(250) as u8 + 1; 16]).unwrap();
            f.write_all(&9_000_000u64.to_le_bytes()).unwrap();
            f.write_all(&vec![3u8; self.rng.below(30_000)]).unwrap();
            self.story.push("  (half a file was left at the end of a pack)".into());
        }
    }

    fn block(&mut self) {
        if !self.blocked {
            // The new library file can't be made: every save fails.
            std::fs::create_dir(self.root.join("meta.db.enc.tmp")).unwrap();
            self.blocked = true;
        }
    }

    fn unblock(&mut self) {
        if self.blocked {
            std::fs::remove_dir(self.root.join("meta.db.enc.tmp")).unwrap();
            self.blocked = false;
        }
    }

    fn picture(&mut self) -> Vec<u8> {
        let mut b = vec![0xFF, 0xD8, 0xFF, 0xE0];
        let n = 200 + self.rng.below(20_000);
        while b.len() < n {
            b.extend_from_slice(&self.rng.roll().to_le_bytes());
        }
        b
    }

    fn pick(&mut self, trashed: bool) -> Vec<i64> {
        let all: Vec<i64> = rows(&self.s().db()).into_iter().filter(|r| r.trashed == trashed).map(|r| r.id).collect();
        self.rng.some(&all)
    }

    fn object(&self, id: i64) -> String {
        self.s().db().query_row("SELECT object_id FROM media WHERE id = ?", [id], |r| r.get(0)).unwrap()
    }

    fn add(&mut self) {
        for _ in 0..=self.rng.below(3) {
            let b = self.picture();
            let id = import::add_bytes(&self.s(), None, "a.jpg", &b).unwrap();
            let x = self.object(id);
            self.tell(format!("add {}", Self::name(&x)));
            self.bytes.insert(x, b);
        }
    }

    fn delete_for_good(&mut self) {
        let ids = self.pick(true);
        let all = self.rng.one_in(4);
        self.tell(if all { "empty the trash".to_string() } else { format!("delete {} for good", ids.len()) });
        let _ = self.deleting(|s| {
            cmd_library::delete_for_good(s, |c| if all { library::empty_trash(c) } else { library::delete_forever(c, &ids) })
        });
    }

    fn purge(&mut self) {
        let s = self.s();
        let ids = self.pick(true);
        s.db().execute(&format!("UPDATE media SET deleted_at = 1000 WHERE id IN ({})", crate::util::id_list(&ids)), []).unwrap();
        let wait = strays::trash_is_held(&s.db()) && self.rng.one_in(2);
        if !wait {
            s.db().execute("DELETE FROM settings WHERE key = 'trash:hold_until'", []).unwrap();
        }
        self.tell(format!("30 days later ({} items){}", ids.len(), if wait { ", on hold" } else { "" }));
        let before = listed(&s.db());
        let _ = self.deleting(|s| cmd_library::purge_old_trash(s));
        if wait && listed(&s.db()) != before {
            self.no("a trash on hold was emptied".into());
        }
    }

    fn put_back(&mut self) {
        let s = self.s();
        let list = restore::list(&s).unwrap();
        if list.is_empty() {
            return;
        }
        let i = self.rng.below(list.len());
        self.tell(format!("put backup {i} of {} back", list.len()));
        let r = restore::restore(&s, &list[i].name);
        if !self.stuck()
            && let Err(e) = &r
        {
            self.no(format!("the backup wasn't put back: {e}"));
        }
        self.undo.clear();
        self.check();
        self.check_offered(true);
    }

    fn turn(&mut self) {
        let Some(id) = self.pick(false).first().copied() else { return };
        let b = self.picture();
        let old = self.object(id);
        let r = rotate::replace(&self.s(), id, &b, 1, true);
        let new = self.object(id);
        if new != old {
            self.tell(format!("turn {} into {}", Self::name(&old), Self::name(&new)));
            self.bytes.insert(new.clone(), b);
            self.turned.insert(old, new);
        }
        self.undo.extend(r.ok());
    }

    fn turn_back(&mut self) {
        let i = self.rng.below(self.undo.len());
        if self.undo.is_empty() {
            return;
        }
        let t = self.undo.remove(i);
        self.tell(format!("turn {} back", Self::name(&t.new_object)));
        let _ = self.deleting(|s| rotate::undo(s, &t));
    }

    fn reclaim(&mut self) {
        let s = self.s();
        self.tell("reclaim");
        let all_there = rows(&s.db()).iter().all(|r| r.trashed || self.there.contains(&r.object));
        if let Err(e) = reclaim_until(&s, &AtomicBool::new(false))
            && all_there
            && !self.stuck()
        {
            self.no(format!("reclaiming was refused: {e}"));
        }
    }

    /// The steps of a reclaim, with something else in between.
    fn disturbed_reclaim(&mut self) {
        let s = self.s();
        if s.save().is_err() || mend(&s).is_err() || check_all_present(&s).is_err() {
            return;
        }
        self.tell("reclaim, and half way…");
        let plan = s.vault().compact(1e-9).unwrap();
        let when = self.rng.below(2);
        if when == 0 {
            self.something_else();
        }
        s.mark_dirty();
        if s.save().is_err() {
            return;
        }
        if when == 1 {
            self.something_else();
        }
        delete_emptied(&s, &plan).unwrap();
        self.tell("…the rest of the reclaim");
    }

    fn something_else(&mut self) {
        match self.rng.below(7) {
            0..=2 => self.put_back(),
            3 => self.delete_for_good(),
            4 => self.purge(),
            5 => self.add(),
            _ => self.turn_back(),
        }
    }

    fn step(&mut self) {
        if self.upgrades && self.rng.one_in(12) {
            return self.drive();
        }
        let s = self.s();
        let many = rows(&s.db()).len() > 40;
        match self.rng.below(44) {
            0..=8 if !many => self.add(),
            0..=12 => {
                let ids = self.pick(false);
                self.tell(format!("{} to the trash", ids.len()));
                library::trash_items(&s.db(), &ids).unwrap();
                s.mark_dirty();
            }
            13 | 14 => {
                let ids = self.pick(true);
                self.tell(format!("{} out of the trash", ids.len()));
                library::restore_items(&s.db(), &ids).unwrap();
                s.mark_dirty();
            }
            15..=17 => self.delete_for_good(),
            18 => self.purge(),
            19..=21 => {
                self.tell("save");
                let _ = s.save();
            }
            22..=24 => {
                self.tell("a backup is made");
                let _ = s.save();
                if !s.vault().fell_back() {
                    let _ = s.vault().back_up_now();
                }
                if self.rng.one_in(2) {
                    self.old.extend(std::fs::read(self.root.join("meta.db.enc")).ok().filter(|b| b != NO_LIBRARY));
                }
            }
            25..=28 => self.put_back(),
            29..=31 => self.reclaim(),
            32..=34 => self.disturbed_reclaim(),
            35 | 36 => self.reopen(),
            37 | 38 => self.turn(),
            39 => self.turn_back(),
            40 => {
                let r = strays::recover(&s, &AtomicBool::new(false), &mut |_, _| {});
                self.tell(format!("put what has no item in a folder: {r:?}"));
                if let Ok((_, damaged)) = r
                    && damaged > 0
                {
                    self.no("a file offered is damaged".into());
                }
            }
            41 => {
                let r = strays::missing_to_trash(&s);
                self.tell(format!("empty items to the trash: {r:?}"));
            }
            42 => {
                self.tell("saving fails from now on");
                self.block();
            }
            _ => {
                self.tell("saving works");
                self.unblock();
            }
        }
        if self.blocked && self.rng.one_in(6) {
            self.tell("saving works again");
            self.unblock();
        }
    }

    /// Everything put in order: nothing that was deleted for good is left in the files.
    fn tidy_up(&mut self) {
        self.unblock();
        self.tight(false);
        let s = self.s();
        self.tell("the end: everything in order");
        strays::missing_to_trash(&s).unwrap();
        strays::recover(&s, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        s.save().unwrap();
        self.check();
        self.reclaim();
        self.check();
        if let Some(x) = self.dead.intersection(&self.there).next() {
            self.no(format!("{} was deleted for good, and is still in the pack files", Self::name(x)));
        }
        self.close();
        self.open(Closed::Saved);
        self.check();
    }
}

/// Deleted for good, and the backup from before put back, while another
/// thread reclaims space: what is still there when that is done stays.
#[test]
fn a_backup_put_back_while_space_is_reclaimed() {
    for seed in 0..12 {
        let t = tempfile::tempdir().unwrap();
        let mut w = Walk::new(t.path(), seed, false);
        while w.bytes.len() < 30 {
            w.add();
        }
        let s = w.s();
        s.save().unwrap();
        let ms = s.vault().back_up_now().unwrap();
        let name = restore::list(&s).unwrap().into_iter().find(|b| b.at_ms == ms).unwrap().name;
        let ids: Vec<i64> = rows(&s.db()).iter().step_by(2).map(|r| r.id).collect();
        library::trash_items(&s.db(), &ids).unwrap();
        cmd_library::delete_for_good(&s, library::empty_trash).unwrap();
        let wait = Duration::from_micros(w.rng.below(60_000) as u64);
        let there = std::thread::scope(|x| {
            let job = x.spawn(|| {
                // (It may be refused: the backup lists what is gone.)
                let _ = reclaim_until(&s, &AtomicBool::new(false));
            });
            std::thread::sleep(wait);
            restore::restore(&s, &name).unwrap();
            let there = {
                let _nothing_goes = s.hold_saves();
                w.on_disk()
            };
            job.join().unwrap();
            there
        });
        let _ = reclaim_until(&s, &AtomicBool::new(false));
        for r in rows(&s.db()) {
            if there.contains(&r.object) {
                let got = s.vault().read_object(ObjectKind::Media, &ObjectId::from_hex(&r.object).unwrap());
                assert!(got.is_ok_and(|b| b[..] == w.bytes[&r.object][..]), "seed {seed}: {} was there when the backup was back", Walk::name(&r.object));
            }
        }
    }
}

/// Every seed is tried, and the ones that fail are told at the end. Returns
/// how often a library from before an upgrade couldn't be kept.
fn walk(seeds: std::ops::Range<u64>, steps: usize, upgrades: bool) -> usize {
    let mut waited = 0;
    let bad: Vec<u64> = seeds
        .filter(|&seed| {
            let mut one = || {
                let t = tempfile::tempdir().unwrap();
                let mut w = Walk::new(t.path(), seed, upgrades);
                for _ in 0..steps {
                    w.step();
                    w.check();
                }
                w.tidy_up();
                waited += w.waited;
            };
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(&mut one)).is_err()
        })
        .collect();
    assert!(bad.is_empty(), "seeds {bad:?}");
    waited
}

#[test]
fn whatever_happens_nothing_is_lost_1() {
    walk(0..3, 250, false);
}

#[test]
fn whatever_happens_nothing_is_lost_2() {
    walk(103..106, 250, false);
}

#[test]
fn whatever_happens_nothing_is_lost_3() {
    walk(200..203, 250, false);
}

#[test]
fn whatever_happens_around_an_upgrade_nothing_is_lost_1() {
    assert!(walk(300..303, 250, true) > 0);
}

#[test]
fn whatever_happens_around_an_upgrade_nothing_is_lost_2() {
    assert!(walk(400..403, 250, true) > 0);
}
