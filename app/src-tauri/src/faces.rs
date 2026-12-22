//! Face recognition, the library side. Faces are found and fingerprinted
//! fully offline by InsightFace buffalo_l (faceid.rs, the optional faces
//! pack; model 1). Faces found by the old built-in face-api (model 0, no
//! longer in the app) may still be stored until the pack scans them again.
//! This module stores them (inside the encrypted library) and
//! works out who is who (facegraph.rs):
//!  - faces very much like someone you confirmed are named automatically
//!    (listed as "recognised", easy to undo); less certain ones are asked;
//!  - everyone else is grouped ("Person 1 · 312 photos"), to be named once;
//!  - a person folder's owner is found among its photos ("Find me");
//!  - people who look the same are offered for merging.
//!
//! Naming faces never moves or changes files: a person's page and searches
//! show every photo they are recognised in. Moving is only ever offered.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use serde::{Deserialize, Serialize};

use crate::facegraph::{self as fg, Analysis, FaceMeta, Graph, PersonMeta};
use crate::faceid;
use crate::library::{self, Item, R};

use crate::util::sql_err as e;

/// face-api fingerprints (model 0).
pub const DIM: usize = 128;
/// The old built-in face-api (its faces may still be stored).
#[cfg(test)]
pub const FACEAPI: i64 = 0;
/// InsightFace buffalo_l (the faces pack).
pub const ARCFACE: i64 = faceid::MODEL_ID;

// Fingerprints as the library keeps them (packed since schema v23; both forms are read).
use vault_core::prints::{pack as to_blob, unpack as from_blob};

pub fn distance(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum::<f32>().sqrt()
}

use crate::util::now_secs as now;

/// Something holding the open library (the session, or a bare database in tests).
pub trait Lib: Sync {
    #[track_caller]
    fn conn(&self) -> crate::dbguard::DbGuard<'_>;
    /// Which vault (so remembered work is never mixed up between vaults).
    fn key(&self) -> String;
    /// Something was written that should be saved.
    fn changed(&self) {}
    /// The library, unless something else holds it right now.
    fn try_conn(&self) -> Option<crate::dbguard::DbGuard<'_>> {
        Some(self.conn())
    }
    /// The vault is locked: long work on it ends.
    fn closed(&self) -> bool {
        false
    }
}

/// Work that ended because the vault was locked meanwhile.
const LOCKED: &str = "The vault was locked.";

impl Lib for crate::session::Session {
    #[track_caller]
    fn conn(&self) -> crate::dbguard::DbGuard<'_> {
        self.db()
    }
    fn key(&self) -> String {
        self.vault().root().display().to_string()
    }
    fn changed(&self) {
        // Look-alike graphs and automatic names: made again at any time.
        self.mark_dirty_bg();
    }
    fn try_conn(&self) -> Option<crate::dbguard::DbGuard<'_>> {
        self.try_db()
    }
    fn closed(&self) -> bool {
        self.is_closed()
    }
}

impl Lib for Mutex<Connection> {
    fn conn(&self) -> crate::dbguard::DbGuard<'_> {
        self.lock().unwrap_or_else(|x| x.into_inner()).into()
    }
    fn key(&self) -> String {
        format!("mem:{:p}", self as *const _)
    }
}

// ---- queue and storage -----------------------------------------------------------------

/// Which items to scan: these ids, a folder (with subfolders) or everything.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanRequest {
    #[serde(default)]
    pub ids: Vec<i64>,
    #[serde(default)]
    pub folder: Option<i64>,
    #[serde(default)]
    pub all: bool,
    /// Scan again items that were already scanned.
    #[serde(default)]
    pub again: bool,
}

/// Pictures and videos not in the trash.
const SCANNABLE: &str = "deleted_at IS NULL AND kind IN ('image', 'gif', 'video')";

/// Which items a request means, as SQL conditions (pictures and videos not in
/// the trash): everything, a folder with its subfolders, or some ids (one
/// condition per 500 ids). Only numbers go into the SQL.
fn scannable_where(conn: &Connection, req: &ScanRequest) -> R<Vec<String>> {
    Ok(if req.all {
        vec![SCANNABLE.to_string()]
    } else if let Some(f) = req.folder {
        vec![format!("{SCANNABLE} AND folder_id IN ({})", crate::util::id_list(&library::descendants(conn, &[f])?))]
    } else {
        req.ids.chunks(500).map(|c| format!("{SCANNABLE} AND id IN ({})", crate::util::id_list(c))).collect()
    })
}

fn scannable_ids(conn: &Connection, req: &ScanRequest) -> R<Vec<i64>> {
    let mut out = Vec::new();
    for w in scannable_where(conn, req)? {
        let mut st = conn.prepare(&format!("SELECT id FROM media WHERE {w} ORDER BY id")).map_err(e)?;
        for id in st.query_map([], |r| r.get(0)).map_err(e)? {
            out.push(id.map_err(e)?);
        }
    }
    Ok(out)
}

/// Put items in the scan queue. Returns how many will be scanned. Items that
/// couldn't be read before get another try when a folder or some items are
/// asked for (not when everything is: the same files would fail every time).
/// Folders where face search is off are left out, unless you asked for just
/// such a folder, or for the items themselves.
pub fn queue(conn: &Connection, req: &ScanRequest) -> R<usize> {
    refresh_off(conn)?;
    let which = match req.folder {
        _ if req.all => vec![format!("{SCANNABLE}{}", off_sql())],
        Some(f) => vec![format!("{SCANNABLE} AND folder_id IN ({})", crate::util::id_list(&scan_tree(conn, f)?))],
        None => scannable_where(conn, req)?,
    };
    let tx = crate::util::Step::begin(conn).map_err(e)?;
    let mut n = 0;
    // One update for all of them (not one per item).
    for w in which {
        let again = match (req.again, req.all) {
            (true, _) => "",
            (_, true) => " AND faces_state IN (0, 2)",
            _ => " AND faces_state IN (0, 2, -1)",
        };
        n += tx.execute(&format!("UPDATE media SET faces_state = 2 WHERE {w}{again}"), []).map_err(e)?;
    }
    tx.commit().map_err(e)?;
    Ok(n)
}

/// What "Scan for faces" on this folder means: everything in it, but not the
/// folders inside it where face search was turned off.
pub(crate) fn scan_tree(conn: &Connection, folder: i64) -> R<Vec<i64>> {
    let all = library::descendants(conn, &[folder])?;
    let off: Vec<i64> = off_folders(conn)?.into_iter().filter(|f| *f != folder && all.contains(f)).collect();
    if off.is_empty() {
        return Ok(all);
    }
    let skip: HashSet<i64> = library::descendants(conn, &off)?.into_iter().collect();
    Ok(all.into_iter().filter(|f| !skip.contains(f)).collect())
}

/// SQL for what waits in the queue: not in folders where face search is off,
/// except for what you asked for by hand (facescan.rs).
pub(crate) fn waits_sql() -> String {
    let (off, asked) = (off_sql(), crate::facescan::asked_sql());
    if off.is_empty() || asked.is_empty() { off } else { format!(" AND ({} OR {asked})", off.trim_start_matches(" AND ")) }
}

// ---- new items join the queue by themselves ------------------------------------------------

/// Items not scanned that stay so until you ask: what "Stop" took out of the
/// queue, and what face data was deleted for.
const LEFT_OUT_SQL: &str = "CREATE TABLE IF NOT EXISTS faces_left_out (media_id INTEGER PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE)";

/// Everything not scanned among these items (an SQL condition) isn't queued by itself any more.
pub(crate) fn leave_unscanned(conn: &Connection, items: &str) -> R<()> {
    conn.execute_batch(LEFT_OUT_SQL).map_err(e)?;
    conn.execute(
        &format!("INSERT OR IGNORE INTO faces_left_out SELECT id FROM media WHERE faces_state IN (0, 2) AND kind IN ('image', 'gif', 'video') AND {items}"),
        [],
    )
    .map_err(e)?;
    Ok(())
}

/// Is face search in use? (Anything was scanned, or waits.)
fn in_use(conn: &Connection) -> R<bool> {
    // (The last one reads every item, so it comes last.)
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM faces) OR EXISTS(SELECT 1 FROM media INDEXED BY media_faces_queued WHERE faces_state = 2) \
         OR EXISTS(SELECT 1 FROM media WHERE faces_state <> 0)",
        [],
        |r| r.get(0),
    )
    .map_err(e)
}

/// The same without reading every item (misses only: scanned, and no face was ever found).
pub(crate) fn found_or_waiting(conn: &Connection) -> R<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM faces) OR EXISTS(SELECT 1 FROM media INDEXED BY media_faces_queued WHERE faces_state = 2)",
        [],
        |r| r.get(0),
    )
    .map_err(e)
}

/// The newest item's number.
pub(crate) fn newest(conn: &Connection) -> R<i64> {
    conn.query_row("SELECT IFNULL(MAX(id), 0) FROM media", [], |r| r.get(0)).map_err(e)
}

/// Can new items be queued by themselves? (Brings `off_sql` up to date for it.)
pub(crate) fn ready_for_new(conn: &Connection) -> R<bool> {
    refresh_off(conn)?;
    in_use(conn)
}

/// The items numbered `after` + 1 … `upto` that were never looked at join the
/// scan queue: whatever way they came in (an import, the phone, a copy the
/// app made). Not in folders where face search is off, nor what was left
/// unscanned on purpose. Returns how many.
///
/// Builds up to 118 kept no list of the latter. What face data was deleted for
/// still names the model that had scanned it (`faces_model`), and so does a
/// copy of it: those stay out too. ("Stop" left no trace there: what waited
/// then and was never scanned looks like anything new, and joins once.)
pub(crate) fn queue_new(conn: &Connection, after: i64, upto: i64) -> R<usize> {
    conn.execute_batch(LEFT_OUT_SQL).map_err(e)?;
    // (Nothing shown on a folder card changes by it.)
    crate::util::quietly(conn, |c| {
        c.execute(
            &format!(
                "UPDATE media SET faces_state = 2 WHERE id > ?1 AND id <= ?2 AND faces_state = 0 AND faces_model = 0 AND {SCANNABLE}{} \
                 AND id NOT IN (SELECT media_id FROM faces_left_out)",
                off_sql()
            ),
            [after, upto],
        )
    })
    .map_err(e)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanTask {
    pub id: i64,
    pub kind: String,
    pub duration_ms: Option<i64>,
}

/// The scan queue, what you asked for and items on screen first (reads only
/// the queued items: db.rs "speed indexes").
pub(crate) fn needed_sql() -> String {
    format!("SELECT id, kind, duration_ms FROM media WHERE faces_state = 2 AND deleted_at IS NULL{} ORDER BY {}id LIMIT ?", waits_sql(), crate::facescan::order())
}

pub fn needed(conn: &Connection, limit: i64) -> R<Vec<ScanTask>> {
    conn.prepare_cached(&needed_sql())
        .map_err(e)?
        .query_map([limit], |r| Ok(ScanTask { id: r.get(0)?, kind: r.get(1)?, duration_ms: r.get(2)? }))
        .map_err(e)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(e)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanStatus {
    pub queued: i64,
    pub scanned: i64,
    pub faces: i64,
    pub failed: i64,
}

pub fn status(conn: &Connection) -> R<ScanStatus> {
    let one = |sql: &str| -> R<i64> { conn.query_row(sql, [], |r| r.get(0)).map_err(e) };
    Ok(ScanStatus {
        queued: one(&format!("SELECT COUNT(*) FROM media WHERE faces_state = 2 AND deleted_at IS NULL{}", waits_sql()))?,
        scanned: one("SELECT COUNT(*) FROM media WHERE faces_state = 1 AND deleted_at IS NULL")?,
        faces: one("SELECT COUNT(*) FROM faces f JOIN media m ON m.id = f.media_id WHERE m.deleted_at IS NULL")?,
        failed: one("SELECT COUNT(*) FROM media WHERE faces_state = -1 AND deleted_at IS NULL")?,
    })
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FaceIn {
    #[serde(default)]
    pub frame_ms: i64,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub score: f32,
    pub descriptor: Vec<f32>,
    /// Poor faces (poorfaces.rs): height in pixels of the picture looked at,
    /// sharpness of the face, how turned it is (degrees). None = not measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub px: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sharp: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<f32>,
}

/// Overlap of two boxes given as [x, y, w, h] (parts of the picture).
fn box_iou(a: [f32; 4], b: [f32; 4]) -> f32 {
    let w = ((a[0] + a[2]).min(b[0] + b[2]) - a[0].max(b[0])).max(0.0);
    let h = ((a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1])).max(0.0);
    let inter = w * h;
    let union = a[2] * a[3] + b[2] * b[3] - inter;
    if union <= 0.0 { 0.0 } else { inter / union }
}

/// A face found before, and what you said about it.
struct OldFace {
    id: i64,
    model: i64,
    frame_ms: i64,
    rect: [f32; 4],
    desc: Vec<f32>,
    person: Option<i64>,
    auto: bool,
    named_at: Option<i64>,
    hidden: bool,
    rejects: Vec<i64>,
}

/// Store what was found in one item by `model`, replacing an earlier scan
/// (of either model) but keeping who was confirmed, "not this person" and
/// "not important": the same face found again (same place in the same
/// frame) carries them over.
pub fn save(conn: &Connection, media: i64, faces: &[FaceIn], model: i64) -> R<usize> {
    let want = fg::dim(model);
    let mut old: Vec<OldFace> = conn
        .prepare("SELECT id, model, frame_ms, x, y, w, h, descriptor, person_id, auto, named_at, hidden FROM faces WHERE media_id = ?")
        .map_err(e)?
        .query_map([media], |r| {
            Ok(OldFace {
                id: r.get(0)?,
                model: r.get(1)?,
                frame_ms: r.get(2)?,
                rect: [r.get::<_, f64>(3)? as f32, r.get::<_, f64>(4)? as f32, r.get::<_, f64>(5)? as f32, r.get::<_, f64>(6)? as f32],
                desc: from_blob(&r.get::<_, Vec<u8>>(7)?),
                person: r.get(8)?,
                auto: r.get::<_, i64>(9)? != 0,
                named_at: r.get(10)?,
                hidden: r.get::<_, i64>(11)? != 0,
                rejects: Vec::new(),
            })
        })
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    for o in old.iter_mut() {
        o.rejects = conn
            .prepare("SELECT folder_id FROM face_rejects WHERE face_id = ?")
            .map_err(e)?
            .query_map([o.id], |r| r.get(0))
            .map_err(e)?
            .collect::<rusqlite::Result<_>>()
            .map_err(e)?;
    }
    // Poor faces: a face's height in the item's own pixels (the picture
    // looked at may have been made smaller first).
    let item_h: Option<f64> = conn.query_row("SELECT height FROM media WHERE id = ?", [media], |r| r.get(0)).optional().map_err(e)?.flatten();
    let tx = crate::util::Step::begin(conn).map_err(e)?;
    tx.execute("DELETE FROM faces WHERE media_id = ?", [media]).map_err(e)?;
    let mut used: HashSet<i64> = HashSet::new();
    let mut n = 0;
    for f in faces.iter().filter(|f| f.descriptor.len() == want && f.descriptor.iter().all(|v| v.is_finite())) {
        let rect = [f.x.clamp(0.0, 1.0), f.y.clamp(0.0, 1.0), f.w.clamp(0.0, 1.0), f.h.clamp(0.0, 1.0)];
        // The same face as before: same frame, mostly the same place (the two
        // models draw their boxes a little differently), or, with the same
        // model, the same fingerprint.
        let same = |o: &OldFace| -> f32 {
            if o.frame_ms != f.frame_ms {
                return 0.0;
            }
            let mut ov = box_iou(o.rect, rect);
            // Boxes of different models: the new box's centre inside the old
            // one, about the same size, counts as the same face.
            let (cx, cy) = (rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
            let ratio = (rect[2] * rect[3]) / (o.rect[2] * o.rect[3]).max(1e-6);
            if ov < 0.3 && cx > o.rect[0] && cx < o.rect[0] + o.rect[2] && cy > o.rect[1] && cy < o.rect[1] + o.rect[3] && (0.33..=3.0).contains(&ratio) {
                ov = 0.3;
            }
            let alike = o.model == model && o.desc.len() == want && fg::similarity(model, &o.desc, &f.descriptor) >= 0.8;
            if alike { ov.max(0.5) + 1.0 } else { ov }
        };
        let keep = old.iter().filter(|o| !used.contains(&o.id)).map(|o| (o, same(o))).filter(|(_, s)| *s >= 0.3).max_by(|a, b| a.1.total_cmp(&b.1)).map(|x| x.0);
        let (person, auto, named_at, hidden) = keep.map(|o| (o.person, o.auto, o.named_at, o.hidden)).unwrap_or((None, false, None, false));
        let px = item_h.filter(|v| *v > 0.0).map(|v| v * rect[3] as f64).or(f.px.map(|v| v as f64)).filter(|v| v.is_finite());
        let fin = |v: Option<f32>| v.filter(|x| x.is_finite());
        tx.execute(
            "INSERT INTO faces(media_id, frame_ms, x, y, w, h, score, descriptor, person_id, model, auto, named_at, hidden, px, sharp, turn) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                media, f.frame_ms, rect[0], rect[1], rect[2], rect[3], f.score, to_blob(&f.descriptor), person, model, auto as i64, named_at, hidden as i64,
                px, fin(f.sharp), fin(f.turn)
            ],
        )
        .map_err(e)?;
        let id = tx.last_insert_rowid();
        if let Some(o) = keep {
            used.insert(o.id);
            for p in &o.rejects {
                tx.execute("INSERT OR IGNORE INTO face_rejects(face_id, folder_id) VALUES (?, ?)", [id, *p]).map_err(e)?;
            }
        }
        n += 1;
    }
    tx.execute("UPDATE media SET faces_state = 1, faces_model = ? WHERE id = ?", [model, media]).map_err(e)?;
    tx.commit().map_err(e)?;
    Ok(n)
}

pub fn failed(conn: &Connection, media: i64, model: i64) -> R<()> {
    conn.execute("UPDATE media SET faces_state = -1, faces_model = ? WHERE id = ?", [model, media]).map_err(e)?;
    Ok(())
}

/// Which of these items still wait to be scanned.
pub fn waiting(conn: &Connection, ids: &[i64]) -> R<Vec<i64>> {
    conn.prepare(&format!("SELECT id FROM media WHERE faces_state = 2 AND id IN ({}) ORDER BY id", crate::util::id_list(ids)))
        .map_err(e)?
        .query_map([], |r| r.get(0))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)
}

/// Items whose faces couldn't be looked for: a folder's (with its subfolders), or all of them.
pub fn unreadable(conn: &Connection, folder: Option<i64>) -> R<Vec<i64>> {
    let inside = match folder {
        Some(f) => format!(" AND folder_id IN ({})", crate::util::id_list(&library::descendants(conn, &[f])?)),
        None => String::new(),
    };
    conn.prepare(&format!("SELECT id FROM media WHERE faces_state = -1 AND deleted_at IS NULL{inside} ORDER BY id"))
        .map_err(e)?
        .query_map([], |r| r.get(0))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)
}

pub fn set_person(conn: &Connection, folder: i64, on: bool) -> R<()> {
    conn.execute("UPDATE folders SET person = ? WHERE id = ?", params![on as i64, folder]).map_err(e)?;
    Ok(())
}

// ---- which model ----------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineStatus {
    pub native: faceid::EngineInfo,
    /// "buffalo_l" (InsightFace), or "none" without the faces pack (nothing is scanned).
    pub active: String,
    /// Items still to be scanned again with the new model.
    pub upgrade_left: i64,
    /// Items already scanned with the new model.
    pub upgraded: i64,
}

pub fn engine_status(conn: &Connection) -> R<EngineStatus> {
    let native = faceid::info();
    let one = |sql: &str| -> R<i64> { conn.query_row(sql, [], |r| r.get(0)).map_err(e) };
    Ok(EngineStatus {
        active: if native.available { "buffalo_l" } else { "none" }.into(),
        upgrade_left: one("SELECT COUNT(*) FROM media WHERE deleted_at IS NULL AND faces_state = 2 AND faces_model = -1")?,
        upgraded: conn
            .query_row("SELECT COUNT(*) FROM media WHERE deleted_at IS NULL AND faces_state IN (1, -1) AND faces_model = ?", [ARCFACE], |r| r.get(0))
            .map_err(e)?,
        native,
    })
}

/// The faces pack is there: everything scanned with the built-in model is
/// scanned again with the new one (once). Answers are carried over. While
/// waiting, `faces_model` is -1 ("to be scanned again").
pub fn upgrade(conn: &Connection) -> R<usize> {
    conn.execute(
        "UPDATE media SET faces_state = 2, faces_model = -1 WHERE deleted_at IS NULL AND kind IN ('image','gif','video') \
         AND faces_state IN (1, -1) AND faces_model = 0",
        [],
    )
    .map_err(e)
}

/// Items outside these folders (and everything in them) that show someone
/// whose person folder is among them: deleting the folders for good would
/// take those names away.
pub fn named_elsewhere(conn: &Connection, folders: &[i64]) -> R<usize> {
    let tree = crate::util::id_list(&library::descendants(conn, folders)?);
    let n: i64 = conn
        .query_row(
            &format!(
                "SELECT COUNT(DISTINCT f.media_id) FROM faces f JOIN media m ON m.id = f.media_id \
                 WHERE f.person_id IN (SELECT id FROM folders WHERE person = 1 AND id IN ({tree})) AND m.deleted_at IS NULL AND IFNULL(m.folder_id, -1) NOT IN ({tree})"
            ),
            [],
            |r| r.get(0),
        )
        .map_err(e)?;
    Ok(n as usize)
}

