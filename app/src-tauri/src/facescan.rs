//! The face scan as you see it. Two loops do the work (the app's own pass,
//! analyse.rs, reads most pictures; the window reads videos and the other
//! formats); this keeps the one account of both:
//!  - what you asked for ("Scan for faces" on a folder or some items) comes
//!    before everything else that waits, also after a restart;
//!  - how far it is, how many faces, what couldn't be read, about how long it
//!    still takes, and why it waits;
//!  - what it found when it is done, told once.
//!
//! The asked-for folders and items are kept in the library's settings
//! (`faces_first`: ids only); there is no new table or column.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::library::R;
use crate::session::Session;
use crate::userbusy::Work;
use crate::util::sql_err as e;
use crate::{faceid, faces, focus, userbusy};

const KEY: &str = "faces_first";
/// Single items put first at most (the rest of a huge selection is scanned all the same).
const MAX_IDS: usize = 10_000;

/// What you asked to have scanned, until all of it has been.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct First {
    /// Folders (with everything inside them) and single items.
    pub folders: Vec<i64>,
    pub ids: Vec<i64>,
    /// How many items that was.
    pub total: i64,
}

struct Kept {
    first: First,
    /// The same as a condition on media rows ("" = nothing asked for).
    sql: String,
}

static FIRST: Mutex<Kept> = Mutex::new(Kept { first: First { folders: Vec::new(), ids: Vec::new(), total: 0 }, sql: String::new() });

/// What was scanned since this scan (or the part you asked for) began.
#[derive(Debug, Clone, Copy)]
struct Part {
    items: i64,
    faces: i64,
    failed: i64,
    /// Time spent scanning: long waits (paused, nobody away yet) don't count.
    worked: Duration,
    last: Option<Instant>,
}
const NOTHING: Part = Part { items: 0, faces: 0, failed: 0, worked: Duration::ZERO, last: None };
static PART: Mutex<Part> = Mutex::new(NOTHING);
/// A longer gap between two items was a wait, not work.
const GAP: Duration = Duration::from_secs(10);

/// The last count of the queue, and how many items were done by then.
#[derive(Clone, Copy)]
struct Counted {
    at: Instant,
    items: i64,
    waiting: i64,
    asked: i64,
}
static COUNTED: Mutex<Option<Counted>> = Mutex::new(None);
/// Counting reads every waiting item: in between it is worked out from what was done.
const RECOUNT: Duration = Duration::from_secs(30);

/// Faces were found since the last naming pass.
static FOUND: AtomicBool = AtomicBool::new(false);

/// "Scan everything" was asked for and isn't done (forgotten with the app:
/// after a restart the setting decides again).
static EVERYTHING: AtomicBool = AtomicBool::new(false);

/// You asked for everything: it is scanned now, also with "Only when I'm away".
pub fn everything() -> bool {
    EVERYTHING.load(Ordering::SeqCst)
}

/// "Only when I'm away" was chosen: that counts from now on.
pub fn not_everything() {
    EVERYTHING.store(false, Ordering::SeqCst);
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|x| x.into_inner())
}

// ---- what comes first ---------------------------------------------------------------------------

fn condition(conn: &Connection, f: &First) -> R<String> {
    let mut parts = Vec::new();
    if !f.folders.is_empty() {
        // (Folders inside them where face search is off aren't meant, see `faces::queue`.)
        let mut inside = std::collections::BTreeSet::new();
        for &one in &f.folders {
            inside.extend(faces::scan_tree(conn, one)?);
        }
        parts.push(format!("IFNULL(folder_id, -1) IN ({})", crate::util::id_list(&inside.into_iter().collect::<Vec<_>>())));
    }
    if !f.ids.is_empty() {
        parts.push(format!("id IN ({})", crate::util::id_list(&f.ids)));
    }
    Ok(if parts.is_empty() { String::new() } else { format!("({})", parts.join(" OR ")) })
}

fn set(conn: &Connection, first: First) -> R<()> {
    let sql = condition(conn, &first)?;
    *lock(&FIRST) = Kept { first, sql };
    *lock(&COUNTED) = None;
    Ok(())
}

/// SQL: the item is one you asked to have scanned ("" = nothing asked for).
pub fn asked_sql() -> String {
    lock(&FIRST).sql.clone()
}

