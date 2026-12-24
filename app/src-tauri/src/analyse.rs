//! The native analysis pass: "decode once, use it for everything".
//!
//! Each picture the app can read itself (JPEG, PNG, WebP, GIF: picture.rs)
//! is decrypted and decoded once, in memory, and from those pixels come its
//! thumbnail and its faces (faceid.rs, with the faces pack). The look-alike
//! fingerprint of every item (videos too) is made from its stored
//! thumbnail, as the window made it. Nothing decrypted is ever written anywhere.
//!
//! It runs in the background while a vault is open (started by the window),
//! on low-priority threads (all cores but one), and can be stopped at any
//! time. Each step keeps its own state in the library (thumb_object_id,
//! phash_state, faces_state), so a step that fails is retried or
//! marked exactly as before. What it can't do (videos, other picture
//! formats, a missing faces pack) the window's loops still do; while this runs
//! they leave the rest to it (`window_*` below), so nothing is done twice.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};
use vault_core::{ObjectId, ObjectKind};
use zeroize::Zeroizing;

use crate::library::R;
use crate::picture;
use crate::session::Session;
use crate::userbusy::{self, Work};
use crate::{faceid, faces, facescan, focus, similar};

/// Items looked at per round.
const ROUND: i64 = 16;
const KINDS: &str = "('image', 'gif', 'video')";

use crate::util::sql_err as e;

// ---- what runs ----------------------------------------------------------------------------

/// What the window asked for.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Options {
    /// People → "Pause scanning".
    #[serde(default)]
    pub faces_paused: bool,
    /// Faces nobody asked for only while nobody is at the computer.
    #[serde(default)]
    pub faces_away: bool,
}

struct Runner {
    session: Arc<Session>,
    stop: Arc<AtomicBool>,
}

static RUNNER: Mutex<Option<Runner>> = Mutex::new(None);
static OPTIONS: Mutex<Options> = Mutex::new(Options { faces_paused: false, faces_away: false });
static WAKE: crate::util::Wake = crate::util::Wake::new();
/// Pictures this pass couldn't decode (left to the window until the app restarts).
static NOT_HERE: Mutex<BTreeSet<i64>> = Mutex::new(BTreeSet::new());
static BUSY: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
struct Counts {
    items: AtomicU64,
    thumbs: AtomicU64,
    prints: AtomicU64,
    faces: AtomicU64,
}
static DONE: Counts = Counts {
    items: AtomicU64::new(0),
    thumbs: AtomicU64::new(0),
    prints: AtomicU64::new(0),
    faces: AtomicU64::new(0),
};

fn running() -> bool {
    RUNNER.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|r| !r.stop.load(Ordering::SeqCst) && !r.session.is_closed())
}

/// Which steps can be done here right now.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Caps {
    pub faces: bool,
    /// Only the faces you asked for ("only when I'm away", and you are there).
    pub asked_only: bool,
}

/// What the settings allow the face scan now.
fn allowed() -> facescan::Allowed {
    let o = *OPTIONS.lock().unwrap_or_else(|e| e.into_inner());
    facescan::Allowed { paused: o.faces_paused, asked_only: o.faces_away && !facescan::everything() && !userbusy::away() }
}

fn caps() -> Caps {
    let a = allowed();
    Caps { faces: !a.paused && faceid::info().available, asked_only: a.asked_only }
}

/// `here_sql` as last made (made again only when NOT_HERE changes, so the
/// queries using it keep the same text and stay prepared).
static HERE_SQL: Mutex<Option<String>> = Mutex::new(None);

/// SQL: a picture this pass decodes itself.
fn here_sql() -> String {
    let mut kept = HERE_SQL.lock().unwrap_or_else(|x| x.into_inner());
    if let Some(s) = kept.as_ref() {
        return s.clone();
    }
    let exts = picture::NATIVE_EXTS.iter().map(|x| format!("'{x}'")).collect::<Vec<_>>().join(", ");
    let not: Vec<i64> = NOT_HERE.lock().unwrap_or_else(|x| x.into_inner()).iter().copied().collect();
    let skip = if not.is_empty() { String::new() } else { format!(" AND id NOT IN ({})", crate::util::id_list(&not)) };
    let sql = format!("(kind IN ('image', 'gif') AND lower(IFNULL(ext, '')) IN ({exts}){skip})");
    *kept = Some(sql.clone());
    sql
}

/// Everything that couldn't be decoded is tried here again (another vault, or locked).
fn forget_not_here() {
    NOT_HERE.lock().unwrap_or_else(|x| x.into_inner()).clear();
    *HERE_SQL.lock().unwrap_or_else(|x| x.into_inner()) = None;
}

// ---- what the window's loops leave to this pass ----------------------------------------------

/// Thumbnails: extra SQL for `thumbs_needed` (" AND NOT (…)" while this runs).
pub fn window_thumbs_sql() -> String {
    if running() { format!(" AND NOT {}", here_sql()) } else { String::new() }
}

/// Fingerprints are all made here while this runs.
pub fn window_skips_prints() -> bool {
    running()
}

/// The window's part of the face scan queue (" AND NOT (…)" while this runs with the faces pack).
fn window_faces_sql() -> String {
    if running() && faceid::info().available { format!(" AND NOT {}", here_sql()) } else { String::new() }
}

/// How many items the window still has to scan for faces.
pub fn window_faces_left(conn: &Connection) -> R<i64> {
    conn.prepare_cached(&format!(
        "SELECT COUNT(*) FROM media INDEXED BY media_faces_queued WHERE faces_state = 2 AND deleted_at IS NULL{}{}",
        faces::waits_sql(),
        window_faces_sql()
    ))
    .map_err(e)?
    .query_row([], |r| r.get(0))
    .map_err(e)
}

/// Faces still for the window (videos, pictures only it can read). Nothing
/// while the scan is paused or waits for you to be away.
pub fn window_faces(conn: &Connection, limit: i64) -> R<Vec<faces::ScanTask>> {
    if !(running() && faceid::info().available) {
        return faces::needed(conn, limit);
    }
    let a = allowed();
    let asked = facescan::asked_sql();
    if a.paused || (a.asked_only && asked.is_empty()) {
        return Ok(Vec::new());
    }
    let only = if a.asked_only { format!(" AND {asked}") } else { String::new() };
    conn.prepare_cached(&format!(
        "SELECT id, kind, duration_ms FROM media WHERE faces_state = 2 AND deleted_at IS NULL{}{}{only} ORDER BY {}id LIMIT ?",
        faces::waits_sql(),
        window_faces_sql(),
        facescan::order()
    ))
    .map_err(e)?
    .query_map([limit], |r| Ok(faces::ScanTask { id: r.get(0)?, kind: r.get(1)?, duration_ms: r.get(2)? }))
    .map_err(e)?
    .collect::<rusqlite::Result<Vec<_>>>()
    .map_err(e)
}

// ---- choosing the work ----------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Task {
    id: i64,
    object: String,
    thumb: Option<String>,
    make_thumb: bool,
    print: bool,
    faces: bool,
    /// A still picture (its thumbnail shows all of it).
    still: bool,
    /// Who waits for it.
    work: Work,
}