/// A copy of an item gets its faces too, with their names, measurements and
/// the answers about them (it shows the same people).
pub fn copy_faces(conn: &Connection, from: i64, to: i64) -> R<()> {
    let old: Vec<i64> = conn
        .prepare_cached("SELECT id FROM faces WHERE media_id = ? ORDER BY id")
        .map_err(e)?
        .query_map([from], |r| r.get(0))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    for face in old {
        conn.prepare_cached(
            "INSERT INTO faces(media_id, frame_ms, x, y, w, h, score, descriptor, person_id, model, auto, named_at, hidden, px, sharp, turn) \
             SELECT ?2, frame_ms, x, y, w, h, score, descriptor, person_id, model, auto, named_at, hidden, px, sharp, turn FROM faces WHERE id = ?1",
        )
        .map_err(e)?
        .execute([face, to])
        .map_err(e)?;
        let new = conn.last_insert_rowid();
        conn.prepare_cached("INSERT INTO face_rejects(face_id, folder_id) SELECT ?2, folder_id FROM face_rejects WHERE face_id = ?1")
            .map_err(e)?
            .execute([face, new])
            .map_err(e)?;
    }
    Ok(())
}

// ---- the analysis, kept between calls -----------------------------------------------------------

struct ModelState {
    graph: Graph,
    last: Option<(u64, Arc<Analysis>)>,
    /// `graph.version` when it was last saved in the library.
    saved_version: u64,
}

struct Cache {
    key: String,
    models: HashMap<i64, ModelState>,
    saved_at: Option<std::time::Instant>,
    /// A model's faces are all gone (its saved graph is to be removed).
    removed: bool,
}

/// The look-alike graphs are saved in the library (table face_graph) at most
/// this often while they change, and when the vault locks, so unlocking
/// doesn't compare every face with every other face again.
const SAVE_GRAPH_EVERY: std::time::Duration = std::time::Duration::from_secs(120);

/// Temporary (never saved) triggers noting faces whose fingerprint changed
/// (a face id can be used again after its face was deleted).
const FACES_DIRTY_SQL: &str = "CREATE TEMP TABLE IF NOT EXISTS faces_dirty (face_id INTEGER PRIMARY KEY); \
    CREATE TEMP TRIGGER IF NOT EXISTS faces_dirty_add AFTER INSERT ON main.faces BEGIN INSERT OR IGNORE INTO faces_dirty VALUES (NEW.id); END; \
    CREATE TEMP TRIGGER IF NOT EXISTS faces_dirty_change AFTER UPDATE OF descriptor, id, model ON main.faces BEGIN \
        INSERT OR IGNORE INTO faces_dirty VALUES (OLD.id); INSERT OR IGNORE INTO faces_dirty VALUES (NEW.id); END; \
    CREATE TEMP TRIGGER IF NOT EXISTS faces_dirty_remove AFTER DELETE ON main.faces BEGIN INSERT OR IGNORE INTO faces_dirty VALUES (OLD.id); END;";

fn has_faces_dirty(conn: &Connection) -> bool {
    conn.query_row("SELECT COUNT(*) FROM temp.sqlite_master WHERE name = 'faces_dirty_remove'", [], |r| r.get::<_, i64>(0)).unwrap_or(0) > 0
}

/// Faces whose fingerprint changed since the last call.
fn take_dirty(conn: &Connection) -> R<Vec<i64>> {
    let ids: Vec<i64> = conn
        .prepare("SELECT face_id FROM temp.faces_dirty")
        .map_err(e)?
        .query_map([], |r| r.get(0))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    if !ids.is_empty() {
        conn.execute_batch("DELETE FROM temp.faces_dirty").map_err(e)?;
    }
    Ok(ids)
}

/// A model's graph from the library (or worked out anew): every fingerprint
/// read in one go, then only faces new since it was saved are compared. The
/// library is held only while reading; the comparisons (which can take a
/// while) run after it is let go.
fn load_graph(lib: &dyn Lib, model: i64, present: &HashSet<i64>) -> R<Graph> {
    let (mut current, saved) = {
        let conn = lib.conn();
        let mut current: HashMap<i64, Vec<f32>> = HashMap::with_capacity(present.len());
        let mut st = conn.prepare("SELECT id, descriptor FROM faces WHERE model = ?").map_err(e)?;
        for row in st.query_map([model], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))).map_err(e)? {
            let (id, b) = row.map_err(e)?;
            if present.contains(&id) {
                current.insert(id, from_blob(&b));
            }
        }
        let saved: Option<Vec<u8>> = conn.query_row("SELECT data FROM face_graph WHERE model = ?", [model], |r| r.get(0)).optional().map_err(e)?;
        (current, saved)
    };
    let mut graph = saved.and_then(|b| Graph::from_bytes(model, &b, &mut current)).unwrap_or_else(|| Graph::new(model));
    let mut rest: Vec<(i64, Vec<f32>)> = current.into_iter().collect();
    rest.sort_unstable_by_key(|x| x.0);
    if lib.closed() || !graph.add(rest, &|| lib.closed()) {
        return Err(LOCKED.into());
    }
    Ok(graph)
}

/// Save the graphs that changed into the library.
fn save_graphs(lib: &dyn Lib, conn: &Connection, cache: &mut Cache) -> R<()> {
    let tx = crate::util::Step::begin(conn).map_err(e)?;
    let models: Vec<i64> = cache.models.keys().copied().collect();
    tx.execute(&format!("DELETE FROM face_graph WHERE model NOT IN ({})", models.iter().map(|m| m.to_string()).chain(["-99".into()]).collect::<Vec<_>>().join(",")), [])
        .map_err(e)?;
    let mut saved = Vec::new();
    for (model, st) in cache.models.iter().filter(|(_, st)| st.graph.version != st.saved_version) {
        tx.execute("INSERT OR REPLACE INTO face_graph(model, data) VALUES (?, ?)", params![model, st.graph.to_bytes()]).map_err(e)?;
        saved.push(*model);
    }
    tx.commit().map_err(e)?;
    for m in saved {
        let st = cache.models.get_mut(&m).expect("listed above");
        st.saved_version = st.graph.version;
    }
    cache.saved_at = Some(std::time::Instant::now());
    cache.removed = false;
    lib.changed();
    Ok(())
}

fn graphs_unsaved(c: &Cache) -> bool {
    c.removed || c.models.values().any(|m| m.graph.version != m.saved_version)
}

/// Save the look-alike graphs now if they changed (the vault is locking).
/// Never waits: if they are being worked on right now, or something else holds
/// the library, locking goes first (what was saved before is used next time,
/// plus the faces new since).
pub fn keep_graphs(lib: &dyn Lib) {
    let mut cache = match CACHE.try_lock() {
        Ok(c) => c,
        Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return,
    };
    if let Some(c) = cache.as_mut().filter(|c| c.key == lib.key() && graphs_unsaved(c))
        && let Some(conn) = lib.try_conn()
    {
        let _ = save_graphs(lib, &conn, c);
    }
}

/// Work out who is who in the background after unlocking (the graphs are
/// read from the library), so the People page is ready when it is opened.
pub fn warm(lib: &dyn Lib) -> R<()> {
    refresh_off(&lib.conn())?;
    analyse_all(lib).map(|_| ())
}

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

/// Forget everything kept in memory (the vault locked). Never waits: while
/// the faces are being worked on, that work sees that its vault is closed and
/// ends, and what it kept goes right after it.
pub fn forget_cache() {
    LAST_REFRESH.lock().unwrap_or_else(|x| x.into_inner()).clear();
    OFF_SQL.lock().unwrap_or_else(|x| x.into_inner()).clear();
    FORGOTTEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    *CENTRES.lock().unwrap_or_else(|x| x.into_inner()) = None;
    match CACHE.try_lock() {
        Ok(mut c) => *c = None,
        Err(std::sync::TryLockError::Poisoned(p)) => *p.into_inner() = None,
        Err(std::sync::TryLockError::WouldBlock) => {
            std::thread::spawn(|| *CACHE.lock().unwrap_or_else(|x| x.into_inner()) = None);
        }
    }
}

/// Everything the analysis needs from the library (no fingerprints).
struct Facts {
    faces: HashMap<i64, Vec<FaceMeta>>,
    people: Vec<PersonMeta>,
    names: HashMap<i64, String>,
    rejects: HashSet<(i64, i64)>,
    not_same: HashSet<(i64, i64)>,
    /// The library as it was when this was read (util::conn_state).
    state: (u64, u64),
}

fn facts(conn: &Connection) -> R<Facts> {
    let mut faces: HashMap<i64, Vec<FaceMeta>> = HashMap::new();
    let mut st = conn
        .prepare(&format!(
            "SELECT f.id, f.media_id, m.folder_id, f.person_id, f.auto, f.hidden, m.kind, f.model, {} FROM faces f \
             JOIN media m ON m.id = f.media_id WHERE m.deleted_at IS NULL ORDER BY f.id",
            crate::poorfaces::poor_sql("f")
        ))
        .map_err(e)?;
    let rows = st
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(7)?,
                FaceMeta {
                    id: r.get(0)?,
                    media: r.get(1)?,
                    folder: r.get(2)?,
                    person: r.get(3)?,
                    auto: r.get::<_, i64>(4)? != 0,
                    hidden: r.get::<_, i64>(5)? != 0,
                    video: r.get::<_, String>(6)? == "video",
                    poor: r.get::<_, i64>(8)? != 0,
                },
            ))
        })
        .map_err(e)?;
    for row in rows {
        let (model, f) = row.map_err(e)?;
        faces.entry(model).or_default().push(f);
    }
    // The folder tree (light: no covers or counts).
    let folders: Vec<(i64, Option<i64>, String, bool)> = conn
        .prepare("SELECT id, parent_id, name, person FROM folders WHERE deleted_at IS NULL")
        .map_err(e)?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, i64>(3)? != 0)))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    let mut kids: HashMap<i64, Vec<i64>> = HashMap::new();
    for (id, parent, _, _) in &folders {
        if let Some(p) = parent {
            kids.entry(*p).or_default().push(*id);
        }
    }
    let mut people = Vec::new();
    let mut names = HashMap::new();
    for (id, _, name, _) in folders.iter().filter(|f| f.3) {
        let mut inside: HashSet<i64> = HashSet::from([*id]);
        let mut todo = vec![*id];
        while let Some(f) = todo.pop() {
            for k in kids.get(&f).into_iter().flatten() {
                if inside.insert(*k) {
                    todo.push(*k);
                }
            }
        }
        people.push(PersonMeta { id: *id, inside });
        names.insert(*id, name.clone());
    }
    let pairs = |sql: &str| -> R<HashSet<(i64, i64)>> {
        conn.prepare(sql)
            .map_err(e)?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(e)?
            .collect::<rusqlite::Result<_>>()
            .map_err(e)
    };
    Ok(Facts { faces, people, names, rejects: pairs("SELECT face_id, folder_id FROM face_rejects")?, not_same: pairs("SELECT a, b FROM face_not_same")?, state: (0, 0) })
}

fn blobs(conn: &Connection, ids: &[i64]) -> R<Vec<(i64, Vec<f32>)>> {
    let mut out = Vec::with_capacity(ids.len());
    for chunk in ids.chunks(500) {
        let sql = format!("SELECT id, descriptor FROM faces WHERE id IN ({})", vec!["?"; chunk.len()].join(","));
        let mut st = conn.prepare(&sql).map_err(e)?;
        let rows = st.query_map(params_from_iter(chunk.iter()), |r| Ok((r.get::<_, i64>(0)?, from_blob(&r.get::<_, Vec<u8>>(1)?)))).map_err(e)?;
        for r in rows {
            out.push(r.map_err(e)?);
        }
    }
    Ok(out)
}

fn fingerprint(model: i64, f: &Facts) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    model.hash(&mut h);
    for x in f.faces.get(&model).map(|v| &v[..]).unwrap_or(&[]) {
        (x.id, x.media, x.folder, if x.auto { None } else { x.person }, x.hidden, x.poor).hash(&mut h);
    }
    let mut people: Vec<(i64, Vec<i64>)> = f.people.iter().map(|p| {
        let mut v: Vec<i64> = p.inside.iter().copied().collect();
        v.sort_unstable();
        (p.id, v)
    }).collect();
    people.sort();
    people.hash(&mut h);
    let mut r: Vec<&(i64, i64)> = f.rejects.iter().collect();
    r.sort();
    r.hash(&mut h);
    let mut n: Vec<&(i64, i64)> = f.not_same.iter().collect();
    n.sort();
    n.hash(&mut h);
    h.finish()
}

/// One model's view of everyone.
pub struct ModelView {
    pub model: i64,
    pub analysis: Arc<Analysis>,
}

/// Bring the neighbour graphs up to date and analyse (only what changed is
/// recomputed). The library is locked only briefly, never during the maths.
fn analyse_all(lib: &dyn Lib) -> R<(Vec<ModelView>, Facts)> {
    let mut cache = CACHE.lock().unwrap_or_else(|x| x.into_inner());
    let key = lib.key();
    let (facts, dirty) = {
        let conn = lib.conn();
        if cache.as_ref().is_none_or(|c| c.key != key) || !has_faces_dirty(&conn) {
            conn.execute_batch(FACES_DIRTY_SQL).map_err(e)?;
            conn.execute_batch("DELETE FROM temp.faces_dirty").map_err(e)?;
            *cache = Some(Cache { key, models: HashMap::new(), saved_at: None, removed: false });
        }
        let (mut facts, dirty) = (facts(&conn)?, take_dirty(&conn)?);
        facts.state = crate::util::conn_state(&conn);
        (facts, dirty)
    };
    let cache = cache.as_mut().expect("set above");
    let mut views = Vec::new();
    let mut models: Vec<i64> = facts.faces.keys().copied().collect();
    models.sort_unstable_by(|a, b| b.cmp(a));
    let before = cache.models.len();
    cache.models.retain(|m, _| models.contains(m));
    cache.removed |= cache.models.len() != before;
    let mut unsaved = cache.removed;
    for model in models {
        let metas = &facts.faces[&model];
        let present: HashSet<i64> = metas.iter().map(|f| f.id).collect();
        let st = match cache.models.entry(model) {
            std::collections::hash_map::Entry::Occupied(o) => o.into_mut(),
            std::collections::hash_map::Entry::Vacant(v) => {
                // Changes since it was saved count from 0 (none = nothing to save).
                v.insert(ModelState { graph: load_graph(lib, model, &present)?, last: None, saved_version: 0 })
            }
        };
        st.graph.forget(&dirty);
        let missing = st.graph.sync(&present);
        if !missing.is_empty() {
            let loaded = blobs(&lib.conn(), &missing)?;
            if !st.graph.add(loaded, &|| lib.closed()) {
                return Err(LOCKED.into());
            }
        }
        unsaved |= st.graph.version != st.saved_version;
        // The analysis is worked out again when the facts or the graph changed.
        let fp = fingerprint(model, &facts) ^ st.graph.version.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let analysis = match &st.last {
            Some((f, a)) if *f == fp => a.clone(),
            _ => {
                let input = fg::Input { faces: metas, people: &facts.people, rejects: &facts.rejects, not_same: &facts.not_same };
                let a = Arc::new(fg::analyse(&st.graph, &input, &|| lib.closed()).ok_or(LOCKED)?);
                st.last = Some((fp, a.clone()));
                a
            }
        };
        views.push(ModelView { model, analysis });
    }
    if unsaved && cache.saved_at.is_none_or(|t| t.elapsed() >= SAVE_GRAPH_EVERY) {
        // (Says nothing new about anybody.)
        crate::util::quietly(&lib.conn(), |c| save_graphs(lib, c, cache))?;
    }
    Ok((views, facts))
}

/// Name faces automatically (and take back names that no longer fit; keep
/// "not important" people hidden). Returns how many faces changed.
/// The library was let go while this was worked out: what you said meanwhile
/// ("this isn't them", a person folder that went) comes first.
fn apply(conn: &Connection, views: &[ModelView]) -> R<usize> {
    let t = now();
    let tx = crate::util::Step::begin(conn).map_err(e)?;
    let mut n = 0;
    for v in views {
        for &(face, person, _) in &v.analysis.auto_set {
            n += tx
                .execute(
                    "UPDATE faces SET person_id = ?1, auto = 1, named_at = ?2 WHERE id = ?3 AND hidden = 0 \
                     AND (person_id IS NULL OR (auto = 1 AND person_id <> ?1)) \
                     AND NOT EXISTS (SELECT 1 FROM face_rejects WHERE face_id = ?3 AND folder_id = ?1) \
                     AND EXISTS (SELECT 1 FROM folders WHERE id = ?1 AND person = 1 AND deleted_at IS NULL)",
                    params![person, t, face],
                )
                .map_err(e)?;
        }
        for &face in &v.analysis.auto_clear {
            n += tx.execute("UPDATE faces SET person_id = NULL, auto = 0, named_at = NULL WHERE id = ? AND auto = 1", [face]).map_err(e)?;
        }
        for &face in &v.analysis.hide {
            n += tx.execute("UPDATE faces SET hidden = 1 WHERE id = ? AND hidden = 0 AND (person_id IS NULL OR auto = 1)", [face]).map_err(e)?;
        }
    }
    tx.commit().map_err(e)?;
    Ok(n)
}

/// The automatic pass (after a scan batch, before showing People): returns
/// how many faces changed (the caller saves the library if any did).
pub fn refresh(lib: &dyn Lib) -> R<usize> {
    // Nothing written to the library since the last pass (and the same rule
    // for poor faces): the answer would be the same, so nothing is read.
    // The window and the analysis pass both ask every 20 s.
    let before = refresh_key(lib);
    if LAST_REFRESH.lock().unwrap_or_else(|x| x.into_inner()).contains(&before) {
        return Ok(0);
    }
    let (views, facts) = analyse_all(lib)?;
    name_and_remember(lib, &views, facts.state, before.2)
}

/// Write the names down. The pass counts as done for the library as it was
/// when its facts were read (`read`): what was changed or scanned while it
/// thought is looked at by the next one. What it writes itself is no change.
fn name_and_remember(lib: &dyn Lib, views: &[ModelView], read: (u64, u64), rule: String) -> R<usize> {
    let (n, after) = {
        let conn = lib.conn();
        let same = crate::util::conn_state(&conn) == read;
        let n = apply(&conn, views)?;
        (n, same.then(|| crate::util::conn_state(&conn)))
    };
    let key = lib.key();
    let mut last = LAST_REFRESH.lock().unwrap_or_else(|x| x.into_inner());
    last.retain(|k| k.0 != key);
    last.extend(after.map(|state| (key, state, rule)));
    if last.len() > 8 {
        last.remove(0);
    }
    Ok(n)
}

/// The library and settings the last automatic pass saw (see `refresh`), per
/// library (only one is open in the app; tests use several at once).
static LAST_REFRESH: Mutex<Vec<RefreshKey>> = Mutex::new(Vec::new());

/// Which library, its state (util::conn_state) and the poor-face rule.
type RefreshKey = (String, (u64, u64), String);

fn refresh_key(lib: &dyn Lib) -> RefreshKey {
    let state = crate::util::conn_state(&lib.conn());
    (lib.key(), state, crate::poorfaces::poor_sql("f"))
}