/// SQL: who waits for this item: 0 = it is on screen without a thumbnail,
/// 1 = you asked for its faces, 2 = nobody (userbusy.rs `Work`).
pub fn urgency_sql() -> String {
    let mut parts = Vec::new();
    if let Some(s) = focus::on_screen() {
        parts.push(format!("WHEN thumb_object_id IS NULL AND {s} THEN 0"));
    }
    let asked = asked_sql();
    if !asked.is_empty() {
        parts.push(format!("WHEN faces_state = 2 AND {asked} THEN 1"));
    }
    if parts.is_empty() { "2".into() } else { format!("CASE {} ELSE 2 END", parts.join(" ")) }
}

pub fn work_of(urgency: i64) -> Work {
    match urgency {
        0 => Work::OnScreen,
        1 => Work::Asked,
        _ => Work::Quiet,
    }
}

/// The start of an ORDER BY for the scan queues ("…, " or nothing): the most
/// urgent first, then what is on screen.
pub fn order() -> String {
    let u = urgency_sql();
    // (A bare number in an ORDER BY would mean "by the second column".)
    if u == "2" { focus::order() } else { format!("{u}, {}", focus::order()) }
}

/// Items waiting in the queue, and how many of those you asked for.
fn count(conn: &Connection) -> R<(i64, i64)> {
    let asked = asked_sql();
    let asked = if asked.is_empty() { "0" } else { &asked };
    conn.query_row(
        // (The index holds just the waiting ones; left to itself SQLite reads every item.)
        &format!(
            "SELECT COUNT(*), IFNULL(SUM({asked}), 0) FROM media INDEXED BY media_faces_queued WHERE faces_state = 2 AND deleted_at IS NULL{}",
            faces::waits_sql()
        ),
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .map_err(e)
}

/// "Scan for faces": queue these items and put them before everything else.
/// Returns how many will be scanned.
pub fn ask(conn: &Connection, req: &faces::ScanRequest) -> R<usize> {
    let n = faces::queue(conn, req)?;
    if n == 0 || req.all {
        *lock(&COUNTED) = None;
        // Everything: nothing is first, but it doesn't wait until you are away either.
        if n > 0 {
            EVERYTHING.store(true, Ordering::SeqCst);
        }
        return Ok(n);
    }
    let mut first = lock(&FIRST).first.clone();
    // Still busy with something asked for before: both together.
    let done = if first.total > 0 { (first.total - count(conn)?.1).max(0) } else { 0 };
    if first.total == 0 {
        *lock(&PART) = NOTHING;
    }
    match req.folder {
        Some(f) if !first.folders.contains(&f) => first.folders.push(f),
        Some(_) => {}
        None => first.ids = joined(&req.ids, &first.ids, MAX_IDS),
    }
    set(conn, first.clone())?;
    first.total = done + count(conn)?.1;
    keep(conn, &first)?;
    lock(&FIRST).first = first;
    Ok(n)
}

/// What you ask for now and what you asked for before, each item once. Too
/// many: those asked for now stay, the older ones lose their place (they are
/// scanned all the same).
fn joined(now: &[i64], before: &[i64], most: usize) -> Vec<i64> {
    let mut seen = std::collections::HashSet::new();
    let mut all: Vec<i64> = now.iter().chain(before).copied().filter(|id| seen.insert(*id)).take(most).collect();
    all.sort_unstable();
    all
}

fn keep(conn: &Connection, f: &First) -> R<()> {
    if f.total == 0 {
        conn.execute("DELETE FROM settings WHERE key = ?", [KEY]).map_err(e)?;
        return Ok(());
    }
    conn.execute(
        "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![KEY, serde_json::to_string(f).map_err(|x| x.to_string())?],
    )
    .map_err(e)?;
    Ok(())
}

/// The vault was opened: what was asked for last time goes on being first.
pub fn load(conn: &Connection) -> R<()> {
    let raw: Option<String> = conn.query_row("SELECT value FROM settings WHERE key = ?", [KEY], |r| r.get(0)).optional().map_err(e)?;
    let first: First = raw.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
    *lock(&PART) = NOTHING;
    set(conn, first)
}

/// "Stop face search" emptied the queue: nothing is asked for any more.
pub fn stopped(conn: &Connection) -> R<()> {
    not_everything();
    *lock(&PART) = NOTHING;
    set(conn, First::default())?;
    keep(conn, &First::default())
}

/// The vault locked.
pub fn forget() {
    not_everything();
    *lock(&FIRST) = Kept { first: First::default(), sql: String::new() };
    *lock(&PART) = NOTHING;
    *lock(&COUNTED) = None;
    FOUND.store(false, Ordering::SeqCst);
}

// ---- how far it is --------------------------------------------------------------------------------

/// One item was scanned (by the app or the window): how many faces, None = it couldn't be read.
/// Called while the library is still held for storing it, so `ended` never sees the one without the other.
pub fn note(found: Option<usize>) {
    let mut p = lock(&PART);
    let gap = p.last.map(|t| t.elapsed()).unwrap_or_default();
    p.last = Some(Instant::now());
    p.worked += gap.min(GAP);
    p.items += 1;
    match found {
        Some(n) => p.faces += n as i64,
        None => p.failed += 1,
    }
    if found.is_some_and(|n| n > 0) {
        FOUND.store(true, Ordering::SeqCst);
    }
}

/// Were faces found since this was last asked?
pub fn take_found() -> bool {
    FOUND.swap(false, Ordering::SeqCst)
}

/// The queue may have changed (an import, a folder with face search off).
pub fn recount() {
    *lock(&COUNTED) = None;
}

// ---- new items ------------------------------------------------------------------------------------

/// Items that were there already may have become pictures (viewable.rs): look at all of them again.
static LOOK_AGAIN: AtomicBool = AtomicBool::new(false);

pub fn look_again() {
    LOOK_AGAIN.store(true, Ordering::SeqCst);
}

/// Puts everything new in the scan queue, whatever way it came in: at the
/// first look (after unlocking) everything never scanned, then only what has
/// a higher number than the last time, so asking often costs nothing.
#[derive(Default)]
pub struct Newcomers {
    /// Every item up to this number was looked at.
    upto: i64,
    /// Face search wasn't in use with this one as the newest item.
    not_in_use: Option<i64>,
}

impl Newcomers {
    /// Items looked at while the library is held.
    const PART: i64 = 2000;

    /// Returns how many joined the queue.
    pub fn queue(&mut self, s: &Session) -> R<usize> {
        if LOOK_AGAIN.swap(false, Ordering::SeqCst) {
            self.upto = 0;
        }
        let newest = {
            let c = s.db();
            let newest = faces::newest(&c)?;
            // (The last ones were deleted for good: their numbers are used again.)
            self.upto = self.upto.min(newest);
            if self.upto == newest || (self.not_in_use == Some(newest) && !faces::found_or_waiting(&c)?) {
                return Ok(0);
            }
            if !faces::ready_for_new(&c)? {
                self.not_in_use = Some(newest);
                return Ok(0);
            }
            newest
        };
        let mut n = 0;
        while self.upto < newest && !s.is_closed() {
            let to = (self.upto + Self::PART).min(newest);
            n += faces::queue_new(&s.db(), self.upto, to)?;
            self.upto = to;
            // The window gets its turn in a big library.
            std::thread::sleep(Duration::from_millis(if to < newest { 5 } else { 0 }));
        }
        if n > 0 {
            s.mark_dirty_bg();
            recount();
        }
        Ok(n)
    }
}

/// Waiting, and of those asked for. `fresh`: count now.
fn left(s: &Session, fresh: bool) -> R<(i64, i64)> {
    let items = lock(&PART).items;
    if !fresh
        && let Some(c) = lock(&COUNTED).filter(|c| c.at.elapsed() < RECOUNT)
    {
        let done = (items - c.items).max(0);
        return Ok(((c.waiting - done).max(0), (c.asked - done).max(0)));
    }
    count_now(&s.db())
}

fn count_now(conn: &Connection) -> R<(i64, i64)> {
    let items = lock(&PART).items;
    let (waiting, asked) = count(conn)?;
    *lock(&COUNTED) = Some(Counted { at: Instant::now(), items, waiting, asked });
    Ok((waiting, asked))
}

/// The progress line of the face scan.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    /// Everything waiting to be scanned, by the app or by the window.
    pub waiting: i64,
    /// What you asked for: how many items, and how many of them still wait.
    pub asked: i64,
    pub asked_left: i64,
    /// The folders you asked for, and whether single items were among it.
    pub folders: Vec<i64>,
    pub single_items: bool,
    /// Since this scan began (the part you asked for counts on its own).
    pub done: i64,
    pub faces: i64,
    pub failed: i64,
    /// About how long it still takes, once that can be said.
    pub seconds_left: Option<i64>,
    /// Why it waits or goes slowly: "paused" (the face scan), "pausedAll"
    /// (all background work), "away" (only when you're away), "card" (3D or the
    /// upscaler uses the graphics card too), "video", "showing", "hands".
    pub hold: Option<&'static str>,
    /// "gpu" or "cpu", once faces were looked for.
    pub device: Option<String>,
    /// The faces pack is missing or its models can't start.
    pub problem: Option<String>,
}