/// The ids with something to do here: one part per step, each reading only
/// the items waiting for that step (the partial indexes in db.rs, "speed
/// indexes"), instead of one big OR that has to look at every item.
/// ?1 = faces on.
fn todo_sql(here: &str, asked_only: bool) -> String {
    let off = faces_where(asked_only);
    format!(
        "SELECT id AS qid FROM media WHERE thumb_object_id IS NULL AND {here} \
         UNION SELECT id FROM media WHERE phash_state = 0 AND IFNULL(thumb_object_id, '') <> '' AND deleted_at IS NULL AND kind IN {KINDS} \
         UNION SELECT id FROM media WHERE ?1 AND faces_state = 2 AND deleted_at IS NULL AND {here}{off}"
    )
}

/// Faces: not in folders where face search is off, and only what you asked for if so.
fn faces_where(asked_only: bool) -> String {
    let asked = if asked_only { facescan::asked_sql() } else { String::new() };
    match (asked_only, asked.is_empty()) {
        (false, _) => faces::waits_sql(),
        (true, true) => " AND 0".into(),
        (true, false) => format!("{} AND {asked}", faces::waits_sql()),
    }
}

fn select_sql(only: Option<&[i64]>, asked_only: bool) -> String {
    let here = here_sql();
    let off = faces_where(asked_only);
    let urgency = facescan::urgency_sql();
    let ids = only.map(|ids| format!(" WHERE m.id IN ({})", crate::util::id_list(ids))).unwrap_or_default();
    // The waiting ids first (CROSS JOIN keeps them first), then their rows.
    format!(
        "SELECT m.id, m.object_id, m.thumb_object_id, \
           (m.thumb_object_id IS NULL AND {here}), \
           (m.phash_state = 0 AND m.deleted_at IS NULL AND m.kind IN {KINDS}), \
           (?1 AND m.faces_state = 2 AND m.deleted_at IS NULL AND {here}{off}), \
           m.kind = 'image', {urgency} \
         FROM ({}) AS q CROSS JOIN media AS m ON m.id = q.qid{ids} ORDER BY {}m.id DESC LIMIT ?2",
        todo_sql(&here, asked_only),
        facescan::order()
    )
}

fn select(conn: &Connection, caps: Caps, limit: i64, only: Option<&[i64]>) -> R<Vec<Task>> {
    // The text only changes with what is on screen, so the prepared query is kept.
    conn.prepare_cached(&select_sql(only, caps.asked_only))
        .map_err(e)?
        .query_map(params![caps.faces, limit], |r| {
            Ok(Task {
                id: r.get(0)?,
                object: r.get(1)?,
                thumb: r.get(2)?,
                make_thumb: r.get(3)?,
                print: r.get(4)?,
                faces: r.get(5)?,
                still: r.get(6)?,
                work: facescan::work_of(r.get(7)?),
            })
        })
        .map_err(e)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(e)
}

/// How many items still have something to be done here.
fn left(conn: &Connection, caps: Caps) -> R<i64> {
    conn.prepare_cached(&format!("SELECT COUNT(*) FROM ({})", todo_sql(&here_sql(), caps.asked_only)))
        .map_err(e)?
        .query_row(params![caps.faces], |r| r.get(0))
        .map_err(e)
}

// ---- one item ---------------------------------------------------------------------------------

fn read(s: &Session, kind: ObjectKind, hex: &str) -> Result<Zeroizing<Vec<u8>>, String> {
    let id = ObjectId::from_hex(hex).map_err(|e| e.to_string())?;
    s.vault().read_object(kind, &id).map_err(|e| e.to_string())
}

/// What happened, for the self-test.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemReport {
    pub id: i64,
    pub thumb: bool,
    pub print: Option<String>,
    pub faces: Option<usize>,
    pub left_to_window: bool,
    pub ms: u64,
}

fn not_here(id: i64) {
    if NOT_HERE.lock().unwrap_or_else(|x| x.into_inner()).insert(id) {
        *HERE_SQL.lock().unwrap_or_else(|x| x.into_inner()) = None;
    }
}

/// These are tried here again (their thumbnails are wanted new).
pub(crate) fn try_again(ids: &[i64]) {
    let mut g = NOT_HERE.lock().unwrap_or_else(|x| x.into_inner());
    let before = g.len();
    g.retain(|id| !ids.contains(id));
    if g.len() != before {
        drop(g);
        *HERE_SQL.lock().unwrap_or_else(|x| x.into_inner()) = None;
    }
}

/// A thumbnail made here. (At the ordinary priority: the window's thumbnails
/// and previews go into the same pack file, one after another.)
fn store_made(s: &Session, id: i64, webp: &[u8], pic: &picture::Rgb) -> Result<(), String> {
    let _fast = full_speed();
    crate::cmd_media::store_thumb(s, id, webp, Some(pic.w as i64), Some(pic.h as i64), None, false)
}

/// The faces of one item (none is an answer too), stored and counted.
fn store_faces(s: &Session, id: i64, found: &[faces::FaceIn]) -> usize {
    let db = s.db();
    let n = faces::save(&db, id, found, faces::ARCFACE).unwrap_or(0);
    facescan::note(Some(n));
    drop(db);
    s.mark_dirty_bg();
    DONE.faces.fetch_add(1, Ordering::Relaxed);
    n
}

/// Its faces couldn't be looked for: marked, counted, not tried again by itself.
fn faces_unreadable(s: &Session, id: i64) {
    let db = s.db();
    let _ = faces::failed(&db, id, faces::ARCFACE);
    facescan::note(None);
    drop(db);
    s.mark_dirty_bg();
    DONE.faces.fetch_add(1, Ordering::Relaxed);
}

/// A quick look at the stored thumbnail: the face finder never sees more than
/// 640 px of a picture anyway, and that is what a thumbnail is. Nothing like a
/// face in it: the picture itself needn't be read and decoded at all. Only
/// where finding faces is quick (the graphics card), and only with a
/// full-size thumbnail. Returns the thumbnail, and whether there may be faces.
fn look_at_thumb(s: &Session, t: &Task) -> Option<(Zeroizing<Vec<u8>>, bool)> {
    if !t.still || !faceid::on_card() {
        return None;
    }
    let bytes = read(s, ObjectKind::Thumbnail, t.thumb.as_deref().filter(|h| !h.is_empty())?).ok()?;
    let th = picture::decode(&bytes).ok().filter(full_size)?;
    let (rgba, w, h) = picture::faces_input(&th);
    let may = faceid::may_have_faces(&rgba, w, h).ok()?;
    Some((bytes, may))
}

/// As big as thumbnails are made now (older or small ones show too little).
fn full_size(th: &picture::Rgb) -> bool {
    th.w.max(th.h) >= picture::THUMB_MAX
}

/// One item, and nothing it does can end the whole pass: if its picture makes
/// the app's code crash, it is marked as unreadable and the next one comes.
fn work(s: &Session, t: &Task, caps: Caps, emit: &dyn Fn(i64)) -> ItemReport {
    guarded(s, t, caps, || work_on(s, t, caps, emit))
}