// ---- what the People page shows ---------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Person {
    pub folder: i64,
    pub name: String,
    /// Faces you confirmed (it learns from these).
    pub known: usize,
    /// Faces named automatically.
    pub recognised: usize,
    /// Photos and videos showing them: in their folder, or recognised anywhere.
    pub photos: usize,
    /// Kept for older windows: always 0 now (group photos are suggested).
    pub unsure: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    pub face_id: i64,
    pub item: Item,
    pub frame_ms: i64,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// 0–100, higher = more alike.
    pub confidence: u32,
    /// Ticked by default (very likely the same person).
    pub sure: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerHint {
    pub photos: usize,
    pub samples: Vec<Suggestion>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonGroup {
    pub person: Person,
    /// Unsure faces to tick, most alike first.
    pub suggestions: Vec<Suggestion>,
    pub suggestions_total: usize,
    /// Named automatically, newest first.
    pub recent: Vec<Suggestion>,
    pub recent_total: usize,
    /// "This looks like X in 46 photos" (few confirmed faces yet).
    pub owner: Option<OwnerHint>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LooksLike {
    pub folder: i64,
    pub name: String,
    pub confidence: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnknownGroup {
    /// Stable while the group stays the same (its first face).
    pub key: i64,
    /// Faces in this group (their ids), for naming or hiding.
    pub face_ids: Vec<i64>,
    pub samples: Vec<Suggestion>,
    pub photos: usize,
    pub looks_like: Option<LooksLike>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeHint {
    pub a: i64,
    pub a_name: String,
    pub b: i64,
    pub b_name: String,
    pub confidence: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Review {
    pub people: Vec<PersonGroup>,
    pub unknown: Vec<UnknownGroup>,
    pub unknown_total: usize,
    pub hidden: Vec<UnknownGroup>,
    /// Faces too small, blurry or turned to be trusted, newest first (People → Poor faces).
    pub poor: Vec<PoorFace>,
    pub poor_total: usize,
    pub merges: Vec<MergeHint>,
    pub status: ScanStatus,
    pub engine: EngineStatus,
    /// Faces named automatically just now (the library needs saving).
    #[serde(skip)]
    pub changed: usize,
}

/// How much the People page shows (it asks for more as you scroll).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewRequest {
    /// Per person: how many suggestions.
    #[serde(default)]
    pub more: Vec<(i64, usize)>,
    /// Per person: how many recognised faces.
    #[serde(default)]
    pub recent: Vec<(i64, usize)>,
    /// How many unknown groups.
    #[serde(default)]
    pub groups: Option<usize>,
    /// How many poor faces.
    #[serde(default)]
    pub poor: Option<usize>,
}

/// A poor face (poorfaces.rs) and why it is one.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PoorFace {
    #[serde(flatten)]
    pub face: Suggestion,
    pub small: bool,
    pub blurry: bool,
    pub turned: bool,
}

const POOR: usize = 60;

/// Poor faces not marked "not important" (newest first, at most `n`):
/// (face, model, px, sharp, turn), and how many there are in all.
#[allow(clippy::type_complexity)]
fn poor_faces(conn: &Connection, n: usize) -> R<(Vec<(i64, i64, Option<f64>, Option<f64>, Option<f64>)>, usize)> {
    let poor = crate::poorfaces::poor_sql("f");
    let from = format!("FROM faces f JOIN media m ON m.id = f.media_id WHERE m.deleted_at IS NULL AND f.hidden = 0 AND {poor}");
    let total: i64 = conn.query_row(&format!("SELECT COUNT(*) {from}"), [], |r| r.get(0)).map_err(e)?;
    let rows = conn
        .prepare(&format!("SELECT f.id, f.model, f.px, f.sharp, f.turn {from} ORDER BY f.id DESC LIMIT ?"))
        .map_err(e)?
        .query_map([n as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    Ok((rows, total as usize))
}

const SUGGESTIONS: usize = 24;
const RECENT: usize = 12;
const GROUPS: usize = 24;
const SAMPLES: usize = 6;

/// 0–100 for people: 40 = barely suggested, 66 = ticked, 90 = named on its own.
pub fn confidence(model: i64, s: f32) -> u32 {
    let m = fg::metric(model);
    let top = m.auto.unwrap_or(m.sure + 0.1);
    (40.0 + 50.0 * (s - m.maybe) / (top - m.maybe)).clamp(1.0, 99.0).round() as u32
}

struct Shown {
    media: i64,
    frame_ms: i64,
    rect: [f32; 4],
}

fn face_places(conn: &Connection, ids: &[i64]) -> R<HashMap<i64, Shown>> {
    let mut out = HashMap::new();
    for chunk in ids.chunks(500) {
        let sql = format!("SELECT id, media_id, frame_ms, x, y, w, h FROM faces WHERE id IN ({})", vec!["?"; chunk.len()].join(","));
        let mut st = conn.prepare(&sql).map_err(e)?;
        let rows = st
            .query_map(params_from_iter(chunk.iter()), |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    Shown {
                        media: r.get(1)?,
                        frame_ms: r.get(2)?,
                        rect: [r.get::<_, f64>(3)? as f32, r.get::<_, f64>(4)? as f32, r.get::<_, f64>(5)? as f32, r.get::<_, f64>(6)? as f32],
                    },
                ))
            })
            .map_err(e)?;
        for r in rows {
            let (id, s) = r.map_err(e)?;
            out.insert(id, s);
        }
    }
    Ok(out)
}

/// Turns (face, similarity, model) into what the window shows.
struct Builder {
    places: HashMap<i64, Shown>,
    items: HashMap<i64, Item>,
}

impl Builder {
    fn new(conn: &Connection, faces: &[i64]) -> R<Builder> {
        let places = face_places(conn, faces)?;
        let media: Vec<i64> = places.values().map(|p| p.media).collect::<HashSet<_>>().into_iter().collect();
        let items = library::items_by_ids(conn, &media)?.into_iter().map(|i| (i.id, i)).collect();
        Ok(Builder { places, items })
    }
    fn get(&self, face: i64, s: f32, model: i64) -> Option<Suggestion> {
        let p = self.places.get(&face)?;
        let item = self.items.get(&p.media)?.clone();
        Some(Suggestion {
            face_id: face,
            item,
            frame_ms: p.frame_ms,
            x: p.rect[0],
            y: p.rect[1],
            w: p.rect[2],
            h: p.rect[3],
            confidence: confidence(model, s),
            sure: s >= fg::metric(model).sure,
        })
    }
}

/// Faces of a group, one per photo, for showing.
fn one_per_photo(faces: &[(i64, f32)], places: &HashMap<i64, Shown>, n: usize) -> Vec<(i64, f32)> {
    let mut seen = HashSet::new();
    faces.iter().filter(|(f, _)| places.get(f).is_some_and(|p| seen.insert(p.media))).take(n).copied().collect()
}

/// Per person: faces you confirmed, faces named automatically, and photos
/// showing them (in their folder, or named anywhere). For everybody at once:
/// two questions to the library, the rest is matched in memory.
fn everyones_counts(conn: &Connection, people: &[PersonMeta]) -> R<HashMap<i64, (usize, usize, usize)>> {
    let mut in_folder: HashMap<i64, usize> = HashMap::new();
    let mut st = conn.prepare("SELECT folder_id, COUNT(*) FROM media WHERE deleted_at IS NULL AND folder_id IS NOT NULL GROUP BY folder_id").map_err(e)?;
    for row in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))).map_err(e)? {
        let (folder, n) = row.map_err(e)?;
        in_folder.insert(folder, n as usize);
    }
    let of: HashMap<i64, &PersonMeta> = people.iter().map(|p| (p.id, p)).collect();
    let mut out: HashMap<i64, (usize, usize, usize)> =
        people.iter().map(|p| (p.id, (0, 0, p.inside.iter().filter_map(|f| in_folder.get(f)).sum()))).collect();
    // Photos of them that aren't in their folder, each once.
    let mut outside: HashSet<(i64, i64)> = HashSet::new();
    let mut st = conn
        .prepare("SELECT f.person_id, f.auto, f.media_id, m.folder_id FROM faces f JOIN media m ON m.id = f.media_id WHERE f.person_id IS NOT NULL AND m.deleted_at IS NULL")
        .map_err(e)?;
    let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)? != 0, r.get::<_, i64>(2)?, r.get::<_, Option<i64>>(3)?))).map_err(e)?;
    for row in rows {
        let (person, auto, media, folder) = row.map_err(e)?;
        let (Some(p), Some(n)) = (of.get(&person), out.get_mut(&person)) else { continue };
        if auto { n.1 += 1 } else { n.0 += 1 }
        if !folder.is_some_and(|f| p.inside.contains(&f)) && outside.insert((person, media)) {
            n.2 += 1;
        }
    }
    Ok(out)
}

/// The same for one person, asked the plain way (to check `everyones_counts`).
#[cfg(test)]
fn person_counts(conn: &Connection, p: &PersonMeta) -> R<(usize, usize, usize)> {
    let known: i64 = conn.query_row("SELECT COUNT(*) FROM faces f JOIN media m ON m.id = f.media_id WHERE f.person_id = ? AND f.auto = 0 AND m.deleted_at IS NULL", [p.id], |r| r.get(0)).map_err(e)?;
    let auto: i64 = conn.query_row("SELECT COUNT(*) FROM faces f JOIN media m ON m.id = f.media_id WHERE f.person_id = ? AND f.auto = 1 AND m.deleted_at IS NULL", [p.id], |r| r.get(0)).map_err(e)?;
    let inside: Vec<i64> = p.inside.iter().copied().collect();
    let sql = format!(
        "SELECT COUNT(*) FROM media WHERE deleted_at IS NULL AND (folder_id IN ({}) OR id IN (SELECT media_id FROM faces WHERE person_id = ?))",
        vec!["?"; inside.len().max(1)].join(",")
    );
    let mut args: Vec<i64> = if inside.is_empty() { vec![-1] } else { inside };
    args.push(p.id);
    let photos: i64 = conn.query_row(&sql, params_from_iter(args.iter()), |r| r.get(0)).map_err(e)?;
    Ok((known as usize, auto as usize, photos as usize))
}

/// Everything the People page shows.
pub fn review(lib: &dyn Lib, req: &ReviewRequest) -> R<Review> {
    let (views, facts) = analyse_all(lib)?;
    let conn = lib.conn();
    let changed = apply(&conn, &views)?;
    let more: HashMap<i64, usize> = req.more.iter().copied().collect();
    let recent_n: HashMap<i64, usize> = req.recent.iter().copied().collect();
    let groups_n = req.groups.unwrap_or(GROUPS);

    // Which faces will be shown (to look them up once).
    let mut people: Vec<&PersonMeta> = facts.people.iter().collect();
    people.sort_by(|a, b| library::fold(&facts.names[&a.id]).cmp(&library::fold(&facts.names[&b.id])).then(a.id.cmp(&b.id)));
    let mut wanted: Vec<i64> = Vec::new();
    let mut sugg: HashMap<i64, Vec<(i64, f32, i64)>> = HashMap::new();
    for v in &views {
        for (p, list) in &v.analysis.suggestions {
            sugg.entry(*p).or_default().extend(list.iter().map(|(f, s)| (*f, *s, v.model)));
        }
    }
    // Recognised automatically: newest first.
    let mut recent: HashMap<i64, Vec<(i64, i64)>> = HashMap::new();
    {
        let mut st = conn
            .prepare("SELECT f.person_id, f.id, f.model FROM faces f JOIN media m ON m.id = f.media_id WHERE f.auto = 1 AND f.person_id IS NOT NULL AND m.deleted_at IS NULL ORDER BY f.named_at DESC, f.id DESC")
            .map_err(e)?;
        let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))).map_err(e)?;
        for r in rows {
            let (p, f, m) = r.map_err(e)?;
            recent.entry(p).or_default().push((f, m));
        }
    }
    for p in &people {
        if let Some(l) = sugg.get(&p.id) {
            wanted.extend(l.iter().take(more.get(&p.id).copied().unwrap_or(SUGGESTIONS)).map(|x| x.0));
        }
        if let Some(l) = recent.get(&p.id) {
            wanted.extend(l.iter().take(recent_n.get(&p.id).copied().unwrap_or(RECENT)).map(|x| x.0));
        }
        for v in &views {
            if let Some(o) = v.analysis.owners.get(&p.id) {
                wanted.extend(o.faces.iter().take(3).map(|x| x.0));
            }
        }
    }
    let mut all_groups: Vec<(&fg::Group, i64)> = Vec::new();
    for v in &views {
        all_groups.extend(v.analysis.groups.iter().map(|g| (g, v.model)));
    }
    // Newer model first within the same size.
    all_groups.sort_by(|a, b| a.0.hidden.cmp(&b.0.hidden).then(b.0.photos.cmp(&a.0.photos)).then(b.1.cmp(&a.1)));
    let shown_groups: Vec<&(&fg::Group, i64)> = all_groups.iter().filter(|g| !g.0.hidden).take(groups_n).chain(all_groups.iter().filter(|g| g.0.hidden).take(100)).collect();
    for (g, _) in &shown_groups {
        wanted.extend(g.faces.iter().take(60).map(|x| x.0));
    }
    let (poor_rows, poor_total) = poor_faces(&conn, req.poor.unwrap_or(POOR))?;
    wanted.extend(poor_rows.iter().map(|x| x.0));
    let b = Builder::new(&conn, &wanted)?;

    let counts = everyones_counts(&conn, &facts.people)?;
    let mut out_people = Vec::new();
    for p in &people {
        let (known, recognised, photos) = counts.get(&p.id).copied().unwrap_or_default();
        let mut list = sugg.remove(&p.id).unwrap_or_default();
        list.sort_by(|a, b| b.2.cmp(&a.2).then(b.1.total_cmp(&a.1)));
        let total = list.len();
        let suggestions = list.iter().take(more.get(&p.id).copied().unwrap_or(SUGGESTIONS)).filter_map(|(f, s, m)| b.get(*f, *s, *m)).collect();
        let rec = recent.get(&p.id).map(|v| &v[..]).unwrap_or(&[]);
        let recent_list = rec
            .iter()
            .take(recent_n.get(&p.id).copied().unwrap_or(RECENT))
            .filter_map(|(f, m)| b.get(*f, fg::metric(*m).auto.unwrap_or(1.0), *m))
            .collect();
        let owner = views.iter().find_map(|v| {
            v.analysis.owners.get(&p.id).map(|o| OwnerHint { photos: o.photos, samples: o.faces.iter().take(3).filter_map(|(f, s)| b.get(*f, *s, v.model)).collect() })
        });
        out_people.push(PersonGroup {
            person: Person { folder: p.id, name: facts.names[&p.id].clone(), known, recognised, photos, unsure: 0 },
            suggestions,
            suggestions_total: total,
            recent: recent_list,
            recent_total: rec.len(),
            owner,
        });
    }
    let group = |g: &fg::Group, model: i64| -> UnknownGroup {
        let samples = one_per_photo(&g.faces, &b.places, SAMPLES).into_iter().filter_map(|(f, s)| b.get(f, s, model)).collect();
        UnknownGroup {
            key: g.faces.iter().map(|x| x.0).min().unwrap_or(0),
            face_ids: g.faces.iter().map(|x| x.0).collect(),
            samples,
            photos: g.photos,
            looks_like: g.looks_like.and_then(|(p, s)| facts.names.get(&p).map(|n| LooksLike { folder: p, name: n.clone(), confidence: confidence(model, s) })),
        }
    };
    let unknown = shown_groups.iter().filter(|g| !g.0.hidden).map(|g| group(g.0, g.1)).collect();
    let hidden = shown_groups.iter().filter(|g| g.0.hidden).map(|g| group(g.0, g.1)).collect();
    let rule = crate::poorfaces::rule();
    let poor = poor_rows
        .iter()
        .filter_map(|&(f, model, px, sharp, turn)| {
            let mut s = b.get(f, 0.0, model)?;
            (s.confidence, s.sure) = (0, false);
            Some(PoorFace { face: s, small: rule.small(px), blurry: rule.blurry(sharp), turned: rule.turned(turn) })
        })
        .collect();
    let mut merges = Vec::new();
    let mut seen = HashSet::new();
    for v in &views {
        for &(a, bb, s) in &v.analysis.merges {
            if seen.insert((a, bb)) {
                merges.push(MergeHint { a, a_name: facts.names[&a].clone(), b: bb, b_name: facts.names[&bb].clone(), confidence: confidence(v.model, s) });
            }
        }
    }
    Ok(Review {
        people: out_people,
        unknown,
        unknown_total: all_groups.iter().filter(|g| !g.0.hidden).count(),
        hidden,
        poor,
        poor_total,
        merges,
        status: status(&conn)?,
        engine: engine_status(&conn)?,
        changed,
    })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerProposal {
    pub person: i64,
    pub name: String,
    /// One face per photo, most alike first.
    pub faces: Vec<Suggestion>,
}

/// "Find me in this folder": the person who recurs across a person
/// folder's photos (or, once some are confirmed, the faces most like them).
pub fn find_owner(lib: &dyn Lib, person: i64) -> R<Option<OwnerProposal>> {
    // Make sure the graphs are current.
    let (_, facts) = analyse_all(lib)?;
    let Some(name) = facts.names.get(&person).cloned() else {
        return Err("That person's folder no longer exists.".into());
    };
    let cache = CACHE.lock().unwrap_or_else(|x| x.into_inner());
    let Some(c) = cache.as_ref() else { return Ok(None) };
    let mut models: Vec<&i64> = c.models.keys().collect();
    models.sort_unstable_by(|a, b| b.cmp(a));
    for &model in models {
        let st = &c.models[&model];
        let metas = facts.faces.get(&model).map(|v| &v[..]).unwrap_or(&[]);
        let input = fg::Input { faces: metas, people: &facts.people, rejects: &facts.rejects, not_same: &facts.not_same };
        if let Some(o) = fg::find_owner(&st.graph, &input, person) {
            let conn = lib.conn();
            let ids: Vec<i64> = o.faces.iter().map(|x| x.0).collect();
            let b = Builder::new(&conn, &ids)?;
            let faces = o.faces.iter().filter_map(|(f, s)| b.get(*f, *s, model)).collect();
            return Ok(Some(OwnerProposal { person, name, faces }));
        }
    }
    Ok(None)
}

// ---- decisions --------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Accepted {
    /// Faces named.
    pub named: usize,
    /// Of those, the ones less like the rest of their group: named for now,
    /// but the app doesn't learn from them and looks at them again by itself.
    pub unsure: usize,
    /// Kept for older windows: nothing is moved or tagged any more.
    pub moved: usize,
    pub tagged: usize,
}

/// The name of this person's folder. A folder that isn't a person (any more)
/// is refused: faces named after it would drop out of People altogether.
fn person_name(conn: &Connection, person: i64) -> R<String> {
    let row: Option<(String, i64)> = conn
        .query_row("SELECT name, person FROM folders WHERE id = ? AND deleted_at IS NULL", [person], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
        .map_err(e)?;
    match row {
        None => Err("That person's folder no longer exists.".into()),
        Some((name, 0)) => Err(format!("“{name}” isn't a person folder. Right-click it → Faces → Person folder, then try again.")),
        Some((name, _)) => Ok(name),
    }
}

// ---- undo: who faces were before ---------------------------------------------------------------

/// What was said about a face, to put it back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FaceWas {
    pub id: i64,
    pub person: Option<i64>,
    pub auto: bool,
    pub named_at: Option<i64>,
    pub hidden: bool,
    /// "Not this person" answers.
    pub rejects: Vec<i64>,
}

/// What is said about these faces now (asked for before naming, hiding or
/// rejecting them, so that can be undone).
pub fn said_about(conn: &Connection, ids: &[i64]) -> R<Vec<FaceWas>> {
    let mut out: Vec<FaceWas> = Vec::with_capacity(ids.len());
    let mut at: HashMap<i64, usize> = HashMap::new();
    for part in ids.chunks(500) {
        let list = crate::util::id_list(part);
        let mut st = conn.prepare(&format!("SELECT id, person_id, auto, named_at, hidden FROM faces WHERE id IN ({list})")).map_err(e)?;
        let rows = st
            .query_map([], |r| {
                Ok(FaceWas { id: r.get(0)?, person: r.get(1)?, auto: r.get::<_, i64>(2)? != 0, named_at: r.get(3)?, hidden: r.get::<_, i64>(4)? != 0, rejects: Vec::new() })
            })
            .map_err(e)?;
        for w in rows {
            let w = w.map_err(e)?;
            at.insert(w.id, out.len());
            out.push(w);
        }
        let mut st = conn.prepare(&format!("SELECT face_id, folder_id FROM face_rejects WHERE face_id IN ({list}) ORDER BY folder_id")).map_err(e)?;
        for row in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))).map_err(e)? {
            let (face, folder) = row.map_err(e)?;
            if let Some(&k) = at.get(&face) {
                out[k].rejects.push(folder);
            }
        }
    }
    Ok(out)
}

/// Undo: these faces are who they were. Faces and folders gone meanwhile are
/// skipped. Returns how many were put back.
pub fn put_back(conn: &Connection, was: &[FaceWas]) -> R<usize> {
    let tx = crate::util::Step::begin(conn).map_err(e)?;
    let mut n = 0;
    for w in was {
        let done = tx
            .execute(
                "UPDATE faces SET person_id = (SELECT id FROM folders WHERE id = ?2), auto = ?3, named_at = ?4, hidden = ?5 WHERE id = ?1",
                params![w.id, w.person, w.auto as i64, w.named_at, w.hidden as i64],
            )
            .map_err(e)?;
        if done == 0 {
            continue;
        }
        n += done;
        tx.execute("DELETE FROM face_rejects WHERE face_id = ?", [w.id]).map_err(e)?;
        for p in &w.rejects {
            tx.execute("INSERT OR IGNORE INTO face_rejects(face_id, folder_id) SELECT ?1, id FROM folders WHERE id = ?2", [w.id, *p]).map_err(e)?;
        }
    }
    tx.commit().map_err(e)?;
    Ok(n)
}

/// "These faces are this person": confirmed (it learns from them). Files
/// are not moved or changed; the person's page shows them wherever they are.
pub fn accept(conn: &Connection, face_ids: &[i64], person: i64) -> R<Accepted> {
    person_name(conn, person)?;
    let tx = crate::util::Step::begin(conn).map_err(e)?;
    let t = now();
    let mut n = 0;
    for fid in face_ids {
        n += tx.execute("UPDATE faces SET person_id = ?, auto = 0, named_at = ?, hidden = 0 WHERE id = ?", params![person, t, fid]).map_err(e)?;
        tx.execute("DELETE FROM face_rejects WHERE face_id = ? AND folder_id = ?", [*fid, person]).map_err(e)?;
    }
    tx.commit().map_err(e)?;
    Ok(Accepted { named: n, ..Default::default() })
}

/// "Confirm the ticked ones of everybody": (person, their faces), all of them or none.
pub fn accept_all(conn: &Connection, answers: &[(i64, Vec<i64>)]) -> R<usize> {
    let tx = crate::util::Step::begin(conn).map_err(e)?;
    let mut n = 0;
    for (person, faces) in answers {
        n += accept(&tx, faces, *person)?.named;
    }
    tx.commit().map_err(e)?;
    Ok(n)
}

/// How like the middle of their group these faces are: (face, model,
/// likeness, clearly typical), the least typical first.
fn in_group(conn: &Connection, face_ids: &[i64]) -> R<Vec<(i64, i64, f32, bool)>> {
    let mut by_model: HashMap<i64, Vec<(i64, Vec<f32>)>> = HashMap::new();
    for part in face_ids.chunks(500) {
        let mut st = conn.prepare(&format!("SELECT id, model, descriptor FROM faces WHERE id IN ({})", crate::util::id_list(part))).map_err(e)?;
        for row in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, from_blob(&r.get::<_, Vec<u8>>(2)?)))).map_err(e)? {
            let (id, model, print) = row.map_err(e)?;
            by_model.entry(model).or_default().push((id, print));
        }
    }
    let mut out = Vec::with_capacity(face_ids.len());
    for (model, faces) in by_model {
        let likeness = fg::likeness_to_middle(model, &faces.iter().map(|f| &f.1[..]).collect::<Vec<_>>());
        out.extend(faces.iter().zip(likeness).map(|(f, s)| (f.0, model, s, s >= fg::typical(model))));
    }
    out.sort_by(|a, b| a.2.total_cmp(&b.2).then(a.0.cmp(&b.0)));
    Ok(out)
}