/// How the face scan may work now (the settings, and whether you are there).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Allowed {
    pub paused: bool,
    /// "Only when I'm away", and you are there: just what you asked for.
    pub asked_only: bool,
}

pub fn state(s: &Session, allowed: Allowed, fresh: bool) -> R<State> {
    let (waiting, asked_left) = left(s, fresh)?;
    let info = faceid::info();
    let (first, part) = (lock(&FIRST).first.clone(), *lock(&PART));
    Ok(State {
        waiting,
        asked: first.total,
        asked_left,
        single_items: !first.ids.is_empty(),
        folders: first.folders,
        done: part.items,
        faces: part.faces,
        failed: part.failed,
        seconds_left: seconds_left(&part, if first.total > 0 { asked_left } else { waiting }),
        hold: hold(allowed, userbusy::now(), crate::gpuroom::faces_held_up(), waiting, asked_left),
        device: info.device.filter(|_| info.device_known),
        problem: info.problem,
    })
}

fn seconds_left(p: &Part, left: i64) -> Option<i64> {
    (p.items >= 6 && p.worked > Duration::from_secs(1) && left > 0).then(|| (p.worked.as_secs_f64() / p.items as f64 * left as f64).round() as i64)
}

fn hold(a: Allowed, u: userbusy::Using, card: bool, waiting: i64, asked: i64) -> Option<&'static str> {
    if waiting == 0 {
        None
    } else if a.paused {
        Some("paused")
    } else if u.paused {
        Some("pausedAll")
    } else if a.asked_only && asked == 0 {
        Some("away")
    } else if card {
        Some("card")
    } else {
        // (What you asked for hardly waits for your hands.)
        u.why().filter(|w| asked == 0 || *w != "hands")
    }
}

