//! "Check for damage": read every encrypted item, thumbnail, preview clip,
//! 3D file, the library and its copies in full. AES-GCM authenticates every
//! chunk, so any changed or missing byte is found. What the app made itself
//! (thumbnails, previews, 3D data) is simply made again; damaged items are
//! listed so the user can decide what to do.
//!
//! A drive that doesn't answer is not damage: it is asked again a few times,
//! and if it stays silent the check stops and says so, instead of calling
//! everything after that damaged.
//!
//! It can be stopped (or the vault locked) at any time: how far it got is
//! kept in the library, and the next check can go on from there.

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use tauri::State;
use vault_core::{Error, ObjectId, ObjectKind};

use crate::session::Session;
use crate::userbusy::{self, Work};
use crate::{Shared, read_db, util};

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Damaged {
    pub id: i64,
    pub name: String,
    /// "People › Alex", or "Not in a folder".
    pub location: String,
    pub in_trash: bool,
    /// What went wrong, in plain words.
    pub problem: String,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub items_checked: usize,
    pub bytes_checked: u64,
    pub damaged: Vec<Damaged>,
    /// Thumbnails that were damaged and will be made again.
    pub thumbs_redone: usize,
    /// The same for preview clips and prepared 3D files.
    pub made_redone: usize,
    pub backups_ok: usize,
    pub backups_bad: Vec<String>,
    /// vault.json, its copy or the library file was damaged and has been written again.
    pub vault_files_fixed: usize,
    /// The drive stopped answering: the check ended there (why).
    pub drive: Option<String>,
    pub cancelled: bool,
    pub seconds: f64,
    /// Found while nobody was at the PC (away.rs): only what is to be said is filled in…
    pub by_itself: bool,
    /// …and how many damaged items are good again, from the second copy.
    pub repaired: usize,
}

/// One check at a time: yours, or a part of the one the vault does by itself
/// (away.rs), which ends as soon as someone is at the PC. `wait`: for one that runs.
pub fn turn(wait: bool) -> Option<std::sync::MutexGuard<'static, ()>> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    match ONE.try_lock() {
        Ok(g) => Some(g),
        Err(std::sync::TryLockError::Poisoned(e)) => Some(e.into_inner()),
        Err(std::sync::TryLockError::WouldBlock) if wait => Some(ONE.lock().unwrap_or_else(|e| e.into_inner())),
        Err(std::sync::TryLockError::WouldBlock) => None,
    }
}

/// How far one part of a check goes.
pub struct Limits<'a> {
    /// After about this many bytes the rest is left for another time…
    pub most: u64,
    /// …and as soon as this doesn't hold any more.
    pub go: &'a dyn Fn() -> bool,
}

/// The last check that ran to its end or was stopped by the drive (kept in
/// the library's settings, shown in Settings).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LastCheck {
    /// Milliseconds since 1970.
    pub at: i64,
    pub items: usize,
    pub damaged: usize,
    /// It got to the end.
    pub whole: bool,
}

const LAST_KEY: &str = "check:last";

/// How far a check got that didn't get to the end.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
struct Place {
    at: i64,
    /// Items up to this one were looked at…
    item: i64,
    /// …and these of them weren't good: they are looked at again (they may have been repaired since).
    bad: Vec<i64>,
    /// Then the files the app made, up to this one (empty: not begun).
    made: String,
    done: usize,
    total: usize,
}

const PLACE_KEY: &str = "check:place";
/// The place is noted this often.
const NOTE_EVERY: Duration = Duration::from_secs(20);
/// After working this long it steps aside if the window is being used.
const REST_AFTER: Duration = Duration::from_millis(200);

impl Place {
    fn load(c: &rusqlite::Connection) -> Option<Place> {
        let v: Option<String> = c.query_row("SELECT value FROM settings WHERE key = ?", [PLACE_KEY], |r| r.get(0)).ok();
        serde_json::from_str(&v?).ok()
    }

    /// Kept in the library, unless something else holds it or it is being locked (another time then).
    fn note(&mut self, s: &Session) {
        if s.is_closed() {
            return;
        }
        let Some(db) = s.try_db() else { return };
        self.at = util::now_ms();
        if let Ok(json) = serde_json::to_string(self) {
            util::quietly(&db, |c| {
                let _ = c.execute(
                    "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    [PLACE_KEY, &json],
                );
            });
            drop(db);
            s.mark_dirty_soft();
        }
    }
}

/// A check that can go on where it stopped (for Settings).
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CheckLeft {
    /// Milliseconds since 1970.
    pub at: i64,
    pub done: usize,
    pub total: usize,
}

/// How one stored file is.
#[derive(Debug, PartialEq)]
enum Found {
    Good,
    Missing,
    Damaged,
    /// The drive reports an error for this file alone (a bad spot).
    Unreadable,
    Stopped,
    /// Nothing can be read any more.
    NoAnswer(String),
}