/// A found group ("Person 3 · 312 photos") is this person. Nobody looked at
/// each of its faces, so only the clearly typical ones are confirmed (the app
/// learns from them); the others are named like those the app recognises by
/// itself, which it takes back or asks about when they don't fit. `seen`:
/// faces you did look at one by one: confirmed too.
pub fn accept_group(conn: &Connection, face_ids: &[i64], person: i64, seen: &[i64]) -> R<Accepted> {
    let mut sure: Vec<i64> = in_group(conn, face_ids)?.into_iter().filter(|f| f.3).map(|f| f.0).collect();
    sure.extend(seen.iter().filter(|f| face_ids.contains(f)));
    let sure: HashSet<i64> = sure.into_iter().collect();
    let tx = crate::util::Step::begin(conn).map_err(e)?;
    let named = accept(&tx, face_ids, person)?.named;
    let mut unsure = 0;
    for f in face_ids.iter().filter(|f| !sure.contains(f)) {
        unsure += tx.execute("UPDATE faces SET auto = 1 WHERE id = ?", [*f]).map_err(e)?;
    }
    tx.commit().map_err(e)?;
    Ok(Accepted { named, unsure, ..Default::default() })
}

/// "See all" of a found group: its faces, the least typical first (`skip` of them left out, `take` at most).
pub fn group_faces(conn: &Connection, face_ids: &[i64], skip: usize, take: usize) -> R<Vec<Suggestion>> {
    let page: Vec<(i64, i64, f32, bool)> = in_group(conn, face_ids)?.into_iter().skip(skip).take(take).collect();
    let b = Builder::new(conn, &page.iter().map(|f| f.0).collect::<Vec<_>>())?;
    Ok(page.iter().filter_map(|&(f, model, s, sure)| b.get(f, s, model).map(|x| Suggestion { sure, ..x })).collect())
}

/// "Not this person": never suggested or named as them again.
pub fn reject(conn: &Connection, face_ids: &[i64], person: i64) -> R<()> {
    let tx = crate::util::Step::begin(conn).map_err(e)?;
    for fid in face_ids {
        tx.execute("INSERT OR IGNORE INTO face_rejects(face_id, folder_id) VALUES (?, ?)", [*fid, person]).map_err(e)?;
        tx.execute("UPDATE faces SET person_id = NULL, auto = 0, named_at = NULL WHERE id = ? AND person_id = ?", [*fid, person]).map_err(e)?;
    }
    tx.commit().map_err(e)?;
    Ok(())
}

/// `new_person_seen` where nobody looked at the faces one by one.
#[cfg(test)]
pub fn new_person(conn: &Connection, name: &str, parent: Option<i64>, face_ids: &[i64], group: bool) -> R<(i64, Accepted)> {
    new_person_seen(conn, name, parent, face_ids, group, &[])
}

/// A new person from these faces (`group`: a found group nobody looked through, but for the faces in `seen`):
/// make their person folder, then name the faces. All of it or nothing.
pub fn new_person_seen(conn: &Connection, name: &str, parent: Option<i64>, face_ids: &[i64], group: bool, seen: &[i64]) -> R<(i64, Accepted)> {
    let tx = crate::util::Step::begin(conn).map_err(e)?;
    let id = library::create_folder(&tx, parent, name)?;
    set_person(&tx, id, true)?;
    let a = if group { accept_group(&tx, face_ids, id, seen)? } else { accept(&tx, face_ids, id)? };
    tx.commit().map_err(e)?;
    Ok((id, a))
}

/// "Not important" (or show again): hidden faces are never suggested or
/// named; their group is listed under Hidden people.
pub fn hide(conn: &Connection, face_ids: &[i64], hidden: bool) -> R<usize> {
    let tx = crate::util::Step::begin(conn).map_err(e)?;
    let mut n = 0;
    for fid in face_ids {
        n += if hidden {
            tx.execute("UPDATE faces SET hidden = 1, person_id = NULL, auto = 0, named_at = NULL WHERE id = ? AND (person_id IS NULL OR auto = 1)", [*fid])
        } else {
            tx.execute("UPDATE faces SET hidden = 0 WHERE id = ?", [*fid])
        }
        .map_err(e)?;
    }
    tx.commit().map_err(e)?;
    Ok(n)
}

/// Everything joining two people changed, so it can be undone.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PeopleMerge {
    pub keep: i64,
    pub other: i64,
    /// Faces that were `other`.
    pub faces: Vec<i64>,
    /// Faces that were said not to be `other`, and those of them for whom "not `keep`" is new.
    pub rejects: Vec<i64>,
    pub rejects_new: Vec<i64>,
    /// "Not the same person" answers taken away and added.
    pub not_same_gone: Vec<(i64, i64)>,
    pub not_same_new: Vec<(i64, i64)>,
    /// `keep` wasn't a person folder before.
    pub made_person: bool,
}

/// Two person folders are the same person: `other`'s faces (and "not this
/// person" and "not the same person" answers) go to `keep`; `other` stays as an
/// ordinary folder.
pub fn merge_people(conn: &Connection, keep: i64, other: i64) -> R<PeopleMerge> {
    if keep == other {
        return Err("That's the same person.".into());
    }
    person_name(conn, keep)?;
    person_name(conn, other)?;
    let tx = crate::util::Step::begin(conn).map_err(e)?;
    let m = join_people(&tx, keep, other)?;
    tx.commit().map_err(e)?;
    Ok(m)
}

/// The same inside a transaction (or a folder merge, organize.rs): `other` is
/// a person folder, `keep` becomes one if it isn't.
pub(crate) fn join_people(tx: &Connection, keep: i64, other: i64) -> R<PeopleMerge> {
    let ids = |sql: &str| -> R<Vec<i64>> { tx.prepare(sql).map_err(e)?.query_map([other], |r| r.get(0)).map_err(e)?.collect::<rusqlite::Result<_>>().map_err(e) };
    let mut m = PeopleMerge { keep, other, ..Default::default() };
    m.faces = ids("SELECT id FROM faces WHERE person_id = ?")?;
    tx.execute("UPDATE faces SET person_id = ? WHERE person_id = ?", [keep, other]).map_err(e)?;
    m.rejects = ids("SELECT face_id FROM face_rejects WHERE folder_id = ?")?;
    for &face in &m.rejects {
        // (Not for a face that is named as them: one answer would contradict the other.)
        let new = tx
            .execute(
                "INSERT OR IGNORE INTO face_rejects(face_id, folder_id) SELECT id, ?2 FROM faces WHERE id = ?1 AND IFNULL(person_id, -1) <> ?2",
                [face, keep],
            )
            .map_err(e)?;
        if new > 0 {
            m.rejects_new.push(face);
        }
    }
    tx.execute("DELETE FROM face_rejects WHERE folder_id = ?", [other]).map_err(e)?;
    m.not_same_gone = tx
        .prepare("SELECT a, b FROM face_not_same WHERE a = ?1 OR b = ?1")
        .map_err(e)?
        .query_map([other], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    tx.execute("DELETE FROM face_not_same WHERE a = ?1 OR b = ?1", [other]).map_err(e)?;
    for &(a, b) in &m.not_same_gone {
        let third = if a == other { b } else { a };
        let pair = (third.min(keep), third.max(keep));
        if third != keep && tx.execute("INSERT OR IGNORE INTO face_not_same(a, b) VALUES (?, ?)", [pair.0, pair.1]).map_err(e)? > 0 {
            m.not_same_new.push(pair);
        }
    }
    m.made_person = tx.execute("UPDATE folders SET person = 1 WHERE id = ? AND person = 0", [keep]).map_err(e)? > 0;
    tx.execute("UPDATE folders SET person = 0 WHERE id = ?", [other]).map_err(e)?;
    Ok(m)
}

/// Undo of `merge_people`: the faces that were `other` (and weren't named
/// anew since) are again, with the answers about them.
pub fn part_people(conn: &Connection, m: &PeopleMerge) -> R<()> {
    let tx = crate::util::Step::begin(conn).map_err(e)?;
    split_people(&tx, m)?;
    tx.commit().map_err(e)
}

pub(crate) fn split_people(tx: &Connection, m: &PeopleMerge) -> R<()> {
    tx.execute("UPDATE folders SET person = 1 WHERE id = ?", [m.other]).map_err(e)?;
    if m.made_person {
        tx.execute("UPDATE folders SET person = 0 WHERE id = ?", [m.keep]).map_err(e)?;
    }
    for face in &m.faces {
        tx.execute("UPDATE faces SET person_id = ?1 WHERE id = ?2 AND person_id = ?3", [m.other, *face, m.keep]).map_err(e)?;
    }
    for face in &m.rejects_new {
        tx.execute("DELETE FROM face_rejects WHERE face_id = ? AND folder_id = ?", [*face, m.keep]).map_err(e)?;
    }
    for face in &m.rejects {
        tx.execute("INSERT OR IGNORE INTO face_rejects(face_id, folder_id) SELECT id, ?2 FROM faces WHERE id = ?1", [*face, m.other]).map_err(e)?;
    }
    for (a, b) in &m.not_same_new {
        tx.execute("DELETE FROM face_not_same WHERE a = ? AND b = ?", [a, b]).map_err(e)?;
    }
    for (a, b) in &m.not_same_gone {
        tx.execute("INSERT OR IGNORE INTO face_not_same(a, b) VALUES (?, ?)", [a, b]).map_err(e)?;
    }
    Ok(())
}

/// "Not the same person": never offered for merging again.
pub fn not_same(conn: &Connection, a: i64, b: i64) -> R<()> {
    conn.execute("INSERT OR IGNORE INTO face_not_same(a, b) VALUES (?, ?)", [a.min(b), a.max(b)]).map_err(e)?;
    Ok(())
}

// ---- face search off for some folders ------------------------------------------------------

/// Folders where face search is off ("Disable face search for this folder"),
/// kept as a list of folder ids in the library's settings (no new columns).
/// Everything inside them, subfolders too, is never scanned for faces.
const OFF_KEY: &str = "faces_off_folders";

/// " AND IFNULL(folder_id, -1) NOT IN (…)" for queries of what to scan
/// (empty when face search is on everywhere). Kept up to date by `refresh_off`.
static OFF_SQL: Mutex<String> = Mutex::new(String::new());

pub fn off_sql() -> String {
    OFF_SQL.lock().unwrap_or_else(|x| x.into_inner()).clone()
}

/// The folders where face search was turned off (not their subfolders).
pub fn off_folders(conn: &Connection) -> R<Vec<i64>> {
    let raw: Option<String> = conn
        .query_row("SELECT value FROM settings WHERE key = ?", [OFF_KEY], |r| r.get(0))
        .optional()
        .map_err(e)?;
    Ok(raw.and_then(|j| serde_json::from_str::<Vec<i64>>(&j).ok()).unwrap_or_default())
}

/// Those folders and everything inside them.
fn off_tree(conn: &Connection) -> R<Vec<i64>> {
    let roots = off_folders(conn)?;
    if roots.is_empty() {
        return Ok(Vec::new());
    }
    library::descendants(conn, &roots)
}

/// Work out `off_sql` again (after a change, at unlock, before queueing).
pub fn refresh_off(conn: &Connection) -> R<()> {
    let tree = off_tree(conn)?;
    let sql = if tree.is_empty() {
        String::new()
    } else {
        format!(" AND IFNULL(folder_id, -1) NOT IN ({})", crate::util::id_list(&tree))
    };
    *OFF_SQL.lock().unwrap_or_else(|x| x.into_inner()) = sql;
    Ok(())
}

/// Items waiting in the scan queue that are inside a folder with face search
/// off leave the queue (as if never asked). Returns how many.
fn dequeue_off(conn: &Connection) -> R<usize> {
    refresh_off(conn)?;
    let tree = off_tree(conn)?;
    if tree.is_empty() {
        return Ok(0);
    }
    let list = crate::util::id_list(&tree);
    conn.execute(&format!("UPDATE media SET faces_state = 0 WHERE faces_state = 2 AND folder_id IN ({list})"), []).map_err(e)
}

/// "Disable / Enable face search for this folder". Turning it off takes the
/// folder's items out of the scan queue (faces already found stay; "Delete
/// face data…" removes them). Turning it on again puts the items not scanned
/// yet in the queue, when face search is in use at all. Returns how many items
/// left or joined the queue.
pub fn set_folder_off(conn: &Connection, folder: i64, off: bool) -> R<usize> {
    let mut list = off_folders(conn)?;
    list.retain(|&f| f != folder);
    if off {
        list.push(folder);
    }
    list.sort_unstable();
    conn.execute(
        "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![OFF_KEY, serde_json::to_string(&list).map_err(|x| x.to_string())?],
    )
    .map_err(e)?;
    if off {
        return dequeue_off(conn);
    }
    refresh_off(conn)?;
    if !in_use(conn)? {
        return Ok(0);
    }
    let inside = library::descendants(conn, &[folder])?;
    let marks = crate::util::id_list(&inside);
    conn.execute(
        &format!(
            "UPDATE media SET faces_state = 2 WHERE faces_state = 0 AND deleted_at IS NULL AND kind IN ('image', 'gif', 'video') AND folder_id IN ({marks}){}",
            off_sql()
        ),
        [],
    )
    .map_err(e)
}

/// Whether face search is off for this folder (itself, or a folder it is inside).
#[cfg(test)]
fn folder_off(conn: &Connection, folder: i64) -> R<bool> {
    Ok(off_tree(conn)?.contains(&folder))
}

/// "Stop face search": everything waiting to be scanned leaves the queue
/// ("Scan for faces" puts it back), and nothing here now is queued by itself
/// later (only what comes after this). Faces already found stay. Returns how many.
pub fn stop(conn: &Connection) -> R<usize> {
    leave_unscanned(conn, "1")?;
    conn.execute("UPDATE media SET faces_state = 0 WHERE faces_state = 2", []).map_err(e)
}

/// "Delete face data…" for a folder and everything inside it: every face found
/// in its items goes, with the names given to them and the answers about them
/// ("not this person", "not the same"); the items count as never scanned. The
/// pictures themselves don't change. Returns how many faces were deleted.
pub fn delete_folder_faces(conn: &Connection, folder: i64) -> R<usize> {
    let inside = library::descendants(conn, &[folder])?;
    delete_faces_of(conn, &format!("SELECT id FROM media WHERE folder_id IN ({})", crate::util::id_list(&inside)))
}

/// "Delete face data…" for chosen items (a selection).
pub fn delete_item_faces(conn: &Connection, ids: &[i64]) -> R<usize> {
    if ids.is_empty() {
        return Ok(0);
    }
    delete_faces_of(conn, &format!("SELECT id FROM media WHERE id IN ({})", crate::util::id_list(ids)))
}

/// Forgets the faces of the items `items` (an SQL list of media ids) and marks them unscanned.
fn delete_faces_of(conn: &Connection, items: &str) -> R<usize> {
    let tx = crate::util::Step::begin(conn).map_err(e)?;
    tx.execute(&format!("DELETE FROM face_rejects WHERE face_id IN (SELECT id FROM faces WHERE media_id IN ({items}))"), []).map_err(e)?;
    // "Not the same person" answers are about person folders, not faces: they stay.
    let n = tx.execute(&format!("DELETE FROM faces WHERE media_id IN ({items})"), []).map_err(e)?;
    tx.execute(&format!("UPDATE media SET faces_state = 0 WHERE id IN ({items})"), []).map_err(e)?;
    leave_unscanned(&tx, &format!("id IN ({items})"))?;
    tx.commit().map_err(e)?;
    // The caller holds the library while the analysis (holding CACHE) may be
    // waiting for it: never wait for CACHE here (that was a deadlock). A busy
    // analysis learns about the deleted faces anyway (temp.faces_dirty).
    if let Ok(mut c) = CACHE.try_lock() {
        *c = None;
    }
    Ok(n)
}

// ---- after an import --------------------------------------------------------------------------

/// Items imported since `since` (seconds): queued for face scanning when
/// face recognition is in use. Returns the pictures and videos imported.
pub fn after_import(conn: &Connection, since: i64) -> R<Vec<i64>> {
    let ids: Vec<i64> = conn
        .prepare("SELECT id FROM media WHERE deleted_at IS NULL AND imported_at >= ? AND kind IN ('image','gif','video') ORDER BY id")
        .map_err(e)?
        .query_map([since], |r| r.get(0))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    if ids.is_empty() || !ready_for_new(conn)? {
        return Ok(Vec::new());
    }
    let tx = crate::util::Step::begin(conn).map_err(e)?;
    for part in ids.chunks(500) {
        tx.execute(&format!("UPDATE media SET faces_state = 2 WHERE faces_state = 0 AND id IN ({}){}", crate::util::id_list(part), off_sql()), []).map_err(e)?;
    }
    tx.commit().map_err(e)?;
    Ok(ids)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SortOffer {
    pub folder: i64,
    pub name: String,
    /// Items showing them that aren't in their folder yet (each stored file once).
    pub items: Vec<Item>,
    /// Those of them that are in another person's folder: (item, that person's
    /// name). They are copied (free copies), so they don't leave that folder.
    pub elsewhere: Vec<(i64, String)>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SortOffers {
    /// Of these items, still waiting to be scanned.
    pub waiting: usize,
    /// Of these items (pictures, GIFs, videos), never scanned and not queued.
    pub unscanned: usize,
    /// Of these items, the ones that couldn't be read.
    pub failed: usize,
    /// How many people you confirmed faces of (0: there is nobody to sort by yet).
    pub people: usize,
    pub offers: Vec<SortOffer>,
    #[serde(skip)]
    pub changed: usize,
}

/// Fewest items for "47 of these are Baran — put them in his folder?".
pub const SORT_MIN: usize = 3;

/// Of these (newly imported) items: who is in them, and which aren't in
/// that person's folder yet. Runs the automatic naming first.
pub fn sort_offers(lib: &dyn Lib, ids: &[i64]) -> R<SortOffers> {
    offers_for(lib, ids, SORT_MIN)
}

/// "Sort people into their folders": every recognised person with the items
/// showing them anywhere in the vault that aren't in their folder yet.
pub fn sort_all(lib: &dyn Lib) -> R<SortOffers> {
    let ids: Vec<i64> = {
        let conn = lib.conn();
        let mut st = conn
            .prepare("SELECT DISTINCT f.media_id FROM faces f JOIN media m ON m.id = f.media_id WHERE f.person_id IS NOT NULL AND f.hidden = 0 AND m.deleted_at IS NULL ORDER BY f.media_id")
            .map_err(e)?;
        let rows = st.query_map([], |r| r.get(0)).map_err(e)?;
        rows.collect::<rusqlite::Result<Vec<i64>>>().map_err(e)?
    };
    offers_for(lib, &ids, 1)
}

/// "Sort into person folders" for some items only (right-click on items) or one
/// folder and its subfolders (right-click on a folder, or inside it).
pub fn sort_scoped(lib: &dyn Lib, ids: &[i64], folder: Option<i64>) -> R<SortOffers> {
    let ids: Vec<i64> = match folder {
        Some(f) => {
            let conn = lib.conn();
            scannable_ids(&conn, &ScanRequest { folder: Some(f), ..Default::default() })?
        }
        None => ids.to_vec(),
    };
    offers_for(lib, &ids, 1)
}

fn offers_for(lib: &dyn Lib, ids: &[i64], min: usize) -> R<SortOffers> {
    let (views, facts) = analyse_all(lib)?;
    let people = facts.people.iter().filter(|p| views.iter().any(|v| v.analysis.confirmed.get(&p.id).is_some_and(|n| *n > 0))).count();
    let conn = lib.conn();
    let changed = apply(&conn, &views)?;
    let (mut waiting, mut unscanned, mut failed) = (0, 0, 0);
    // Where each item is, and who is in it: read in one go and matched in
    // memory. (Asking about every item and every person one by one held the
    // whole library for minutes.)
    let mut folder_of: HashMap<i64, Option<i64>> = HashMap::with_capacity(ids.len());
    // Which stored file each has, and the folders that file is in (free copies share one).
    let mut file_of: HashMap<i64, String> = HashMap::with_capacity(ids.len());
    let mut places: HashMap<String, HashSet<i64>> = HashMap::new();
    let mut who: HashMap<i64, HashSet<i64>> = HashMap::new();
    for part in ids.chunks(500) {
        let list = crate::util::id_list(part);
        let mut st = conn.prepare(&format!("SELECT id, folder_id, faces_state, kind IN ('image', 'gif', 'video'), object_id FROM media WHERE deleted_at IS NULL AND id IN ({list})")).map_err(e)?;
        for row in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?, r.get::<_, i64>(2)?, r.get::<_, bool>(3)?, r.get::<_, String>(4)?))).map_err(e)? {
            let (id, folder, state, scannable, file) = row.map_err(e)?;
            folder_of.insert(id, folder);
            file_of.insert(id, file);
            match state {
                2 => waiting += 1,
                0 if scannable => unscanned += 1,
                -1 => failed += 1,
                _ => {}
            }
        }
        let mut st = conn
            .prepare(&format!(
                "SELECT object_id, folder_id FROM media WHERE deleted_at IS NULL AND folder_id IS NOT NULL \
                 AND object_id IN (SELECT object_id FROM media WHERE id IN ({list}))"
            ))
            .map_err(e)?;
        for row in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))).map_err(e)? {
            let (file, folder) = row.map_err(e)?;
            places.entry(file).or_default().insert(folder);
        }
        // ("+": by the item; SQLite would rather read everything of every person.)
        let mut st = conn.prepare(&format!("SELECT DISTINCT person_id, media_id FROM faces WHERE media_id IN ({list}) AND +person_id IS NOT NULL")).map_err(e)?;
        for row in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))).map_err(e)? {
            let (person, media) = row.map_err(e)?;
            who.entry(person).or_default().insert(media);
        }
    }
    let mut owners: HashMap<i64, Vec<&PersonMeta>> = HashMap::new();
    for p in &facts.people {
        for f in &p.inside {
            owners.entry(*f).or_default().push(p);
        }
    }
    // Whose folder an item would leave by moving it to `p` (the closest one, for folders in folders).
    let leaves = |id: i64, p: &PersonMeta| -> Option<i64> {
        let of = owners.get(&(*folder_of.get(&id)?)?)?;
        of.iter().filter(|q| q.id != p.id && !q.inside.contains(&p.id)).min_by_key(|q| (q.inside.len(), q.id)).map(|q| q.id)
    };
    let mut found: Vec<(&PersonMeta, Vec<i64>)> = Vec::new();
    for p in &facts.people {
        let Some(theirs) = who.get(&p.id) else { continue };
        // In the order they were given; each stored file once, and not one that has an item in their folder already.
        let mut list: Vec<i64> = Vec::new();
        let mut at: HashMap<&str, usize> = HashMap::new();
        for id in ids.iter().copied().filter(|id| theirs.contains(id)) {
            let Some(file) = file_of.get(&id) else { continue };
            if places.get(file).is_some_and(|v| v.iter().any(|f| p.inside.contains(f))) {
                continue;
            }
            match at.get(file.as_str()) {
                None => {
                    at.insert(file, list.len());
                    list.push(id);
                }
                // Of several, one that can be moved without leaving somebody else's folder.
                Some(&k) if leaves(list[k], p).is_some() && leaves(id, p).is_none() => list[k] = id,
                _ => {}
            }
        }
        if list.len() >= min {
            found.push((p, list));
        }
    }
    let needed: Vec<i64> = found.iter().flat_map(|x| x.1.iter().copied()).collect::<HashSet<_>>().into_iter().collect();
    let items: HashMap<i64, Item> = library::items_by_ids(&conn, &needed)?.into_iter().map(|i| (i.id, i)).collect();
    drop(conn);
    let mut offers: Vec<SortOffer> = found
        .into_iter()
        .map(|(p, list)| SortOffer {
            folder: p.id,
            name: facts.names[&p.id].clone(),
            elsewhere: list.iter().filter_map(|&id| leaves(id, p).map(|q| (id, facts.names[&q].clone()))).collect(),
            items: list.iter().filter_map(|id| items.get(id).cloned()).collect(),
        })
        .collect();
    offers.sort_by_key(|o| std::cmp::Reverse(o.items.len()));
    Ok(SortOffers { waiting, unscanned, failed, people, offers, changed })
}