// ---- done ---------------------------------------------------------------------------------------------

/// A scan (or the part you asked for) that is done.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Finished {
    /// Whether you asked for it, and for what.
    pub asked: bool,
    pub folders: Vec<i64>,
    pub single_items: bool,
    pub items: i64,
    pub faces: i64,
    pub failed: i64,
    pub seconds: i64,
    pub device: Option<String>,
    /// Other items that still wait.
    pub waiting: i64,
}

/// Is the part you asked for, or everything, done? (Looked at after every round; told once.)
pub fn ended(s: &Session) -> R<Option<Finished>> {
    let asked = || lock(&FIRST).first.total > 0;
    let nothing = |asked: bool| !asked && lock(&PART).items == 0;
    let over = |(waiting, asked_left): (i64, i64), asked: bool| waiting == 0 || (asked && asked_left == 0);
    if nothing(asked()) || !over(left(s, false)?, asked()) {
        return Ok(None);
    }
    // (That may be an estimate: count before saying so.) The library is held
    // until it is all cleared: what is asked for meanwhile comes after this.
    let db = s.db();
    let asked = asked();
    let now = count_now(&db)?;
    if nothing(asked) || !over(now, asked) {
        return Ok(None);
    }
    if now.0 == 0 {
        not_everything();
    }
    let part = std::mem::replace(&mut *lock(&PART), NOTHING);
    let first = lock(&FIRST).first.clone();
    if asked {
        set(&db, First::default())?;
        keep(&db, &First::default())?;
        drop(db);
        s.mark_dirty_bg();
    } else {
        drop(db);
        recount();
    }
    // Nothing scanned (its items were deleted or left the queue): nothing to tell.
    if part.items == 0 {
        return Ok(None);
    }
    let info = faceid::info();
    Ok(Some(Finished {
        asked,
        single_items: !first.ids.is_empty(),
        folders: first.folders,
        items: part.items,
        faces: part.faces,
        failed: part.failed,
        seconds: part.worked.as_secs() as i64,
        device: info.device.filter(|_| info.device_known),
        waiting: now.0,
    }))
}