/// Reading failed for this many files in a row: it's the drive, not the files.
const IN_A_ROW: u32 = 5;

struct Checker<'a> {
    s: &'a Session,
    stop: &'a dyn Fn() -> bool,
    /// Waits before asking a drive again.
    waits: &'a [Duration],
    /// Files in a row the drive couldn't read.
    silent: u32,
}

/// The vault's folder is there and can be listed.
pub(crate) fn drive_answers(s: &Session) -> bool {
    let root = s.vault().root().to_path_buf();
    std::fs::read(root.join(vault_core::vault::HEADER_FILE)).is_ok() || std::fs::read_dir(&root).is_ok_and(|mut d| d.next().is_some())
}

impl Checker<'_> {
    fn drive_answers(&self) -> bool {
        drive_answers(self.s)
    }

    fn look(&mut self, kind: ObjectKind, hex: &str) -> Found {
        let Ok(id) = ObjectId::from_hex(hex) else { return Found::Missing };
        let mut waits = self.waits.iter();
        let (mut damaged_before, mut missing_before) = (false, false);
        loop {
            // The vault isn't held while a file is read.
            let opened = self.s.vault().open_object(kind, &id);
            let seen = match opened.and_then(|mut r| r.verify_until(self.stop)) {
                Ok(true) => Found::Good,
                Ok(false) => Found::Stopped,
                Err(Error::NotFound(_)) => Found::Missing,
                Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => Found::Missing,
                Err(Error::Io(e)) => Found::NoAnswer(e.to_string()),
                Err(_) => Found::Damaged,
            };
            match seen {
                Found::Good | Found::Stopped => {
                    self.silent = 0;
                    return seen;
                }
                // A folder that isn't there has no missing files in it.
                Found::Missing if self.drive_answers() => {
                    if missing_before {
                        self.silent = 0;
                        return seen;
                    }
                    missing_before = true; // it may just have been moved to another pack: once more
                }
                // Read once more: a loose cable gives wrong bytes too.
                Found::Damaged if damaged_before => {
                    self.silent = 0;
                    return seen;
                }
                Found::Damaged => damaged_before = true,
                _ => match waits.next() {
                    Some(w) if !(self.stop)() => std::thread::sleep(*w),
                    _ => {
                        self.silent += 1;
                        if self.silent < IN_A_ROW && self.drive_answers() {
                            return Found::Unreadable;
                        }
                        return match seen {
                            Found::NoAnswer(_) => seen,
                            _ => Found::NoAnswer("the vault's folder can't be reached".into()),
                        };
                    }
                },
            }
        }
    }
}

/// An item: id, object, thumbnail, name, folder, size, in trash
type Row = (i64, String, Option<String>, String, Option<i64>, i64, bool);

/// So many items are read from the library at a time: it is let go in between.
/// (Tests: a few, so that they turn pages too.)
const PAGE: i64 = if cfg!(test) { 3 } else { 5_000 };

/// The next page of items after `after`, up to `last`.
fn items_page(s: &Session, after: i64, last: i64) -> Result<Vec<Row>, String> {
    let e = |x: rusqlite::Error| x.to_string();
    let db = s.db();
    let mut st = db
        .prepare_cached(
            "SELECT id, object_id, thumb_object_id, original_name, folder_id, size, deleted_at IS NOT NULL FROM media \
             WHERE id > ?1 AND id <= ?2 ORDER BY id LIMIT ?3",
        )
        .map_err(e)?;
    st.query_map([after, last, PAGE], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)
}

/// What there is to check, looked up before anything is read.
#[derive(Default)]
struct Todo {
    /// How many items, and the newest one's id (what is added later isn't looked at).
    items: usize,
    last: i64,
    /// Preview clips, tiny clips and prepared 3D files (a thumbnail page is one of these too).
    made: BTreeSet<String>,
}