// ---- faces of items ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FaceBox {
    pub id: i64,
    pub frame_ms: i64,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub person: Option<i64>,
    /// Named automatically (not by you).
    pub auto: bool,
    /// Marked "not important" (only listed when asked for).
    pub hidden: bool,
    /// Too small, blurry or turned to be trusted (poorfaces.rs); the viewer
    /// shows these only when asked. Never set for a face you named.
    pub poor: bool,
}

/// Faces found in one item (for "which one is them?").
pub fn faces_of(conn: &Connection, media: i64) -> R<Vec<FaceBox>> {
    faces_of_with(conn, media, false)
}

/// Faces of one item, the "not important" ones too when `hidden` is set
/// (so one marked by mistake can be fixed).
pub fn faces_of_with(conn: &Connection, media: i64, hidden: bool) -> R<Vec<FaceBox>> {
    let sql = format!(
        "SELECT id, frame_ms, x, y, w, h, person_id, auto, hidden, {} FROM faces WHERE media_id = ?{} ORDER BY x",
        crate::poorfaces::poor_sql("faces"),
        if hidden { "" } else { " AND hidden = 0" }
    );
    conn.prepare(&sql)
        .map_err(e)?
        .query_map([media], |r| {
            Ok(FaceBox {
                id: r.get(0)?,
                frame_ms: r.get(1)?,
                x: r.get(2)?,
                y: r.get(3)?,
                w: r.get(4)?,
                h: r.get(5)?,
                person: r.get(6)?,
                auto: r.get::<_, i64>(7)? != 0,
                hidden: r.get::<_, i64>(8)? != 0,
                poor: r.get::<_, i64>(9)? != 0,
            })
        })
        .map_err(e)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(e)
}

/// The faces of an item as they were, whole, to put them back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FacesBefore {
    pub media: i64,
    state: i64,
    model: i64,
    faces: Vec<FaceRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FaceRow {
    was: FaceWas,
    frame_ms: i64,
    rect: [f64; 4],
    score: f64,
    /// The stored fingerprint, as hex.
    print: String,
    model: i64,
    px: Option<f64>,
    sharp: Option<f64>,
    turn: Option<f64>,
}

fn faces_now(conn: &Connection, media: i64) -> R<Option<FacesBefore>> {
    let Some((state, model)) = conn
        .query_row("SELECT faces_state, IFNULL(faces_model, 0) FROM media WHERE id = ?", [media], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
        .map_err(e)?
    else {
        return Ok(None);
    };
    let mut faces: Vec<FaceRow> = conn
        .prepare("SELECT id, frame_ms, x, y, w, h, score, descriptor, model, px, sharp, turn FROM faces WHERE media_id = ? ORDER BY id")
        .map_err(e)?
        .query_map([media], |r| {
            Ok(FaceRow {
                was: FaceWas { id: r.get(0)?, person: None, auto: false, named_at: None, hidden: false, rejects: Vec::new() },
                frame_ms: r.get(1)?,
                rect: [r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?],
                score: r.get(6)?,
                print: hex::encode(r.get::<_, Vec<u8>>(7)?),
                model: r.get(8)?,
                px: r.get(9)?,
                sharp: r.get(10)?,
                turn: r.get(11)?,
            })
        })
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    let mut said: HashMap<i64, FaceWas> = said_about(conn, &faces.iter().map(|f| f.was.id).collect::<Vec<_>>())?.into_iter().map(|w| (w.id, w)).collect();
    for f in &mut faces {
        if let Some(w) = said.remove(&f.was.id) {
            f.was = w;
        }
    }
    Ok(Some(FacesBefore { media, state, model, faces }))
}

/// "Reset and re-scan": forget every face found in these items (names,
/// "not important", "this isn't X" answers) and scan them again from
/// scratch (also where face search is off: you asked for these). Returns
/// what was forgotten, for [`put_faces_back`].
pub fn reset(conn: &Connection, media: &[i64]) -> R<Vec<FacesBefore>> {
    let tx = crate::util::Step::begin(conn).map_err(e)?;
    let mut before = Vec::new();
    for &m in media {
        before.extend(faces_now(&tx, m)?);
        tx.execute("DELETE FROM face_rejects WHERE face_id IN (SELECT id FROM faces WHERE media_id = ?1)", [m]).map_err(e)?;
        tx.execute("DELETE FROM faces WHERE media_id = ?", [m]).map_err(e)?;
        tx.execute("UPDATE media SET faces_state = 2 WHERE id = ? AND kind IN ('image', 'gif', 'video')", [m]).map_err(e)?;
    }
    tx.commit().map_err(e)?;
    Ok(before)
}

/// Undo of [`reset`]: these items have the faces they had, with everything
/// said about them, in place of what was found since.
pub fn put_faces_back(conn: &Connection, before: &[FacesBefore]) -> R<()> {
    let tx = crate::util::Step::begin(conn).map_err(e)?;
    for b in before {
        let there = tx.execute("UPDATE media SET faces_state = ?2, faces_model = ?3 WHERE id = ?1", [b.media, b.state, b.model]).map_err(e)?;
        if there == 0 {
            continue; // deleted for good meanwhile
        }
        tx.execute("DELETE FROM face_rejects WHERE face_id IN (SELECT id FROM faces WHERE media_id = ?1)", [b.media]).map_err(e)?;
        tx.execute("DELETE FROM faces WHERE media_id = ?", [b.media]).map_err(e)?;
        for f in &b.faces {
            let print = hex::decode(&f.print).map_err(|x| x.to_string())?;
            // (Its number may belong to another face by now.)
            tx.execute(
                "INSERT INTO faces(id, media_id, frame_ms, x, y, w, h, score, descriptor, model, px, sharp, turn) \
                 VALUES ((SELECT ?1 WHERE NOT EXISTS(SELECT 1 FROM faces WHERE id = ?1)), ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                params![f.was.id, b.media, f.frame_ms, f.rect[0], f.rect[1], f.rect[2], f.rect[3], f.score, print, f.model, f.px, f.sharp, f.turn],
            )
            .map_err(e)?;
            let id = tx.last_insert_rowid();
            put_back(&tx, &[FaceWas { id, ..f.was.clone() }])?;
        }
    }
    tx.commit().map_err(e)
}

/// Faces of many items at once (for face boxes on the grid), by item.
pub fn faces_of_many(conn: &Connection, media: &[i64]) -> R<Vec<(i64, Vec<FaceBox>)>> {
    let mut out = Vec::new();
    for &m in media.iter().take(2000) {
        let f = faces_of(conn, m)?;
        if !f.is_empty() {
            out.push((m, f));
        }
    }
    Ok(out)
}

/// Photos in a person's folder with several faces and no answer yet (older windows).
pub fn unsure_items(conn: &Connection, person: i64) -> R<Vec<Item>> {
    let folder_items = library::query_items(conn, &library::ItemFilter { folder: Some(Some(person)), recursive: true, ..Default::default() })?;
    let mut out = Vec::new();
    for it in folder_items {
        let faces = faces_of(conn, it.id)?;
        if faces.len() > 1 && !faces.iter().any(|f| f.person == Some(person)) {
            out.push(it);
        }
    }
    Ok(out)
}

/// Every person's average face, per model: the sum of up to 200 of their faces
/// (named by you first, then the newest), and which ones those are.
struct Average {
    sum: Vec<f64>,
    faces: HashSet<i64>,
}

/// Kept between questions: reading every named face's fingerprint for every
/// "Who is it?" took longer than finding the answer.
struct Centres {
    /// The library as it was (util::conn_state)…
    state: (u64, u64),
    /// …and who was named as whom: other changes don't matter.
    key: u64,
    by: Arc<HashMap<(i64, i64), Average>>,
}
static CENTRES: Mutex<Option<Centres>> = Mutex::new(None);
/// How often everything was forgotten: averages worked out while the vault
/// locked aren't kept.
static FORGOTTEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Faces an average is made of at most.
const AVERAGE_OF: usize = 200;

/// Changes when a face gets or loses a name, is found anew, or a person folder
/// comes or goes (read from the index alone).
fn names_key(conn: &Connection) -> R<u64> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (crate::util::conn_token(conn), crate::poorfaces::poor_sql("f")).hash(&mut h);
    for sql in ["SELECT person_id, id FROM faces WHERE person_id IS NOT NULL ORDER BY person_id, id", "SELECT id, 0 FROM folders WHERE person = 1 AND deleted_at IS NULL ORDER BY id"] {
        let mut st = conn.prepare_cached(sql).map_err(e)?;
        for row in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))).map_err(e)? {
            row.map_err(e)?.hash(&mut h);
        }
        0u8.hash(&mut h);
    }
    Ok(h.finish())
}

fn averages(conn: &Connection) -> R<Arc<HashMap<(i64, i64), Average>>> {
    // (Locked only for a moment each time: locking the vault empties it too.)
    let kept = || CENTRES.lock().unwrap_or_else(|x| x.into_inner());
    let forgotten = || FORGOTTEN.load(std::sync::atomic::Ordering::SeqCst);
    let since = forgotten();
    let state = crate::util::conn_state(conn);
    if let Some(c) = kept().as_ref().filter(|c| c.state == state) {
        return Ok(c.by.clone());
    }
    let key = names_key(conn)?;
    if let Some(c) = kept().as_mut().filter(|c| c.key == key) {
        c.state = state;
        return Ok(c.by.clone());
    }
    let mut by: HashMap<(i64, i64), Average> = HashMap::new();
    // Poor faces named automatically don't teach (ones you named do).
    let mut st = conn
        .prepare(&format!(
            "SELECT f.person_id, f.model, f.id, f.descriptor FROM faces f JOIN folders d ON d.id = f.person_id JOIN media m ON m.id = f.media_id \
             WHERE d.person = 1 AND d.deleted_at IS NULL AND m.deleted_at IS NULL AND f.hidden = 0 AND NOT {} ORDER BY f.auto, f.id DESC",
            crate::poorfaces::poor_sql("f")
        ))
        .map_err(e)?;
    let mut rows = st.query([]).map_err(e)?;
    while let Some(r) = rows.next().map_err(e)? {
        let key = (r.get::<_, i64>(0).map_err(e)?, r.get::<_, i64>(1).map_err(e)?);
        let a = by.entry(key).or_insert_with(|| Average { sum: Vec::new(), faces: HashSet::new() });
        if a.faces.len() >= AVERAGE_OF {
            continue;
        }
        let d = from_blob(&r.get::<_, Vec<u8>>(3).map_err(e)?);
        if a.sum.is_empty() {
            a.sum = vec![0.0; d.len()];
        }
        if d.len() == a.sum.len() {
            a.sum.iter_mut().zip(&d).for_each(|(s, v)| *s += *v as f64);
            a.faces.insert(r.get(2).map_err(e)?);
        }
    }
    let by = Arc::new(by);
    let mut k = kept();
    if forgotten() == since {
        *k = Some(Centres { state, key, by: by.clone() });
    }
    drop(k);
    Ok(by)
}

/// Every person's average face (per model), from their faces outside `except_media`.
fn person_centres(conn: &Connection, except_media: i64) -> R<Vec<(i64, i64, Vec<f32>)>> {
    let mine: Vec<(i64, Vec<f32>)> = conn
        .prepare_cached("SELECT id, descriptor FROM faces WHERE media_id = ?")
        .map_err(e)?
        .query_map([except_media], |r| Ok((r.get(0)?, from_blob(&r.get::<_, Vec<u8>>(1)?))))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    Ok(averages(conn)?.iter().filter_map(|(&(p, m), a)| average_without(m, a, &mine).map(|c| (p, m, c))).collect())
}

/// The average face without these (the photo being looked at doesn't vouch for itself).
fn average_without(model: i64, a: &Average, out: &[(i64, Vec<f32>)]) -> Option<Vec<f32>> {
    let mut sum = a.sum.clone();
    let mut n = a.faces.len();
    for (id, d) in out {
        if a.faces.contains(id) && d.len() == sum.len() {
            sum.iter_mut().zip(d).for_each(|(s, v)| *s -= *v as f64);
            n -= 1;
        }
    }
    if n == 0 {
        return None;
    }
    let mut c: Vec<f32> = sum.iter().map(|s| (s / n as f64) as f32).collect();
    if model == fg::ARCFACE.model {
        crate::faceid_math::normalize(&mut c);
    }
    Some(c)
}

/// "Who is it?" for one face: how likely each person is (0–99, the same
/// scale as the People page), most likely first. Only people it looks at
/// least a little like are listed, and never one you said it isn't.
pub fn face_matches(conn: &Connection, face: i64) -> R<Vec<(i64, u32)>> {
    let Some((media, model, desc)) = conn
        .query_row("SELECT media_id, model, descriptor FROM faces WHERE id = ?", [face], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, from_blob(&r.get::<_, Vec<u8>>(2)?)))
        })
        .optional()
        .map_err(e)?
    else {
        return Ok(Vec::new());
    };
    let rejected: HashSet<i64> = conn
        .prepare("SELECT folder_id FROM face_rejects WHERE face_id = ?")
        .map_err(e)?
        .query_map([face], |r| r.get(0))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    let maybe = fg::metric(model).maybe;
    let mut out: Vec<(i64, u32)> = person_centres(conn, media)?
        .into_iter()
        .filter(|c| c.1 == model && c.2.len() == desc.len() && !rejected.contains(&c.0))
        .map(|c| (c.0, fg::similarity(model, &desc, &c.2)))
        .filter(|x| x.1 >= maybe)
        .map(|(p, sim)| (p, confidence(model, sim)))
        .collect();
    out.sort_by_key(|x| std::cmp::Reverse(x.1));
    Ok(out)
}

/// Quick sort: people recognised in an item (1.0), else the person its
/// faces are most like (their average face, same model only), best first.
pub fn person_matches(conn: &Connection, media: i64) -> R<Vec<(i64, f32)>> {
    let mine: Vec<(Option<i64>, i64, Vec<f32>)> = conn
        .prepare(&format!("SELECT f.person_id, f.model, f.descriptor FROM faces f WHERE f.media_id = ? AND f.hidden = 0 AND NOT {}", crate::poorfaces::poor_sql("f")))
        .map_err(e)?
        .query_map([media], |r| Ok((r.get(0)?, r.get(1)?, from_blob(&r.get::<_, Vec<u8>>(2)?))))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    let mut out: Vec<(i64, f32)> = Vec::new();
    let unnamed: Vec<&(Option<i64>, i64, Vec<f32>)> = mine.iter().filter(|f| f.0.is_none()).collect();
    for f in &mine {
        if let Some(p) = f.0 {
            out.push((p, 1.0));
        }
    }
    if !unnamed.is_empty() {
        let centres = person_centres(conn, media)?;
        for (_, model, d) in unnamed {
            let best = centres
                .iter()
                .filter(|c| c.1 == *model && c.2.len() == d.len())
                .map(|c| (c.0, fg::similarity(*model, d, &c.2)))
                .max_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((p, s)) = best.filter(|b| b.1 >= fg::metric(*model).maybe) {
                out.push((p, confidence(*model, s) as f32 / 100.0));
            }
        }
    }
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut seen = HashSet::new();
    out.retain(|x| seen.insert(x.0));
    Ok(out)
}