/// The line in diagnostics.log about it (numbers only).
pub fn line(f: &Finished) -> String {
    format!(
        "faces: scan finished · {} items · {} faces · {} couldn't be read · {} s of work · {} · {} other items waiting",
        f.items,
        f.faces,
        f.failed,
        f.seconds,
        match f.device.as_deref() {
            Some("gpu") => "graphics card",
            Some(_) => "processor",
            None => "no model ran",
        },
        f.waiting
    )
}

/// The first-list, the counts and the focus are shared: tests that use them take turns.
#[cfg(test)]
pub(crate) static TEST_TURN: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use crate::faces::ScanRequest;
    use crate::library;
    use crate::userbusy::Using;

    fn vault() -> (tempfile::TempDir, Session) {
        let t = tempfile::tempdir().unwrap();
        let s = crate::session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap().0;
        (t, s)
    }

    fn add(c: &Connection, folder: Option<i64>) -> i64 {
        c.execute(
            "INSERT INTO media(object_id, folder_id, kind, original_name, ext, size, sha256, imported_at, thumb_object_id) \
             VALUES (lower(hex(randomblob(16))), ?1, 'image', 'p.jpg', 'jpg', 1, 'h', 0, 't')",
            params![folder],
        )
        .unwrap();
        c.last_insert_rowid()
    }

    fn order_of(c: &Connection) -> Vec<i64> {
        faces::needed(c, 1000).unwrap().into_iter().map(|t| t.id).collect()
    }

    #[test]
    fn what_you_ask_for_goes_first_and_is_told_once_when_done() {
        let _turn = lock(&TEST_TURN);
        forget();
        focus::set(None);
        let (_t, s) = vault();
        let (backlog, mine, deep, folder);
        {
            let c = s.db();
            folder = library::create_folder(&c, None, "Trip").unwrap();
            let sub = library::create_folder(&c, Some(folder), "Day 1").unwrap();
            backlog = (0..20).map(|_| add(&c, None)).collect::<Vec<_>>();
            mine = (0..3).map(|_| add(&c, Some(folder))).collect::<Vec<_>>();
            deep = add(&c, Some(sub));
            assert_eq!(ask(&c, &ScanRequest { all: true, ..Default::default() }).unwrap(), 24);
            assert_eq!(order_of(&c)[0], backlog[0], "everything: nothing is first");
            assert!(everything());
            // One folder of it: its items (and its subfolders') come before the other 20.
            assert_eq!(ask(&c, &ScanRequest { folder: Some(folder), ..Default::default() }).unwrap(), 4);
            let want: Vec<i64> = mine.iter().copied().chain([deep]).collect();
            assert_eq!(order_of(&c)[..4], want[..]);
        }
        let st = state(&s, Allowed::default(), false).unwrap();
        assert_eq!((st.waiting, st.asked, st.asked_left, st.folders.clone(), st.single_items), (24, 4, 4, vec![folder], false));
        assert!(ended(&s).unwrap().is_none());
        // A restart: still first.
        {
            let c = s.db();
            forget();
            assert_eq!(order_of(&c)[0], backlog[0]);
            load(&c).unwrap();
            assert_eq!(order_of(&c)[0], mine[0]);
        }
        // Scanned one by one; one can't be read.
        for (i, id) in mine.iter().chain([&deep]).enumerate() {
            let c = s.db();
            if i == 1 {
                faces::failed(&c, *id, faces::ARCFACE).unwrap();
                note(None);
            } else {
                faces::save(&c, *id, &[], faces::ARCFACE).unwrap();
                note(Some(i));
            }
        }
        let st = state(&s, Allowed::default(), false).unwrap();
        assert_eq!((st.waiting, st.asked_left, st.done, st.faces, st.failed), (20, 0, 4, 5, 1));
        let f = ended(&s).unwrap().expect("the folder is done");
        assert_eq!((f.asked, f.items, f.faces, f.failed, f.waiting, f.folders.clone()), (true, 4, 5, 1, 20, vec![folder]));
        assert!(line(&f).contains("4 items · 5 faces · 1 couldn't be read"), "{}", line(&f));
        assert!(ended(&s).unwrap().is_none(), "told once");
        assert_eq!((asked_sql(), everything()), (String::new(), false), "(a restart ended \"everything\")");
        EVERYTHING.store(true, Ordering::SeqCst);
        assert!(take_found() && !take_found());
        // The rest goes on, counted on its own; then that is done too.
        for id in &backlog {
            faces::save(&s.db(), *id, &[], faces::ARCFACE).unwrap();
            note(Some(0));
        }
        assert!(everything(), "until all of it is done");
        let f = ended(&s).unwrap().expect("everything is done");
        assert!(!everything());
        assert_eq!((f.asked, f.items, f.waiting), (false, 20, 0));
        let kept: i64 = s.db().query_row("SELECT COUNT(*) FROM settings WHERE key = ?", [KEY], |r| r.get(0)).unwrap();
        assert_eq!(kept, 0);
        forget();
    }

    #[test]
    fn two_requests_are_counted_together_and_unreadable_ones_get_another_try() {
        let _turn = lock(&TEST_TURN);
        forget();
        focus::set(None);
        let (_t, s) = vault();
        let c = s.db();
        let f = library::create_folder(&c, None, "A").unwrap();
        let in_f = [add(&c, Some(f)), add(&c, Some(f)), add(&c, Some(f))];
        let (x, y) = (add(&c, None), add(&c, None));
        faces::failed(&c, in_f[0], faces::ARCFACE).unwrap();
        faces::save(&c, in_f[1], &[], faces::ARCFACE).unwrap();
        // Scanned already: left alone. Couldn't be read: tried again, as you asked for this folder.
        assert_eq!(ask(&c, &ScanRequest { folder: Some(f), ..Default::default() }).unwrap(), 2);
        faces::save(&c, in_f[0], &[], faces::ARCFACE).unwrap();
        assert_eq!(ask(&c, &ScanRequest { ids: vec![x, y], ..Default::default() }).unwrap(), 2);
        let first = lock(&FIRST).first.clone();
        assert_eq!((first.total, first.folders, first.ids), (4, vec![f], vec![x, y]), "1 done + 1 left + 2 new");
        // Stop: nothing is first any more, nothing is kept.
        assert_eq!(faces::stop(&c).unwrap(), 3);
        stopped(&c).unwrap();
        assert_eq!(asked_sql(), "");
        load(&c).unwrap();
        assert_eq!(asked_sql(), "");
        drop(c);
        assert!(ended(&s).unwrap().is_none());
        forget();
    }

    #[test]
    fn newcomers_are_queued_once_and_a_first_time_backlog_too() {
        let _turn = lock(&TEST_TURN);
        forget();
        focus::set(None);
        let (_t, s) = vault();
        let mut new = Newcomers::default();
        assert_eq!(new.queue(&s).unwrap(), 0);
        let old: Vec<i64> = (0..Newcomers::PART * 2 + 5).map(|_| add(&s.db(), None)).collect();
        assert_eq!(new.queue(&s).unwrap(), 0, "face search isn't in use");
        assert_eq!(new.queue(&s).unwrap(), 0);
        // The first scan by hand: from now on it is, and the rest follows, after what you asked for.
        ask(&s.db(), &ScanRequest { ids: vec![old[7]], ..Default::default() }).unwrap();
        assert_eq!(new.queue(&s).unwrap(), old.len() - 1);
        assert_eq!(order_of(&s.db())[0], old[7]);
        assert_eq!(new.queue(&s).unwrap(), 0);
        // One picture from the phone.
        let one = add(&s.db(), None);
        assert_eq!(new.queue(&s).unwrap(), 1);
        // Deleted for good, and another one with the same number.
        s.db().execute("DELETE FROM media WHERE id = ?", [one]).unwrap();
        assert_eq!(new.queue(&s).unwrap(), 0);
        assert_eq!(add(&s.db(), None), one);
        assert_eq!(new.queue(&s).unwrap(), 1);
        // Stopped: looking through all of them again (the next unlock) changes nothing.
        faces::stop(&s.db()).unwrap();
        stopped(&s.db()).unwrap();
        faces::save(&s.db(), old[0], &[], faces::ARCFACE).unwrap();
        look_again();
        assert_eq!(new.queue(&s).unwrap(), 0);
        assert_eq!(Newcomers::default().queue(&s).unwrap(), 0);
        forget();
    }

    #[test]
    fn what_you_ask_for_now_keeps_its_place_in_a_full_list() {
        assert_eq!(joined(&[9, 3, 9], &[1, 3, 2], 10), vec![1, 2, 3, 9]);
        // The old list is full: the new ones (high numbers) are first all the same.
        assert_eq!(joined(&[500, 501], &(1..=10).collect::<Vec<_>>(), 10), vec![1, 2, 3, 4, 5, 6, 7, 8, 500, 501]);
        assert_eq!(joined(&(1..=30).collect::<Vec<_>>(), &[99], 10).len(), 10);
    }

    #[test]
    fn asking_at_the_very_end_of_a_scan_is_not_forgotten() {
        let _turn = lock(&TEST_TURN);
        forget();
        focus::set(None);
        let (_t, s) = vault();
        let ids: Vec<i64> = (0..300).map(|_| add(&s.db(), None)).collect();
        for two in ids.chunks(2) {
            forget();
            let of = |id: i64| ScanRequest { ids: vec![id], ..Default::default() };
            {
                let c = s.db();
                ask(&c, &of(two[0])).unwrap();
                faces::save(&c, two[0], &[], faces::ARCFACE).unwrap();
                note(Some(0));
            }
            let start = std::sync::Barrier::new(2);
            std::thread::scope(|sc| {
                sc.spawn(|| {
                    start.wait();
                    ended(&s).unwrap();
                });
                sc.spawn(|| {
                    start.wait();
                    ask(&s.db(), &of(two[1])).unwrap();
                });
            });
            let first = lock(&FIRST).first.clone();
            assert!(first.ids.contains(&two[1]) && first.total >= 1, "{first:?}");
            faces::save(&s.db(), two[1], &[], faces::ARCFACE).unwrap();
        }
        forget();
    }

    #[test]
    fn a_picture_on_screen_without_a_thumbnail_is_the_most_urgent() {
        let _turn = lock(&TEST_TURN);
        forget();
        focus::set(None);
        assert_eq!(urgency_sql(), "2");
        let (_t, s) = vault();
        let c = s.db();
        let (a, b, d) = (add(&c, None), add(&c, None), add(&c, None));
        c.execute("UPDATE media SET thumb_object_id = NULL WHERE id = ?", [a]).unwrap();
        ask(&c, &ScanRequest { ids: vec![b], ..Default::default() }).unwrap();
        focus::set(Some(focus::Focus { folder: None, in_folder: false, ids: vec![a, d] }));
        let sql = format!("SELECT {} FROM media WHERE id = ?", urgency_sql());
        let of = |id: i64| work_of(c.query_row(&sql, [id], |r| r.get(0)).unwrap());
        assert_eq!((of(a), of(b), of(d)), (Work::OnScreen, Work::Asked, Work::Quiet));
        focus::set(None);
        drop(c);
        forget();
    }

    #[test]
    fn why_it_waits() {
        let free = Allowed::default();
        let video = Using { video: true, ..Default::default() };
        let hands = Using { hands: true, ..Default::default() };
        assert_eq!(hold(free, Using::default(), false, 10, 0), None);
        assert_eq!(hold(Allowed { paused: true, ..free }, video, true, 10, 0), Some("paused"));
        assert_eq!(hold(Allowed { paused: true, ..free }, video, false, 0, 0), None, "nothing waits: nothing to say");
        assert_eq!(hold(free, Using { paused: true, ..Default::default() }, false, 10, 3), Some("pausedAll"));
        let away = Allowed { asked_only: true, ..free };
        assert_eq!(hold(away, Using::default(), false, 10, 0), Some("away"));
        assert_eq!(hold(away, Using::default(), false, 10, 3), None, "what you asked for runs at once");
        assert_eq!((hold(free, hands, false, 10, 0), hold(free, hands, false, 10, 3)), (Some("hands"), None));
        assert_eq!(hold(free, video, false, 10, 3), Some("video"));
        assert_eq!((hold(free, video, true, 10, 3), hold(away, hands, true, 10, 3)), (Some("card"), Some("card")), "3D is being prepared");
        assert_eq!(hold(free, hands, true, 0, 0), None);
    }

    #[test]
    fn the_time_left_goes_by_the_work_done() {
        let p = |items: i64, secs: u64| Part { items, worked: Duration::from_secs(secs), ..NOTHING };
        assert_eq!(seconds_left(&p(100, 50), 1000), Some(500));
        assert_eq!(seconds_left(&p(3, 50), 1000), None, "too early to say");
        assert_eq!(seconds_left(&p(100, 50), 0), None);
    }
}