/// Go through the library a page at a time. `each` gets every item's id,
/// original and size. None: stopped.
fn look_up(s: &Session, stop: &dyn Fn() -> bool, each: &mut dyn FnMut(i64, String, i64)) -> Result<Option<Todo>, String> {
    let e = |x: rusqlite::Error| x.to_string();
    let mut todo = Todo::default();
    type Row = (i64, String, i64, Option<String>, Option<String>);
    loop {
        if stop() {
            return Ok(None);
        }
        let page: Vec<Row> = {
            let db = s.db();
            let mut st = db
                .prepare_cached("SELECT id, object_id, size, preview_object_id, tiny_object_id FROM media WHERE id > ?1 ORDER BY id LIMIT ?2")
                .map_err(e)?;
            st.query_map([todo.last, PAGE], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
                .map_err(e)?
                .collect::<rusqlite::Result<_>>()
                .map_err(e)?
        };
        let Some(end) = page.last().map(|r| r.0) else { break };
        todo.last = end;
        todo.items += page.len();
        for (id, object, size, preview, tiny) in page {
            todo.made.extend(preview.into_iter().chain(tiny).filter(|o| !o.is_empty()));
            each(id, object, size);
        }
    }
    let mut after = String::new();
    loop {
        if stop() {
            return Ok(None);
        }
        let page: Vec<String> = {
            let db = s.db();
            let mut st = db.prepare_cached("SELECT object_id FROM derived WHERE object_id > ?1 ORDER BY object_id LIMIT ?2").map_err(e)?;
            st.query_map(rusqlite::params![after, PAGE], |r| r.get(0)).map_err(e)?.collect::<rusqlite::Result<_>>().map_err(e)?
        };
        let Some(end) = page.last() else { break };
        after = end.clone();
        todo.made.extend(page);
    }
    Ok(Some(todo))
}

const WAITS: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(4)];

/// What is wrong with an original, in plain words.
fn problem_with(found: Found) -> Option<&'static str> {
    match found {
        Found::Missing => Some("its encrypted data is missing"),
        Found::Damaged => Some("its encrypted data is damaged"),
        Found::Unreadable => Some("the drive can't read it (a bad spot on the drive?)"),
        Found::Good | Found::Stopped | Found::NoAnswer(_) => None,
    }
}

/// Why a stored file can't be read (None: it can, or the vault is being
/// locked). An error: the drive doesn't answer, so it can't be told.
pub(crate) fn why_unreadable(s: &Session, kind: ObjectKind, id: &ObjectId) -> Result<Option<&'static str>, String> {
    let stop = || s.is_closed();
    match (Checker { s, stop: &stop, waits: &WAITS, silent: 0 }).look(kind, &id.to_hex()) {
        Found::NoAnswer(why) => Err(format!("The vault's drive doesn't answer ({why}).")),
        found => Ok(problem_with(found)),
    }
}

/// The items (also in the trash) that have one of these originals, with what is wrong with it.
pub(crate) fn items_of(s: &Session, bad: &HashMap<ObjectId, &'static str>) -> Result<Vec<Damaged>, String> {
    let e = |x: rusqlite::Error| x.to_string();
    let db = s.db();
    let paths = vault_core::db::folder_paths(&db).map_err(|e| e.to_string())?;
    let mut st = db.prepare("SELECT id, original_name, folder_id, deleted_at IS NOT NULL FROM media WHERE object_id = ? ORDER BY id").map_err(e)?;
    let mut out = Vec::new();
    for (object, problem) in bad {
        let rows = st
            .query_map([object.to_hex()], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<i64>>(2)?, r.get::<_, bool>(3)?)))
            .map_err(e)?;
        for row in rows {
            let (id, name, folder, in_trash) = row.map_err(e)?;
            out.push(Damaged { id, name, location: location(&paths, folder), in_trash, problem: problem.to_string() });
        }
    }
    out.sort_by_key(|d| d.id);
    Ok(out)
}

fn location(paths: &HashMap<i64, Vec<String>>, folder: Option<i64>) -> String {
    folder.and_then(|f| paths.get(&f)).map(|p| p.join(" › ")).unwrap_or_else(|| "Not in a folder".into())
}

/// Run the check: the whole of it, or (`go_on`) from where the last one
/// stopped. `progress(done, total)` is called as it goes.
pub fn run(s: &Session, go_on: bool, cancel: &AtomicBool, progress: &mut dyn FnMut(usize, usize)) -> Result<Report, String> {
    run_with(s, go_on, cancel, &WAITS, progress)
}

/// A part of a check, going on from where the last one (also yours) stopped.
/// It counts as stopped (`cancelled`) unless it got to the end.
pub fn run_part(s: &Session, cancel: &AtomicBool, limits: &Limits) -> Result<Report, String> {
    run_limited(s, true, cancel, &WAITS, Some(limits), &mut |_, _| {})
}

/// Ask `due` with the last check, and whether there is one to go on with.
pub fn check_is_due(s: &Session, due: impl FnOnce(Option<&LastCheck>, bool) -> bool) -> bool {
    let db = s.db();
    let last = load_last(&db);
    due(last.as_ref(), Place::load(&db).is_some_and(|p| p.done > 0))
}

fn load_last(c: &rusqlite::Connection) -> Option<LastCheck> {
    let v: Option<String> = c.query_row("SELECT value FROM settings WHERE key = ?", [LAST_KEY], |r| r.get(0)).ok();
    serde_json::from_str(&v?).ok()
}