#[cfg(test)]
pub fn person_folders(conn: &Connection) -> R<Vec<i64>> {
    conn.prepare("SELECT id FROM folders WHERE person = 1 AND deleted_at IS NULL")
        .map_err(e)?
        .query_map([], |r| r.get(0))
        .map_err(e)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(e)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vault_core::db;

    fn add(conn: &Connection, folder: Option<i64>) -> i64 {
        conn.execute(
            "INSERT INTO media(object_id, folder_id, kind, original_name, ext, size, sha256, imported_at, thumb_object_id) \
             VALUES (lower(hex(randomblob(16))), ?1, 'image', 'p.jpg', 'jpg', 1, 'h', 0, 't')",
            params![folder],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    /// An old (face-api) fingerprint near a person's base point.
    fn face(base: f32, wobble: f32) -> FaceIn {
        let mut d = vec![0.0f32; DIM];
        d[0] = base;
        d[1] = wobble;
        FaceIn { frame_ms: 0, x: 0.1, y: 0.1, w: 0.2, h: 0.2, score: 0.9, descriptor: d, ..Default::default() }
    }

    /// A new (ArcFace) fingerprint for person `p`, at a place in the picture.
    fn arc(p: usize, seed: u64, x: f32) -> FaceIn {
        let mut v = vec![0.0f32; 512];
        v[p * 5] = 1.0;
        let mut s = seed.wrapping_mul(2862933555777941757).wrapping_add(3037000493);
        for k in v.iter_mut() {
            s = s.wrapping_mul(2862933555777941757).wrapping_add(3037000493);
            *k += ((s >> 33) as f32 / (1u64 << 31) as f32 - 0.5) * 0.06;
        }
        crate::faceid_math::normalize(&mut v);
        FaceIn { frame_ms: 0, x, y: 0.12, w: 0.15, h: 0.2, score: 0.9, descriptor: v, ..Default::default() }
    }

    /// The analysis keeps one cache for the whole app (CACHE): tests that use it take turns.
    static SERIAL: Mutex<()> = Mutex::new(());
    fn serial() -> std::sync::MutexGuard<'static, ()> {
        SERIAL.lock().unwrap_or_else(|x| x.into_inner())
    }

    fn lib(c: Connection) -> Mutex<Connection> {
        Mutex::new(c)
    }

    #[test]
    fn old_model_learns_suggests_and_groups_strangers() {
        let _serial = serial();
        let l = lib(db::create_empty().unwrap());
        let (ayse, mehmet, a1, m1, both);
        {
            let c = l.conn();
            ayse = library::create_folder(&c, None, "Ayşe").unwrap();
            mehmet = library::create_folder(&c, None, "Mehmet").unwrap();
            set_person(&c, ayse, true).unwrap();
            set_person(&c, mehmet, true).unwrap();
            for w in [0.0, 0.05] {
                let m = add(&c, Some(ayse));
                save(&c, m, &[face(0.0, w)], FACEAPI).unwrap();
                let f = faces_of(&c, m).unwrap()[0].id;
                accept(&c, &[f], ayse).unwrap();
                let m = add(&c, Some(mehmet));
                save(&c, m, &[face(1.0, w)], FACEAPI).unwrap();
                let f = faces_of(&c, m).unwrap()[0].id;
                accept(&c, &[f], mehmet).unwrap();
            }
            a1 = add(&c, None);
            save(&c, a1, &[face(0.02, 0.1)], FACEAPI).unwrap();
            m1 = add(&c, None);
            save(&c, m1, &[face(0.98, 0.5)], FACEAPI).unwrap(); // a little less alike
            both = add(&c, None);
            save(&c, both, &[face(0.0, 0.0), face(1.0, 0.0)], FACEAPI).unwrap();
            for w in [0.0, 0.1, 0.2] {
                let s = add(&c, None);
                save(&c, s, &[face(3.0, w)], FACEAPI).unwrap();
            }
        }
        let r = review(&l, &ReviewRequest::default()).unwrap();
        let ga = r.people.iter().find(|g| g.person.folder == ayse).unwrap();
        let gm = r.people.iter().find(|g| g.person.folder == mehmet).unwrap();
        assert_eq!(ga.person.known, 2);
        assert!(ga.recent.is_empty(), "the old model never names on its own");
        assert_eq!(ga.suggestions.iter().map(|s| s.item.id).collect::<HashSet<_>>(), HashSet::from([a1, both]));
        assert!(ga.suggestions.iter().all(|s| s.sure));
        assert_eq!(gm.suggestions.iter().map(|s| s.item.id).collect::<HashSet<_>>(), HashSet::from([m1, both]));
        assert!(gm.suggestions.iter().any(|s| s.item.id == m1 && !s.sure), "less alike = suggested but not ticked");
        assert_eq!(r.unknown.len(), 1);
        assert_eq!(r.unknown[0].photos, 3);
        assert_eq!(r.engine.active, if faceid::available() { "buffalo_l" } else { "none" });

        // Accepting names the faces; nothing is moved or tagged.
        let fa: Vec<i64> = ga.suggestions.iter().map(|s| s.face_id).collect();
        let a = accept(&l.conn(), &fa, ayse).unwrap();
        assert_eq!((a.named, a.moved, a.tagged), (2, 0, 0));
        assert_eq!(library::get_item(&l.conn(), both).unwrap().folder_id, None);
        let fm: Vec<i64> = review(&l, &ReviewRequest::default()).unwrap().people.iter().find(|g| g.person.folder == mehmet).unwrap().suggestions.iter().map(|s| s.face_id).collect();
        accept(&l.conn(), &fm, mehmet).unwrap();
        // A person's page (and search) finds them everywhere.
        let found: HashSet<i64> = library::query_items(&l.conn(), &library::ItemFilter { people: vec![mehmet], ..Default::default() }).unwrap().into_iter().map(|i| i.id).collect();
        assert!(found.contains(&m1) && found.contains(&both), "{found:?}");
        let both_people = library::query_items(&l.conn(), &library::ItemFilter { people: vec![mehmet, ayse], ..Default::default() }).unwrap();
        assert_eq!(both_people.iter().map(|i| i.id).collect::<Vec<_>>(), vec![both]);
        let r = review(&l, &ReviewRequest::default()).unwrap();
        assert_eq!(r.people.iter().find(|g| g.person.folder == mehmet).unwrap().person.photos, 4);

        // "Not this person" sticks, even after scanning again.
        let s = add(&l.conn(), None);
        save(&l.conn(), s, &[face(0.03, 0.0)], FACEAPI).unwrap();
        let f = review(&l, &ReviewRequest::default()).unwrap().people.iter().find(|g| g.person.folder == ayse).unwrap().suggestions[0].face_id;
        reject(&l.conn(), &[f], ayse).unwrap();
        save(&l.conn(), s, &[face(0.03, 0.0)], FACEAPI).unwrap();
        assert!(review(&l, &ReviewRequest::default()).unwrap().people.iter().find(|g| g.person.folder == ayse).unwrap().suggestions.is_empty());

        // The stranger becomes a person.
        let ids = review(&l, &ReviewRequest::default()).unwrap().unknown[0].face_ids.clone();
        let (pid, acc) = new_person(&l.conn(), "Zeynep", None, &ids, false).unwrap();
        assert_eq!(acc.named, 3);
        assert!(person_folders(&l.conn()).unwrap().contains(&pid));
        assert_eq!(review(&l, &ReviewRequest::default()).unwrap().people.iter().find(|g| g.person.folder == pid).unwrap().person.photos, 3);
    }

    #[test]
    fn new_model_names_automatically_and_finds_the_folder_owner() {
        let _serial = serial();
        let l = lib(db::create_empty().unwrap());
        let (baran, elsewhere, group);
        {
            let c = l.conn();
            baran = library::create_folder(&c, None, "Baran").unwrap();
            set_person(&c, baran, true).unwrap();
            // His folder: him in every photo, friends in some (group photos).
            for k in 0..8u64 {
                let m = add(&c, Some(baran));
                let mut fs = vec![arc(0, k, 0.1)];
                if k % 2 == 0 {
                    fs.push(arc(1, 100 + k, 0.5));
                }
                save(&c, m, &fs, ARCFACE).unwrap();
            }
            elsewhere = add(&c, None);
            save(&c, elsewhere, &[arc(0, 50, 0.3)], ARCFACE).unwrap();
            group = add(&c, None);
            save(&c, group, &[arc(1, 60, 0.1), arc(0, 61, 0.6)], ARCFACE).unwrap();
        }
        // Nothing confirmed yet: "This looks like Baran in 8 photos".
        let r = review(&l, &ReviewRequest::default()).unwrap();
        let g = &r.people[0];
        assert_eq!(g.owner.as_ref().map(|o| o.photos), Some(8));
        assert!(g.recent.is_empty());
        let o = find_owner(&l, baran).unwrap().unwrap();
        assert_eq!(o.faces.len(), 8);
        assert!(o.faces.iter().all(|f| f.x < 0.2), "his face, not the friend's");
        // The friend (in five photos) is a group of their own.
        assert_eq!(r.unknown.len(), 1);
        assert_eq!(r.unknown[0].photos, 5);

        // Confirm once: from now on he is recognised everywhere by himself.
        let ids: Vec<i64> = o.faces.iter().map(|f| f.face_id).collect();
        accept(&l.conn(), &ids, baran).unwrap();
        let changed = refresh(&l).unwrap();
        assert_eq!(changed, 2, "him alone and in the group photo");
        // Asked again with nothing new: nothing to do (and nothing is read).
        let before = l.conn().total_changes();
        assert_eq!(refresh(&l).unwrap(), 0);
        assert_eq!(l.conn().total_changes(), before);
        assert!(LAST_REFRESH.lock().unwrap_or_else(|e| e.into_inner()).contains(&refresh_key(&l)));
        let r = review(&l, &ReviewRequest::default()).unwrap();
        let g = &r.people[0];
        assert!(g.owner.is_none());
        assert_eq!(g.recent_total, 2);
        assert_eq!(g.person.photos, 10);
        assert_eq!(g.person.recognised, 2);
        let found: HashSet<i64> = library::query_items(&l.conn(), &library::ItemFilter { people: vec![baran], ..Default::default() }).unwrap().into_iter().map(|i| i.id).collect();
        assert!(found.contains(&elsewhere) && found.contains(&group));

        // Undo one: "not Baran" — it stays undone.
        let wrong = g.recent.iter().find(|s| s.item.id == group).unwrap().face_id;
        reject(&l.conn(), &[wrong], baran).unwrap();
        refresh(&l).unwrap();
        let r = review(&l, &ReviewRequest::default()).unwrap();
        assert_eq!(r.people[0].recent_total, 1);

        // Scanning again (e.g. the model is updated) keeps all of it.
        let c = l.conn();
        save(&c, group, &[arc(1, 60, 0.1), arc(0, 61, 0.61)], ARCFACE).unwrap();
        let again = faces_of(&c, group).unwrap();
        let his = again.iter().find(|f| f.x > 0.5).unwrap();
        assert_eq!(his.person, None);
        let rejected: i64 = c.query_row("SELECT COUNT(*) FROM face_rejects WHERE face_id = ? AND folder_id = ?", [his.id, baran], |r| r.get(0)).unwrap();
        assert_eq!(rejected, 1);
        drop(c);

        // Hiding a group, and showing it again.
        let r = review(&l, &ReviewRequest::default()).unwrap();
        let ids = r.unknown[0].face_ids.clone();
        hide(&l.conn(), &ids, true).unwrap();
        let r = review(&l, &ReviewRequest::default()).unwrap();
        assert!(r.unknown.is_empty());
        assert_eq!(r.hidden.len(), 1);
        hide(&l.conn(), &r.hidden[0].face_ids, false).unwrap();
        assert_eq!(review(&l, &ReviewRequest::default()).unwrap().unknown.len(), 1);
    }

    #[test]
    fn who_is_it_lists_the_likeliest_person_first() {
        let _serial = serial();
        let c = db::create_empty().unwrap();
        let ayse = library::create_folder(&c, None, "Ayşe").unwrap();
        let baran = library::create_folder(&c, None, "Baran").unwrap();
        set_person(&c, ayse, true).unwrap();
        set_person(&c, baran, true).unwrap();
        // Two known photos of each.
        for (p, who) in [(0, ayse), (1, baran)] {
            for seed in 0..2 {
                let m = add(&c, None);
                save(&c, m, &[arc(p, 10 * p as u64 + seed, 0.2)], ARCFACE).unwrap();
                let f = faces_of(&c, m).unwrap()[0].id;
                accept(&c, &[f], who).unwrap();
            }
        }
        // A new photo of Baran.
        let m = add(&c, None);
        save(&c, m, &[arc(1, 99, 0.4)], ARCFACE).unwrap();
        let f = faces_of(&c, m).unwrap()[0].id;
        let list = face_matches(&c, f).unwrap();
        assert_eq!(list.first().map(|x| x.0), Some(baran), "{list:?}");
        assert!(list.iter().all(|x| x.0 != ayse), "not like Ayşe at all: {list:?}");
        assert!(list[0].1 >= 66, "{list:?}");
        // Said it isn't Baran: not offered any more.
        reject(&c, &[f], baran).unwrap();
        assert!(face_matches(&c, f).unwrap().iter().all(|x| x.0 != baran));
        assert!(face_matches(&c, 123_456).unwrap().is_empty());
    }

    #[test]
    fn reset_forgets_every_face_and_scans_again() {
        let _serial = serial();
        let l = lib(db::create_empty().unwrap());
        let c = l.conn();
        let p = library::create_folder(&c, None, "P").unwrap();
        set_person(&c, p, true).unwrap();
        let m = add(&c, None);
        queue(&c, &ScanRequest { ids: vec![m], folder: None, all: false, again: false }).unwrap();
        let mut left = face(0.0, 0.0);
        left.x = 0.1;
        let mut right = face(2.0, 0.0);
        right.x = 0.6;
        save(&c, m, &[left.clone(), right.clone()], FACEAPI).unwrap();
        let f = faces_of(&c, m).unwrap();
        accept(&c, &[f[0].id], p).unwrap();
        hide(&c, &[f[1].id], true).unwrap();
        assert_eq!(faces_of(&c, m).unwrap().len(), 1);
        let all = faces_of_with(&c, m, true).unwrap();
        assert_eq!(all.len(), 2);
        assert!(all.iter().any(|x| x.hidden));
        reject(&c, &[f[1].id], p).unwrap();
        let whole = faces_now(&c, m).unwrap().unwrap();
        // (Numbers read back from JSON may differ in the last digit.)
        let said = |x: &FacesBefore| {
            let near = |r: [f64; 4]| r.map(|v| (v * 1e6).round() as i64);
            (x.state, x.model, x.faces.iter().map(|f| (f.was.person, f.was.hidden, f.was.rejects.clone(), f.print.clone(), near(f.rect))).collect::<Vec<_>>())
        };
        let before = reset(&c, &[m]).unwrap();
        assert_eq!((before.len(), before[0].faces.len()), (1, 2));
        assert!(faces_of_with(&c, m, true).unwrap().is_empty());
        assert_eq!(needed(&c, 10).unwrap().len(), 1, "queued again");
        // Undo (as the window sends it back): exactly as it was, also after it was scanned again meanwhile.
        let before: Vec<FacesBefore> = serde_json::from_str(&serde_json::to_string(&before).unwrap()).unwrap();
        put_faces_back(&c, &before).unwrap();
        let back = faces_now(&c, m).unwrap().unwrap();
        assert_eq!(said(&back), said(&whole));
        assert_eq!(back.faces[0].was, whole.faces[0].was);
        assert!(needed(&c, 10).unwrap().is_empty());
        reset(&c, &[m]).unwrap();
        save(&c, m, &[left.clone()], FACEAPI).unwrap();
        // (One of the numbers was given to a face of another picture.)
        let other = add(&c, None);
        save(&c, other, &[left.clone(), right.clone()], FACEAPI).unwrap();
        let theirs = faces_of(&c, other).unwrap().len();
        put_faces_back(&c, &before).unwrap();
        let back = faces_now(&c, m).unwrap().unwrap();
        assert_eq!(said(&back), said(&whole));
        assert_eq!(faces_of(&c, other).unwrap().len(), theirs, "nobody else's face is touched");
        reset(&c, &[m]).unwrap();
        // Found again: nobody is named or hidden any more.
        save(&c, m, &[left, right], FACEAPI).unwrap();
        let again = faces_of_with(&c, m, true).unwrap();
        assert_eq!(again.len(), 2);
        assert!(again.iter().all(|x| x.person.is_none() && !x.hidden));
    }

    #[test]
    fn queueing_picks_pictures_and_videos_not_in_the_trash() {
        let _serial = serial();
        refresh_off(&db::create_empty().unwrap()).unwrap();
        let c = db::create_empty().unwrap();
        let top = library::create_folder(&c, None, "Top").unwrap();
        let sub = library::create_folder(&c, Some(top), "Sub").unwrap();
        let a = add(&c, Some(top));
        let b = add(&c, Some(sub));
        let text = add(&c, Some(sub));
        c.execute("UPDATE media SET kind = 'text' WHERE id = ?", [text]).unwrap();
        let trashed = add(&c, None);
        c.execute("UPDATE media SET deleted_at = 1 WHERE id = ?", [trashed]).unwrap();
        let elsewhere = add(&c, None);
        let queued = |c: &Connection| -> Vec<i64> {
            let mut v: Vec<i64> = needed(c, 100).unwrap().into_iter().map(|t| t.id).collect();
            v.sort();
            v
        };
        assert_eq!(scannable_ids(&c, &ScanRequest { folder: Some(top), ..Default::default() }).unwrap(), vec![a, b]);
        assert_eq!(queue(&c, &ScanRequest { folder: Some(top), ..Default::default() }).unwrap(), 2);
        assert_eq!(queued(&c), vec![a, b]);
        assert_eq!(queue(&c, &ScanRequest { ids: vec![text, trashed, elsewhere], ..Default::default() }).unwrap(), 1);
        c.execute("UPDATE media SET faces_state = 1", []).unwrap();
        // Scanned already: only again when asked.
        assert_eq!(queue(&c, &ScanRequest { all: true, ..Default::default() }).unwrap(), 0);
        assert_eq!(queue(&c, &ScanRequest { all: true, again: true, ..Default::default() }).unwrap(), 3);
        assert_eq!(queued(&c), vec![a, b, elsewhere]);
    }

    #[test]
    fn upgrading_to_the_new_model_keeps_answers() {
        let _serial = serial();
        let l = lib(db::create_empty().unwrap());
        let c = l.conn();
        let p = library::create_folder(&c, None, "P").unwrap();
        set_person(&c, p, true).unwrap();
        let q = library::create_folder(&c, None, "Q").unwrap();
        set_person(&c, q, true).unwrap();
        let m = add(&c, None);
        assert_eq!(queue(&c, &ScanRequest { ids: vec![m], folder: None, all: false, again: false }).unwrap(), 1);
        assert_eq!(needed(&c, 10).unwrap().len(), 1);
        let mut left = face(0.0, 0.0);
        left.x = 0.1;
        let mut right = face(2.0, 0.0);
        right.x = 0.6;
        save(&c, m, &[left, right], FACEAPI).unwrap();
        assert!(needed(&c, 10).unwrap().is_empty());
        let old = faces_of(&c, m).unwrap();
        accept(&c, &[old[0].id], p).unwrap();
        reject(&c, &[old[1].id], q).unwrap();
        hide(&c, &[old[1].id], true).unwrap();
        // Scanning again with the old model keeps who it was.
        assert_eq!(queue(&c, &ScanRequest { ids: vec![m], folder: None, all: false, again: false }).unwrap(), 0);
        // The faces pack arrives: everything is scanned again with the new model.
        assert_eq!(upgrade(&c).unwrap(), 1);
        assert_eq!(upgrade(&c).unwrap(), 0, "already waiting");
        assert_eq!(engine_status(&c).unwrap().upgrade_left, 1);
        // The new model draws slightly different boxes.
        save(&c, m, &[arc(0, 1, 0.12), arc(3, 2, 0.58)], ARCFACE).unwrap();
        assert_eq!(upgrade(&c).unwrap(), 0, "done once");
        let new = faces_of(&c, m).unwrap();
        assert_eq!(new.len(), 1, "the hidden one isn't listed");
        assert_eq!(new[0].person, Some(p));
        let (model, hidden): (i64, i64) = c.query_row("SELECT model, hidden FROM faces WHERE media_id = ? AND x > 0.5", [m], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((model, hidden), (ARCFACE, 1));
        let rej: i64 = c.query_row("SELECT COUNT(*) FROM face_rejects r JOIN faces f ON f.id = r.face_id WHERE f.media_id = ? AND r.folder_id = ?", [m, q], |r| r.get(0)).unwrap();
        assert_eq!(rej, 1);
        let fm: i64 = c.query_row("SELECT faces_model FROM media WHERE id = ?", [m], |r| r.get(0)).unwrap();
        assert_eq!(fm, ARCFACE);
        // Wrong lengths are refused.
        assert_eq!(save(&c, m, &[face(0.0, 0.0)], ARCFACE).unwrap(), 0);
        assert_eq!(status(&c).unwrap().faces, 0);
    }

    #[test]
    fn merging_people_and_sorting_after_an_import() {
        let _serial = serial();
        let l = lib(db::create_empty().unwrap());
        let (a, b, news);
        {
            let c = l.conn();
            a = library::create_folder(&c, None, "Anna").unwrap();
            b = library::create_folder(&c, None, "Anne").unwrap();
            set_person(&c, a, true).unwrap();
            set_person(&c, b, true).unwrap();
            for (k, folder) in [(1u64, a), (2, a), (3, b)] {
                let m = add(&c, Some(folder));
                save(&c, m, &[arc(2, k, 0.3)], ARCFACE).unwrap();
                let f = faces_of(&c, m).unwrap()[0].id;
                accept(&c, &[f], folder).unwrap();
            }
        }
        let r = review(&l, &ReviewRequest::default()).unwrap();
        assert_eq!(r.merges.len(), 1);
        assert_eq!((r.merges[0].a, r.merges[0].b), (a, b));
        not_same(&l.conn(), b, a).unwrap();
        assert!(review(&l, &ReviewRequest::default()).unwrap().merges.is_empty());
        merge_people(&l.conn(), a, b).unwrap();
        let r = review(&l, &ReviewRequest::default()).unwrap();
        assert_eq!(r.people.len(), 1);
        assert_eq!(r.people[0].person.known, 3);

        // An import: face scanning is in use, so the new items are queued.
        {
            let c = l.conn();
            c.execute("UPDATE media SET imported_at = 100", []).unwrap();
            let mut v = vec![];
            for _ in 0..4 {
                let m = add(&c, None);
                c.execute("UPDATE media SET imported_at = 500 WHERE id = ?", [m]).unwrap();
                v.push(m);
            }
            news = v;
            assert_eq!(after_import(&c, 400).unwrap(), news);
            assert_eq!(needed(&c, 10).unwrap().len(), 4);
        }
        let o = sort_offers(&l, &news).unwrap();
        assert_eq!(o.waiting, 4);
        assert!(o.offers.is_empty());
        {
            let c = l.conn();
            for (k, m) in news.iter().enumerate() {
                let fs = if k < 3 { vec![arc(2, 40 + k as u64, 0.4)] } else { vec![arc(4, 9, 0.4)] };
                save(&c, *m, &fs, ARCFACE).unwrap();
            }
        }
        let o = sort_offers(&l, &news).unwrap();
        assert_eq!(o.waiting, 0);
        assert_eq!(o.offers.len(), 1);
        assert_eq!(o.offers[0].folder, a);
        assert_eq!(o.offers[0].items.len(), 3);
        // "Sort people into their folders" finds the same, from the whole vault.
        let all = sort_all(&l).unwrap();
        assert_eq!(all.offers.len(), 1);
        assert_eq!(all.offers[0].folder, a);
        assert!(news[..3].iter().all(|m| all.offers[0].items.iter().any(|it| it.id == *m)));
        // …and for chosen items only (right-click), even a single one.
        let one = sort_scoped(&l, &news[..1], None).unwrap();
        assert_eq!((one.offers.len(), one.offers[0].items.len(), one.unscanned, one.waiting), (1, 1, 0, 0));
        assert!(sort_scoped(&l, &news[3..], None).unwrap().offers.is_empty());
        // Quick sort's suggestion for one of them.
        assert_eq!(person_matches(&l.conn(), news[0]).unwrap()[0].0, a);
        assert!(person_matches(&l.conn(), news[3]).unwrap().is_empty());
    }

    /// Someone in a photo of their own, with one face; returns (item, face).
    fn photo_of(c: &Connection, folder: Option<i64>, who: usize, seed: u64) -> (i64, i64) {
        let m = add(c, folder);
        save(c, m, &[arc(who, seed, 0.3)], ARCFACE).unwrap();
        (m, faces_of(c, m).unwrap()[0].id)
    }

    fn people(c: &Connection, names: &[&str]) -> Vec<i64> {
        names
            .iter()
            .map(|n| {
                let f = library::create_folder(c, None, n).unwrap();
                set_person(c, f, true).unwrap();
                f
            })
            .collect()
    }

    #[test]
    fn naming_hiding_and_not_them_can_be_undone() {
        let c = db::create_empty().unwrap();
        let p = people(&c, &["Anna", "Bea"]);
        let faces: Vec<i64> = (0..4).map(|k| photo_of(&c, None, 1, k).1).collect();
        accept(&c, &faces[..1], p[1]).unwrap();
        reject(&c, &faces[1..2], p[0]).unwrap();
        hide(&c, &faces[2..3], true).unwrap();
        let before = said_about(&c, &faces).unwrap();
        assert_eq!(before.len(), 4);
        assert_eq!((before[0].person, &before[1].rejects[..], before[2].hidden), (Some(p[1]), &[p[0]][..], true));
        // One wrong click names them all…
        accept(&c, &faces, p[0]).unwrap();
        assert!(said_about(&c, &faces).unwrap().iter().all(|w| w.person == Some(p[0]) && !w.hidden && w.rejects.is_empty()));
        // …and back, exactly as it was.
        assert_eq!(put_back(&c, &before).unwrap(), 4);
        assert_eq!(said_about(&c, &faces).unwrap(), before);
        // A face and a person gone meanwhile are skipped.
        c.execute("DELETE FROM faces WHERE id = ?", [faces[3]]).unwrap();
        c.execute("DELETE FROM folders WHERE id = ?", [p[1]]).unwrap();
        assert_eq!(put_back(&c, &before).unwrap(), 3);
        let now = said_about(&c, &faces).unwrap();
        assert_eq!((now.len(), now[0].person, &now[1].rejects[..]), (3, None, &[p[0]][..]));
    }

    #[test]
    fn a_face_is_only_named_after_a_person_folder() {
        let c = db::create_empty().unwrap();
        let plain = library::create_folder(&c, None, "Holidays").unwrap();
        let (_, f) = photo_of(&c, None, 1, 1);
        assert!(accept(&c, &[f], plain).unwrap_err().contains("isn't a person folder"));
        assert!(accept(&c, &[f], 9999).is_err());
        assert_eq!(said_about(&c, &[f]).unwrap()[0].person, None);
        set_person(&c, plain, true).unwrap();
        accept(&c, &[f], plain).unwrap();
    }

    #[test]
    fn joining_two_people_takes_every_answer_along_and_back() {
        let c = db::create_empty().unwrap();
        let p = people(&c, &["Anna", "Anna 2", "Carl"]);
        let (keep, other, third) = (p[0], p[1], p[2]);
        let mine: Vec<i64> = (0..3).map(|k| photo_of(&c, Some(keep), 1, k).1).collect();
        let theirs: Vec<i64> = (0..2).map(|k| photo_of(&c, None, 1, 10 + k).1).collect();
        let stranger = photo_of(&c, None, 3, 20).1;
        accept(&c, &mine, keep).unwrap();
        accept(&c, &theirs, other).unwrap();
        // "Not Anna 2": a stranger, and one of Anna's own photos.
        reject(&c, &[stranger, mine[0]], other).unwrap();
        not_same(&c, other, third).unwrap();
        not_same(&c, keep, other).unwrap();
        let all: Vec<i64> = mine.iter().chain(&theirs).copied().chain([stranger]).collect();
        let look = |c: &Connection| -> (Vec<FaceWas>, Vec<(i64, i64)>, Vec<i64>) {
            let pairs = c.prepare("SELECT a, b FROM face_not_same ORDER BY a, b").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap();
            (said_about(c, &all).unwrap(), pairs, person_folders(c).unwrap())
        };
        let before = look(&c);
        let m = merge_people(&c, keep, other).unwrap();
        assert_eq!((m.faces.len(), m.made_person), (2, false));
        let (said, pairs, folders) = look(&c);
        assert!(said[..5].iter().all(|w| w.person == Some(keep)));
        assert_eq!(said[5].rejects, vec![keep], "not them either way");
        assert!(said[0].rejects.is_empty(), "a photo named as Anna isn't also said not to be her");
        assert_eq!(pairs, vec![(keep.min(third), keep.max(third))], "still not the same as Carl");
        assert_eq!(folders, vec![keep, third]);
        // Undo, also as the window sends it back.
        let m: PeopleMerge = serde_json::from_str(&serde_json::to_string(&m).unwrap()).unwrap();
        part_people(&c, &m).unwrap();
        assert_eq!(look(&c), before);
        assert!(merge_people(&c, keep, keep).is_err());
        assert!(merge_people(&c, keep, 9999).is_err());
    }

    #[test]
    fn sorting_a_big_folder_asks_the_library_once() {
        let _serial = serial();
        let l = lib(db::create_empty().unwrap());
        let (p, ids, named);
        {
            let c = l.conn();
            p = people(&c, &(0..30).map(|i| format!("P{i}")).collect::<Vec<_>>().iter().map(|s| &s[..]).collect::<Vec<_>>());
            let all: Vec<i64> = (0..3000).map(|_| add(&c, None)).collect();
            // Every third photo shows one of the 30 (old-model faces: the sums stay small).
            for (k, m) in all.iter().enumerate().filter(|(k, _)| k % 3 == 0) {
                save(&c, *m, &[face(k as f32 * 100.0, 0.0)], FACEAPI).unwrap();
                c.execute("UPDATE faces SET person_id = ? WHERE media_id = ?", [p[k % 30], *m]).unwrap();
            }
            failed(&c, all[1], ARCFACE).unwrap();
            c.execute("UPDATE media SET faces_state = 2 WHERE id = ?", [all[2]]).unwrap();
            // Three of them are where they belong already.
            c.execute("UPDATE media SET folder_id = ? WHERE id IN (?, ?)", [p[0], all[0], all[30]]).unwrap();
            named = all.iter().enumerate().filter(|(k, _)| k % 3 == 0).map(|x| *x.1).collect::<Vec<_>>();
            ids = all;
        }
        let start = std::time::Instant::now();
        let o = sort_scoped(&l, &ids, None).unwrap();
        // 90,000 questions took about half a minute here; now it is a few.
        assert!(start.elapsed() < std::time::Duration::from_secs(15), "{:?}", start.elapsed());
        assert_eq!((o.waiting, o.failed, o.unscanned, o.people), (1, 1, 1998, 10));
        assert_eq!(o.offers.len(), 10, "ten of the thirty are in these photos");
        let offered: HashSet<i64> = o.offers.iter().flat_map(|x| x.items.iter().map(|i| i.id)).collect();
        let want: HashSet<i64> = named.iter().copied().filter(|id| *id != ids[0] && *id != ids[30]).collect();
        assert_eq!(offered, want);
        assert_eq!(o.offers.iter().find(|x| x.folder == p[0]).unwrap().items.len(), 98);
    }

    #[test]
    fn who_is_it_remembers_the_average_faces_until_names_change() {
        let c = db::create_empty().unwrap();
        let p = people(&c, &["Anna", "Bea"]);
        let faces: Vec<(i64, i64)> = (0..6).map(|k| photo_of(&c, None, 1, k)).collect();
        accept(&c, &faces[..4].iter().map(|f| f.1).collect::<Vec<_>>(), p[0]).unwrap();
        let blob = |id: i64| from_blob(&c.query_row("SELECT descriptor FROM faces WHERE id = ?", [id], |r| r.get::<_, Vec<u8>>(0)).unwrap());
        // Leaving one photo out gives the average of the others.
        let got = person_centres(&c, faces[0].0).unwrap();
        let others: Vec<Vec<f32>> = faces[1..4].iter().map(|f| blob(f.1)).collect();
        let want = fg::centroid(ARCFACE, &others.iter().map(|v| &v[..]).collect::<Vec<_>>()).unwrap();
        assert_eq!((got.len(), got[0].0, got[0].1), (1, p[0], ARCFACE));
        assert!(got[0].2.iter().zip(&want).all(|(a, b)| (a - b).abs() < 1e-5));
        // Something else changes: the same averages are used.
        let kept = averages(&c).unwrap();
        c.execute("UPDATE media SET favourite = 1 WHERE id = ?", [faces[0].0]).unwrap();
        assert!(Arc::ptr_eq(&kept, &averages(&c).unwrap()));
        // Someone gets a name: worked out again.
        assert_eq!(face_matches(&c, faces[5].1).unwrap().iter().map(|x| x.0).collect::<Vec<_>>(), vec![p[0]]);
        accept(&c, &[faces[4].1], p[1]).unwrap();
        assert!(!Arc::ptr_eq(&kept, &averages(&c).unwrap()));
        assert_eq!(face_matches(&c, faces[5].1).unwrap().len(), 2, "like both now");
    }

    #[test]
    fn locking_never_waits_for_the_faces() {
        let _serial = serial();
        struct Held<'a>(&'a Mutex<Connection>);
        impl Lib for Held<'_> {
            fn conn(&self) -> crate::dbguard::DbGuard<'_> {
                self.0.lock().unwrap_or_else(|x| x.into_inner()).into()
            }
            fn try_conn(&self) -> Option<crate::dbguard::DbGuard<'_>> {
                self.0.try_lock().ok().map(Into::into)
            }
            fn key(&self) -> String {
                format!("held:{:p}", self.0 as *const _)
            }
        }
        let l = lib(db::create_empty().unwrap());
        {
            let c = l.conn();
            for k in 0..4 {
                photo_of(&c, None, 1, k);
            }
        }
        let held = Held(&l);
        analyse_all(&held).unwrap();
        // Another part of the app holds the library and the faces are being worked on: locking goes on.
        std::thread::scope(|sc| {
            let (go, wait) = std::sync::mpsc::channel::<()>();
            let (ready, is_ready) = std::sync::mpsc::channel::<()>();
            let library = &l;
            let busy = sc.spawn(move || {
                let _library = library.lock().unwrap();
                let _faces = CACHE.lock().unwrap_or_else(|x| x.into_inner());
                ready.send(()).unwrap();
                let _ = wait.recv_timeout(std::time::Duration::from_secs(20));
            });
            is_ready.recv().unwrap();
            let start = std::time::Instant::now();
            keep_graphs(&held);
            forget_cache();
            assert!(start.elapsed() < std::time::Duration::from_secs(5), "{:?}", start.elapsed());
            go.send(()).unwrap();
            busy.join().unwrap();
        });
        // What was kept goes as soon as the work on it ends.
        let start = std::time::Instant::now();
        while CACHE.lock().unwrap_or_else(|x| x.into_inner()).is_some() && start.elapsed() < std::time::Duration::from_secs(10) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(CACHE.lock().unwrap_or_else(|x| x.into_inner()).is_none());
        // Only the library is busy, and there is something to save: not waited for either…
        analyse_all(&held).unwrap();
        CACHE.lock().unwrap_or_else(|x| x.into_inner()).as_mut().unwrap().removed = true;
        let unsaved = || graphs_unsaved(CACHE.lock().unwrap_or_else(|x| x.into_inner()).as_ref().unwrap());
        {
            let _library = l.lock().unwrap();
            keep_graphs(&held);
        }
        assert!(unsaved());
        // …and saved when it is free.
        keep_graphs(&held);
        assert!(!unsaved());
        forget_cache();
        assert!(CACHE.lock().unwrap_or_else(|x| x.into_inner()).is_none());
    }

    /// The whole thing with the real models on real photos (see faceid.rs
    /// real_faces for what is needed): a person folder with group photos,
    /// "find me", automatic naming elsewhere, grouping of strangers.
    /// MV_FACES=… MV_FACES_PHOTOS=… cargo test real_people -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_people() {
        let dir = std::path::PathBuf::from(std::env::var("MV_FACES_PHOTOS").expect("MV_FACES_PHOTOS"));
        let l = lib(db::create_empty().unwrap());
        let mut ids: HashMap<String, i64> = HashMap::new();
        let (baran, kit);
        {
            let c = l.conn();
            baran = library::create_folder(&c, None, "Baran").unwrap();
            set_person(&c, baran, true).unwrap();
            kit = library::create_folder(&c, None, "Kit").unwrap();
            set_person(&c, kit, true).unwrap();
        }
        let mut names: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        for n in &names {
            let Ok(img) = image::open(dir.join(n)) else { continue };
            let img = img.to_rgba8();
            let req = faceid::DetectRequest { width: img.width() as usize, height: img.height() as usize, frame_ms: 0 };
            let faces = faceid::detect_faces(&req, img.as_raw()).unwrap();
            // Baran's folder: his portraits and a photo with a friend; Kit's: one photo.
            let folder = if n.contains("obama") && !n.starts_with("test_") || n == "examples_two_people.jpg" {
                Some(baran)
            } else if n == "kit_harington_john1.jpeg" {
                Some(kit)
            } else {
                None
            };
            let c = l.conn();
            let m = add(&c, folder);
            save(&c, m, &faces, ARCFACE).unwrap();
            ids.insert(n.clone(), m);
        }
        let who = |m: i64, p: i64| -> bool {
            l.conn().query_row("SELECT COUNT(*) FROM faces WHERE media_id = ? AND person_id = ?", [m, p], |r| r.get::<_, i64>(0)).unwrap() > 0
        };
        let r = review(&l, &ReviewRequest::default()).unwrap();
        let g = r.people.iter().find(|g| g.person.folder == baran).unwrap();
        eprintln!("Baran owner: {:?}", g.owner.as_ref().map(|o| o.photos));
        let o = find_owner(&l, baran).unwrap().expect("owner of Baran's folder");
        for f in &o.faces {
            eprintln!("  owner face in {} ({}%)", names.iter().find(|n| ids[*n] == f.item.id).unwrap(), f.confidence);
        }
        assert_eq!(o.faces.len(), 5, "four portraits and the photo with a friend");
        assert!(!r.people.iter().find(|g| g.person.folder == kit).unwrap().owner.is_some(), "one photo isn't enough");
        for u in &r.unknown {
            let photos: Vec<&String> = u.samples.iter().map(|s| names.iter().find(|n| ids[*n] == s.item.id).unwrap()).collect();
            eprintln!("group of {} photos: {photos:?}", u.photos);
        }
        // Confirm once: then he is named in the other photos by himself.
        let faces: Vec<i64> = o.faces.iter().map(|f| f.face_id).collect();
        accept(&l.conn(), &faces, baran).unwrap();
        let n = refresh(&l).unwrap();
        eprintln!("named automatically: {n}");
        assert!(who(ids["test_obama1.jpg"], baran) && who(ids["test_obama_and_biden.jpg"], baran));
        for (name, m) in &ids {
            if !name.contains("obama") && !name.contains("two_people") {
                assert!(!who(*m, baran), "{name} isn't Baran");
            }
        }
        // Kit: name him once in his folder; the others are suggested (one confirmed face isn't enough to name on its own).
        let kf = faces_of(&l.conn(), ids["kit_harington_john1.jpeg"]).unwrap()[0].id;
        accept(&l.conn(), &[kf], kit).unwrap();
        let r = review(&l, &ReviewRequest::default()).unwrap();
        let gk = r.people.iter().find(|g| g.person.folder == kit).unwrap();
        let sugg: Vec<(&String, u32, bool)> = gk.suggestions.iter().map(|s| (names.iter().find(|n| ids[*n] == s.item.id).unwrap(), s.confidence, s.sure)).collect();
        eprintln!("Kit suggestions: {sugg:?}");
        assert_eq!(sugg.len(), 2);
        assert!(sugg.iter().all(|s| s.0.contains("john") && s.2));
        // Strangers: Biden (4 photos, one in Baran's folder) is a group of his own.
        let biden = r.unknown.iter().find(|u| u.samples.iter().any(|s| s.item.id == ids["biden_biden.jpg"])).expect("Biden's group");
        assert_eq!(biden.photos, 4);
        for u in &r.unknown {
            let photos: Vec<&String> = u.samples.iter().map(|s| names.iter().find(|n| ids[*n] == s.item.id).unwrap()).collect();
            eprintln!("group of {} photos: {photos:?}", u.photos);
        }
        // Accepting the group names all four, so Ayşe = Biden's page has them all.
        let (ayse, _) = new_person(&l.conn(), "Ayşe", None, &biden.face_ids, false).unwrap();
        let found = library::query_items(&l.conn(), &library::ItemFilter { people: vec![ayse, baran], ..Default::default() }).unwrap();
        let both: HashSet<i64> = found.iter().map(|i| i.id).collect();
        assert_eq!(both, HashSet::from([ids["examples_two_people.jpg"], ids["test_obama_and_biden.jpg"]]), "the two of them together");
        assert!(review(&l, &ReviewRequest::default()).unwrap().merges.is_empty());
    }

    // ---- poor faces tests (begin) ----
    fn poor(mut f: FaceIn, px: Option<f32>, sharp: Option<f32>, turn: Option<f32>) -> FaceIn {
        (f.px, f.sharp, f.turn) = (px, sharp, turn);
        f
    }

    #[test]
    fn poor_faces_are_never_named_or_learned_from_unless_you_name_them() {
        let _serial = serial();
        use crate::poorfaces::{PoorRule, set_test_rule};
        let strict = PoorRule { min_px: 40.0, min_sharp: 5.0, max_turn: 60.0 };
        set_test_rule(Some(strict));
        let l = lib(db::create_empty().unwrap());
        let (baran, ana, turned, small_kit, good_kit, strangers);
        {
            let c = l.conn();
            baran = library::create_folder(&c, None, "Baran").unwrap();
            set_person(&c, baran, true).unwrap();
            for k in 0..3u64 {
                let m = add(&c, None);
                save(&c, m, &[poor(arc(0, k, 0.2), Some(300.0), Some(80.0), Some(5.0))], ARCFACE).unwrap();
                accept(&c, &[faces_of(&c, m).unwrap()[0].id], baran).unwrap();
            }
            // Baran, but turned away.
            let m = add(&c, None);
            save(&c, m, &[poor(arc(0, 10, 0.2), Some(300.0), Some(80.0), Some(75.0))], ARCFACE).unwrap();
            turned = faces_of(&c, m).unwrap()[0].id;
            // Someone tiny in four photos (in Ana's folder: no owner is found from them).
            ana = library::create_folder(&c, None, "Ana").unwrap();
            set_person(&c, ana, true).unwrap();
            let mut v = Vec::new();
            for k in 0..4u64 {
                let m = add(&c, Some(ana));
                save(&c, m, &[poor(arc(2, 20 + k, 0.5), Some(18.0), None, None)], ARCFACE).unwrap();
                v.push(faces_of(&c, m).unwrap()[0].id);
            }
            strangers = v;
            // Kit: one blurry face, one fine one.
            let m = add(&c, None);
            save(&c, m, &[poor(arc(1, 30, 0.2), Some(200.0), Some(1.0), Some(3.0))], ARCFACE).unwrap();
            small_kit = faces_of(&c, m).unwrap()[0].id;
            let m = add(&c, None);
            save(&c, m, &[poor(arc(1, 31, 0.2), Some(200.0), Some(90.0), Some(3.0))], ARCFACE).unwrap();
            good_kit = faces_of(&c, m).unwrap()[0].id;
        }
        let measures = |id: i64| -> (Option<f64>, Option<f64>, Option<f64>) {
            l.conn().query_row("SELECT px, sharp, turn FROM faces WHERE id = ?", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap()
        };
        let person_of = |id: i64| -> (Option<i64>, bool) {
            l.conn().query_row("SELECT person_id, auto FROM faces WHERE id = ?", [id], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? != 0))).unwrap()
        };
        let before = measures(turned);

        // Never named automatically, suggested, grouped or offered as a folder owner.
        refresh(&l).unwrap();
        assert_eq!(person_of(turned), (None, false));
        let r = review(&l, &ReviewRequest::default()).unwrap();
        let gb = r.people.iter().find(|g| g.person.folder == baran).unwrap();
        assert!(gb.suggestions.iter().all(|s| s.face_id != turned) && gb.recent.is_empty());
        assert!(r.unknown.iter().all(|u| u.face_ids.iter().all(|f| !strangers.contains(f))), "tiny faces aren't a group");
        assert!(r.people.iter().find(|g| g.person.folder == ana).unwrap().owner.is_none());
        // They wait under Poor faces, with why.
        let ids: HashSet<i64> = r.poor.iter().map(|p| p.face.face_id).collect();
        assert_eq!(r.poor_total, 6);
        assert!(ids.contains(&turned) && ids.contains(&small_kit) && strangers.iter().all(|f| ids.contains(f)));
        let p = r.poor.iter().find(|p| p.face.face_id == turned).unwrap();
        assert!(p.turned && !p.small && !p.blurry);
        assert!(r.poor.iter().find(|p| p.face.face_id == small_kit).unwrap().blurry);
        // The viewer is told which faces are poor.
        let media_of = |id: i64| -> i64 { l.conn().query_row("SELECT media_id FROM faces WHERE id = ?", [id], |r| r.get(0)).unwrap() };
        // (Looked up first: the library is locked by one caller at a time.)
        let (m_turned, m_good, m_small) = (media_of(turned), media_of(good_kit), media_of(small_kit));
        assert!(faces_of_with(&l.conn(), m_turned, false).unwrap()[0].poor);
        assert!(!faces_of_with(&l.conn(), m_good, false).unwrap()[0].poor);
        // Quick sort doesn't go by a poor face either.
        assert!(person_matches(&l.conn(), m_turned).unwrap().is_empty());

        // Moving the sliders re-sorts at once: nothing stored changes but the name.
        set_test_rule(Some(PoorRule { max_turn: 90.0, ..strict }));
        refresh(&l).unwrap();
        assert_eq!(person_of(turned), (Some(baran), true), "now named automatically");
        assert_eq!(measures(turned), before);
        assert_eq!(review(&l, &ReviewRequest::default()).unwrap().poor_total, 5);
        assert!(!person_matches(&l.conn(), m_turned).unwrap().is_empty());
        set_test_rule(Some(strict));
        refresh(&l).unwrap();
        assert_eq!(person_of(turned), (None, false), "the automatic name is taken back");
        assert_eq!(measures(turned), before);

        // Named by you, a poor face counts: it isn't poor any more and teaches the app.
        assert!(face_matches(&l.conn(), good_kit).unwrap().is_empty(), "nobody known looks like Kit yet");
        let (kit, _) = new_person(&l.conn(), "Kit", None, &[small_kit], false).unwrap();
        assert!(!faces_of_with(&l.conn(), m_small, false).unwrap()[0].poor);
        assert_eq!(face_matches(&l.conn(), good_kit).unwrap().first().map(|x| x.0), Some(kit));
        let r = review(&l, &ReviewRequest::default()).unwrap();
        assert!(r.poor.iter().all(|p| p.face.face_id != small_kit));
        assert_eq!(r.people.iter().find(|g| g.person.folder == kit).unwrap().person.known, 1);
        // You named it: stricter settings never take that away.
        set_test_rule(Some(PoorRule { min_sharp: 1000.0, ..strict }));
        refresh(&l).unwrap();
        assert_eq!(person_of(small_kit), (Some(kit), false));
        set_test_rule(None);
    }

    #[test]
    fn saving_keeps_poor_face_measures_in_the_items_own_pixels() {
        let _serial = serial();
        let c = db::create_empty().unwrap();
        let m = add(&c, None);
        c.execute("UPDATE media SET height = 2000 WHERE id = ?", [m]).unwrap();
        save(&c, m, &[poor(arc(0, 1, 0.2), Some(9.0), Some(12.5), Some(33.0))], ARCFACE).unwrap();
        let (px, sharp, turn): (f64, f64, f64) = c.query_row("SELECT px, sharp, turn FROM faces", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert!((px - 400.0).abs() < 0.01, "0.2 of 2000 px, not the smaller picture looked at: {px}");
        assert_eq!((sharp, turn), (12.5, 33.0));
        // Without the item's size, the height measured when found.
        let m = add(&c, None);
        save(&c, m, &[poor(arc(0, 2, 0.2), Some(9.0), None, None)], ARCFACE).unwrap();
        let px: f64 = c.query_row("SELECT px FROM faces WHERE media_id = ?", [m], |r| r.get(0)).unwrap();
        assert_eq!(px, 9.0);
        // A window that sends no measures (older) still saves.
        let j: FaceIn = serde_json::from_str(r#"{"x":0.1,"y":0.1,"w":0.2,"h":0.2,"score":0.9,"descriptor":[]}"#).unwrap();
        assert_eq!((j.px, j.sharp, j.turn), (None, None, None));
    }
    // ---- poor faces tests (end) ----

    #[test]
    fn confidence_scale() {
        let _serial = serial();
        assert_eq!(confidence(ARCFACE, fg::ARCFACE.maybe), 40);
        assert_eq!(confidence(ARCFACE, fg::ARCFACE.auto.unwrap()), 90);
        assert!(confidence(ARCFACE, fg::ARCFACE.sure) > 60);
        assert_eq!(confidence(ARCFACE, 2.0), 99);
        assert_eq!(confidence(FACEAPI, 1.0 - 0.55), 40);
        assert!((box_iou([0.0, 0.0, 0.5, 0.5], [0.25, 0.0, 0.5, 0.5]) - 1.0 / 3.0).abs() < 1e-6);
    }

    #[test]
    fn face_search_off_for_a_folder_stop_and_delete() {
        let _serial = serial();
        let l = lib(db::create_empty().unwrap());
        let c = l.conn();
        let top = library::create_folder(&c, None, "Trip").unwrap();
        let inner = library::create_folder(&c, Some(top), "Day 1").unwrap();
        let other = library::create_folder(&c, None, "Other").unwrap();
        let a = add(&c, Some(inner));
        let b = add(&c, Some(other));
        save(&c, b, &[arc(0, 1, 0.2)], ARCFACE).unwrap();
        // Face search in use; the trip is queued.
        assert_eq!(queue(&c, &ScanRequest { folder: Some(top), ..Default::default() }).unwrap(), 1);
        // Off for the trip: its items leave the queue, and can't be queued again.
        assert_eq!(set_folder_off(&c, top, true).unwrap(), 1);
        assert!(folder_off(&c, inner).unwrap(), "subfolders too");
        assert_eq!(off_folders(&c).unwrap(), vec![top]);
        assert_eq!(queue(&c, &ScanRequest { all: true, ..Default::default() }).unwrap(), 0);
        assert!(needed(&c, 10).unwrap().is_empty());
        assert_eq!(status_queued(&c), 0);
        // On again: queued.
        assert_eq!(set_folder_off(&c, top, false).unwrap(), 1);
        assert_eq!(needed(&c, 10).unwrap().iter().map(|t| t.id).collect::<Vec<_>>(), vec![a]);
        // Stop: the queue empties; faces found stay.
        assert_eq!(stop(&c).unwrap(), 1);
        assert!(needed(&c, 10).unwrap().is_empty());
        let faces_of_b: i64 = c.query_row("SELECT COUNT(*) FROM faces WHERE media_id = ?", [b], |r| r.get(0)).unwrap();
        assert_eq!(faces_of_b, 1);
        // Delete face data for "Other": its faces go, the item counts as never scanned.
        assert_eq!(delete_folder_faces(&c, other).unwrap(), 1);
        let st: i64 = c.query_row("SELECT faces_state FROM media WHERE id = ?", [b], |r| r.get(0)).unwrap();
        assert_eq!(st, 0);
    }

    #[test]
    fn what_couldnt_be_read_is_listed_and_tried_again_when_asked() {
        let _serial = serial();
        let l = lib(db::create_empty().unwrap());
        let c = l.conn();
        let top = library::create_folder(&c, None, "Trip").unwrap();
        let inner = library::create_folder(&c, Some(top), "Day 1").unwrap();
        let (a, b, d) = (add(&c, Some(inner)), add(&c, Some(top)), add(&c, None));
        let ask = |folder: i64| queue(&c, &ScanRequest { folder: Some(folder), ..Default::default() }).unwrap();
        assert_eq!(ask(top), 2);
        assert_eq!(waiting(&c, &[a, b, d]).unwrap(), vec![a, b]);
        save(&c, b, &[], ARCFACE).unwrap();
        failed(&c, a, ARCFACE).unwrap();
        failed(&c, d, ARCFACE).unwrap();
        assert!(waiting(&c, &[a, b, d]).unwrap().is_empty(), "a failed one isn't waited for");
        assert_eq!((unreadable(&c, Some(top)).unwrap(), unreadable(&c, None).unwrap()), (vec![a], vec![a, d]));
        // Asking again tries only what failed; "everything not scanned yet" leaves it alone.
        assert_eq!(queue(&c, &ScanRequest { all: true, ..Default::default() }).unwrap(), 0);
        assert_eq!(ask(top), 1);
        assert_eq!(waiting(&c, &[a, b, d]).unwrap(), vec![a]);
        assert_eq!(unreadable(&c, Some(top)).unwrap(), Vec::<i64>::new());
    }

    fn status_queued(c: &Connection) -> i64 {
        c.query_row(&format!("SELECT COUNT(*) FROM media WHERE faces_state = 2 AND deleted_at IS NULL{}", off_sql()), [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn new_items_join_the_queue_whatever_way_they_came() {
        let _serial = serial();
        let _turn = crate::facescan::TEST_TURN.lock().unwrap_or_else(|x| x.into_inner());
        crate::facescan::forget();
        let c = db::create_empty().unwrap();
        let off = library::create_folder(&c, None, "Off").unwrap();
        let sub = library::create_folder(&c, Some(off), "Sub").unwrap();
        let new = |c: &Connection| -> usize {
            if ready_for_new(c).unwrap() { queue_new(c, 0, newest(c).unwrap()).unwrap() } else { 0 }
        };
        let a = add(&c, None);
        assert_eq!(new(&c), 0, "face search isn't in use yet");
        save(&c, a, &[], ARCFACE).unwrap();
        assert_eq!(set_folder_off(&c, off, true).unwrap(), 0);
        let (one, hidden, gone, text) = (add(&c, None), add(&c, Some(sub)), add(&c, None), add(&c, None));
        library::trash_items(&c, &[gone]).unwrap();
        c.execute("UPDATE media SET kind = 'text' WHERE id = ?", [text]).unwrap();
        assert_eq!(new(&c), 1, "one from the phone, say");
        assert_eq!(waiting(&c, &[a, one, hidden, gone, text]).unwrap(), vec![one]);
        // Stopped: neither that one nor what wasn't queued yet comes back by itself…
        let late = add(&c, None);
        assert_eq!(stop(&c).unwrap(), 1);
        assert_eq!(new(&c), 0);
        // …only what arrives after that, and what is asked for.
        let after = add(&c, None);
        assert_eq!(new(&c), 1);
        assert_eq!(waiting(&c, &[one, late, after]).unwrap(), vec![after]);
        assert_eq!(queue(&c, &ScanRequest { all: true, ..Default::default() }).unwrap(), 3, "all but the folder where it is off");
        // Face data deleted: not looked for again either. A new item that gets a deleted one's number is.
        save(&c, after, &[], ARCFACE).unwrap();
        delete_item_faces(&c, &[after]).unwrap();
        assert_eq!(new(&c), 0);
        c.execute("DELETE FROM media WHERE id = ?", [after]).unwrap();
        assert_eq!(add(&c, None), after);
        assert_eq!(new(&c), 1);
        set_folder_off(&c, off, false).unwrap();
    }

    #[test]
    fn face_data_deleted_by_an_older_build_is_not_looked_for_again() {
        let _serial = serial();
        let _turn = crate::facescan::TEST_TURN.lock().unwrap_or_else(|x| x.into_inner());
        crate::facescan::forget();
        let c = db::create_empty().unwrap();
        let (kept, deleted) = (add(&c, None), add(&c, None));
        for m in [kept, deleted] {
            save(&c, m, &[arc(0, m as u64, 0.2)], ARCFACE).unwrap();
        }
        delete_item_faces(&c, &[deleted]).unwrap();
        // As build 118 left it: nothing says that this was on purpose.
        c.execute_batch("DROP TABLE faces_left_out").unwrap();
        let never = add(&c, None);
        let copy = crate::organize::free_copy(&c, &[deleted], None).unwrap()[0];
        assert!(ready_for_new(&c).unwrap());
        assert_eq!(queue_new(&c, 0, newest(&c).unwrap()).unwrap(), 1);
        assert_eq!(waiting(&c, &[kept, deleted, never, copy]).unwrap(), vec![never]);
        // Asked for by hand it is.
        assert_eq!(queue(&c, &ScanRequest { ids: vec![deleted], ..Default::default() }).unwrap(), 1);
        crate::facescan::forget();
    }

    #[test]
    fn what_you_ask_for_by_hand_is_scanned_where_face_search_is_off_too() {
        let _serial = serial();
        let _turn = crate::facescan::TEST_TURN.lock().unwrap_or_else(|x| x.into_inner());
        crate::facescan::forget();
        let c = db::create_empty().unwrap();
        let top = library::create_folder(&c, None, "Top").unwrap();
        let off = library::create_folder(&c, Some(top), "Off").unwrap();
        let sub = library::create_folder(&c, Some(off), "Sub").unwrap();
        let (t, o, s1, s2) = (add(&c, Some(top)), add(&c, Some(off)), add(&c, Some(sub)), add(&c, Some(sub)));
        set_folder_off(&c, off, true).unwrap();
        let ask = |ids: Vec<i64>, folder: Option<i64>| crate::facescan::ask(&c, &ScanRequest { ids, folder, ..Default::default() }).unwrap();
        let queued = || -> Vec<i64> {
            let mut v: Vec<i64> = needed(&c, 100).unwrap().into_iter().map(|t| t.id).collect();
            v.sort_unstable();
            v
        };
        // The folder around it: everything but the part that is off.
        assert_eq!(ask(vec![], Some(top)), 1);
        assert_eq!(queued(), vec![t]);
        // One picture reset in the viewer: it stays in the queue, and is found there.
        save(&c, o, &[arc(0, 1, 0.2)], ARCFACE).unwrap();
        reset(&c, &[o]).unwrap();
        assert_eq!(ask(vec![o], None), 1);
        assert_eq!(queued(), vec![t, o]);
        assert_eq!(status(&c).unwrap().queued, 2);
        // A folder inside the one that is off.
        assert_eq!(ask(vec![], Some(sub)), 2);
        assert_eq!(queued(), vec![t, o, s1, s2]);
        // Turned off once more: that counts from now on.
        set_folder_off(&c, off, true).unwrap();
        assert_eq!(queued(), vec![t]);
        set_folder_off(&c, off, false).unwrap();
        crate::facescan::forget();
    }

    #[test]
    fn sorting_never_copies_twice_nor_empties_somebody_elses_folder() {
        let _serial = serial();
        let l = lib(db::create_empty().unwrap());
        let (p, photo, alone);
        {
            let c = l.conn();
            p = people(&c, &["Ali", "Baran", "Ayse"]);
            for (k, who) in p.iter().enumerate() {
                for seed in 0..2 {
                    let f = photo_of(&c, Some(*who), k, 10 * k as u64 + seed).1;
                    accept(&c, &[f], *who).unwrap();
                }
            }
            // Everybody together, and Ali alone.
            photo = add(&c, None);
            save(&c, photo, &[arc(0, 50, 0.1), arc(1, 51, 0.4), arc(2, 52, 0.7)], ARCFACE).unwrap();
            alone = photo_of(&c, None, 0, 60).0;
        }
        type Offered = (Vec<i64>, Vec<(i64, String)>);
        let offers = |ids: Option<&[i64]>| -> HashMap<i64, Offered> {
            refresh(&l).unwrap(); // (who is sure gets their name)
            let o = match ids {
                Some(ids) => sort_scoped(&l, ids, None),
                None => sort_all(&l),
            };
            o.unwrap().offers.into_iter().map(|o| (o.folder, (o.items.iter().map(|i| i.id).collect(), o.elsewhere))).collect()
        };
        let o = offers(None);
        assert_eq!(o[&p[0]], (vec![photo, alone], vec![]));
        assert_eq!(o[&p[1]], (vec![photo], vec![]));
        // Copied for Ali: not offered for him again, and once (the one outside) for the others.
        crate::organize::free_copy(&l.conn(), &[photo], Some(p[0])).unwrap();
        let o = offers(None);
        assert_eq!(o[&p[0]], (vec![alone], vec![]));
        assert_eq!(o[&p[1]], (vec![photo], vec![]));
        // Also when only the original is asked about.
        assert!(!offers(Some(&[photo])).contains_key(&p[0]));
        // Moved to Baran: for Ayse it is one in his folder, to be copied.
        l.conn().execute("UPDATE media SET folder_id = ? WHERE id = ?", [p[1], photo]).unwrap();
        let o = offers(None);
        assert!(!o.contains_key(&p[1]));
        assert_eq!(o[&p[2]].0.len(), 1);
        assert_eq!(o[&p[2]].1.len(), 1);
        // Ayse's folder is inside Baran's: moving it there doesn't take it from him.
        l.conn().execute("UPDATE folders SET parent_id = ? WHERE id = ?", [p[1], p[2]]).unwrap();
        l.conn().execute("DELETE FROM media WHERE folder_id = ? AND copy_of IS NOT NULL", [p[0]]).unwrap();
        assert_eq!(offers(None)[&p[2]], (vec![photo], vec![]));
    }

    /// Person `who`, but only `part` of the way (1 = as clear as `arc`).
    fn less_like(who: usize, part: f32, seed: u64) -> FaceIn {
        let mut f = arc(who, seed, 0.3);
        // The rest of it is somebody who is like nobody else.
        let own = 100 + (seed as usize % 300);
        let left = (1.0 - part * part).sqrt();
        for (k, v) in f.descriptor.iter_mut().enumerate() {
            *v = *v * part + if k == own { left } else { 0.0 };
        }
        crate::faceid_math::normalize(&mut f.descriptor);
        f
    }

    #[test]
    fn a_named_group_teaches_only_its_typical_faces() {
        let _serial = serial();
        let l = lib(db::create_empty().unwrap());
        let (good, odd);
        {
            let c = l.conn();
            good = (0..10).map(|k| photo_of(&c, None, 1, k).1).collect::<Vec<i64>>();
            // Somebody else who got into the group, and their other photos.
            odd = (0..3)
                .map(|k| {
                    let m = add(&c, None);
                    save(&c, m, &[less_like(1, 0.45, 700 + k * 300)], ARCFACE).unwrap();
                    faces_of(&c, m).unwrap()[0].id
                })
                .collect::<Vec<i64>>();
        }
        let all: Vec<i64> = good.iter().chain(&odd).copied().collect();
        // "See all": those come first, page by page.
        let shown = group_faces(&l.conn(), &all, 0, 4).unwrap();
        assert_eq!(shown[..3].iter().map(|s| s.face_id).collect::<HashSet<_>>(), odd.iter().copied().collect());
        assert!(shown[..3].iter().all(|s| !s.sure) && shown[3].sure);
        assert_eq!(group_faces(&l.conn(), &all, 4, 100).unwrap().len(), 9);
        // Named with one click: they don't count as confirmed, and the app takes the name off them again.
        let (p, a) = new_person(&l.conn(), "Bea", None, &all, true).unwrap();
        assert_eq!((a.named, a.unsure), (13, 3));
        let auto = |id: i64| l.conn().query_row("SELECT auto, person_id FROM faces WHERE id = ?", [id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?))).unwrap();
        assert!(good.iter().all(|f| auto(*f) == (0, Some(p))) && odd.iter().all(|f| auto(*f) == (1, Some(p))));
        refresh(&l).unwrap();
        assert!(good.iter().all(|f| auto(*f) == (0, Some(p))));
        assert!(odd.iter().all(|f| auto(*f).1.is_none()), "asked about instead");
        // Looked at one by one: your word counts.
        let a = accept_group(&l.conn(), &all, p, &odd).unwrap();
        assert_eq!((a.named, a.unsure), (13, 0));
        // The same for a new person named after "See all".
        let (_, a) = new_person_seen(&l.conn(), "Cem", None, &all, true, &odd[..1]).unwrap();
        assert_eq!((a.named, a.unsure), (13, 2));
        assert_eq!(auto(odd[0]).0, 0);
        // A name that is taken: nothing at all has changed.
        library::create_folder(&l.conn(), None, "Taken").unwrap();
        let before = said_about(&l.conn(), &all).unwrap();
        assert!(new_person(&l.conn(), "Taken", None, &all, true).is_err());
        assert_eq!(said_about(&l.conn(), &all).unwrap(), before);
    }

    #[test]
    fn an_answer_given_while_names_are_worked_out_counts() {
        let _serial = serial();
        let l = lib(db::create_empty().unwrap());
        let (p, faces);
        {
            let c = l.conn();
            p = people(&c, &["Anna", "Bea"]);
            for (k, who) in p.iter().enumerate() {
                for seed in 0..2 {
                    let f = photo_of(&c, Some(*who), k + 1, 10 * k as u64 + seed).1;
                    accept(&c, &[f], *who).unwrap();
                }
            }
            faces = (0..2).map(|k| photo_of(&c, None, 1, 40 + k).1).chain([photo_of(&c, None, 2, 50).1]).collect::<Vec<i64>>();
        }
        // Worked out: two faces are Anna, one is Bea. Before that is written down…
        let rule = refresh_key(&l).2;
        let (views, facts) = analyse_all(&l).unwrap();
        assert_eq!(views[0].analysis.auto_set.len(), 3);
        let late = {
            let c = l.conn();
            reject(&c, &faces[..1], p[0]).unwrap(); // …"this isn't Anna",
            set_person(&c, p[1], false).unwrap(); // Bea's folder is no person folder any more,
            photo_of(&c, None, 1, 60).1 // and a video scan stores a face.
        };
        assert_eq!(name_and_remember(&l, &views, facts.state, rule).unwrap(), 1);
        let who = |l: &Mutex<Connection>, id: i64| said_about(&l.conn(), &[id]).unwrap()[0].person;
        assert_eq!((who(&l, faces[0]), who(&l, faces[1]), who(&l, faces[2]), who(&l, late)), (None, Some(p[0]), None, None));
        // The next pass doesn't take the library for done: the late face gets its name.
        assert_eq!(refresh(&l).unwrap(), 1);
        assert_eq!((who(&l, faces[0]), who(&l, late)), (None, Some(p[0])));
        // With nothing said meanwhile it is done.
        let before = l.conn().total_changes();
        assert_eq!((refresh(&l).unwrap(), l.conn().total_changes()), (0, before));
    }

    #[test]
    fn everybody_counted_at_once_is_the_same_as_one_by_one() {
        let c = db::create_empty().unwrap();
        let p = people(&c, &["Anna", "Bea", "Carl", "Nobody"]);
        // Carl's folder is inside Anna's, with a folder of its own in it.
        c.execute("UPDATE folders SET parent_id = ? WHERE id = ?", [p[0], p[2]]).unwrap();
        let deep = library::create_folder(&c, Some(p[2]), "Deep").unwrap();
        let places = [None, Some(p[0]), Some(p[1]), Some(p[2]), Some(deep)];
        let mut x = 7u64;
        for k in 0..200 {
            let m = add(&c, places[k % 5]);
            for _ in 0..k % 4 {
                x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let who = [Some(p[0]), Some(p[1]), Some(p[2]), None][(x >> 40) as usize % 4];
                c.execute(
                    "INSERT INTO faces(media_id, x, y, w, h, score, descriptor, person_id, auto) VALUES (?1, 0, 0, 1, 1, 0.9, x'00', ?2, ?3)",
                    params![m, who, (x >> 50) as i64 % 2],
                )
                .unwrap();
            }
            if k % 9 == 0 {
                library::trash_items(&c, &[m]).unwrap();
            }
        }
        let people = facts(&c).unwrap().people;
        let all = everyones_counts(&c, &people).unwrap();
        assert_eq!(all.len(), 4);
        for one in &people {
            assert_eq!(all[&one.id], person_counts(&c, one).unwrap(), "person {}", one.id);
        }
        assert_eq!(all[&p[3]], (0, 0, 0));
        assert!(all[&p[0]].0 > 5 && all[&p[0]].1 > 5);
    }

    #[test]
    fn everybodys_ticked_faces_are_confirmed_together_or_not_at_all() {
        let c = db::create_empty().unwrap();
        let p = people(&c, &["Anna", "Bea"]);
        let f: Vec<i64> = (0..3).map(|k| photo_of(&c, None, 1, k).1).collect();
        assert!(accept_all(&c, &[(p[0], vec![f[0]]), (9999, vec![f[1]])]).is_err());
        assert!(said_about(&c, &f).unwrap().iter().all(|w| w.person.is_none()));
        assert_eq!(accept_all(&c, &[(p[0], vec![f[0], f[1]]), (p[1], vec![f[2]])]).unwrap(), 3);
        assert_eq!(said_about(&c, &f).unwrap().iter().map(|w| w.person).collect::<Vec<_>>(), vec![Some(p[0]), Some(p[0]), Some(p[1])]);
    }
}