fn guarded(s: &Session, t: &Task, caps: Caps, f: impl FnOnce() -> ItemReport) -> ItemReport {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|_| {
        crate::diaglog::note(&format!(
            "analysis: one item crashed and was marked as unreadable (thumbnail {}, fingerprint {}, faces {})",
            t.make_thumb, t.print, t.faces
        ));
        if t.make_thumb {
            not_here(t.id); // the window tries, and marks it when it can't either
        } else if t.faces && caps.faces && faces::waiting(&s.db(), &[t.id]).is_ok_and(|w| !w.is_empty()) {
            // (Its faces may be stored already, and something after that crashed.)
            faces_unreadable(s, t.id);
        }
        if t.print {
            let _ = similar::failed(&s.db(), t.id);
            s.mark_dirty_bg();
        }
        DONE.items.fetch_add(1, Ordering::Relaxed);
        ItemReport { id: t.id, left_to_window: t.make_thumb, ..Default::default() }
    })
}

/// Everything for one item.
fn work_on(s: &Session, t: &Task, caps: Caps, emit: &dyn Fn(i64)) -> ItemReport {
    let start = Instant::now();
    let mut rep = ItemReport { id: t.id, ..Default::default() };
    let mut thumb_bytes: Option<Zeroizing<Vec<u8>>> = None;
    let mut thumb_id = t.thumb.clone();
    let mut print = t.print;
    let mut scan = t.faces && caps.faces;
    if scan
        && !t.make_thumb
        && let Some((bytes, may)) = look_at_thumb(s, t)
    {
        thumb_bytes = Some(bytes);
        if !may {
            scan = false;
            rep.faces = Some(store_faces(s, t.id, &[]));
        }
    }
    if t.make_thumb || scan {
        match read(s, ObjectKind::Media, &t.object).and_then(|b| picture::decode(&b)) {
            Err(_) => {
                not_here(t.id);
                rep.left_to_window = true;
            }
            Ok(pic) => {
                if t.make_thumb {
                    match picture::thumbnail(&pic) {
                        Ok((_, webp)) => match store_made(s, t.id, &webp, &pic) {
                            Ok(()) => {
                                DONE.thumbs.fetch_add(1, Ordering::Relaxed);
                                rep.thumb = true;
                                emit(t.id);
                                thumb_bytes = Some(webp);
                                thumb_id = Some("new".into());
                                // A new thumbnail: its fingerprint is made again.
                                let db = s.db();
                                if let Ok(p) = db.query_row(
                                    &format!("SELECT phash_state = 0 AND deleted_at IS NULL AND kind IN {KINDS} FROM media WHERE id = ?"),
                                    [t.id],
                                    |r| r.get::<_, bool>(0),
                                ) {
                                    print = p;
                                }
                            }
                            Err(_) => {
                                not_here(t.id);
                                rep.left_to_window = true;
                            }
                        },
                        Err(_) => {
                            not_here(t.id);
                            rep.left_to_window = true;
                        }
                    }
                }
                if scan {
                    let (rgba, w, h) = picture::faces_input(&pic);
                    drop(pic);
                    match faceid::faces_in(&rgba, w, h, 0) {
                        Ok(found) => rep.faces = Some(store_faces(s, t.id, &found)),
                        // The model itself failing: left as it is (scanned when it works again).
                        Err(_) if !faceid::info().available => {}
                        Err(_) => faces_unreadable(s, t.id),
                    }
                }
            }
        }
    }
    if print {
        let thumb = match (&thumb_bytes, thumb_id.as_deref()) {
            (Some(j), _) => picture::decode(j),
            (None, Some(hex)) if !hex.is_empty() => read(s, ObjectKind::Thumbnail, hex).and_then(|b| picture::decode(&b)),
            _ => Err("no thumbnail".into()),
        };
        match thumb {
            Ok(th) => {
                let (hash, sharp) = picture::fingerprint(&th);
                let _ = similar::save(&s.db(), t.id, &hash, sharp);
                s.mark_dirty_bg();
                DONE.prints.fetch_add(1, Ordering::Relaxed);
                rep.print = Some(hash);
            }
            Err(_) => {
                // An empty thumbnail (the window couldn't make one) isn't fingerprinted at all.
                if thumb_id.as_deref().is_some_and(|h| !h.is_empty()) {
                    let _ = similar::failed(&s.db(), t.id);
                    s.mark_dirty_bg();
                }
            }
        }
    }
    DONE.items.fetch_add(1, Ordering::Relaxed);
    rep.ms = start.elapsed().as_millis() as u64;
    rep
}

/// How this thread runs: whether it is a polite one, and how many things it
/// holds now for which it runs at the ordinary priority (see [`full_speed`]).
#[derive(Clone, Copy)]
struct Pace {
    polite: bool,
    full: u32,
}

thread_local! {
    static PACE: Cell<Pace> = const { Cell::new(Pace { polite: false, full: 0 }) };
}

/// Background threads are polite: lower priority (and on Windows lower disk priority too).
pub(crate) fn polite_thread() {
    let p = PACE.get();
    PACE.set(Pace { polite: true, ..p });
    if !p.polite && p.full == 0 {
        in_background(true);
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: whether this thread is in background mode now.
    pub(crate) static BACKGROUND: Cell<bool> = const { Cell::new(false) };
}

/// Windows' background mode for this thread, on or off.
fn in_background(on: bool) {
    #[cfg(windows)]
    // SAFETY: only changes the calling thread's own scheduling priority.
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN, THREAD_MODE_BACKGROUND_END};
        SetThreadPriority(GetCurrentThread(), if on { THREAD_MODE_BACKGROUND_BEGIN } else { THREAD_MODE_BACKGROUND_END });
    }
    #[cfg(test)]
    BACKGROUND.set(on);
    #[cfg(not(any(windows, test)))]
    let _ = on;
}

/// The ordinary priority until this is dropped (nothing changes for a thread
/// that isn't polite): a polite thread that has the graphics card, the library
/// or a lock the window needs would let everybody else wait for it, for
/// seconds when the processor is busy. Counted, so one may be kept while
/// others come and go, in any order.
pub(crate) struct FullSpeed {
    /// It belongs to the thread that asked for it.
    _here: PhantomData<*const ()>,
}

pub(crate) fn full_speed() -> FullSpeed {
    let p = PACE.get();
    PACE.set(Pace { full: p.full + 1, ..p });
    if p.polite && p.full == 0 {
        in_background(false);
    }
    FullSpeed { _here: PhantomData }
}

impl Drop for FullSpeed {
    fn drop(&mut self) {
        let p = PACE.get();
        PACE.set(Pace { full: p.full - 1, ..p });
        if p.polite && p.full == 1 {
            in_background(true);
        }
    }
}

fn workers() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).saturating_sub(1).clamp(1, 6)
}