fn store_last(s: &Session, last: &LastCheck) {
    if let Ok(json) = serde_json::to_string(last) {
        let _ = s.db().execute(
            "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [LAST_KEY, &json],
        );
        s.mark_dirty();
    }
}

/// So many of the damaged items the last check counted are good again.
pub fn repaired(s: &Session, n: usize) {
    let last = load_last(&s.db());
    if let Some(l) = last.filter(|l| l.damaged > 0) {
        store_last(s, &LastCheck { damaged: l.damaged.saturating_sub(n), ..l });
    }
}

/// These items (number, what is wrong), with their names; those that are gone are left out.
pub fn items_with(s: &Session, items: &[(i64, String)]) -> Result<Vec<Damaged>, String> {
    let e = |x: rusqlite::Error| x.to_string();
    let db = s.db();
    let paths = vault_core::db::folder_paths(&db).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for (id, problem) in items {
        let row: Option<(String, Option<i64>, bool)> = db
            .query_row("SELECT original_name, folder_id, deleted_at IS NOT NULL FROM media WHERE id = ?", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()
            .map_err(e)?;
        if let Some((name, folder, in_trash)) = row {
            out.push(Damaged { id: *id, name, location: location(&paths, folder), in_trash, problem: problem.clone() });
        }
    }
    Ok(out)
}

fn run_with(s: &Session, go_on: bool, cancel: &AtomicBool, waits: &[Duration], progress: &mut dyn FnMut(usize, usize)) -> Result<Report, String> {
    run_limited(s, go_on, cancel, waits, None, progress)
}

fn run_limited(s: &Session, go_on: bool, cancel: &AtomicBool, waits: &[Duration], limits: Option<&Limits>, progress: &mut dyn FnMut(usize, usize)) -> Result<Report, String> {
    let e = |x: rusqlite::Error| x.to_string();
    let started = std::time::Instant::now();
    let folder_paths = || vault_core::db::folder_paths(&s.db()).map_err(|e| e.to_string());
    let mut paths = folder_paths()?;
    let before = if go_on { Place::load(&s.db()).unwrap_or_default() } else { Place::default() };
    // Read for the first time in this part: the limit. (Not what was damaged before,
    // or a part could be used up by that every time and never get further.)
    let fresh = Cell::new(0u64);
    let enough = || limits.is_some_and(|l| fresh.get() >= l.most);
    let over = || cancel.load(Ordering::SeqCst) || s.is_closed() || limits.is_some_and(|l| !(l.go)());
    // Asked every few megabytes: also the moment to step aside.
    let rested = Cell::new(Instant::now());
    let stop = || {
        if rested.get().elapsed() >= REST_AFTER {
            userbusy::give_way_for(Work::Asked, &over);
            rested.set(Instant::now());
        }
        over()
    };
    let mut check = Checker { s, stop: &stop, waits, silent: 0 };
    let mut report = Report::default();
    // Free copies share their files: each is read once.
    let mut originals: HashMap<String, Option<&'static str>> = HashMap::new();
    let mut redo: HashSet<String> = HashSet::new();
    let mut thumbs_seen: HashSet<String> = HashSet::new();
    let mut done = 0;
    let mut noted = Instant::now();
    // What was looked at before: counted, not read again.
    let looked_at = |id: i64| id <= before.item && !before.bad.contains(&id);
    let listed = look_up(s, &stop, &mut |id, obj, size| {
        if !looked_at(id) {
            return;
        }
        if originals.insert(obj, None).is_none() {
            report.bytes_checked += size.max(0) as u64;
        }
        report.items_checked += 1;
        done += 1;
    })?;
    // (Stopped before it began: the place noted before stays.)
    let Some(Todo { items, last, made }) = listed else { return Ok(Report { cancelled: true, ..Report::default() }) };
    let mut total = items + made.len();
    let mut place = Place { total, ..before.clone() };
    // The end was reached. (Not told from the numbers: items may go while it runs.)
    let mut ended = false;
    'all: {
        let mut page = Vec::new().into_iter();
        let mut at = if before.bad.is_empty() { before.item } else { 0 };
        loop {
            let (id, obj, thumb, name, folder, size, in_trash): Row = match page.next() {
                Some(row) => row,
                None => {
                    if stop() {
                        break 'all;
                    }
                    page = items_page(s, at, last)?.into_iter();
                    match page.next() {
                        Some(row) => row,
                        None => break,
                    }
                }
            };
            at = id;
            if looked_at(id) {
                continue;
            }
            if enough() {
                break 'all;
            }
            let problem = match originals.get(&obj) {
                Some(p) => *p,
                None => {
                    let p = match check.look(ObjectKind::Media, &obj) {
                        Found::Good => {
                            report.bytes_checked += size.max(0) as u64;
                            None
                        }
                        Found::Stopped => break 'all,
                        Found::NoAnswer(why) => {
                            report.drive = Some(why);
                            break 'all;
                        }
                        Found::Missing | Found::Damaged | Found::Unreadable if !still_lists(s, id, &obj)? => {
                            done += 1; // deleted for good, or turned, since the list was made: not damage
                            continue;
                        }
                        found => problem_with(found),
                    };
                    if !before.bad.contains(&id) {
                        fresh.set(fresh.get() + size.max(0) as u64);
                    }
                    originals.insert(obj, p);
                    p
                }
            };
            place.bad.retain(|b| *b != id);
            if let Some(problem) = problem {
                place.bad.push(id);
                if folder.is_some_and(|f| !paths.contains_key(&f)) {
                    paths = folder_paths()?; // (a folder made since)
                }
                report.damaged.push(Damaged { id, name, location: location(&paths, folder), in_trash, problem: problem.into() });
            }
            if let Some(t) = thumb.filter(|t| !t.is_empty())
                && thumbs_seen.insert(t.clone())
            {
                match check.look(ObjectKind::Thumbnail, &t) {
                    Found::Good => {}
                    Found::Stopped => break 'all,
                    Found::NoAnswer(why) => {
                        report.drive = Some(why);
                        break 'all;
                    }
                    _ => {
                        redo.insert(t);
                    }
                }
            }
            report.items_checked += 1;
            done += 1;
            progress(done, total);
            place.item = place.item.max(id);
            place.done = done;
            if noted.elapsed() >= NOTE_EVERY {
                noted = Instant::now();
                note_place(s, &mut place, &mut redo, &mut report)?;
            }
        }
        // (Items that went since they were counted don't count.)
        total = done + made.len();
        place.total = total;
        for o in made {
            if !before.made.is_empty() && o <= before.made {
                done += 1;
                continue;
            }
            if enough() {
                break 'all;
            }
            if let Some((_, _, len)) = ObjectId::from_hex(&o).ok().and_then(|id| s.vault().object_location(ObjectKind::Thumbnail, &id)) {
                fresh.set(fresh.get() + len);
            }
            match check.look(ObjectKind::Thumbnail, &o) {
                Found::Good => {}
                Found::Stopped => break 'all,
                Found::NoAnswer(why) => {
                    report.drive = Some(why);
                    break 'all;
                }
                _ => {
                    redo.insert(o.clone());
                }
            }
            done += 1;
            progress(done, total);
            place.made = o;
            place.done = done;
            if noted.elapsed() >= NOTE_EVERY {
                noted = Instant::now();
                note_place(s, &mut place, &mut redo, &mut report)?;
            }
        }
        ended = true;
    }
    report.cancelled = report.drive.is_none() && (over() || !ended);
    note_place(s, &mut place, &mut redo, &mut report)?;
    if report.drive.is_none() && !report.cancelled {
        check_vault_files(s, &mut report)?;
        s.db().execute("DELETE FROM settings WHERE key = ?", [PLACE_KEY]).map_err(e)?; // it got to the end
    }
    report.seconds = started.elapsed().as_secs_f64();
    if !report.cancelled {
        let last = LastCheck { at: util::now_ms(), items: report.items_checked, damaged: report.damaged.len(), whole: report.drive.is_none() };
        store_last(s, &last);
    }
    crate::diaglog::note(&format!(
        "check for damage: {} of {total} files in {:.0} s, {} damaged, {} made again{}{}",
        done,
        report.seconds,
        report.damaged.len(),
        report.thumbs_redone + report.made_redone,
        if report.drive.is_some() { ", THE DRIVE STOPPED ANSWERING" } else { "" },
        if report.cancelled { ", stopped" } else { "" }
    ));
    Ok(report)
}

/// The item still has this original.
fn still_lists(s: &Session, id: i64, object: &str) -> Result<bool, String> {
    s.db().query_row("SELECT EXISTS(SELECT 1 FROM media WHERE id = ?1 AND object_id = ?2)", rusqlite::params![id, object], |r| r.get(0)).map_err(|e| e.to_string())
}

/// How far it got is noted, after what was found on the way there is put right.
fn note_place(s: &Session, place: &mut Place, redo: &mut HashSet<String>, report: &mut Report) -> Result<(), String> {
    if s.is_closed() {
        return Ok(()); // being locked: the place noted before stays
    }
    if !redo.is_empty() {
        make_again(s, redo, report)?;
        redo.clear();
    }
    place.note(s);
    Ok(())
}

/// The library forgets these damaged files of its own making: the window
/// makes them again in the background. What is left of them is removed
/// after the next save.
pub(crate) fn make_again(s: &Session, objects: &HashSet<String>, report: &mut Report) -> Result<(), String> {
    let e = |x: rusqlite::Error| x.to_string();
    let db = s.db();
    for o in objects {
        report.thumbs_redone += db.execute("UPDATE media SET thumb_object_id = NULL WHERE thumb_object_id = ?", [o]).map_err(e)?;
        for column in ["preview_object_id", "tiny_object_id"] {
            report.made_redone += db.execute(&format!("UPDATE media SET {column} = NULL WHERE {column} = ?"), [o]).map_err(e)?;
        }
        report.made_redone += db.execute("DELETE FROM derived WHERE object_id = ?", [o]).map_err(e)?;
    }
    drop(db);
    for id in objects.iter().filter_map(|o| ObjectId::from_hex(o).ok()) {
        s.delete_after_save(ObjectKind::Thumbnail, id);
    }
    s.mark_dirty();
    Ok(())
}