/// One round: the tasks on all cores but one (fewer while a video plays). What
/// is on screen never waits; the rest steps aside while you use the window.
/// `done`: called after every item.
fn process(s: &Session, tasks: &[Task], caps: Caps, stop: &AtomicBool, emit: &(dyn Fn(i64) + Sync), done: &(dyn Fn() + Sync)) -> Vec<ItemReport> {
    let next = AtomicUsize::new(0);
    let reports: Mutex<Vec<ItemReport>> = Mutex::new(Vec::new());
    let shown = focus::changes();
    let halted = || stop.load(Ordering::SeqCst) || s.is_closed();
    let most_urgent = tasks.iter().map(|t| t.work).min().unwrap_or(Work::Quiet);
    let n = userbusy::now().workers(most_urgent, workers()).clamp(1, tasks.len().max(1));
    std::thread::scope(|sc| {
        for _ in 0..n {
            sc.spawn(|| {
                polite_thread();
                loop {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    let Some(t) = tasks.get(i) else { break };
                    // Waiting ends when something else is on screen: that comes first then.
                    if !userbusy::give_way_for(t.work, &|| halted() || focus::changes() != shown) || halted() {
                        break;
                    }
                    // (Paused meanwhile: the rest of it, without looking for faces.)
                    let caps = Caps { faces: caps.faces && !allowed().paused, ..caps };
                    let rep = work(s, t, caps, emit);
                    reports.lock().unwrap_or_else(|e| e.into_inner()).push(rep);
                    done();
                }
            });
        }
    });
    reports.into_inner().unwrap_or_else(|e| e.into_inner())
}

/// Naming sure faces compares everyone with everyone, and the scan stands
/// still meanwhile: at the end of a scan, and now and then during a long one.
struct Naming {
    wanted: bool,
    last: Instant,
    took: Duration,
}

/// During a scan at most this often (and never more than a tenth of the time).
const NAME_EVERY: Duration = Duration::from_secs(180);
/// With nothing left to scan at most this often (the window's part comes in one by one).
const NAME_REST: Duration = Duration::from_secs(20);

impl Naming {
    fn new() -> Self {
        Naming { wanted: false, last: Instant::now(), took: Duration::ZERO }
    }

    /// Time for it, in the middle of the work (`resting`: nothing to do right now)?
    fn due(&mut self, resting: bool) -> bool {
        self.wanted |= facescan::take_found();
        self.wanted && self.last.elapsed() >= if resting { NAME_REST } else { NAME_EVERY.max(self.took * 10) }
    }

    fn run(&mut self, s: &Session) {
        self.wanted |= facescan::take_found();
        if !std::mem::take(&mut self.wanted) {
            return;
        }
        let start = Instant::now();
        if faces::refresh(s).unwrap_or(0) > 0 {
            s.mark_dirty_bg();
        }
        self.took = start.elapsed();
        self.last = Instant::now();
        if self.took > Duration::from_secs(5) {
            crate::diaglog::note(&format!("faces: naming took {:.1} s", self.took.as_secs_f64()));
        }
    }
}

fn sleep_until_woken(ms: u64) {
    WAKE.sleep(ms);
}

/// How far the pass and the face scan are, for the window. Sent after every
/// round, so the window needn't keep asking.
fn tell(app: &AppHandle, s: &Session, fresh: bool) {
    if let Ok(st) = status(s, fresh) {
        *TOLD.lock().unwrap_or_else(|x| x.into_inner()) = Some(st.scan.clone());
        let _ = app.emit("analyse-status", st);
    }
}
/// The progress line as last sent.
static TOLD: Mutex<Option<facescan::State>> = Mutex::new(None);
/// The window's part of the scan reports through here too, about once a second.
static OFTEN: Mutex<Option<Instant>> = Mutex::new(None);

/// An item is done: say how far it is now.
fn tell_soon(app: &AppHandle, s: &Session) {
    {
        let mut last = OFTEN.lock().unwrap_or_else(|x| x.into_inner());
        if last.is_some_and(|t| t.elapsed() < Duration::from_millis(900)) {
            return;
        }
        *last = Some(Instant::now());
    }
    tell(app, s, false);
}

/// The window stored an item's faces. This pass says when the scan is done;
/// if it isn't there any more (it kept crashing), the window does all of the
/// work, and it is said here.
pub fn window_did_one(app: &AppHandle, s: &Session) {
    if s.is_closed() {
        return;
    }
    if !running() {
        finish_scan(app, s, &mut Naming::new());
    }
    tell_soon(app, s);
}

/// The scan (or the part you asked for) is done: name who is sure, write one
/// line down and tell the window what it found.
fn finish_scan(app: &AppHandle, s: &Session, naming: &mut Naming) {
    if let Ok(Some(done)) = facescan::ended(s) {
        naming.run(s);
        crate::diaglog::note(&facescan::line(&done));
        tell(app, s, true);
        let _ = app.emit("faces-scan-done", done);
    }
}

fn run_loop(app: &AppHandle, s: &Session, stop: &AtomicBool) {
    polite_thread();
    // New thumbnails go to the window in batches, at most about ten times a second.
    let pending: Mutex<(Vec<i64>, crate::throttle::Throttle)> = Mutex::new((Vec::new(), crate::throttle::Throttle::new()));
    let send = |force: bool| {
        let mut p = pending.lock().unwrap_or_else(|x| x.into_inner());
        if !p.0.is_empty() && p.1.ready(force) {
            let ids = std::mem::take(&mut p.0);
            let _ = app.emit("analyse-thumb", ids);
        }
    };
    let emit = |id: i64| {
        pending.lock().unwrap_or_else(|x| x.into_inner()).0.push(id);
        send(false);
    };
    let mut naming = Naming::new();
    let mut newcomers = facescan::Newcomers::default();
    let mut unmeasured = Vec::new();
    let mut idle = true;
    while !stop.load(Ordering::SeqCst) && !s.is_closed() {
        let c = caps();
        let tasks = select(&s.db(), c, ROUND, None).unwrap_or_default();
        // Whatever came in since (an import, the phone, a copy the app made) is scanned too.
        // (Not while the face scan is paused: it is looked at when that ends.)
        if tasks.is_empty() && c.faces && newcomers.queue(s).unwrap_or(0) > 0 {
            continue;
        }
        // Poor faces: faces found before they were measured, a few pictures
        // at a time when there's nothing else to do (names are kept).
        if tasks.is_empty() && c.faces && !c.asked_only && crate::poorfaces::measure_round(s, &here_sql(), &mut unmeasured) > 0 {
            naming.wanted = true; // auto-names of faces now known to be poor are taken back
            // (The window may have scanned the last one meanwhile: that is said now, not after all this.)
            finish_scan(app, s, &mut naming);
            continue;
        }
        if tasks.is_empty() {
            BUSY.store(false, Ordering::SeqCst);
            if !std::mem::replace(&mut idle, true) {
                let _ = note_count(s, c, true);
                tell(app, s, false);
            }
            finish_scan(app, s, &mut naming);
            if naming.due(true) {
                naming.run(s);
            }
            // What the line says may change by itself: you left, the pause ended, the window went on.
            if facescan::state(s, allowed(), false).ok() != *TOLD.lock().unwrap_or_else(|x| x.into_inner()) {
                tell(app, s, false);
            }
            sleep_until_woken(5000);
            continue;
        }
        BUSY.store(true, Ordering::SeqCst);
        // New work after a rest (an import): count what is left again.
        let woke = std::mem::replace(&mut idle, false);
        if woke {
            facescan::recount();
            tell(app, s, true);
        }
        process(s, &tasks, c, stop, &emit, &|| {
            if running() {
                tell_soon(app, s);
            }
        });
        send(true);
        tell(app, s, false);
        finish_scan(app, s, &mut naming);
        if naming.due(false) {
            naming.run(s);
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    BUSY.store(false, Ordering::SeqCst);
}

/// The pass on its own thread. If it ever crashes it starts again (a few
/// times); after that the window does the work, as it does without this pass.
fn run(app: AppHandle, s: Arc<Session>, stop: Arc<AtomicBool>) {
    // What you asked for last time still comes first.
    if !stop.load(Ordering::SeqCst) {
        let _ = facescan::load(&s.db());
    }
    for left in (0..4).rev() {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_loop(&app, &s, &stop))).is_ok() {
            return;
        }
        crate::diaglog::note(&format!("analysis: the background pass crashed{}", if left > 0 { ": started again" } else { "; the window goes on with the work" }));
        std::thread::sleep(Duration::from_secs(2));
    }
    stop.store(true, Ordering::SeqCst);
    BUSY.store(false, Ordering::SeqCst);
    // The window hears that it is alone now, and that the scan is done if it just was.
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if !s.is_closed() {
            finish_scan(&app, &s, &mut Naming::new());
            tell(&app, &s, true);
        }
    }));
}