/// vault.json and its copy, the library file and its backups.
fn check_vault_files(s: &Session, report: &mut Report) -> Result<(), String> {
    report.vault_files_fixed = s.vault().mend_header_files().map_err(crate::session::friendly)?;
    let main = s.vault().root().join(vault_core::vault::DB_FILE);
    // (Read twice before it is called damaged. Saving replaces it in one
    // step, so it can be read at any time.)
    let damaged = |p: &std::path::Path| matches!(s.vault().verify_db_file(p), Err(Error::Corrupt(_)));
    if damaged(&main) && damaged(&main) {
        // The open library is fine: it is written again.
        s.vault().db_file_is_damaged();
        s.mark_dirty();
        s.save()?;
        report.vault_files_fixed += 1;
    }
    let backups = s.vault().db_backups().map_err(|e| e.to_string())?;
    for b in backups {
        let first = s.vault().verify_db_file(&b);
        let bad = match first {
            Ok(()) => false,
            Err(Error::Corrupt(_)) => damaged(&b),
            // Gone meanwhile (a save thinned them out), or held by another program.
            Err(Error::Io(_)) => continue,
            Err(_) => true,
        };
        if bad {
            report.backups_bad.push(b.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
        } else {
            report.backups_ok += 1;
        }
    }
    Ok(())
}

/// When the vault was last checked, and how that ended.
#[tauri::command]
pub async fn last_check(state: State<'_, Shared>) -> Result<Option<LastCheck>, String> {
    read_db(state.inner(), |c| Ok(load_last(c))).await
}

/// A check that didn't get to the end, and can go on from there.
#[tauri::command]
pub async fn check_left(state: State<'_, Shared>) -> Result<Option<CheckLeft>, String> {
    read_db(state.inner(), |c| Ok(Place::load(c).filter(|p| p.done > 0).map(|p| CheckLeft { at: p.at, done: p.done.min(p.total), total: p.total }))).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{import, session};
    use std::io::{Seek, SeekFrom, Write};

    #[test]
    fn finds_a_damaged_item_and_remakes_damaged_thumbnails() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        let src = t.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        for i in 0..4 {
            std::fs::write(src.join(format!("{i}.jpg")), vec![i as u8 + 1; 300_000]).unwrap();
        }
        import::run(
            &s,
            &import::Job { id: 1, paths: vec![src.display().to_string()], target: None, password: None, archive_folder: true, keep_archives: false },
            &AtomicBool::new(false),
            &mut |_| {},
        );
        // A thumbnail for one item.
        let thumb = s.vault().add_object(ObjectKind::Thumbnail, &[7u8; 5000][..]).unwrap().0;
        s.db().execute("UPDATE media SET thumb_object_id = ? WHERE original_name = '1.jpg'", [thumb.to_hex()]).unwrap();
        s.save().unwrap();

        let clean = run(&s, false, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        assert_eq!(clean.items_checked, 4);
        assert!(clean.damaged.is_empty());
        assert!(clean.backups_ok >= 1);

        // Flip one byte in the middle of item 2.jpg and inside the thumbnail.
        let corrupt = |kind: ObjectKind, hex: &str| {
            let (path, off, len) = s.vault().object_location(kind, &ObjectId::from_hex(hex).unwrap()).unwrap();
            let mut f = std::fs::OpenOptions::new().read(true).write(true).open(path).unwrap();
            // Changed for sure (writing a fixed byte would change nothing once in 256 runs).
            let mut b = [0u8; 1];
            f.seek(SeekFrom::Start(off + len / 2)).unwrap();
            std::io::Read::read_exact(&mut f, &mut b).unwrap();
            f.seek(SeekFrom::Start(off + len / 2)).unwrap();
            f.write_all(&[!b[0]]).unwrap();
        };
        let obj: String = s.db().query_row("SELECT object_id FROM media WHERE original_name = '2.jpg'", [], |r| r.get(0)).unwrap();
        corrupt(ObjectKind::Media, &obj);
        corrupt(ObjectKind::Thumbnail, &thumb.to_hex());

        let r = run(&s, false, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        assert_eq!(r.damaged.len(), 1);
        assert_eq!(r.damaged[0].name, "2.jpg");
        assert_eq!(r.damaged[0].location, "src");
        assert_eq!(r.thumbs_redone, 1);
        let t: Option<String> = s.db().query_row("SELECT thumb_object_id FROM media WHERE original_name = '1.jpg'", [], |r| r.get(0)).unwrap();
        assert!(t.is_none(), "the damaged thumbnail will be made again");
        // Remembered for Settings.
        let last: String = s.db().query_row("SELECT value FROM settings WHERE key = ?", [LAST_KEY], |r| r.get(0)).unwrap();
        let last: LastCheck = serde_json::from_str(&last).unwrap();
        assert_eq!((last.items, last.damaged, last.whole), (4, 1, true));
    }

    #[test]
    fn previews_are_checked_too_and_damaged_vault_files_are_written_again() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        import::add_bytes(&s, None, "a.mp4", &[5u8; 9000]).unwrap();
        // (An id the vault has no file for: a preview that went missing.)
        s.db().execute("UPDATE media SET preview_object_id = ?", ["11111111111111111111111111111111"]).unwrap();
        s.mark_dirty();
        s.save().unwrap();
        let root = s.vault().root().to_path_buf();
        std::fs::write(root.join("vault.json.bak"), b"{").unwrap();
        let main = root.join("meta.db.enc");
        let mut raw = std::fs::read(&main).unwrap();
        let mid = raw.len() / 2;
        raw[mid] ^= 1;
        std::fs::write(&main, &raw).unwrap();

        let r = run(&s, false, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        assert!(r.damaged.is_empty());
        assert_eq!((r.made_redone, r.thumbs_redone), (1, 0));
        assert_eq!(r.vault_files_fixed, 2, "the copy of vault.json and the library file");
        assert!(root.join("meta.db.enc.damaged").is_file(), "put aside, not among the backups");
        assert_eq!(std::fs::read(root.join("vault.json")).unwrap(), std::fs::read(root.join("vault.json.bak")).unwrap());
        s.vault().verify_db_file(&main).unwrap();
        let again = run(&s, false, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        assert_eq!((again.made_redone, again.vault_files_fixed), (0, 0));
    }

    fn vault(t: &std::path::Path, items: u8) -> Session {
        let (s, _) = session::create(t.to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        for i in 0..items {
            import::add_bytes(&s, None, &format!("{i}.jpg"), &vec![i; 9000]).unwrap();
        }
        s.save().unwrap();
        s
    }

    fn damage(s: &Session, name: &str) {
        let obj: String = s.db().query_row("SELECT object_id FROM media WHERE original_name = ?", [name], |r| r.get(0)).unwrap();
        let (path, off, len) = s.vault().object_location(ObjectKind::Media, &ObjectId::from_hex(&obj).unwrap()).unwrap();
        let mut raw = std::fs::read(&path).unwrap();
        raw[(off + len / 2) as usize] ^= 1;
        std::fs::write(path, raw).unwrap();
    }

    #[test]
    fn a_stopped_check_goes_on_where_it_was() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path(), 6);
        damage(&s, "0.jpg");
        damage(&s, "1.jpg");
        let cancel = AtomicBool::new(false);
        let r = run(&s, false, &cancel, &mut |done, _| cancel.store(done == 3, Ordering::SeqCst)).unwrap();
        assert!(r.cancelled && r.items_checked == 3 && r.damaged.len() == 2, "{r:?}");
        let place = Place::load(&s.db()).unwrap();
        assert_eq!((place.done, place.total, place.bad.len()), (3, 6, 2));
        // Kept with the vault. One is repaired meanwhile, another one is damaged after it was looked at.
        s.save().unwrap();
        damage(&s, "1.jpg"); // (the same bit again: good)
        damage(&s, "2.jpg");
        damage(&s, "4.jpg");
        let path = s.info().path;
        drop(s);
        let s = session::unlock(&path, "long enough pw").unwrap();
        let mut seen = Vec::new();
        let r = run(&s, true, &AtomicBool::new(false), &mut |done, total| seen.push((done, total))).unwrap();
        assert_eq!(seen.first(), Some(&(2, 6)), "the two bad ones are looked at again, the good one isn't");
        assert_eq!(seen.last(), Some(&(6, 6)));
        assert_eq!(r.damaged.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["0.jpg", "4.jpg"]);
        assert_eq!((r.items_checked, r.cancelled), (6, false));
        assert_eq!(Place::load(&s.db()), None, "it got to the end");
        // From the start it reads everything.
        assert_eq!(run(&s, false, &AtomicBool::new(false), &mut |_, _| {}).unwrap().damaged.len(), 3);
    }

    #[test]
    fn what_goes_while_it_runs_is_not_damage() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path(), 4);
        let r = run(&s, false, &AtomicBool::new(false), &mut |done, _| {
            if done == 1 {
                // Deleted for good while the check runs, and space given back.
                let id: i64 = s.db().query_row("SELECT id FROM media WHERE original_name = '2.jpg'", [], |r| r.get(0)).unwrap();
                crate::library::trash_items(&s.db(), &[id]).unwrap();
                let o = crate::library::delete_forever(&s.db(), &[id]).unwrap();
                import::remove_objects(&s, &o).unwrap();
                assert!(crate::storage::reclaim_all_deleted(&s).unwrap().packs_removed > 0);
            }
        })
        .unwrap();
        assert!(r.damaged.is_empty() && r.drive.is_none(), "{r:?}");
    }

    #[test]
    fn items_that_come_and_go_while_it_runs_are_neither_damage_nor_missed() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path(), 10);
        let id = |name: &str| s.db().query_row("SELECT id FROM media WHERE original_name = ?", [name], |r| r.get::<_, i64>(0)).unwrap();
        let delete = |name: &str| {
            let one = id(name);
            crate::library::trash_items(&s.db(), &[one]).unwrap();
            let o = crate::library::delete_forever(&s.db(), &[one]).unwrap();
            import::remove_objects(&s, &o).unwrap();
        };
        damage(&s, "9.jpg");
        // While the first page is read, items of this page and of later ones go, one is moved to a new folder, and new ones come.
        let mut seen = Vec::new();
        let r = run(&s, false, &AtomicBool::new(false), &mut |done, total| {
            if done == 1 {
                for gone in ["1.jpg", "4.jpg", "5.jpg", "6.jpg"] {
                    delete(gone);
                }
                let new = crate::library::create_folder(&s.db(), None, "New").unwrap();
                let moved = id("9.jpg");
                s.db().execute("UPDATE media SET folder_id = ?1 WHERE id = ?2", [new, moved]).unwrap();
                import::add_bytes(&s, None, "new.jpg", &[77; 9000]).unwrap();
            }
            seen.push((done, total));
        })
        .unwrap();
        assert_eq!(r.damaged.iter().map(|d| (d.name.as_str(), d.location.as_str())).collect::<Vec<_>>(), [("9.jpg", "New")]);
        assert!(!r.cancelled && r.drive.is_none(), "it got to the end: {r:?}");
        assert_eq!(r.items_checked, 6, "0, 2, 3, 7, 8 and 9");
        assert!(seen.iter().all(|(done, total)| done <= total), "{seen:?}");
        assert_eq!(Place::load(&s.db()), None);
        assert!(load_last(&s.db()).unwrap().whole);
        // The next check finds the new one too.
        assert_eq!(run(&s, false, &AtomicBool::new(false), &mut |_, _| {}).unwrap().items_checked, 7);
    }

    #[test]
    fn stopped_before_it_begins_it_keeps_the_place() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path(), 5);
        let cancel = AtomicBool::new(false);
        run(&s, false, &cancel, &mut |done, _| cancel.store(done == 4, Ordering::SeqCst)).unwrap();
        let place = Place::load(&s.db()).unwrap();
        assert_eq!((place.item > 0, place.done), (true, 4));
        assert!(run(&s, true, &cancel, &mut |_, _| {}).unwrap().cancelled);
        assert_eq!(Place::load(&s.db()).unwrap(), place);
    }

    /// The vault's folder goes away in the middle: that isn't damage.
    #[cfg(unix)] // Windows doesn't rename a folder with an open file in it
    #[test]
    fn a_drive_that_goes_away_is_not_called_damage() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        for i in 0..4u8 {
            import::add_bytes(&s, None, &format!("{i}.jpg"), &vec![i; 9000]).unwrap();
        }
        s.save().unwrap();
        let root = s.vault().root().to_path_buf();
        let away = t.path().join("unplugged");
        let waits = [Duration::from_millis(1)];
        let r = run_with(&s, false, &AtomicBool::new(false), &waits, &mut |done, _| {
            if done == 2 {
                std::fs::rename(&root, &away).unwrap();
            }
        })
        .unwrap();
        assert!(r.drive.is_some() && r.damaged.is_empty() && r.items_checked == 2, "{r:?}");
        assert_eq!(r.backups_bad.len(), 0);
        std::fs::rename(&away, &root).unwrap();
        let r = run_with(&s, false, &AtomicBool::new(false), &waits, &mut |_, _| {}).unwrap();
        assert!(r.drive.is_none() && r.damaged.is_empty() && r.items_checked == 4);
    }
}