/// Stop the pass (the vault locked): it ends after the item it is on.
pub fn stop() {
    if let Some(r) = RUNNER.lock().unwrap_or_else(|e| e.into_inner()).take() {
        r.stop.store(true, Ordering::SeqCst);
    }
    forget_not_here();
    *COUNTED.lock().unwrap_or_else(|x| x.into_inner()) = None;
    *TOLD.lock().unwrap_or_else(|x| x.into_inner()) = None;
    facescan::forget();
    kick();
}

pub fn kick() {
    WAKE.wake();
}

/// Start the pass for this session (or just take the new options).
pub fn start(app: AppHandle, s: Arc<Session>, opts: Options) {
    let before = std::mem::replace(&mut *OPTIONS.lock().unwrap_or_else(|e| e.into_inner()), opts);
    if opts.faces_away && !before.faces_away {
        facescan::not_everything();
    }
    let mut r = RUNNER.lock().unwrap_or_else(|e| e.into_inner());
    let same = r.as_ref().is_some_and(|r| Arc::ptr_eq(&r.session, &s) && !r.stop.load(Ordering::SeqCst));
    if !same {
        if let Some(old) = r.take() {
            old.stop.store(true, Ordering::SeqCst);
        }
        // Another vault: what couldn't be decoded there means nothing here.
        forget_not_here();
        *COUNTED.lock().unwrap_or_else(|x| x.into_inner()) = None;
        *TOLD.lock().unwrap_or_else(|x| x.into_inner()) = None;
        let stop = Arc::new(AtomicBool::new(false));
        *r = Some(Runner { session: s.clone(), stop: stop.clone() });
        for c in [&DONE.items, &DONE.thumbs, &DONE.prints, &DONE.faces] {
            c.store(0, Ordering::SeqCst);
        }
        let _ = std::thread::Builder::new().name("analyse".into()).spawn(move || run(app, s, stop));
    }
    drop(r);
    kick();
}

// ---- commands -------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalyseStatus {
    pub running: bool,
    /// Working right now (not waiting for new items).
    pub busy: bool,
    /// Items done since the pass started, and per step.
    pub done: u64,
    pub thumbs: u64,
    pub prints: u64,
    pub faces: u64,
    /// Items still with something to do here.
    pub left: i64,
    /// Faces are part of what is left.
    pub faces_left: i64,
    /// The whole face scan: this pass and the window's part together.
    pub scan: facescan::State,
}

/// What is left, as last counted: counting holds the library, so it is
/// done at most every `RECOUNT` (or when asked for a fresh count) and in
/// between worked out from the items done since.
struct Counted {
    at: Instant,
    caps: Caps,
    done: u64,
    faces_done: u64,
    left: i64,
    faces_left: i64,
}
static COUNTED: Mutex<Option<Counted>> = Mutex::new(None);
const RECOUNT: Duration = Duration::from_secs(30);

fn count_left(s: &Session, c: Caps) -> R<(i64, i64)> {
    let db = s.db();
    let left = left(&db, c)?;
    let faces_left = if c.faces {
        db.prepare_cached(&format!(
            "SELECT COUNT(*) FROM media INDEXED BY media_faces_queued WHERE faces_state = 2 AND deleted_at IS NULL{} AND {}",
            faces_where(c.asked_only),
            here_sql()
        ))
            .map_err(e)?
            .query_row([], |r| r.get(0))
            .map_err(e)?
    } else {
        0
    };
    Ok((left, faces_left))
}

/// Remember a count (`nothing_left`: the pass just found nothing to do, so nothing is counted).
fn note_count(s: &Session, c: Caps, nothing_left: bool) -> R<(i64, i64)> {
    let (left, faces_left) = if nothing_left { (0, 0) } else { count_left(s, c)? };
    *COUNTED.lock().unwrap_or_else(|x| x.into_inner()) = Some(Counted {
        at: Instant::now(),
        caps: c,
        done: DONE.items.load(Ordering::Relaxed),
        faces_done: DONE.faces.load(Ordering::Relaxed),
        left,
        faces_left,
    });
    Ok((left, faces_left))
}

/// `fresh`: count now (otherwise the last count, less what was done since,
/// unless it is older than `RECOUNT`).
fn status(s: &Session, fresh: bool) -> R<AnalyseStatus> {
    let c = caps();
    let (left, faces_left) = if !running() {
        (0, 0)
    } else {
        let kept = COUNTED.lock().unwrap_or_else(|x| x.into_inner()).as_ref().and_then(|k| {
            (!fresh && k.caps == c && k.at.elapsed() < RECOUNT).then(|| {
                let done = DONE.items.load(Ordering::Relaxed).saturating_sub(k.done) as i64;
                let faces = DONE.faces.load(Ordering::Relaxed).saturating_sub(k.faces_done) as i64;
                ((k.left - done).max(0), (k.faces_left - faces).max(0))
            })
        });
        match kept {
            Some(k) => k,
            None => note_count(s, c, false)?,
        }
    };
    Ok(AnalyseStatus {
        running: running(),
        busy: BUSY.load(Ordering::SeqCst),
        done: DONE.items.load(Ordering::Relaxed),
        thumbs: DONE.thumbs.load(Ordering::Relaxed),
        prints: DONE.prints.load(Ordering::Relaxed),
        faces: DONE.faces.load(Ordering::Relaxed),
        left,
        faces_left,
        scan: facescan::state(s, allowed(), fresh)?,
    })
}

/// Start (or update) the background pass while a vault is open.
#[tauri::command]
pub async fn analyse_start(app: AppHandle, state: State<'_, crate::Shared>, options: Options) -> Result<AnalyseStatus, String> {
    let s = crate::sess(&state)?;
    start(app, s.clone(), options);
    tauri::async_runtime::spawn_blocking(move || status(&s, true)).await.map_err(|e| e.to_string())?
}

/// The same as the "analyse-status" event sent after every round (the
/// window only asks now and then, in case it missed one). Cheap: what is
/// left was counted at most `RECOUNT` ago.
#[tauri::command]
pub async fn analyse_status(state: State<'_, crate::Shared>) -> Result<AnalyseStatus, String> {
    let s = crate::sess(&state)?;
    tauri::async_runtime::spawn_blocking(move || status(&s, false)).await.map_err(|e| e.to_string())?
}

/// New items (an import): look now instead of in a few seconds.
#[tauri::command]
pub fn analyse_kick() {
    kick();
}

/// Remake one thumbnail here (the "sharper thumbnails" job). False when the
/// window has to do it (a video, a picture only it can read).
#[tauri::command]
pub async fn analyse_thumb(state: State<'_, crate::Shared>, id: i64) -> Result<bool, String> {
    let s = crate::sess(&state)?;
    tauri::async_runtime::spawn_blocking(move || -> Result<bool, String> {
        let row: Option<(String, String, String)> = s
            .db()
            .query_row("SELECT kind, IFNULL(ext, ''), object_id FROM media WHERE id = ?", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .ok();
        let Some((kind, ext, object)) = row else { return Ok(false) };
        if !matches!(kind.as_str(), "image" | "gif") || !picture::native_ext(&ext) || NOT_HERE.lock().unwrap_or_else(|e| e.into_inner()).contains(&id) {
            return Ok(false);
        }
        let Ok(pic) = read(&s, ObjectKind::Media, &object).and_then(|b| picture::decode(&b)) else {
            not_here(id);
            return Ok(false);
        };
        let (_, webp) = picture::thumbnail(&pic)?;
        crate::cmd_media::store_thumb(&s, id, &webp, Some(pic.w as i64), Some(pic.h as i64), None, true)?;
        Ok(true)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The self-test: everything this pass does, now, for these items.
#[tauri::command]
pub async fn analyse_now(state: State<'_, crate::Shared>, ids: Vec<i64>) -> Result<Vec<ItemReport>, String> {
    let s = crate::sess(&state)?;
    tauri::async_runtime::spawn_blocking(move || -> Result<Vec<ItemReport>, String> {
        let c = Caps { faces: faceid::info().available, ..Default::default() };
        let tasks = select(&s.db(), c, ids.len().max(1) as i64, Some(&ids))?;
        let out = process(&s, &tasks, c, &AtomicBool::new(false), &|_| {}, &|| {});
        s.mark_dirty();
        Ok(out)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use vault_core::db;

    fn add(c: &Connection, kind: &str, ext: &str, thumb: Option<&str>) -> i64 {
        c.execute(
            "INSERT INTO media(object_id, kind, original_name, ext, size, sha256, imported_at, thumb_object_id) \
             VALUES (lower(hex(randomblob(16))), ?1, 'x', ?2, 1, 'h', 0, ?3)",
            params![kind, ext, thumb],
        )
        .unwrap();
        c.last_insert_rowid()
    }

    #[test]
    fn full_speed_ends_with_the_last_thing_that_needs_it() {
        // (A thread of its own: this one stays as it is.)
        std::thread::spawn(|| {
            let slow = || BACKGROUND.get();
            drop(full_speed());
            assert!(!slow(), "a thread that was never polite stays as it is");
            polite_thread();
            polite_thread();
            assert!(slow());
            {
                let _a = full_speed();
                assert!(!slow());
                drop(full_speed());
                assert!(!slow(), "one inside another");
            }
            assert!(slow());
            // Let go in another order than taken.
            let (a, b) = (full_speed(), full_speed());
            drop(a);
            assert!(!slow(), "the second one is still there");
            drop(b);
            assert!(slow());
            // It becomes polite while it holds something: from then on.
            let a = full_speed();
            polite_thread();
            assert!(!slow());
            drop(a);
            assert!(slow());
        })
        .join()
        .unwrap();
    }

    /// NOT_HERE and what comes first are shared: tests that use them take turns.
    use crate::facescan::TEST_TURN as TURN;

    #[test]
    fn one_decode_makes_the_thumbnail_and_fingerprint() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let t = tempfile::tempdir().unwrap();
        let s = crate::session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap().0;
        let img = image::RgbImage::from_fn(1200, 800, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, 90]));
        let mut jpg = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img).write_to(&mut jpg, image::ImageFormat::Jpeg).unwrap();
        let good = crate::import::add_bytes(&s, None, "photo.jpg", &jpg.into_inner()).unwrap();
        let bad = crate::import::add_bytes(&s, None, "broken.jpg", b"not really a jpeg at all").unwrap();
        let caps = Caps::default();
        let tasks = select(&s.db(), caps, 10, Some(&[good, bad])).unwrap();
        assert_eq!(tasks.len(), 2);
        let made = Mutex::new(Vec::new());
        let reps = process(&s, &tasks, caps, &AtomicBool::new(false), &|id| made.lock().unwrap_or_else(|e| e.into_inner()).push(id), &|| {});
        assert_eq!(made.into_inner().unwrap(), vec![good], "grids hear about the new thumbnail");
        let (thumb, w, h, ps): (String, i64, i64, i64) = s
            .db()
            .query_row("SELECT thumb_object_id, width, height, phash_state FROM media WHERE id = ?", [good], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap();
        assert_eq!((w, h, ps), (1200, 800, 1));
        let back = picture::decode(&read(&s, ObjectKind::Thumbnail, &thumb).unwrap()).unwrap();
        assert_eq!((back.w, back.h), (640, 427));
        let r = reps.iter().find(|r| r.id == good).unwrap();
        assert!(r.thumb && r.print.is_some() && !r.left_to_window);
        // The broken one is left to the window, which then sees it again.
        assert!(reps.iter().find(|r| r.id == bad).unwrap().left_to_window);
        let thumb_bad: Option<String> = s.db().query_row("SELECT thumb_object_id FROM media WHERE id = ?", [bad], |r| r.get(0)).unwrap();
        assert_eq!(thumb_bad, None);
        assert!(NOT_HERE.lock().unwrap_or_else(|e| e.into_inner()).contains(&bad));
        assert!(select(&s.db(), caps, 10, Some(&[bad])).unwrap().is_empty());
        forget_not_here();
        // Nothing left to do for the good one.
        assert!(select(&s.db(), caps, 10, Some(&[good])).unwrap().is_empty());
    }

    #[test]
    fn picks_what_it_can_do_and_leaves_the_rest() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let c = db::create_empty().unwrap();
        let jpg = add(&c, "image", "JPG", None);
        let heic = add(&c, "image", "heic", None);
        let vid = add(&c, "video", "mp4", None);
        let vid_thumb = add(&c, "video", "mp4", Some("aa"));
        let done = add(&c, "image", "png", Some("bb"));
        c.execute("UPDATE media SET phash_state = 1 WHERE id = ?", [done]).unwrap();
        let ids = |t: Vec<Task>| t.into_iter().map(|t| t.id).collect::<Vec<_>>();
        let none = Caps::default();
        // Thumbnails of pictures it reads, fingerprints of anything with a thumbnail; the done picture isn't picked.
        assert_eq!(ids(select(&c, none, 10, None).unwrap()), vec![vid_thumb, jpg]);
        let t = select(&c, none, 10, None).unwrap();
        assert!(t[1].make_thumb && t[0].print && !t[0].make_thumb);
        // Faces queued: only for pictures it reads.
        c.execute("UPDATE media SET faces_state = 2", []).unwrap();
        let both = Caps { faces: true, ..Default::default() };
        assert_eq!(ids(select(&c, both, 10, None).unwrap()), vec![done, vid_thumb, jpg]);
        assert_eq!(left(&c, both).unwrap(), 3);
        // A picture it couldn't decode goes to the window.
        not_here(jpg);
        assert_eq!(ids(select(&c, none, 10, None).unwrap()), vec![vid_thumb]);
        assert!(here_sql().contains(&jpg.to_string()));
        forget_not_here();
        let _ = (heic, vid);
        // Only some ids (the self-test).
        assert_eq!(ids(select(&c, both, 10, Some(&[jpg])).unwrap()), vec![jpg]);
    }

    /// The whole pass on real pictures (with the faces pack when MV_FACES is
    /// set), timed, written as JSON for comparing with the window's results:
    /// MV_NATIVE_PICS=<pictures> MV_NATIVE_OUT=<out.json>
    /// cargo test real_pass -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_pass() {
        let dir = std::env::var("MV_NATIVE_PICS").expect("MV_NATIVE_PICS");
        let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).collect();
        files.sort();
        let faces_on = faceid::info().available;
        let mut out = Vec::new();
        let (mut t_decode, mut t_thumb, mut t_print, mut t_faces, mut n) = (0u128, 0u128, 0u128, 0u128, 0);
        for p in &files {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            let bytes = std::fs::read(p).unwrap();
            let t = Instant::now();
            let pic = picture::decode(&bytes).unwrap();
            let d = t.elapsed();
            let t = Instant::now();
            let (thumb, jpeg) = picture::thumbnail(&pic).unwrap();
            let back = picture::decode(&jpeg).unwrap();
            let th = t.elapsed();
            let t = Instant::now();
            let (hash, sharp) = picture::fingerprint(&back);
            let pr = t.elapsed();
            let t = Instant::now();
            let nfaces = if faces_on {
                let (rgba, w, h) = picture::faces_input(&pic);
                faceid::faces_in(&rgba, w, h, 0).unwrap().len() as i64
            } else {
                -1
            };
            let fa = t.elapsed();
            eprintln!("{name:34} {}×{} decode {d:?} thumb {th:?} print {pr:?} faces {nfaces} in {fa:?}", pic.w, pic.h);
            t_decode += d.as_micros();
            t_thumb += th.as_micros();
            t_print += pr.as_micros();
            t_faces += fa.as_micros();
            n += 1;
            out.push(serde_json::json!({ "name": name, "w": pic.w, "h": pic.h, "tw": thumb.w, "th": thumb.h, "hash": hash, "sharp": sharp,
                "jpeg": hex::encode(&*jpeg), "faces": nfaces }));
        }
        let n = n.max(1) as u128;
        eprintln!(
            "per picture (ms): decode {:.1}, thumbnail {:.1}, fingerprint {:.1}, faces {:.1}",
            t_decode as f64 / n as f64 / 1000.0, t_thumb as f64 / n as f64 / 1000.0, t_print as f64 / n as f64 / 1000.0,
            t_faces as f64 / n as f64 / 1000.0
        );
        // The whole pass in a real vault: one decode, everything stored.
        {
            let t = tempfile::tempdir().unwrap();
            let s = crate::session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap().0;
            let ids: Vec<i64> = files
                .iter()
                .take(4)
                .map(|p| crate::import::add_bytes(&s, None, &p.file_name().unwrap().to_string_lossy(), &std::fs::read(p).unwrap()).unwrap())
                .collect();
            if faces_on {
                faces::queue(&s.db(), &faces::ScanRequest { ids: ids.clone(), folder: None, all: false, again: true }).unwrap();
            }
            let c = Caps { faces: faces_on, ..Default::default() };
            let t0 = Instant::now();
            let tasks = select(&s.db(), c, 10, Some(&ids)).unwrap();
            let reps = process(&s, &tasks, c, &AtomicBool::new(false), &|_| {}, &|| {});
            eprintln!("pass over {} pictures in a vault: {:?} ({:?})", ids.len(), t0.elapsed(), reps);
            for id in &ids {
                let (ps, fs): (i64, i64) = s
                    .db()
                    .query_row("SELECT phash_state, faces_state FROM media WHERE id = ?", [id], |r| Ok((r.get(0)?, r.get(1)?)))
                    .unwrap();
                assert_eq!(ps, 1, "item {id}");
                assert!(!faces_on || fs == 1, "faces of item {id}: {fs}");
            }
        }
        if let Ok(path) = std::env::var("MV_NATIVE_OUT") {
            std::fs::write(&path, serde_json::to_vec(&serde_json::json!({ "items": out })).unwrap()).unwrap();
        }
    }

    /// How SQLite runs a query, and that it never reads every item.
    pub(crate) fn assert_no_full_scan(c: &Connection, sql: &str, index: &str) {
        let mut st = c.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let args = vec![rusqlite::types::Value::Integer(1); st.parameter_count()];
        let plan: Vec<String> = st.query_map(rusqlite::params_from_iter(args), |r| r.get(3)).unwrap().collect::<rusqlite::Result<_>>().unwrap();
        let p = plan.join(" | ");
        assert!(p.contains(index), "{index} not used: {sql}\n{p}");
        for step in &plan {
            let whole = (step == "SCAN media" || step == "SCAN m" || step.starts_with("SCAN media ") || step.starts_with("SCAN m "))
                && !step.contains("INDEX");
            assert!(!whole, "reads every item: {step}\n{sql}\n{p}");
        }
    }

    #[test]
    fn the_queues_read_only_what_is_waiting() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let c = db::create_empty().unwrap();
        // Something on screen and a picture it couldn't read: the SQL still uses the indexes.
        crate::focus::set(Some(crate::focus::Focus { folder: Some(999_999), in_folder: true, ids: vec![999_998] }));
        not_here(999_997);
        let all = select_sql(None, false).replace("?3", "5");
        assert_no_full_scan(&c, &all, "media_need_thumb");
        for index in ["media_need_print", "media_faces_queued"] {
            assert_no_full_scan(&c, &all, index);
        }
        let left = format!("SELECT COUNT(*) FROM ({})", todo_sql(&here_sql(), false));
        assert_no_full_scan(&c, &left, "media_need_print");
        assert_no_full_scan(&c, &faces::needed_sql().replace('?', "5"), "media_faces_queued");
        assert_no_full_scan(&c, &crate::cmd_media::thumbs_needed_sql().replace('?', "5"), "media_need_thumb");
        assert_no_full_scan(&c, crate::sketch::BACKFILL_SQL, "media_need_sketch");
        assert_no_full_scan(&c, crate::meta::BACKFILL_SQL, "media_need_taken");
        crate::focus::set(None);
        forget_not_here();
    }

    fn vault_with(n: usize) -> (tempfile::TempDir, Session, Vec<i64>) {
        let t = tempfile::tempdir().unwrap();
        let s = crate::session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap().0;
        let ids = (0..n).map(|_| add(&s.db(), "image", "jpg", Some("aa"))).collect();
        (t, s, ids)
    }

    #[test]
    fn a_crash_in_one_picture_marks_it_and_the_others_go_on() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        facescan::forget();
        let (_t, s, ids) = vault_with(3);
        s.db().execute("UPDATE media SET faces_state = 2, phash_state = 1", []).unwrap();
        let caps = Caps { faces: true, ..Default::default() };
        let tasks = select(&s.db(), caps, 10, None).unwrap();
        assert_eq!(tasks.len(), 3);
        for t in &tasks {
            let rep = guarded(&s, t, caps, || {
                if t.id == ids[1] {
                    // Crashes while it holds the library, as a real one could.
                    let _held = s.db();
                    panic!("this picture crashes the decoder (expected in this test)");
                }
                ItemReport { id: t.id, faces: Some(store_faces(&s, t.id, &[])), ..Default::default() }
            });
            assert_eq!(rep.id, t.id);
        }
        let states: Vec<i64> = ids.iter().map(|id| s.db().query_row("SELECT faces_state FROM media WHERE id = ?", [id], |r| r.get(0)).unwrap()).collect();
        assert_eq!(states, vec![1, -1, 1], "only that one is unreadable, and it isn't picked again");
        assert!(select(&s.db(), caps, 10, None).unwrap().is_empty());
        facescan::forget();
    }

    #[test]
    fn a_crash_after_the_faces_were_stored_doesnt_lose_them() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        facescan::forget();
        let (_t, s, ids) = vault_with(1);
        s.db().execute("UPDATE media SET faces_state = 2", []).unwrap();
        let caps = Caps { faces: true, ..Default::default() };
        let t = select(&s.db(), caps, 10, None).unwrap().remove(0);
        guarded(&s, &t, caps, || {
            store_faces(&s, t.id, &[]);
            panic!("the fingerprint step crashes (expected in this test)");
        });
        let state: i64 = s.db().query_row("SELECT faces_state FROM media WHERE id = ?", [ids[0]], |r| r.get(0)).unwrap();
        assert_eq!(state, 1, "scanned, not unreadable");
        let done = facescan::ended(&s).unwrap().expect("done");
        assert_eq!((done.items, done.failed), (1, 0), "counted once");
        facescan::forget();
    }

    #[test]
    fn only_what_you_asked_for_while_you_are_there() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        facescan::forget();
        focus::set(None);
        let (_t, s, ids) = vault_with(4);
        let c = s.db();
        c.execute("UPDATE media SET faces_state = 2, phash_state = 1", []).unwrap();
        let all = Caps { faces: true, asked_only: false };
        let asked = Caps { faces: true, asked_only: true };
        let pick = |caps: Caps| select(&c, caps, 10, None).unwrap().into_iter().map(|t| (t.id, t.work)).collect::<Vec<_>>();
        assert_eq!(pick(all).len(), 4);
        assert!(pick(asked).is_empty(), "nothing asked for: nothing is scanned while you are there");
        assert_eq!(left(&c, asked).unwrap(), 0);
        facescan::ask(&c, &faces::ScanRequest { ids: vec![ids[1]], ..Default::default() }).unwrap();
        assert_eq!(pick(asked), vec![(ids[1], Work::Asked)]);
        assert_eq!(left(&c, asked).unwrap(), 1);
        // Away: everything, what you asked for first.
        assert_eq!(pick(all)[0], (ids[1], Work::Asked));
        assert!(pick(all)[1..].iter().all(|x| x.1 == Work::Quiet));
        drop(c);
        facescan::forget();
    }

    #[test]
    fn a_pause_holds_everything_but_what_is_on_screen() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        facescan::forget();
        focus::set(None);
        let (_t, s, ids) = vault_with(2);
        s.db().execute("UPDATE media SET thumb_object_id = NULL WHERE id = ?", [ids[0]]).unwrap();
        focus::set(Some(focus::Focus { folder: None, in_folder: false, ids: vec![ids[0]] }));
        let tasks = select(&s.db(), Caps::default(), 10, None).unwrap();
        assert_eq!(tasks.iter().map(|t| (t.id, t.work)).collect::<Vec<_>>(), vec![(ids[0], Work::OnScreen), (ids[1], Work::Quiet)]);
        userbusy::set(userbusy::Using { paused: true, ..Default::default() });
        let stop = AtomicBool::new(false);
        let reps = std::thread::scope(|sc| {
            let h = sc.spawn(|| process(&s, &tasks, Caps::default(), &stop, &|_| {}, &|| {}));
            std::thread::sleep(Duration::from_millis(400));
            assert!(!h.is_finished(), "the other one waits for as long as the pause lasts");
            // Something else comes on screen: the round ends, to look at that first.
            focus::set(None);
            h.join().unwrap()
        });
        userbusy::set(userbusy::Using::default());
        assert_eq!(reps.iter().map(|r| r.id).collect::<Vec<_>>(), vec![ids[0]]);
        forget_not_here();
    }

    #[test]
    fn a_small_old_thumbnail_is_not_enough_to_say_nobody_is_there() {
        let rgb = |w: usize, h: usize| {
            let img = image::RgbImage::from_pixel(w as u32, h as u32, image::Rgb([9, 9, 9]));
            let mut png = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgb8(img).write_to(&mut png, image::ImageFormat::Png).unwrap();
            picture::decode(&png.into_inner()).unwrap()
        };
        assert!(full_size(&rgb(640, 427)) && full_size(&rgb(300, 640)));
        assert!(!full_size(&rgb(400, 300)));
    }

    #[test]
    fn the_window_keeps_what_it_alone_can_do() {
        // Not running: the window does everything as before.
        assert_eq!(window_thumbs_sql(), "");
        assert!(!window_skips_prints());
        let c = db::create_empty().unwrap();
        let v = add(&c, "video", "mp4", None);
        c.execute("UPDATE media SET faces_state = 2", []).unwrap();
        assert_eq!(window_faces(&c, 5).unwrap().len(), 1);
        assert_eq!(window_faces_left(&c).unwrap(), 1);
        let _ = v;
    }
}
