//! Library queries and edits: folders, items, tags, favourites, weights,
//! covers, presets and layouts. Plain functions over the SQLite connection,
//! so they are easy to test.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value};
use serde::{Deserialize, Serialize};

pub type R<T> = Result<T, String>;

use crate::util::{Step, sql_err as e, whole};

pub use crate::util::now_secs;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: i64,
    pub kind: String,
    pub name: String,
    pub ext: String,
    pub size: i64,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub duration_ms: Option<i64>,
    pub favourite: bool,
    pub weight: f64,
    /// "ok", "pending" (not made yet) or "failed" (the file can't be shown).
    pub thumb: String,
    /// The thumbnail's version: the start of its object id (a new one when it
    /// is remade), put in its address so the window never shows an old copy.
    pub thumb_v: Option<String>,
    pub imported_at: i64,
    pub folder_id: Option<i64>,
    /// Best known date: when the photo/video was taken, else the original
    /// file's modified time, else when it was imported (seconds).
    pub taken_at: i64,
    pub views: i64,
    /// When it was last looked at (seconds; on screen in the viewer for two seconds or more).
    pub last_viewed_at: Option<i64>,
    /// When it was put in the trash (ms), if it is there.
    pub deleted_at: Option<i64>,
    /// Videos: a small preview clip exists (for smooth grids).
    pub preview: bool,
    /// Videos: a tiny preview clip (a few seconds of small silent video) exists.
    pub tiny: bool,
    /// A free copy: the original's id (shares its stored file).
    pub copy_of: Option<i64>,
    /// Other items (originals or free copies) share this item's stored file.
    pub linked: bool,
    /// Your note.
    pub note: Option<String>,
    /// Videos: where you left off (ms).
    pub resume_ms: Option<i64>,
    /// A tiny colour sketch of the thumbnail, drawn until it loads (sketch.rs).
    pub sketch: Option<String>,
}

/// Many items on their way to the window: the names of the fields once, then
/// only their values ("All items" of a big vault is half as much text that way,
/// read four times as fast). The window makes items of them again (api.ts `itemsOf`).
pub struct Rows(pub Vec<Item>);

const ROW_FIELDS: [&str; 25] = [
    "id", "kind", "name", "ext", "size", "width", "height", "durationMs", "favourite", "weight", "thumb", "thumbV", "importedAt", "folderId", "takenAt",
    "views", "lastViewedAt", "deletedAt", "preview", "tiny", "copyOf", "linked", "note", "resumeMs", "sketch",
];

struct Row<'a>(&'a Item);

impl Serialize for Row<'_> {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeTuple;
        let i = self.0;
        let mut t = to.serialize_tuple(ROW_FIELDS.len())?;
        macro_rules! put {
            ($($f:ident)*) => { $(t.serialize_element(&i.$f)?;)* };
        }
        put!(id kind name ext size width height duration_ms favourite weight thumb thumb_v imported_at folder_id taken_at
            views last_viewed_at deleted_at preview tiny copy_of linked note resume_ms sketch);
        t.end()
    }
}

impl Serialize for Rows {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut s = to.serialize_struct("Rows", 2)?;
        s.serialize_field("fields", &ROW_FIELDS)?;
        s.serialize_field("rows", &self.0.iter().map(Row).collect::<Vec<_>>())?;
        s.end()
    }
}

/// Does another item share this one's stored file?
const LINKED: &str = "EXISTS(SELECT 1 FROM media x WHERE x.object_id = m.object_id AND x.id <> m.id AND x.deleted_at IS NULL)";

/// Say so on each of these items. Copies are few, so mostly this is told
/// without asking for every item. (Of the items sharing a file, all but one
/// say whose copy they are: without any there is nothing shared.)
fn mark_linked(conn: &Connection, items: &mut [Item]) -> R<()> {
    let copies: i64 = conn
        .prepare_cached("SELECT COUNT(*) FROM media WHERE copy_of IS NOT NULL")
        .and_then(|mut st| st.query_row([], |r| r.get(0)))
        .map_err(e)?;
    if copies == 0 {
        return Ok(());
    }
    if copies as usize <= items.len() {
        let linked = linked_items(conn)?;
        for i in items {
            i.linked = linked.contains(&i.id);
        }
    } else {
        // A small folder in a library with many copies: only its own items.
        let mut st = conn.prepare_cached(&format!("SELECT {LINKED} FROM media m WHERE m.id = ?")).map_err(e)?;
        for i in items {
            i.linked = st.query_row([i.id], |r| r.get(0)).map_err(e)?;
        }
    }
    Ok(())
}

/// The items for which that is so, from the few that have copies.
fn linked_items(conn: &Connection) -> R<HashSet<i64>> {
    conn.prepare_cached(&format!("SELECT m.id FROM media m WHERE m.object_id IN (SELECT object_id FROM media WHERE copy_of IS NOT NULL) AND {LINKED}"))
        .map_err(e)?
        .query_map([], |r| r.get(0))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)
}

const ITEM_COLS: &str = "m.id, m.kind, m.original_name, m.ext, m.size, m.width, m.height, m.duration_ms, \
     m.favourite, m.weight, m.thumb_object_id, m.imported_at, m.folder_id, \
     COALESCE(NULLIF(m.taken_at, 0), NULLIF(m.file_mtime, 0), m.imported_at), m.views, m.deleted_at, \
     IFNULL(m.preview_object_id, '') <> '', m.copy_of, \
     EXISTS(SELECT 1 FROM media x WHERE x.object_id = m.object_id AND x.id <> m.id AND x.deleted_at IS NULL), \
     m.note, m.resume_ms, m.sketch, IFNULL(m.tiny_object_id, '') <> '', m.last_viewed_at";

fn item_row(r: &rusqlite::Row) -> rusqlite::Result<Item> {
    let thumb: Option<String> = r.get(10)?;
    Ok(Item {
        id: r.get(0)?,
        kind: r.get(1)?,
        name: r.get(2)?,
        ext: r.get(3)?,
        size: r.get(4)?,
        width: r.get(5)?,
        height: r.get(6)?,
        duration_ms: r.get(7)?,
        favourite: r.get::<_, i64>(8)? != 0,
        weight: r.get(9)?,
        thumb: match thumb.as_deref() {
            None => "pending",
            Some("") => "failed",
            Some(_) => "ok",
        }
        .into(),
        thumb_v: thumb.as_deref().filter(|t| t.len() >= 8).map(|t| t[..8].to_string()),
        imported_at: r.get(11)?,
        folder_id: r.get(12)?,
        taken_at: r.get(13)?,
        views: r.get(14)?,
        deleted_at: r.get(15)?,
        preview: r.get(16)?,
        copy_of: r.get(17)?,
        linked: r.get(18)?,
        note: r.get(19)?,
        resume_ms: r.get(20)?,
        sketch: r.get::<_, Option<String>>(21)?.filter(|s| !s.is_empty()),
        tiny: r.get(22)?,
        last_viewed_at: r.get(23)?,
    })
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Crumb {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FolderCard {
    pub id: i64,
    pub name: String,
    pub parent_id: Option<i64>,
    /// Ancestors, top first (not including this folder).
    pub path: Vec<Crumb>,
    pub depth: usize,
    /// Items in this folder and everything below it.
    pub items: i64,
    pub direct_items: i64,
    pub subfolders: i64,
    /// Media id whose thumbnail is the folder's cover.
    pub cover: Option<i64>,
    /// Kind of the cover item: a "video" or "gif" cover plays in the folders view.
    pub cover_kind: Option<String>,
    pub tags: Vec<String>,
    pub pinned: bool,
    /// Colour dot shown with the name ("#rrggbb").
    pub color: Option<String>,
    /// Emoji shown before the name.
    pub emoji: Option<String>,
    /// A person folder: face recognition learns this person from it.
    pub person: bool,
    /// Up to three pictures from inside (for stacked cards).
    pub samples: Vec<i64>,
    /// Your note.
    pub note: Option<String>,
    /// When the folder was made (seconds).
    pub created_at: i64,
    /// Size of everything inside, subfolders included (bytes).
    pub bytes: i64,
    /// The newest and oldest picture date inside, subfolders included (seconds:
    /// date taken, else the file's date, else when it was added; 0 = empty).
    pub newest: i64,
    pub oldest: i64,
    /// Person folders: the face in the cover picture ([x, y, w, h] as parts of
    /// its width and height), so the round cover can be centred on it.
    pub cover_face: Option<[f32; 4]>,
    /// The hand-set framing of the cover ("Adjust cover…"); None = automatic.
    pub cover_pos: Option<CoverPos>,
    /// Left out of the river, Today's pick, Memories and Random journey
    /// (leftout.rs): the folder that was chosen for, this one or one around it.
    pub left_out: Option<i64>,
}

/// Which part of a folder's cover shows on its card: the point of the picture
/// kept in view (`x`, `y`, 0–1, placed like CSS `object-position`) and how far
/// to zoom in (1 = the picture just fills the card).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct CoverPos {
    pub x: f64,
    pub y: f64,
    pub zoom: f64,
}

/// Highest zoom the cover editor offers (and the most we store).
pub const COVER_ZOOM_MAX: f64 = 8.0;

struct FolderRow {
    note: Option<String>,
    created_at: i64,
    id: i64,
    parent: Option<i64>,
    name: String,
    cover: Option<i64>,
    pinned: bool,
    color: Option<String>,
    emoji: Option<String>,
    person: bool,
    cover_pos: Option<CoverPos>,
}

/// Every folder with counts, covers and tags, in tree order (parents before
/// children, siblings by sort order then name).
/// The folder cards last worked out, for which state of the library
/// (util::conn_state). Every page shows them, so while nothing changes they
/// are not worked out again on every click.
type KeptCards = Option<((u64, u64), Arc<Vec<FolderCard>>)>;
static CARDS: std::sync::Mutex<KeptCards> = std::sync::Mutex::new(None);

/// Which face each person folder shows on its card, and the faces it was
/// worked out from (see `person_covers_key`).
type KeptCovers = Option<(u64, String, HashMap<i64, i64>)>;
static PERSON_COVERS: std::sync::Mutex<KeptCovers> = std::sync::Mutex::new(None);

/// Nothing from this library stays in memory (the vault locked).
pub fn forget_cache() {
    *CARDS.lock().unwrap_or_else(|x| x.into_inner()) = None;
    *PERSON_COVERS.lock().unwrap_or_else(|x| x.into_inner()) = None;
    crate::growth::forget();
}

/// Every folder card, in tree order.
pub fn all_folders(conn: &Connection) -> R<Vec<FolderCard>> {
    kept_folders(conn).map(Arc::unwrap_or_clone)
}

/// The same, as they are kept until the library changes (nothing is copied).
pub fn kept_folders(conn: &Connection) -> R<Arc<Vec<FolderCard>>> {
    // Inside a transaction nothing is kept: it might still be undone.
    if !conn.is_autocommit() {
        return make_all_folders(conn).map(Arc::new);
    }
    let state = crate::util::conn_state(conn);
    if let Some((k, cards)) = CARDS.lock().unwrap_or_else(|x| x.into_inner()).as_ref()
        && *k == state
    {
        return Ok(cards.clone());
    }
    let cards = Arc::new(make_all_folders(conn)?);
    *CARDS.lock().unwrap_or_else(|x| x.into_inner()) = Some((state, cards.clone()));
    Ok(cards)
}

fn make_all_folders(conn: &Connection) -> R<Vec<FolderCard>> {
    let rows: Vec<FolderRow> = conn
        .prepare(
            "SELECT f.id, f.parent_id, f.name, m.id, f.pinned, f.color, f.emoji, f.person, f.note, f.created_at, f.cover_x, f.cover_y, f.cover_zoom FROM folders f \
             LEFT JOIN media m ON m.id = f.cover_media_id AND m.deleted_at IS NULL \
             WHERE f.deleted_at IS NULL ORDER BY f.sort_order, f.name COLLATE NOCASE",
        )
        .map_err(e)?
        .query_map([], |r| {
            Ok(FolderRow {
                id: r.get(0)?,
                parent: r.get(1)?,
                name: r.get(2)?,
                cover: r.get(3)?,
                pinned: r.get::<_, i64>(4)? != 0,
                color: r.get(5)?,
                emoji: r.get(6)?,
                person: r.get::<_, i64>(7)? != 0,
                note: r.get(8)?,
                created_at: r.get(9)?,
                cover_pos: match (r.get::<_, Option<f64>>(10)?, r.get::<_, Option<f64>>(11)?, r.get::<_, Option<f64>>(12)?) {
                    (Some(x), Some(y), Some(zoom)) => Some(CoverPos { x, y, zoom }),
                    _ => None,
                },
            })
        })
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;

    // Counts and sizes are kept up to date by the library itself
    // (folder_stats, see vault-core db.rs), so nothing is counted here.
    let mut direct: HashMap<i64, i64> = HashMap::new();
    let mut direct_bytes: HashMap<i64, i64> = HashMap::new();
    {
        let mut st = conn.prepare("SELECT folder_id, items, bytes FROM folder_stats WHERE items > 0").map_err(e)?;
        for row in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))).map_err(e)? {
            let (f, n, bytes) = row.map_err(e)?;
            direct.insert(f, n);
            direct_bytes.insert(f, bytes);
        }
    }
    // The newest and oldest item date of each folder's own items (sorting folders by date):
    // two look-ups per folder in index media_folder_newest instead of reading every item.
    let mut direct_dates: HashMap<i64, (i64, i64)> = HashMap::new();
    {
        const D: &str = "COALESCE(NULLIF(taken_at, 0), NULLIF(file_mtime, 0), imported_at)";
        let mut st = conn
            .prepare(&format!(
                "SELECT (SELECT MAX({D}) FROM media WHERE folder_id = ?1 AND deleted_at IS NULL), \
                        (SELECT MIN({D}) FROM media WHERE folder_id = ?1 AND deleted_at IS NULL)"
            ))
            .map_err(e)?;
        for f in direct.keys() {
            let (hi, lo): (Option<i64>, Option<i64>) = st.query_row([f], |r| Ok((r.get(0)?, r.get(1)?))).map_err(e)?;
            if let (Some(hi), Some(lo)) = (hi, lo) {
                direct_dates.insert(*f, (hi, lo));
            }
        }
    }
    // A few pictures per folder for stacked cards (pictures first); the
    // first is the folder's cover unless one was chosen. One quick look-up
    // per folder (index media_samples) instead of sorting the whole library.
    let mut samples: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut first_thumb: HashMap<i64, i64> = HashMap::new();
    {
        let mut st = conn
            .prepare(
                "SELECT id FROM media WHERE folder_id = ? AND deleted_at IS NULL \
                 AND thumb_object_id IS NOT NULL AND thumb_object_id <> '' ORDER BY kind <> 'image', id LIMIT 3",
            )
            .map_err(e)?;
        for f in rows.iter().map(|r| r.id).filter(|f| direct.contains_key(f)) {
            let v: Vec<i64> = st.query_map([f], |r| r.get(0)).map_err(e)?.collect::<rusqlite::Result<_>>().map_err(e)?;
            if let Some(first) = v.first() {
                first_thumb.insert(f, *first);
                samples.insert(f, v);
            }
        }
    }
    let person_covers = person_covers(conn)?;
    let mut tags: HashMap<i64, Vec<String>> = HashMap::new();
    {
        let mut st = conn
            .prepare("SELECT ft.folder_id, t.name FROM folder_tags ft JOIN tags t ON t.id = ft.tag_id ORDER BY t.name COLLATE NOCASE")
            .map_err(e)?;
        for row in st
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .map_err(e)?
        {
            let (f, t) = row.map_err(e)?;
            tags.entry(f).or_default().push(t);
        }
    }

    let by_id: HashMap<i64, &FolderRow> = rows.iter().map(|r| (r.id, r)).collect();
    let mut children: HashMap<Option<i64>, Vec<i64>> = HashMap::new();
    for r in &rows {
        // A parent that no longer exists is treated as top level.
        let p = r.parent.filter(|p| by_id.contains_key(p));
        children.entry(p).or_default().push(r.id);
    }

    // Depth-first walk: produces tree order and lets us sum counts bottom-up.
    let mut order: Vec<(i64, Vec<Crumb>)> = Vec::new();
    let mut stack: Vec<(i64, Vec<Crumb>)> = children
        .get(&None)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .rev()
        .map(|id| (id, Vec::new()))
        .collect();
    let mut seen = HashSet::new();
    while let Some((id, path)) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let mut child_path = path.clone();
        child_path.push(Crumb {
            id,
            name: by_id[&id].name.clone(),
        });
        if let Some(kids) = children.get(&Some(id)) {
            for k in kids.iter().rev() {
                stack.push((*k, child_path.clone()));
            }
        }
        order.push((id, path));
    }

    let mut total: HashMap<i64, i64> = HashMap::new();
    let mut total_bytes: HashMap<i64, i64> = HashMap::new();
    let mut cover_below: HashMap<i64, i64> = HashMap::new();
    let mut dates: HashMap<i64, (i64, i64)> = HashMap::new();
    for (id, _) in order.iter().rev() {
        let mut t = *direct.get(id).unwrap_or(&0);
        let mut b = *direct_bytes.get(id).unwrap_or(&0);
        let mut dt = direct_dates.get(id).copied();
        for k in children.get(&Some(*id)).map(|v| v.as_slice()).unwrap_or(&[]) {
            if let Some((hi, lo)) = dates.get(k).copied() {
                dt = Some(match dt {
                    Some((h, l)) => (h.max(hi), l.min(lo)),
                    None => (hi, lo),
                });
            }
        }
        if let Some(d) = dt {
            dates.insert(*id, d);
        }
        let mut cov = first_thumb.get(id).copied();
        for k in children
            .get(&Some(*id))
            .map(|v| v.as_slice())
            .unwrap_or(&[])
        {
            t += total.get(k).copied().unwrap_or(0);
            b += total_bytes.get(k).copied().unwrap_or(0);
            if cov.is_none() {
                cov = cover_below.get(k).copied();
            }
        }
        total.insert(*id, t);
        total_bytes.insert(*id, b);
        if let Some(c) = cov {
            cover_below.insert(*id, c);
        }
        // Not enough pictures of its own: borrow from subfolders.
        let mut mine = samples.get(id).cloned().unwrap_or_default();
        for k in children.get(&Some(*id)).map(|v| v.as_slice()).unwrap_or(&[]) {
            for x in samples.get(k).cloned().unwrap_or_default() {
                if mine.len() < 3 && !mine.contains(&x) {
                    mine.push(x);
                }
            }
        }
        samples.insert(*id, mine);
    }

    // The kind of each possible cover (only those, not every item).
    let kinds: HashMap<i64, String> = {
        let mut ids: Vec<i64> = rows.iter().filter_map(|r| r.cover).chain(person_covers.values().copied()).chain(cover_below.values().copied()).collect();
        ids.sort_unstable();
        ids.dedup();
        let mut out = HashMap::new();
        for chunk in ids.chunks(500) {
            let (list, args) = id_list(chunk);
            let mut st = conn.prepare(&format!("SELECT id, kind FROM media WHERE id IN ({list})")).map_err(e)?;
            for row in st.query_map(params_from_iter(args), |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))).map_err(e)? {
                let (id, k) = row.map_err(e)?;
                out.insert(id, k);
            }
        }
        out
    };
    let left_out = crate::leftout::chosen(conn)?;
    Ok(order
        .into_iter()
        .map(|(id, path)| {
            let r = by_id[&id];
            // Person folders without a chosen cover: the face most like that person.
            let cover = r
                .cover
                .or_else(|| if r.person { person_covers.get(&id).copied() } else { None })
                .or_else(|| cover_below.get(&id).copied());
            let cover_face = match cover {
                Some(c) if r.person && matches!(kinds.get(&c).map(String::as_str), Some("image") | Some("gif")) => cover_face(conn, c, id),
                _ => None,
            };
            FolderCard {
                cover_face,
                // The framing was made for the chosen cover; if that item is
                // gone (the cover fell back to another picture) it doesn't fit.
                cover_pos: if r.cover.is_some() { r.cover_pos } else { None },
                left_out: std::iter::once(id).chain(path.iter().rev().map(|c| c.id)).find(|f| left_out.contains(f)),
                cover_kind: cover.and_then(|c| kinds.get(&c).cloned()),
                id,
                name: r.name.clone(),
                parent_id: r.parent,
                depth: path.len(),
                path,
                items: total.get(&id).copied().unwrap_or(0),
                direct_items: direct.get(&id).copied().unwrap_or(0),
                subfolders: children.get(&Some(id)).map(|v| v.len() as i64).unwrap_or(0),
                cover,
                tags: tags.remove(&id).unwrap_or_default(),
                pinned: r.pinned,
                color: r.color.clone(),
                emoji: r.emoji.clone(),
                person: r.person,
                samples: samples.remove(&id).unwrap_or_default(),
                note: r.note.clone(),
                created_at: r.created_at,
                bytes: total_bytes.get(&id).copied().unwrap_or(0),
                newest: dates.get(&id).map(|d| d.0).unwrap_or(0),
                oldest: dates.get(&id).map(|d| d.1).unwrap_or(0),
            }
        })
        .collect())
}

/// The face to centre a person's round cover on: theirs, else the biggest one.
fn cover_face(conn: &Connection, media: i64, person: i64) -> Option<[f32; 4]> {
    conn.query_row(
        "SELECT x, y, w, h FROM faces WHERE media_id = ?1 AND w > 0 AND h > 0 \
         ORDER BY IFNULL(person_id = ?2, 0) DESC, w * h DESC LIMIT 1",
        [media, person],
        |r| Ok([r.get::<_, f64>(0)? as f32, r.get::<_, f64>(1)? as f32, r.get::<_, f64>(2)? as f32, r.get::<_, f64>(3)? as f32]),
    )
    .ok()
}

/// For each person folder: the picture whose face is closest to that
/// person's average face, preferring big, clear faces.
/// What the person covers are worked out from, in a few cheap numbers: the
/// named faces (and their names, hidden and automatic marks; index
/// faces_named), the person folders, and which items with a named face are in
/// the trash or still without a thumbnail (a cover needs one). Other
/// background work (thumbnails and fingerprints of everything else, scans that
/// find no named faces) and deleting other things change none of these, so
/// the covers are kept.
fn person_covers_key(conn: &Connection) -> R<String> {
    const NAMED: &str = "EXISTS(SELECT 1 FROM faces f WHERE f.media_id = m.id AND f.person_id IS NOT NULL)";
    conn.query_row(&format!(
        "SELECT (SELECT COUNT(*) || ':' || IFNULL(MAX(id), 0) || ':' || IFNULL(SUM(person_id), 0) || ':' || IFNULL(SUM(auto), 0) || ':' || IFNULL(SUM(hidden), 0) \
                 FROM faces WHERE person_id IS NOT NULL) \
         || '/' || (SELECT IFNULL(group_concat(id), '') FROM folders WHERE person = 1 AND deleted_at IS NULL) \
         || '/' || (SELECT COUNT(*) || ':' || IFNULL(MAX(m.deleted_at), 0) FROM media m WHERE m.deleted_at IS NOT NULL AND {NAMED}) \
         || '/' || (SELECT COUNT(*) FROM media m WHERE m.thumb_object_id IS NULL AND {NAMED})"),
        [],
        |r| r.get(0),
    )
    .map_err(e)
}

fn person_covers(conn: &Connection) -> R<HashMap<i64, i64>> {
    if !conn.is_autocommit() {
        return make_person_covers(conn);
    }
    let token = crate::util::conn_token(conn);
    let key = person_covers_key(conn)?;
    if let Some((t, k, covers)) = PERSON_COVERS.lock().unwrap_or_else(|x| x.into_inner()).as_ref()
        && *t == token
        && *k == key
    {
        return Ok(covers.clone());
    }
    let covers = make_person_covers(conn)?;
    *PERSON_COVERS.lock().unwrap_or_else(|x| x.into_inner()) = Some((token, key, covers.clone()));
    Ok(covers)
}

fn make_person_covers(conn: &Connection) -> R<HashMap<i64, i64>> {
    type Row = (i64, i64, f32, f32, Vec<u8>);
    let rows: Vec<Row> = conn
        .prepare(
            // At most 200 faces per person (confirmed ones first): people
            // recognised in thousands of photos stay quick. Which faces comes
            // first, then their fingerprints (half a KB each) are read for only those.
            "WITH best AS (SELECT fid FROM ( \
               SELECT f.id AS fid, ROW_NUMBER() OVER (PARTITION BY f.person_id ORDER BY f.auto, f.id DESC) AS k \
               FROM faces f JOIN folders d ON d.id = f.person_id JOIN media m ON m.id = f.media_id \
               WHERE f.person_id IS NOT NULL AND f.hidden = 0 AND d.person = 1 AND d.deleted_at IS NULL \
               AND m.deleted_at IS NULL AND m.kind = 'image' AND IFNULL(m.thumb_object_id, '') <> '') WHERE k <= 200) \
             SELECT f.person_id, f.media_id, f.w, f.score, f.descriptor FROM best JOIN faces f ON f.id = best.fid",
        )
        .map_err(e)?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    type Face = (i64, f32, f32, Vec<f32>);
    let mut by_person: HashMap<i64, Vec<Face>> = HashMap::new();
    for (p, m, w, sc, d) in rows {
        by_person.entry(p).or_default().push((m, w, sc, vault_core::prints::unpack(&d)));
    }
    let mut out = HashMap::new();
    for (p, faces) in by_person {
        // Faces from the newer model (longer fingerprints) win while both exist.
        let dim = faces.iter().map(|f| f.3.len()).max().unwrap_or(0);
        let n = faces.iter().filter(|f| f.3.len() == dim).count() as f32;
        let mut avg = vec![0f32; dim];
        for f in faces.iter().filter(|f| f.3.len() == dim) {
            for (a, b) in avg.iter_mut().zip(&f.3) {
                *a += b / n;
            }
        }
        // Lower is better: like the person, big in the picture, confidently found.
        let best = faces
            .iter()
            .filter(|f| f.3.len() == dim)
            .map(|f| (f.0, crate::faces::distance(&f.3, &avg) - 0.25 * f.1.min(0.5) - 0.1 * f.2))
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((m, _)) = best {
            out.insert(p, m);
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderView {
    pub folder: Option<FolderCard>,
    pub subfolders: Vec<FolderCard>,
    pub items: Vec<Item>,
}

pub fn folder_view(conn: &Connection, folder: Option<i64>) -> R<FolderView> {
    let all = kept_folders(conn)?;
    let this = match folder {
        Some(id) => Some(
            all.iter()
                .find(|f| f.id == id)
                .cloned()
                .ok_or("That folder no longer exists.")?,
        ),
        None => None,
    };
    let subfolders = all.iter().filter(|f| f.parent_id == folder).cloned().collect();
    let items = query_items(
        conn,
        &ItemFilter {
            folder: Some(folder),
            ..Default::default()
        },
    )?;
    Ok(FolderView {
        folder: this,
        subfolders,
        items,
    })
}

/// Which items to list. `folder: Some(None)` means "top level".
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ItemFilter {
    #[serde(with = "double_option")]
    pub folder: Option<Option<i64>>,
    /// Include everything below `folder` (or below each of `folders`).
    pub recursive: bool,
    /// Several folders at once (slideshow sources). Combined with `folder` as OR.
    pub folders: Vec<i64>,
    /// All of these tags (direct or inherited from a folder).
    pub tags: Vec<String>,
    pub favourites_only: bool,
    /// "image", "gif", "video"; empty = all kinds.
    pub kinds: Vec<String>,
    /// Imported within the last N days.
    pub recent_days: Option<i64>,
    /// File name contains each of these (case-insensitive).
    pub names: Vec<String>,
    /// List what is in the trash instead of what is not.
    pub trash: bool,
    /// Person folders: items in that folder (or below it), or confirmed by
    /// face recognition to show that person. Several = all of them.
    pub people: Vec<i64>,
    /// Only among these.
    pub ids: Option<Vec<i64>>,
    /// What was looked at (the last `VIEWED_MOST` of them), last first.
    pub viewed: bool,
    /// For things that come up by themselves (the river, Memories): without
    /// what is in folders left out of that (leftout.rs).
    pub surprise: bool,
    /// The Filter button's choices.
    pub narrow: crate::narrow::Narrow,
}

/// "Recently viewed" goes back this many items.
pub const VIEWED_MOST: i64 = 5000;

mod double_option {
    use serde::{Deserialize, Deserializer};
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Option<i64>>, D::Error> {
        Ok(Some(Option::<i64>::deserialize(d)?))
    }
}

pub fn descendants(conn: &Connection, roots: &[i64]) -> R<Vec<i64>> {
    Ok(below(&children(conn)?, roots))
}

/// Every folder's subfolders (those in the trash too).
pub(crate) fn children(conn: &Connection) -> R<HashMap<i64, Vec<i64>>> {
    let mut kids: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut st = conn
        .prepare("SELECT id, parent_id FROM folders WHERE parent_id IS NOT NULL")
        .map_err(e)?;
    for row in st
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
        .map_err(e)?
    {
        let (id, p) = row.map_err(e)?;
        kids.entry(p).or_default().push(id);
    }
    Ok(kids)
}

/// These folders and everything below them.
pub(crate) fn below(kids: &HashMap<i64, Vec<i64>>, roots: &[i64]) -> Vec<i64> {
    let mut out: Vec<i64> = roots.to_vec();
    let mut seen: HashSet<i64> = out.iter().copied().collect();
    let mut i = 0;
    while i < out.len() {
        if let Some(k) = kids.get(&out[i]) {
            for c in k {
                if seen.insert(*c) {
                    out.push(*c);
                }
            }
        }
        i += 1;
    }
    out
}

/// The conditions of a filter (on `media m`) with their arguments; None when
/// nothing can match. File names aren't in it: those are compared here.
fn conditions(conn: &Connection, f: &ItemFilter) -> R<Option<(String, Vec<Value>)>> {
    let mut wh: Vec<String> = vec![if f.trash {
        "m.deleted_at IS NOT NULL".into()
    } else {
        "m.deleted_at IS NULL".into()
    }];
    let mut args: Vec<Value> = Vec::new();

    let mut folder_ids: Vec<i64> = f.folders.clone();
    let mut include_top = false;
    match f.folder {
        Some(Some(id)) => folder_ids.push(id),
        Some(None) => include_top = true,
        None => {}
    }
    if f.recursive && !folder_ids.is_empty() {
        folder_ids = descendants(conn, &folder_ids)?;
    }
    if include_top && f.recursive {
        // Top level + everything = the whole library: no folder condition.
    } else if include_top || !folder_ids.is_empty() || f.folder.is_some() || !f.folders.is_empty() {
        let mut parts = Vec::new();
        if include_top {
            parts.push("m.folder_id IS NULL".to_string());
        }
        if !folder_ids.is_empty() {
            let (list, ids) = id_list(&folder_ids);
            parts.push(format!("m.folder_id IN ({list})"));
            args.extend(ids);
        }
        if parts.is_empty() {
            parts.push("0".into());
        }
        wh.push(format!("({})", parts.join(" OR ")));
    }
    if f.favourites_only {
        wh.push("m.favourite = 1".into());
    }
    let kinds: Vec<&String> = f
        .kinds
        .iter()
        .filter(|k| ["image", "gif", "video", "text", "pdf"].contains(&k.as_str()))
        .collect();
    if !kinds.is_empty() {
        wh.push(format!("m.kind IN ({})", vec!["?"; kinds.len()].join(",")));
        args.extend(kinds.iter().map(|k| Value::Text((*k).clone())));
    }
    if let Some(d) = f.recent_days {
        wh.push("m.imported_at >= ?".into());
        args.push(Value::Integer(now_secs() - d * 86_400));
    }
    if !f.tags.is_empty() {
        let names: Vec<&str> = f.tags.iter().map(|s| s.as_str()).collect();
        let ids = vault_core::db::search_by_tags(conn, &names).map_err(|x| x.to_string())?;
        if ids.is_empty() {
            return Ok(None);
        }
        let (list, ids) = id_list(&ids);
        wh.push(format!("m.id IN ({list})"));
        args.extend(ids);
    }
    for p in &f.people {
        let (list, inside) = id_list(&descendants(conn, &[*p])?);
        wh.push(format!("(m.folder_id IN ({list}) OR m.id IN (SELECT media_id FROM faces WHERE person_id = ?))"));
        args.extend(inside);
        args.push(Value::Integer(*p));
    }
    if let Some(ids) = &f.ids {
        let (list, ids) = id_list(ids);
        wh.push(format!("m.id IN ({list})"));
        args.extend(ids);
    }
    if f.viewed {
        wh.push("m.last_viewed_at IS NOT NULL".into());
    }
    f.narrow.add_to(conn, &mut wh, &mut args)?;
    let mut sql = wh.join(" AND ");
    if f.surprise {
        let asked: Vec<i64> = f.folder.flatten().into_iter().chain(f.folders.iter().copied()).chain(f.people.iter().copied()).collect();
        sql.push_str(&crate::leftout::sql(conn, "m.folder_id", &asked)?);
    }
    Ok(Some((sql, args)))
}

/// The items a filter asks for, newest import first (`viewed`: last viewed first).
pub fn query_items(conn: &Connection, f: &ItemFilter) -> R<Vec<Item>> {
    let Some((wh, args)) = conditions(conn, f)? else { return Ok(Vec::new()) };
    let order = if f.viewed {
        format!("m.last_viewed_at DESC, m.id DESC LIMIT {VIEWED_MOST}")
    } else {
        "m.imported_at DESC, m.id DESC".into()
    };
    // (Asking for each item whether its file is shared would take a third of the time: `mark_linked`, below.)
    let cols = ITEM_COLS.replace(LINKED, "0");
    let sql = format!("SELECT {cols} FROM media m WHERE {wh} ORDER BY {order}");
    let mut st = conn.prepare(&sql).map_err(e)?;
    let mut items = st
        .query_map(params_from_iter(args), item_row)
        .map_err(e)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(e)?;
    // Name search is done here rather than in SQL so that Turkish letters
    // match regardless of case (SQLite only folds A–Z).
    let names: Vec<String> = f
        .names
        .iter()
        .map(|n| fold(n.trim()))
        .filter(|n| !n.is_empty())
        .collect();
    if !names.is_empty() {
        items.retain(|i| names_match(i, &names));
    }
    mark_linked(conn, &mut items)?;
    Ok(items)
}

/// How many items a filter asks for, without reading them ("12 of 340").
pub fn count_items(conn: &Connection, f: &ItemFilter) -> R<i64> {
    let names: Vec<String> = f.names.iter().map(|n| fold(n.trim())).filter(|n| !n.is_empty()).collect();
    if !names.is_empty() && f.viewed {
        return Ok(query_items(conn, f)?.len() as i64); // (only among the last ones viewed)
    }
    let Some((wh, args)) = conditions(conn, f)? else { return Ok(0) };
    if !names.is_empty() {
        // Only what a name search looks in, one row at a time: the items themselves were read for the list.
        let mut st = conn.prepare(&format!("SELECT m.original_name, m.note FROM media m WHERE {wh}")).map_err(e)?;
        let mut rows = st.query(params_from_iter(args)).map_err(e)?;
        let mut n = 0;
        while let Some(r) = rows.next().map_err(e)? {
            let text = haystack(&r.get::<_, String>(0).map_err(e)?, r.get::<_, Option<String>>(1).map_err(e)?.as_deref());
            n += names.iter().all(|q| text.contains(q.as_str())) as i64;
        }
        return Ok(n);
    }
    let n: i64 = conn
        .query_row(&format!("SELECT COUNT(*) FROM media m WHERE {wh}"), params_from_iter(args), |r| r.get(0))
        .map_err(e)?;
    Ok(if f.viewed { n.min(VIEWED_MOST) } else { n })
}

/// What a name search looks in: the file name and your note (folded).
/// Shared with "Why is this here?" (explain.rs) so the two can't drift apart.
pub fn name_haystack(i: &Item) -> String {
    haystack(&i.name, i.note.as_deref())
}

fn haystack(name: &str, note: Option<&str>) -> String {
    fold(&format!("{name} {}", note.unwrap_or("")))
}

/// Does the item match every (already folded, non-empty) searched word?
pub fn names_match(i: &Item, folded: &[String]) -> bool {
    let n = name_haystack(i);
    folded.iter().all(|q| n.contains(q.as_str()))
}

/// Lower-case for searching ("İ", "I", "ı" and "i" all match each other):
/// the same for names here and for tags in `search_by_tags`.
pub use vault_core::db::fold;

pub fn get_item(conn: &Connection, id: i64) -> R<Item> {
    conn.query_row(
        &format!("SELECT {ITEM_COLS} FROM media m WHERE m.id = ?"),
        [id],
        item_row,
    )
    .optional()
    .map_err(e)?
    .ok_or_else(|| "That item no longer exists.".into())
}

/// Items (not in the trash) by id, in no particular order (face recognition).
pub fn items_by_ids(conn: &Connection, ids: &[i64]) -> R<Vec<Item>> {
    let mut out = Vec::with_capacity(ids.len());
    for chunk in ids.chunks(500) {
        let sql = format!("SELECT {ITEM_COLS} FROM media m WHERE m.deleted_at IS NULL AND m.id IN ({})", crate::util::placeholders(chunk.len()));
        let mut st = conn.prepare(&sql).map_err(e)?;
        let rows = st.query_map(params_from_iter(chunk.iter()), item_row).map_err(e)?;
        for r in rows {
            out.push(r.map_err(e)?);
        }
    }
    Ok(out)
}

/// The folders these items are in (None: not in a folder), each with how many of them.
pub fn homes_of(conn: &Connection, ids: &[i64]) -> R<Vec<(Option<i64>, i64)>> {
    let mut out: BTreeMap<Option<i64>, i64> = BTreeMap::new();
    for chunk in ids.chunks(500) {
        let sql = format!("SELECT folder_id, COUNT(*) FROM media WHERE id IN ({}) GROUP BY folder_id", crate::util::placeholders(chunk.len()));
        let mut st = conn.prepare(&sql).map_err(e)?;
        let rows = st.query_map(params_from_iter(chunk.iter()), |r| Ok((r.get(0)?, r.get::<_, i64>(1)?))).map_err(e)?;
        for r in rows {
            let (folder, n) = r.map_err(e)?;
            *out.entry(folder).or_default() += n;
        }
    }
    Ok(out.into_iter().collect())
}

// ---- folders ------------------------------------------------------------------------

pub fn check_name(name: &str) -> R<String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("Give the folder a name.".into());
    }
    if n.chars().count() > 200 {
        return Err("That name is too long.".into());
    }
    Ok(n.to_string())
}

/// There is such a folder and it isn't in the trash.
pub(crate) fn folder_exists(conn: &Connection, id: i64) -> R<bool> {
    conn.query_row(
        "SELECT 1 FROM folders WHERE id = ? AND deleted_at IS NULL",
        [id],
        |_| Ok(()),
    )
    .optional()
    .map_err(e)
    .map(|o| o.is_some())
}

pub fn find_child(conn: &Connection, parent: Option<i64>, name: &str) -> R<Option<i64>> {
    conn.query_row(
        "SELECT id FROM folders WHERE IFNULL(parent_id, 0) = IFNULL(?1, 0) AND name = ?2 COLLATE NOCASE AND deleted_at IS NULL",
        params![parent, name.trim()],
        |r| r.get(0),
    )
    .optional()
    .map_err(e)
}

pub fn create_folder(conn: &Connection, parent: Option<i64>, name: &str) -> R<i64> {
    let name = check_name(name)?;
    if let Some(p) = parent
        && !folder_exists(conn, p)?
    {
        return Err("The parent folder no longer exists.".into());
    }
    if find_child(conn, parent, &name)?.is_some() {
        return Err(format!("There is already a folder called “{name}” here."));
    }
    // New folders go to the end of their level (in your own order).
    let last: i64 = conn
        .query_row(
            "SELECT IFNULL(MAX(sort_order), 0) FROM folders WHERE IFNULL(parent_id, 0) = IFNULL(?1, 0) AND deleted_at IS NULL",
            params![parent],
            |r| r.get(0),
        )
        .map_err(e)?;
    conn.execute(
        "INSERT INTO folders(parent_id, name, created_at, sort_order) VALUES (?1, ?2, ?3, ?4)",
        params![parent, name, now_secs(), last + 1],
    )
    .map_err(e)?;
    Ok(conn.last_insert_rowid())
}

/// Find a child folder by name (case-insensitive) or create it. Used by import
/// so dropping the same folder twice merges into one.
pub fn get_or_create_folder(conn: &Connection, parent: Option<i64>, name: &str) -> R<i64> {
    let name = check_name(name)?;
    match find_child(conn, parent, &name)? {
        Some(id) => Ok(id),
        None => create_folder(conn, parent, &name),
    }
}

pub fn rename_folder(conn: &Connection, id: i64, name: &str) -> R<()> {
    let name = check_name(name)?;
    let parent: Option<i64> = conn
        .query_row("SELECT parent_id FROM folders WHERE id = ?", [id], |r| {
            r.get(0)
        })
        .optional()
        .map_err(e)?
        .ok_or("That folder no longer exists.")?;
    if let Some(other) = find_child(conn, parent, &name)?
        && other != id
    {
        return Err(format!("There is already a folder called “{name}” here."));
    }
    conn.execute(
        "UPDATE folders SET name = ? WHERE id = ?",
        params![name, id],
    )
    .map_err(e)?;
    Ok(())
}

/// Characters Windows doesn't allow in file names (exports use these names).
const BAD_CHARS: &[char] = &['\\', '/', ':', '*', '?', '"', '<', '>', '|'];

/// Check an item's new name (including its extension).
pub fn check_item_name(name: &str) -> R<String> {
    let n = name.trim();
    // Empty, or only an extension (".jpg").
    if n.is_empty() || (n.starts_with('.') && !n[1..].contains('.')) {
        return Err("Give it a name.".into());
    }
    if n.chars().count() > 200 {
        return Err(format!("“{n}” is too long."));
    }
    if let Some(c) = n.chars().find(|c| BAD_CHARS.contains(c) || c.is_control()) {
        return Err(format!("A name can't contain {c}"));
    }
    Ok(n.to_string())
}

/// Rename several folders and items at once. All or nothing: if one name
/// doesn't work, nothing is renamed. Folders can swap names with each other.
pub fn rename_many(conn: &Connection, folders: &[(i64, String)], items: &[(i64, String)]) -> R<()> {
    let tx = Step::begin(conn).map_err(e)?;
    // Out of the way first, so A → B and B → A works.
    for (id, _) in folders {
        tx.execute("UPDATE folders SET name = ?1 WHERE id = ?2", params![format!("\u{1}rename{id}"), id]).map_err(e)?;
    }
    for (id, name) in folders {
        let name = check_name(name).map_err(|_| "Every folder needs a name.".to_string())?;
        if let Some(c) = name.chars().find(|c| BAD_CHARS.contains(c) || c.is_control()) {
            return Err(format!("A folder name can't contain {c}"));
        }
        rename_folder(&tx, *id, &name)?;
    }
    for (id, name) in items {
        let name = check_item_name(name)?;
        let n = tx.execute("UPDATE media SET original_name = ?1 WHERE id = ?2", params![name, id]).map_err(e)?;
        if n == 0 {
            return Err("One of the items no longer exists.".into());
        }
    }
    tx.commit().map_err(e)?;
    Ok(())
}

pub fn move_folder(conn: &Connection, id: i64, new_parent: Option<i64>) -> R<()> {
    if let Some(p) = new_parent {
        if descendants(conn, &[id])?.contains(&p) {
            return Err("A folder can't be moved inside itself.".into());
        }
        if !folder_exists(conn, p)? {
            return Err("The target folder no longer exists.".into());
        }
    }
    let name: String = conn
        .query_row("SELECT name FROM folders WHERE id = ?", [id], |r| r.get(0))
        .optional()
        .map_err(e)?
        .ok_or("That folder no longer exists.")?;
    if let Some(other) = find_child(conn, new_parent, &name)?
        && other != id
    {
        return Err(format!("The target already has a folder called “{name}”."));
    }
    conn.execute(
        "UPDATE folders SET parent_id = ? WHERE id = ?",
        params![new_parent, id],
    )
    .map_err(e)?;
    Ok(())
}

/// Encrypted files that must be removed from disk after rows are deleted.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Orphans {
    pub media: Vec<String>,
    pub thumbs: Vec<String>,
}

/// Keep only the stored files no item uses any more (free copies share them).
/// Call after the rows are gone. One pass over the library, however many
/// files are asked about; if anything can't be read nothing is returned, so
/// nothing is deleted.
pub fn unused_only(conn: &Connection, o: Orphans) -> R<Orphans> {
    let mut unused: HashSet<String> = o.media.iter().chain(&o.thumbs).filter(|x| !x.is_empty()).cloned().collect();
    if !unused.is_empty() {
        for (sql, columns) in [
            ("SELECT object_id, thumb_object_id, preview_object_id, tiny_object_id FROM media", 4),
            ("SELECT object_id FROM derived", 1),
        ] {
            let mut st = conn.prepare(sql).map_err(e)?;
            let mut rows = st.query([]).map_err(e)?;
            while let Some(r) = rows.next().map_err(e)? {
                for k in 0..columns {
                    if let rusqlite::types::ValueRef::Text(x) = r.get_ref(k).map_err(e)?
                        && let Ok(x) = std::str::from_utf8(x)
                    {
                        unused.remove(x);
                    }
                }
            }
        }
    }
    // As asked, each file once.
    let keep = |list: Vec<String>| -> Vec<String> {
        let mut seen = HashSet::new();
        list.into_iter().filter(|x| unused.contains(x) && seen.insert(x.clone())).collect()
    };
    Ok(Orphans { media: keep(o.media), thumbs: keep(o.thumbs) })
}

fn collect_orphans(conn: &Connection, where_sql: &str, args: &[Value]) -> R<Orphans> {
    let mut o = Orphans::default();
    let mut st = conn
        .prepare(&format!(
            "SELECT object_id, thumb_object_id, preview_object_id, tiny_object_id FROM media WHERE {where_sql}"
        ))
        .map_err(e)?;
    for row in st
        .query_map(params_from_iter(args.iter().cloned()), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })
        .map_err(e)?
    {
        let (m, t, p, tiny) = row.map_err(e)?;
        o.media.push(m);
        // Preview strips and tiny clips live with the thumbnails.
        for x in [t, p, tiny].into_iter().flatten().filter(|x| !x.is_empty()) {
            o.thumbs.push(x);
        }
    }
    // So do saved depth maps and outlines (their rows go with the item).
    let mut st = conn
        .prepare(&format!("SELECT object_id FROM derived WHERE media_id IN (SELECT id FROM media WHERE {where_sql})"))
        .map_err(e)?;
    for row in st.query_map(params_from_iter(args.iter().cloned()), |r| r.get::<_, String>(0)).map_err(e)? {
        o.thumbs.push(row.map_err(e)?);
    }
    Ok(o)
}

// ---- trash -------------------------------------------------------------------------------

pub const TRASH_DAYS: i64 = 30;

use crate::util::now_ms;

/// A fresh trash stamp. Everything deleted in one action shares a stamp, so
/// restoring a folder brings back exactly what was deleted with it.
pub(crate) fn next_stamp(conn: &Connection) -> R<i64> {
    let last: Option<i64> = conn
        .query_row(
            "SELECT MAX(x) FROM (SELECT MAX(deleted_at) AS x FROM media WHERE deleted_at IS NOT NULL UNION ALL SELECT MAX(deleted_at) FROM folders)",
            [],
            |r| r.get(0),
        )
        .map_err(e)?;
    Ok(now_ms().max(last.unwrap_or(0) + 1))
}

/// Put a folder, its subfolders and everything in them in the trash.
pub fn trash_folder(conn: &Connection, id: i64) -> R<i64> {
    if !folder_exists(conn, id)? {
        return Err("That folder no longer exists.".into());
    }
    let stamp = next_stamp(conn)?;
    let all = descendants(conn, &[id])?;
    let (ph, args) = id_list(&all);
    let mut a = vec![Value::Integer(stamp)];
    a.extend(args);
    let tx = Step::begin(conn).map_err(e)?;
    tx.execute(
        &format!(
            "UPDATE media SET deleted_at = ? WHERE deleted_at IS NULL AND folder_id IN ({ph})"
        ),
        params_from_iter(a.iter().cloned()),
    )
    .map_err(e)?;
    tx.execute(
        &format!("UPDATE folders SET deleted_at = ? WHERE deleted_at IS NULL AND id IN ({ph})"),
        params_from_iter(a),
    )
    .map_err(e)?;
    tx.commit().map_err(e)?;
    Ok(stamp)
}

/// Several folders to the trash, all of them or none. Returns how many items
/// went with them.
pub fn trash_folders(conn: &Connection, ids: &[i64]) -> R<i64> {
    whole(conn, |conn| {
        let mut stamps = HashSet::new();
        let mut n = 0;
        for &id in ids {
            let gone: Option<i64> = conn
                .query_row("SELECT deleted_at FROM folders WHERE id = ?", [id], |r| r.get(0))
                .optional()
                .map_err(e)?
                .flatten();
            if gone.is_some_and(|at| stamps.contains(&at)) {
                continue; // it was inside one that just went
            }
            let stamp = trash_folder(conn, id)?;
            stamps.insert(stamp);
            n += conn.query_row("SELECT COUNT(*) FROM media WHERE deleted_at = ?", [stamp], |r| r.get::<_, i64>(0)).map_err(e)?;
        }
        Ok(n)
    })
}

pub fn trash_items(conn: &Connection, ids: &[i64]) -> R<i64> {
    let stamp = next_stamp(conn)?;
    if ids.is_empty() {
        return Ok(stamp);
    }
    let (ph, mut args) = id_list(ids);
    args.insert(0, Value::Integer(stamp));
    conn.execute(
        &format!("UPDATE media SET deleted_at = ? WHERE deleted_at IS NULL AND id IN ({ph})"),
        params_from_iter(args),
    )
    .map_err(e)?;
    Ok(stamp)
}

/// What bringing items back did.
#[derive(Debug, Clone, Copy, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Restored {
    /// How many of them are in the library now (the others were deleted for good).
    pub there: usize,
    /// How many of those went to the top level, because their folder is gone.
    pub homeless: usize,
}

/// Bring items back. Items whose folder is gone (or in the trash) come back
/// at the top level.
pub fn restore_items(conn: &Connection, ids: &[i64]) -> R<Restored> {
    if ids.is_empty() {
        return Ok(Restored::default());
    }
    let (ph, args) = id_list(ids);
    let tx = Step::begin(conn).map_err(e)?;
    let homeless = tx
        .execute(
            &format!(
                "UPDATE media SET folder_id = NULL WHERE id IN ({ph}) AND deleted_at IS NOT NULL AND folder_id IS NOT NULL \
                 AND folder_id NOT IN (SELECT id FROM folders WHERE deleted_at IS NULL)"
            ),
            params_from_iter(args.iter().cloned()),
        )
        .map_err(e)?;
    let there = tx
        .execute(
            &format!("UPDATE media SET deleted_at = NULL WHERE id IN ({ph})"),
            params_from_iter(args),
        )
        .map_err(e)?;
    tx.commit().map_err(e)?;
    Ok(Restored { there, homeless })
}

/// A free name for a folder beside others: "Name", else "Name (2)", "Name (3)", …
pub fn numbered_name(conn: &Connection, parent: Option<i64>, name: &str) -> R<String> {
    let mut candidate = name.to_string();
    let mut n = 2;
    while find_child(conn, parent, &candidate)?.is_some() {
        candidate = format!("{name} ({n})");
        n += 1;
    }
    Ok(candidate)
}

/// A free name for a folder coming back: "Name", else "Name (restored)", …
pub fn free_name(conn: &Connection, parent: Option<i64>, name: &str, except: i64) -> R<String> {
    let mut candidate = name.to_string();
    let mut n = 1;
    loop {
        match find_child(conn, parent, &candidate)? {
            Some(other) if other != except => {
                candidate = if n == 1 {
                    format!("{name} (restored)")
                } else {
                    format!("{name} (restored {n})")
                };
                n += 1;
            }
            _ => return Ok(candidate),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Extracted {
    /// Where everything went (None = top level).
    pub parent: Option<i64>,
    pub items: Vec<i64>,
    pub folders: Vec<i64>,
    /// Subfolders renamed because the parent already had one with that name: (id, old, new).
    pub renamed: Vec<(i64, String, String)>,
}

/// "Extract here": move everything inside a folder up into its parent. The
/// folder itself stays (empty); a subfolder whose name is taken in the
/// parent gets " (2)", " (3)", …
pub fn extract_folder(conn: &Connection, id: i64) -> R<Extracted> {
    let parent: Option<i64> = conn
        .query_row("SELECT parent_id FROM folders WHERE id = ? AND deleted_at IS NULL", [id], |r| r.get(0))
        .map_err(|_| "That folder doesn't exist any more.".to_string())?;
    let mut out = Extracted { parent, ..Default::default() };
    let tx = Step::begin(conn).map_err(e)?;
    let kids: Vec<(i64, String)> = tx
        .prepare("SELECT id, name FROM folders WHERE parent_id = ? AND deleted_at IS NULL ORDER BY name COLLATE NOCASE")
        .map_err(e)?
        .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    for (kid, name) in kids {
        let candidate = numbered_name(&tx, parent, &name)?;
        tx.execute("UPDATE folders SET parent_id = ?, name = ? WHERE id = ?", params![parent, candidate, kid])
            .map_err(e)?;
        if candidate != name {
            out.renamed.push((kid, name, candidate));
        }
        out.folders.push(kid);
    }
    out.items = tx
        .prepare("SELECT id FROM media WHERE folder_id = ? AND deleted_at IS NULL")
        .map_err(e)?
        .query_map([id], |r| r.get(0))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    tx.execute("UPDATE media SET folder_id = ? WHERE folder_id = ? AND deleted_at IS NULL", params![parent, id])
        .map_err(e)?;
    tx.commit().map_err(e)?;
    Ok(out)
}

/// Undo "Extract here": everything goes back inside the folder, renamed
/// subfolders get their old names back.
pub fn unextract_folder(conn: &Connection, id: i64, x: &Extracted) -> R<()> {
    let tx = Step::begin(conn).map_err(e)?;
    for f in &x.folders {
        tx.execute("UPDATE folders SET parent_id = ? WHERE id = ?", params![id, f]).map_err(e)?;
    }
    for (f, old, _) in &x.renamed {
        tx.execute("UPDATE folders SET name = ? WHERE id = ?", params![old, f]).map_err(e)?;
    }
    for m in &x.items {
        tx.execute("UPDATE media SET folder_id = ? WHERE id = ?", params![id, m]).map_err(e)?;
    }
    tx.commit().map_err(e)?;
    Ok(())
}

/// Bring a deleted folder back with everything that was deleted with it.
pub fn restore_folder(conn: &Connection, id: i64) -> R<()> {
    let (stamp, parent, name): (Option<i64>, Option<i64>, String) = conn
        .query_row(
            "SELECT deleted_at, parent_id, name FROM folders WHERE id = ?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(e)?
        .ok_or("That folder no longer exists.")?;
    let Some(stamp) = stamp else {
        return Ok(());
    };
    // If the folder it was in is gone or still in the trash, it returns to the top level.
    let parent = match parent {
        Some(p) if folder_exists(conn, p)? => Some(p),
        _ => None,
    };
    let name = free_name(conn, parent, &name, id)?;
    let tree: Vec<i64> = descendants(conn, &[id])?;
    let (ph, args) = id_list(&tree);
    let mut a = vec![Value::Integer(stamp)];
    a.extend(args);
    let tx = Step::begin(conn).map_err(e)?;
    tx.execute(
        "UPDATE folders SET parent_id = ?, name = ? WHERE id = ?",
        params![parent, name, id],
    )
    .map_err(e)?;
    tx.execute(
        &format!("UPDATE folders SET deleted_at = NULL WHERE deleted_at = ? AND id IN ({ph})"),
        params_from_iter(a.iter().cloned()),
    )
    .map_err(e)?;
    tx.execute(
        &format!("UPDATE media SET deleted_at = NULL WHERE deleted_at = ? AND folder_id IN ({ph})"),
        params_from_iter(a),
    )
    .map_err(e)?;
    tx.commit().map_err(e)?;
    Ok(())
}

/// Several deleted folders back. One that was deleted for good is passed over; returns how many are there now.
pub fn restore_folders(conn: &Connection, ids: &[i64]) -> R<usize> {
    let mut there = 0;
    for id in ids {
        let known: bool = conn
            .query_row("SELECT EXISTS(SELECT 1 FROM folders WHERE id = ?)", [id], |r| r.get(0))
            .map_err(e)?;
        if known {
            restore_folder(conn, *id)?;
            there += 1;
        }
    }
    Ok(there)
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrashFolder {
    pub id: i64,
    pub name: String,
    /// Where it was, e.g. "People › Family".
    pub location: String,
    pub deleted_at: i64,
    pub items: i64,
    pub bytes: i64,
    pub cover: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashView {
    pub folders: Vec<TrashFolder>,
    /// Items deleted on their own (not as part of a deleted folder).
    pub items: Vec<Item>,
    pub total_items: i64,
    pub total_bytes: i64,
}

pub fn trash_view(conn: &Connection) -> R<TrashView> {
    let paths = vault_core::db::folder_paths(conn).map_err(|x| x.to_string())?;
    let roots: Vec<(i64, String, Option<i64>, i64)> = conn
        .prepare(
            "SELECT f.id, f.name, f.parent_id, f.deleted_at FROM folders f LEFT JOIN folders p ON p.id = f.parent_id \
             WHERE f.deleted_at IS NOT NULL AND (p.id IS NULL OR p.deleted_at IS NULL OR p.deleted_at <> f.deleted_at) \
             ORDER BY f.deleted_at DESC",
        )
        .map_err(e)?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    let mut folders = Vec::new();
    let kids = children(conn)?;
    for (id, name, parent, stamp) in roots {
        let tree = below(&kids, &[id]);
        let (ph, args) = id_list(&tree);
        let mut a = vec![Value::Integer(stamp)];
        a.extend(args);
        let (items, bytes, cover): (i64, i64, Option<i64>) = conn
            .query_row(
                &format!(
                    "SELECT COUNT(*), IFNULL(SUM(size), 0), MIN(CASE WHEN thumb_object_id <> '' THEN id END) FROM media \
                     WHERE deleted_at = ? AND folder_id IN ({ph})"
                ),
                params_from_iter(a),
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(e)?;
        folders.push(TrashFolder {
            id,
            name,
            location: parent
                .and_then(|p| paths.get(&p))
                .map(|v| v.join(" › "))
                .unwrap_or_else(|| "Not in a folder".into()),
            deleted_at: stamp,
            items,
            bytes,
            cover,
        });
    }
    let items = conn
        .prepare(&format!(
            "SELECT {ITEM_COLS} FROM media m LEFT JOIN folders f ON f.id = m.folder_id \
             WHERE m.deleted_at IS NOT NULL AND (f.id IS NULL OR f.deleted_at IS NULL OR f.deleted_at <> m.deleted_at) \
             ORDER BY m.deleted_at DESC, m.id"
        ))
        .map_err(e)?
        .query_map([], item_row)
        .map_err(e)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(e)?;
    let (total_items, total_bytes) = conn
        .query_row(
            "SELECT COUNT(*), IFNULL(SUM(size), 0) FROM media WHERE deleted_at IS NOT NULL",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(e)?;
    Ok(TrashView {
        folders,
        items,
        total_items,
        total_bytes,
    })
}

/// What was deleted with this folder (its own items and those of the folders deleted with it).
pub fn trash_folder_items(conn: &Connection, id: i64) -> R<Vec<Item>> {
    let stamp: Option<i64> = conn.query_row("SELECT deleted_at FROM folders WHERE id = ?", [id], |r| r.get(0)).optional().map_err(e)?.flatten();
    let Some(stamp) = stamp else { return Ok(Vec::new()) };
    let (list, args) = id_list(&descendants(conn, &[id])?);
    conn.prepare(&format!("SELECT {ITEM_COLS} FROM media m WHERE m.deleted_at = ? AND m.folder_id IN ({list}) ORDER BY m.folder_id, m.id"))
        .map_err(e)?
        .query_map(params_from_iter(std::iter::once(Value::Integer(stamp)).chain(args)), item_row)
        .map_err(e)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(e)
}

/// Remove folder rows that are in the trash and no longer hold anything.
fn drop_empty_trashed_folders(conn: &Connection) -> R<()> {
    loop {
        let n = conn
            .execute(
                "DELETE FROM folders WHERE deleted_at IS NOT NULL \
                 AND id NOT IN (SELECT folder_id FROM media WHERE folder_id IS NOT NULL) \
                 AND id NOT IN (SELECT parent_id FROM folders WHERE parent_id IS NOT NULL)",
                [],
            )
            .map_err(e)?;
        if n == 0 {
            return Ok(());
        }
    }
}

/// Delete items in the trash for good. Returns the encrypted files to remove.
pub fn delete_forever(conn: &Connection, ids: &[i64]) -> R<Orphans> {
    if ids.is_empty() {
        return Ok(Orphans::default());
    }
    let (ph, args) = id_list(ids);
    let w = format!("id IN ({ph}) AND deleted_at IS NOT NULL");
    let orphans = collect_orphans(conn, &w, &args)?;
    let tx = Step::begin(conn).map_err(e)?;
    tx.execute(
        &format!("DELETE FROM media WHERE {w}"),
        params_from_iter(args),
    )
    .map_err(e)?;
    drop_empty_trashed_folders(&tx)?;
    tx.commit().map_err(e)?;
    unused_only(conn, orphans)
}

/// Delete a folder in the trash (and what was deleted with it) for good. A
/// folder inside it that went to the trash another time (or never) has a card
/// of its own there: it stays as it is, with everything in it.
pub fn delete_folder_forever(conn: &Connection, id: i64) -> R<Orphans> {
    let stamp: Option<i64> = conn
        .query_row("SELECT deleted_at FROM folders WHERE id = ?", [id], |r| {
            r.get(0)
        })
        .optional()
        .map_err(e)?
        .flatten();
    let Some(stamp) = stamp else {
        return Err("Only folders in the trash can be deleted for good.".into());
    };
    // Only folders deleted in the same moment, from the top down: below any other one nothing is touched.
    let mut tree = vec![id];
    {
        let mut kids = conn.prepare("SELECT id FROM folders WHERE parent_id = ?1 AND deleted_at = ?2 AND id <> ?1").map_err(e)?;
        let mut seen = HashSet::from([id]);
        let mut next = 0;
        while let Some(&f) = tree.get(next) {
            next += 1;
            for k in kids.query_map([f, stamp], |r| r.get::<_, i64>(0)).map_err(e)? {
                let k = k.map_err(e)?;
                if seen.insert(k) {
                    tree.push(k);
                }
            }
        }
    }
    let (ph, args) = id_list(&tree);
    let mut a = vec![Value::Integer(stamp)];
    a.extend(args.iter().cloned());
    let w = format!("deleted_at = ? AND folder_id IN ({ph})");
    let orphans = collect_orphans(conn, &w, &a)?;
    let tx = Step::begin(conn).map_err(e)?;
    tx.execute(&format!("DELETE FROM media WHERE {w}"), params_from_iter(a))
        .map_err(e)?;
    // Items deleted earlier on their own stay in the trash; they come back at the top level.
    tx.execute(
        &format!("UPDATE media SET folder_id = NULL WHERE folder_id IN ({ph})"),
        params_from_iter(args.iter().cloned()),
    )
    .map_err(e)?;
    // The folders inside that stay have no folder above them any more. (One that isn't in the
    // trash must not have the name of another one there.)
    let stay: Vec<(i64, String, bool)> = tx
        .prepare(&format!("SELECT id, name, deleted_at IS NULL FROM folders WHERE parent_id IN ({ph}) AND id NOT IN ({ph}) ORDER BY id"))
        .map_err(e)?
        .query_map(params_from_iter(args.iter().cloned().chain(args.iter().cloned())), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    for (f, name, live) in stay {
        let name = if live { free_name(&tx, None, &name, f)? } else { name };
        tx.execute("UPDATE folders SET parent_id = NULL, name = ?1 WHERE id = ?2", params![name, f]).map_err(e)?;
    }
    tx.execute(
        &format!("UPDATE folders SET deleted_at = ?, parent_id = NULL WHERE id IN ({ph})"),
        params_from_iter(std::iter::once(Value::Integer(stamp)).chain(args.iter().cloned())),
    )
    .map_err(e)?;
    tx.execute(
        &format!("DELETE FROM folders WHERE id IN ({ph})"),
        params_from_iter(args),
    )
    .map_err(e)?;
    tx.commit().map_err(e)?;
    unused_only(conn, orphans)
}

/// Items and folders that aren't in the trash but whose folder is (it was
/// deleted while files were still arriving in it) come to the top level, as
/// when such a folder is deleted for good. Otherwise its row couldn't go.
fn bring_out_of_trashed_folders(conn: &Connection) -> R<()> {
    const TRASHED: &str = "(SELECT id FROM folders WHERE deleted_at IS NOT NULL)";
    conn.execute(&format!("UPDATE media SET folder_id = NULL WHERE deleted_at IS NULL AND folder_id IN {TRASHED}"), []).map_err(e)?;
    let folders: Vec<(i64, String)> = conn
        .prepare(&format!("SELECT id, name FROM folders WHERE deleted_at IS NULL AND parent_id IN {TRASHED} ORDER BY id"))
        .map_err(e)?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    for (id, name) in folders {
        let name = free_name(conn, None, &name, id)?;
        conn.execute("UPDATE folders SET parent_id = NULL, name = ?1 WHERE id = ?2", params![name, id]).map_err(e)?;
    }
    Ok(())
}

pub fn empty_trash(conn: &Connection) -> R<Orphans> {
    let orphans = collect_orphans(conn, "deleted_at IS NOT NULL", &[])?;
    let tx = Step::begin(conn).map_err(e)?;
    bring_out_of_trashed_folders(&tx)?;
    tx.execute("DELETE FROM media WHERE deleted_at IS NOT NULL", [])
        .map_err(e)?;
    tx.execute(
        "UPDATE folders SET parent_id = NULL WHERE deleted_at IS NOT NULL",
        [],
    )
    .map_err(e)?;
    tx.execute("DELETE FROM folders WHERE deleted_at IS NOT NULL", [])
        .map_err(e)?;
    tx.commit().map_err(e)?;
    unused_only(conn, orphans)
}

/// When things put in the trash now are old enough to go for good ([`TRASH_DAYS`]).
pub fn purge_cutoff() -> i64 {
    now_ms() - TRASH_DAYS * 86_400_000
}

/// A small part of the 30-day clean-up, so the library is never held long:
/// up to `max` items put in the trash before `cutoff` (ms), and once there are
/// none left, such folders. Returns the stored files nothing uses any more;
/// None when there was nothing left to do.
pub fn purge_some(conn: &Connection, cutoff: i64, max: usize) -> R<Option<Orphans>> {
    let ids: Vec<i64> = conn
        .prepare("SELECT id FROM media WHERE deleted_at IS NOT NULL AND deleted_at < ?1 ORDER BY deleted_at, id LIMIT ?2")
        .map_err(e)?
        .query_map([cutoff, max as i64], |r| r.get(0))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    if !ids.is_empty() {
        return delete_forever(conn, &ids).map(Some);
    }
    let old_roots: Vec<i64> = conn
        .prepare("SELECT id FROM folders WHERE deleted_at IS NOT NULL AND deleted_at < ?")
        .map_err(e)?
        .query_map([cutoff], |r| r.get(0))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    let mut out = None;
    for f in old_roots {
        // (A folder inside one that just went is gone already.)
        if let Ok(more) = delete_folder_forever(conn, f) {
            let o = out.get_or_insert_with(Orphans::default);
            o.media.extend(more.media);
            o.thumbs.extend(more.thumbs);
        }
    }
    Ok(out)
}

// ---- folder look -----------------------------------------------------------------------

pub fn set_pinned(conn: &Connection, id: i64, on: bool) -> R<()> {
    conn.execute(
        "UPDATE folders SET pinned = ? WHERE id = ?",
        params![on as i64, id],
    )
    .map_err(e)?;
    Ok(())
}

fn clean_color(c: Option<&str>) -> Option<String> {
    let c = c?.trim();
    let ok = c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|ch| ch.is_ascii_hexdigit());
    ok.then(|| c.to_ascii_lowercase())
}

pub fn set_folder_look(
    conn: &Connection,
    id: i64,
    color: Option<&str>,
    emoji: Option<&str>,
) -> R<()> {
    let emoji = emoji
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(8).collect::<String>());
    conn.execute(
        "UPDATE folders SET color = ?, emoji = ? WHERE id = ?",
        params![clean_color(color), emoji, id],
    )
    .map_err(e)?;
    Ok(())
}

pub fn set_cover(conn: &Connection, folder: i64, media: Option<i64>) -> R<()> {
    // A framing made for another picture wouldn't fit the new one, so it goes
    // (SQLite works out every SET from the old row, so the CASEs see the old cover).
    conn.execute(
        "UPDATE folders SET \
           cover_x = CASE WHEN cover_media_id IS ?1 THEN cover_x END, \
           cover_y = CASE WHEN cover_media_id IS ?1 THEN cover_y END, \
           cover_zoom = CASE WHEN cover_media_id IS ?1 THEN cover_zoom END, \
           cover_media_id = ?1 WHERE id = ?2",
        params![media, folder],
    )
    .map_err(e)?;
    Ok(())
}

/// Sets (or with `pos` None clears) the hand-set framing of a folder's cover.
/// `media` is the picture the framing was made for (the cover on screen): it
/// becomes the folder's chosen cover, so an automatic cover can't later change
/// under the framing.
pub fn set_cover_frame(conn: &Connection, folder: i64, media: Option<i64>, pos: Option<CoverPos>) -> R<()> {
    match pos {
        None => {
            conn.execute("UPDATE folders SET cover_x = NULL, cover_y = NULL, cover_zoom = NULL WHERE id = ?", [folder]).map_err(e)?;
        }
        Some(p) => {
            if ![p.x, p.y, p.zoom].iter().all(|v| v.is_finite()) {
                return Err("That cover framing isn't valid.".into());
            }
            let media = match media {
                Some(m) => m,
                None => return Err("This folder has no cover to adjust.".into()),
            };
            conn.execute(
                "UPDATE folders SET cover_media_id = ?, cover_x = ?, cover_y = ?, cover_zoom = ? WHERE id = ?",
                params![media, p.x.clamp(0.0, 1.0), p.y.clamp(0.0, 1.0), p.zoom.clamp(1.0, COVER_ZOOM_MAX), folder],
            )
            .map_err(e)?;
        }
    }
    Ok(())
}

// ---- items ---------------------------------------------------------------------------

/// A list of ids for `… IN ({list})`, with its arguments. Any number of ids:
/// they go in as one argument (SQLite takes at most 32,766 separate ones).
pub fn id_list(ids: &[i64]) -> (String, Vec<Value>) {
    match ids {
        // One id stays a plain "= ?" for SQLite (one folder's items come sorted from an index).
        [one] => ("?".into(), vec![Value::Integer(*one)]),
        _ => ("SELECT value FROM json_each(?)".into(), vec![Value::Text(format!("[{}]", crate::util::id_list(ids)))]),
    }
}

pub fn move_items(conn: &Connection, ids: &[i64], folder: Option<i64>) -> R<usize> {
    if ids.is_empty() {
        return Ok(0);
    }
    if let Some(f) = folder
        && !folder_exists(conn, f)?
    {
        return Err("The target folder no longer exists.".into());
    }
    let (ph, mut args) = id_list(ids);
    args.insert(0, folder.map(Value::Integer).unwrap_or(Value::Null));
    conn.execute(
        &format!("UPDATE media SET folder_id = ? WHERE id IN ({ph})"),
        params_from_iter(args),
    )
    .map_err(e)
}

pub fn set_favourite(conn: &Connection, ids: &[i64], on: bool) -> R<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let (ph, mut args) = id_list(ids);
    args.insert(0, Value::Integer(on as i64));
    conn.execute(
        &format!("UPDATE media SET favourite = ? WHERE id IN ({ph})"),
        params_from_iter(args),
    )
    .map_err(e)?;
    Ok(())
}

pub const MAX_WEIGHT: f64 = 1000.0;

pub fn set_weight(conn: &Connection, ids: &[i64], weight: f64) -> R<()> {
    if !weight.is_finite() || !(0.0..=MAX_WEIGHT).contains(&weight) {
        return Err(format!("How often it comes up is a number between 0 and {MAX_WEIGHT}."));
    }
    if ids.is_empty() {
        return Ok(());
    }
    let (ph, mut args) = id_list(ids);
    args.insert(0, Value::Real(weight));
    crate::util::quietly(conn, |c| c.execute(&format!("UPDATE media SET weight = ? WHERE id IN ({ph})"), params_from_iter(args))).map_err(e)?;
    Ok(())
}

/// Where a video was left off (None = from the start).
pub fn set_resume(conn: &Connection, id: i64, ms: Option<i64>) -> R<()> {
    crate::util::quietly(conn, |c| c.execute("UPDATE media SET resume_ms = ?1 WHERE id = ?2", params![ms.filter(|m| *m > 0), id])).map_err(e)?;
    Ok(())
}

// ---- tags ------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TagCount {
    pub name: String,
    pub items: i64,
    pub folders: i64,
}

/// Every tag with how many items and folders have it (those in the trash don't count).
pub fn all_tags(conn: &Connection) -> R<Vec<TagCount>> {
    // Counted from the (few) items in the trash and taken off, so the items
    // of every tag needn't be looked up each time a page opens.
    let trashed: HashMap<i64, i64> = conn
        .prepare(
            "SELECT mt.tag_id, COUNT(*) FROM media m CROSS JOIN media_tags mt ON mt.media_id = m.id \
             WHERE m.deleted_at IS NOT NULL GROUP BY mt.tag_id",
        )
        .map_err(e)?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    let mut st = conn
        .prepare(
            "SELECT t.name, (SELECT COUNT(*) FROM media_tags mt WHERE mt.tag_id = t.id), \
             (SELECT COUNT(*) FROM folder_tags ft JOIN folders f ON f.id = ft.folder_id WHERE ft.tag_id = t.id AND f.deleted_at IS NULL), \
             t.id FROM tags t ORDER BY t.name COLLATE NOCASE",
        )
        .map_err(e)?;
    let v = st
        .query_map([], |r| {
            Ok(TagCount {
                name: r.get(0)?,
                items: r.get::<_, i64>(1)? - trashed.get(&r.get::<_, i64>(3)?).copied().unwrap_or(0),
                folders: r.get(2)?,
            })
        })
        .map_err(e)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(e)?;
    Ok(v)
}

fn clean_tag(t: &str) -> Option<String> {
    let t: String = t
        .trim()
        .trim_start_matches('#')
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    (!t.is_empty() && t.chars().count() <= 80).then_some(t)
}

fn tag_id(conn: &Connection, name: &str) -> R<i64> {
    conn.execute("INSERT OR IGNORE INTO tags(name) VALUES (?)", [name])
        .map_err(e)?;
    conn.query_row("SELECT id FROM tags WHERE name = ?", [name], |r| r.get(0))
        .map_err(e)
}

fn drop_unused_tags(conn: &Connection) -> R<()> {
    conn.execute(
        "DELETE FROM tags WHERE id NOT IN (SELECT tag_id FROM media_tags) AND id NOT IN (SELECT tag_id FROM folder_tags)",
        [],
    )
    .map_err(e)?;
    Ok(())
}

/// Returns, per tag, the items that didn't have it before (for undo).
pub fn tag_items(conn: &Connection, ids: &[i64], tags: &[String]) -> R<Vec<(String, Vec<i64>)>> {
    let mut out = Vec::new();
    let tx = Step::begin(conn).map_err(e)?;
    for t in tags.iter().filter_map(|t| clean_tag(t)) {
        let tid = tag_id(&tx, &t)?;
        let mut added = Vec::new();
        let mut st = tx.prepare_cached("INSERT OR IGNORE INTO media_tags(media_id, tag_id) VALUES (?, ?)").map_err(e)?;
        for id in ids {
            if st.execute([id, &tid]).map_err(e)? > 0 {
                added.push(*id);
            }
        }
        out.push((t, added));
    }
    tx.commit().map_err(e)?;
    Ok(out)
}

/// Returns the items that had the tag (for undo).
pub fn untag_items(conn: &Connection, ids: &[i64], tag: &str) -> R<Vec<i64>> {
    let mut had = Vec::new();
    let tx = Step::begin(conn).map_err(e)?;
    {
        let mut st = tx
            .prepare_cached("DELETE FROM media_tags WHERE media_id = ? AND tag_id = (SELECT id FROM tags WHERE name = ?)")
            .map_err(e)?;
        for id in ids {
            if st.execute(params![id, tag.trim()]).map_err(e)? > 0 {
                had.push(*id);
            }
        }
    }
    drop_unused_tags(&tx)?;
    tx.commit().map_err(e)?;
    Ok(had)
}

/// Returns the tags the folder didn't have before (an undo takes off only those).
pub fn tag_folder(conn: &Connection, folder: i64, tags: &[String]) -> R<Vec<String>> {
    let mut fresh = Vec::new();
    for t in tags.iter().filter_map(|t| clean_tag(t)) {
        let tid = tag_id(conn, &t)?;
        let sql = "INSERT OR IGNORE INTO folder_tags(folder_id, tag_id) VALUES (?, ?)";
        if conn.execute(sql, [folder, tid]).map_err(e)? > 0 {
            fresh.push(t);
        }
    }
    Ok(fresh)
}

pub fn untag_folder(conn: &Connection, folder: i64, tag: &str) -> R<()> {
    conn.execute(
        "DELETE FROM folder_tags WHERE folder_id = ? AND tag_id = (SELECT id FROM tags WHERE name = ?)",
        params![folder, tag.trim()],
    )
    .map_err(e)?;
    drop_unused_tags(conn)
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ItemTags {
    /// Put on the item itself (removable here).
    pub own: Vec<String>,
    /// Inherited from a folder above it, with that folder's name.
    pub inherited: Vec<(String, String)>,
}

pub fn item_tags(conn: &Connection, id: i64) -> R<ItemTags> {
    let own = conn
        .prepare("SELECT t.name FROM media_tags mt JOIN tags t ON t.id = mt.tag_id WHERE mt.media_id = ? ORDER BY t.name COLLATE NOCASE")
        .map_err(e)?
        .query_map([id], |r| r.get(0))
        .map_err(e)?
        .collect::<rusqlite::Result<Vec<String>>>()
        .map_err(e)?;
    let mut inherited = Vec::new();
    let mut folder: Option<i64> = conn
        .query_row("SELECT folder_id FROM media WHERE id = ?", [id], |r| {
            r.get(0)
        })
        .optional()
        .map_err(e)?
        .flatten();
    let mut guard = 0;
    while let Some(f) = folder {
        let (name, parent): (String, Option<i64>) = conn
            .query_row(
                "SELECT name, parent_id FROM folders WHERE id = ?",
                [f],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(e)?;
        let mut st = conn.prepare("SELECT t.name FROM folder_tags ft JOIN tags t ON t.id = ft.tag_id WHERE ft.folder_id = ?").map_err(e)?;
        for t in st.query_map([f], |r| r.get::<_, String>(0)).map_err(e)? {
            inherited.push((t.map_err(e)?, name.clone()));
        }
        folder = parent;
        guard += 1;
        if guard > 1000 {
            break;
        }
    }
    Ok(ItemTags { own, inherited })
}

/// A tag on a selection: how many of the items have it themselves.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TagOn {
    pub name: String,
    pub color: Option<String>,
    pub items: i64,
}

/// The tags of several items at once (the tag window).
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TagsOn {
    /// How many of the items there are (each counted once).
    pub total: i64,
    /// Their own tags, by name.
    pub own: Vec<TagOn>,
    /// Tags that come from a folder above: (tag, the folder's name, how many of the items).
    pub inherited: Vec<(String, String, i64)>,
}

pub fn tags_of_items(conn: &Connection, ids: &[i64]) -> R<TagsOn> {
    let mut ids = ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    let homes = homes_of(conn, &ids)?;
    let mut on: HashMap<i64, i64> = HashMap::new();
    for chunk in ids.chunks(500) {
        let sql = format!("SELECT tag_id, COUNT(*) FROM media_tags WHERE media_id IN ({}) GROUP BY tag_id", crate::util::placeholders(chunk.len()));
        let mut st = conn.prepare(&sql).map_err(e)?;
        for r in st.query_map(params_from_iter(chunk.iter()), |r| Ok((r.get(0)?, r.get::<_, i64>(1)?))).map_err(e)? {
            let (tag, n) = r.map_err(e)?;
            *on.entry(tag).or_default() += n;
        }
    }
    let mut own = Vec::new();
    let mut st = conn.prepare("SELECT id, name, color FROM tags ORDER BY name COLLATE NOCASE").map_err(e)?;
    for r in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get(1)?, r.get(2)?))).map_err(e)? {
        let (id, name, color) = r.map_err(e)?;
        if let Some(n) = on.get(&id) {
            own.push(TagOn { name, color, items: *n });
        }
    }
    // Every folder these items are in, and the ones above it.
    let mut folders: HashMap<i64, (String, Option<i64>)> = HashMap::new();
    let mut st = conn.prepare("SELECT id, name, parent_id FROM folders").map_err(e)?;
    for r in st.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?)))).map_err(e)? {
        let (id, f) = r.map_err(e)?;
        folders.insert(id, f);
    }
    let mut through: BTreeMap<(String, i64), i64> = BTreeMap::new();
    let mut st = conn
        .prepare("SELECT t.name FROM folder_tags ft JOIN tags t ON t.id = ft.tag_id WHERE ft.folder_id = ? ORDER BY t.name COLLATE NOCASE")
        .map_err(e)?;
    for (home, n) in &homes {
        let mut at = *home;
        let mut guard = 0;
        while let Some((f, (_, parent))) = at.and_then(|f| folders.get(&f).map(|x| (f, x))) {
            for t in st.query_map([f], |r| r.get::<_, String>(0)).map_err(e)? {
                *through.entry((t.map_err(e)?, f)).or_default() += n;
            }
            at = *parent;
            guard += 1;
            if guard > 1000 {
                break;
            }
        }
    }
    Ok(TagsOn {
        total: homes.iter().map(|(_, n)| n).sum(),
        own,
        inherited: through.into_iter().map(|((tag, f), n)| (tag, folders[&f].0.clone(), n)).collect(),
    })
}

// ---- presets & layouts (named JSON blobs) ----------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Named {
    pub id: Option<i64>,
    pub name: String,
    pub settings: serde_json::Value,
}

fn named_table(kind: &str) -> R<&'static str> {
    match kind {
        "preset" => Ok("presets"),
        "layout" => Ok("layouts"),
        "freeLayout" => Ok("free_layouts"),
        _ => Err("Unknown kind.".into()),
    }
}

pub fn list_named(conn: &Connection, kind: &str) -> R<Vec<Named>> {
    let t = named_table(kind)?;
    let mut st = conn
        .prepare(&format!(
            "SELECT id, name, settings_json FROM {t} ORDER BY name COLLATE NOCASE"
        ))
        .map_err(e)?;
    let v = st
        .query_map([], |r| {
            let json: String = r.get(2)?;
            Ok(Named {
                id: Some(r.get(0)?),
                name: r.get(1)?,
                settings: serde_json::from_str(&json).unwrap_or(serde_json::Value::Null),
            })
        })
        .map_err(e)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(e)?;
    Ok(v)
}

pub fn save_named(conn: &Connection, kind: &str, n: &Named) -> R<i64> {
    let t = named_table(kind)?;
    let name = n.name.trim();
    if name.is_empty() {
        return Err("Give it a name.".into());
    }
    let json = serde_json::to_string(&n.settings).map_err(|x| x.to_string())?;
    let clash: Option<i64> = conn
        .query_row(&format!("SELECT id FROM {t} WHERE name = ?"), [name], |r| {
            r.get(0)
        })
        .optional()
        .map_err(e)?;
    match (n.id, clash) {
        (_, Some(c)) if Some(c) != n.id => {
            conn.execute(
                &format!("UPDATE {t} SET settings_json = ? WHERE id = ?"),
                params![json, c],
            )
            .map_err(e)?;
            if let Some(old) = n.id {
                conn.execute(&format!("DELETE FROM {t} WHERE id = ?"), [old])
                    .map_err(e)?;
            }
            Ok(c)
        }
        (Some(id), _) => {
            conn.execute(
                &format!("UPDATE {t} SET name = ?, settings_json = ? WHERE id = ?"),
                params![name, json, id],
            )
            .map_err(e)?;
            Ok(id)
        }
        (None, _) => {
            conn.execute(
                &format!("INSERT INTO {t}(name, settings_json) VALUES (?, ?)"),
                params![name, json],
            )
            .map_err(e)?;
            Ok(conn.last_insert_rowid())
        }
    }
}

pub fn delete_named(conn: &Connection, kind: &str, id: i64) -> R<()> {
    let t = named_table(kind)?;
    conn.execute(&format!("DELETE FROM {t} WHERE id = ?"), [id])
        .map_err(e)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vault_core::db;

    fn add(conn: &Connection, name: &str, folder: Option<i64>, kind: &str) -> i64 {
        conn.execute(
            "INSERT INTO media(object_id, folder_id, kind, original_name, ext, size, sha256, imported_at, thumb_object_id) \
             VALUES (lower(hex(randomblob(16))), ?1, ?2, ?3, 'jpg', 10, 'h', 0, 'thumb')",
            params![folder, kind, name],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    #[test]
    fn cover_framing_is_kept_until_the_cover_changes() {
        let c = db::create_empty().unwrap();
        let trips = create_folder(&c, None, "Trips").unwrap();
        let a = add(&c, "a", Some(trips), "image");
        let b = add(&c, "b", Some(trips), "video");
        let card = || all_folders(&c).unwrap().into_iter().find(|f| f.id == trips).unwrap();
        assert_eq!(card().cover, Some(a));
        assert_eq!(card().cover_pos, None);
        // Framing an automatic cover makes it the chosen one; values are kept in range.
        set_cover_frame(&c, trips, Some(a), Some(CoverPos { x: 1.5, y: 0.25, zoom: 9.0 })).unwrap();
        assert_eq!(card().cover_pos, Some(CoverPos { x: 1.0, y: 0.25, zoom: COVER_ZOOM_MAX }));
        let chosen: Option<i64> = c.query_row("SELECT cover_media_id FROM folders WHERE id = ?", [trips], |r| r.get(0)).unwrap();
        assert_eq!(chosen, Some(a));
        // Choosing the same cover again keeps it; another picture clears it.
        set_cover(&c, trips, Some(a)).unwrap();
        assert!(card().cover_pos.is_some());
        set_cover(&c, trips, Some(b)).unwrap();
        assert_eq!(card().cover_pos, None);
        assert_eq!(card().cover, Some(b));
        // Clearing goes back to automatic; nonsense is refused.
        set_cover_frame(&c, trips, Some(b), Some(CoverPos { x: 0.5, y: 0.5, zoom: 2.0 })).unwrap();
        set_cover_frame(&c, trips, Some(b), None).unwrap();
        assert_eq!(card().cover_pos, None);
        assert!(set_cover_frame(&c, trips, Some(b), Some(CoverPos { x: f64::NAN, y: 0.5, zoom: 1.0 })).is_err());
        assert!(set_cover_frame(&c, trips, None, Some(CoverPos { x: 0.5, y: 0.5, zoom: 1.0 })).is_err());
    }

    #[test]
    fn folder_tree_counts_and_covers() {
        let c = db::create_empty().unwrap();
        let people = create_folder(&c, None, "People").unwrap();
        let alex = create_folder(&c, Some(people), "Alex").unwrap();
        let sam = create_folder(&c, Some(people), "Sam").unwrap();
        let trips = create_folder(&c, None, "Trips").unwrap();
        let a1 = add(&c, "a1", Some(alex), "image");
        add(&c, "a2", Some(alex), "video");
        add(&c, "s1", Some(sam), "image");
        add(&c, "top", None, "image");

        let all = all_folders(&c).unwrap();
        let names: Vec<_> = all
            .iter()
            .map(|f| (f.name.as_str(), f.depth, f.items))
            .collect();
        assert_eq!(
            names,
            vec![
                ("People", 0, 3),
                ("Alex", 1, 2),
                ("Sam", 1, 1),
                ("Trips", 0, 0)
            ]
        );
        assert_eq!(
            all[0].cover,
            Some(a1),
            "cover falls back to the first picture below"
        );
        assert_eq!(all[3].cover, None);
        assert_eq!(
            all[1].path,
            vec![Crumb {
                id: people,
                name: "People".into()
            }]
        );

        set_cover(&c, people, Some(add(&c, "chosen", Some(sam), "image"))).unwrap();
        assert_ne!(all_folders(&c).unwrap()[0].cover, Some(a1));

        let v = folder_view(&c, Some(people)).unwrap();
        assert_eq!(v.subfolders.len(), 2);
        assert!(v.items.is_empty());
        assert_eq!(folder_view(&c, None).unwrap().items.len(), 1);
        let _ = trips;
    }

    #[test]
    fn person_covers_carry_the_face() {
        let c = db::create_empty().unwrap();
        let alex = create_folder(&c, None, "Alex").unwrap();
        let trips = create_folder(&c, None, "Trips").unwrap();
        let p = add(&c, "p", Some(alex), "image");
        add(&c, "t", Some(trips), "image");
        let face = |media: i64, x: f64, w: f64, person: Option<i64>| {
            c.execute(
                "INSERT INTO faces(media_id, frame_ms, x, y, w, h, score, descriptor, person_id) VALUES (?1, 0, ?2, 0.25, ?3, ?3, 0.9, ?4, ?5)",
                params![media, x, w, vec![0u8; 512], person],
            )
            .unwrap();
        };
        face(p, 0.1, 0.4, None); // a bigger stranger
        face(p, 0.6, 0.2, Some(alex));
        let card = |id: i64| all_folders(&c).unwrap().into_iter().find(|f| f.id == id).unwrap();
        // Not a person folder yet: no face.
        assert_eq!(card(alex).cover_face, None);
        crate::faces::set_person(&c, alex, true).unwrap();
        let f = card(alex).cover_face.expect("face of the cover");
        assert!((f[0] - 0.6).abs() < 1e-6 && (f[2] - 0.2).abs() < 1e-6, "their own face, not the biggest: {f:?}");
        assert_eq!(card(trips).cover_face, None);
    }

    #[test]
    fn folder_cards_are_kept_until_something_changes() {
        let c = db::create_empty().unwrap();
        let a = create_folder(&c, None, "A").unwrap();
        add(&c, "x", Some(a), "image");
        let first = all_folders(&c).unwrap();
        assert_eq!(all_folders(&c).unwrap(), first, "the same cards again");
        // Any change shows at once, also one made straight in the library.
        c.execute("UPDATE folders SET name = 'Renamed' WHERE id = ?", [a]).unwrap();
        assert_eq!(all_folders(&c).unwrap()[0].name, "Renamed");
        // Another library never gets these cards.
        let other = db::create_empty().unwrap();
        assert!(all_folders(&other).unwrap().is_empty());
        assert_eq!(all_folders(&c).unwrap()[0].name, "Renamed");
        forget_cache();
        assert_eq!(all_folders(&c).unwrap()[0].items, 1);
    }

    #[test]
    fn folder_names_moves_and_cycles() {
        let c = db::create_empty().unwrap();
        let a = create_folder(&c, None, "A").unwrap();
        let b = create_folder(&c, Some(a), "B").unwrap();
        assert!(
            create_folder(&c, None, "a").is_err(),
            "names are unique ignoring case"
        );
        assert!(create_folder(&c, None, "  ").is_err());
        assert_eq!(get_or_create_folder(&c, None, "a").unwrap(), a);
        assert!(move_folder(&c, a, Some(b)).is_err(), "no cycles");
        move_folder(&c, b, None).unwrap();
        assert!(rename_folder(&c, b, "A").is_err());
        rename_folder(&c, b, "Bee").unwrap();
    }

    #[test]
    fn trash_restore_and_delete_forever() {
        let c = db::create_empty().unwrap();
        let a = create_folder(&c, None, "A").unwrap();
        let b = create_folder(&c, Some(a), "B").unwrap();
        let x = add(&c, "x", Some(a), "image");
        let y = add(&c, "y", Some(b), "image");
        let early = add(&c, "early", Some(b), "image");
        let keep = add(&c, "z", None, "image");
        let live = |c: &Connection| {
            let mut v: Vec<i64> = query_items(c, &ItemFilter::default())
                .unwrap()
                .iter()
                .map(|i| i.id)
                .collect();
            v.sort();
            v
        };

        // One item deleted on its own first, then the whole folder.
        trash_items(&c, &[early]).unwrap();
        trash_folder(&c, a).unwrap();
        assert_eq!(live(&c), vec![keep]);
        assert!(all_folders(&c).unwrap().is_empty());
        let t = trash_view(&c).unwrap();
        assert_eq!(
            t.folders.len(),
            1,
            "only the deleted folder itself, not its subfolder"
        );
        assert_eq!(t.folders[0].items, 2, "items deleted with it");
        assert_eq!(
            t.items.iter().map(|i| i.id).collect::<Vec<_>>(),
            vec![early],
            "deleted on its own"
        );
        assert_eq!(t.total_items, 3);

        // A new folder may take the deleted one's name; restoring then renames.
        let a2 = create_folder(&c, None, "A").unwrap();
        restore_folder(&c, a).unwrap();
        let names: Vec<String> = all_folders(&c)
            .unwrap()
            .iter()
            .map(|f| f.name.clone())
            .collect();
        assert!(
            names.contains(&"A (restored)".to_string()) && names.contains(&"B".to_string()),
            "{names:?}"
        );
        assert_eq!(live(&c), vec![x, y, keep]);
        assert!(
            query_items(
                &c,
                &ItemFilter {
                    trash: true,
                    ..Default::default()
                }
            )
            .unwrap()
            .iter()
            .all(|i| i.id == early)
        );

        // Restoring an item whose folder is gone puts it at the top level.
        trash_folder(&c, a).unwrap();
        let o = delete_folder_forever(&c, a).unwrap();
        assert_eq!(o.media.len(), 2);
        // (Those deleted for good are not counted as brought back.)
        assert_eq!(restore_items(&c, &[early, x]).unwrap().there, 1);
        assert_eq!(get_item(&c, early).unwrap().folder_id, None);
        trash_folder(&c, a2).unwrap();
        assert_eq!(restore_folders(&c, &[a, a2]).unwrap(), 1, "the one that is gone doesn't hold up the other");
        assert!(folder_exists(&c, a2).unwrap());

        // Duplicate checks, names and empty trash.
        trash_items(&c, &[keep]).unwrap();
        let o = empty_trash(&c).unwrap();
        assert_eq!(o.media.len(), 1);
        assert_eq!(live(&c), vec![early]);
        assert_eq!(trash_view(&c).unwrap().total_items, 0);
        assert!(
            delete_forever(&c, &[early]).unwrap().media.is_empty(),
            "only things in the trash"
        );
    }

    #[test]
    fn rows_say_the_same_as_items() {
        let c = db::create_empty().unwrap();
        let f = create_folder(&c, None, "F").unwrap();
        let a = add(&c, "a", Some(f), "video");
        add(&c, "b", None, "image");
        c.execute(
            "UPDATE media SET width = 4, height = 3, duration_ms = 9, favourite = 1, weight = 2.5, thumb_object_id = '0123456789', last_viewed_at = 7, \
             preview_object_id = 'p', tiny_object_id = 't', note = 'n', resume_ms = 5, sketch = 'ab', views = 6 WHERE id = ?",
            [a],
        )
        .unwrap();
        let free = crate::organize::free_copy(&c, &[a], None).unwrap()[0];
        let items = query_items(&c, &ItemFilter::default()).unwrap();
        assert!(ITEM_COLS.contains(LINKED));
        // Shared or not, whichever way it was worked out (also when one of the two is in the trash).
        for trashed in [false, true] {
            if trashed {
                trash_items(&c, &[free]).unwrap();
            }
            for i in query_items(&c, &ItemFilter::default()).unwrap() {
                assert_eq!((i.linked, &i), ([a, free].contains(&i.id) && !trashed, &get_item(&c, i.id).unwrap()));
            }
        }
        let v = serde_json::to_value(Rows(items.clone())).unwrap();
        for (i, row) in items.iter().zip(v["rows"].as_array().unwrap()) {
            let fields = v["fields"].as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string());
            let back: serde_json::Map<String, serde_json::Value> = fields.zip(row.as_array().unwrap().iter().cloned()).collect();
            assert_eq!(serde_json::Value::Object(back), serde_json::to_value(i).unwrap());
        }
    }

    #[test]
    fn a_folder_page_says_which_files_are_shared() {
        let c = db::create_empty().unwrap();
        let (small, big) = (create_folder(&c, None, "Small").unwrap(), create_folder(&c, None, "Big").unwrap());
        let page = |f: i64| {
            let mut v: Vec<(i64, bool)> = query_items(&c, &ItemFilter { folder: Some(Some(f)), ..Default::default() }).unwrap().iter().map(|i| (i.id, i.linked)).collect();
            v.sort_unstable();
            v
        };
        let a = add(&c, "a", Some(small), "image");
        assert_eq!(page(small), [(a, false)], "no copies at all");
        let copy = |of: i64| {
            c.execute(
                "INSERT INTO media(object_id, copy_of, folder_id, kind, original_name, ext, size, sha256, imported_at) \
                 SELECT object_id, id, ?1, kind, original_name, ext, size, sha256, imported_at FROM media WHERE id = ?2",
                [big, of],
            )
            .unwrap();
            c.last_insert_rowid()
        };
        // More copies than the small folder has items, fewer than the big one has.
        let b = add(&c, "b", Some(big), "image");
        let (one, two) = (copy(a), copy(a));
        assert_eq!(page(small), [(a, true)]);
        assert_eq!(page(big), [(b, false), (one, true), (two, true)]);
        trash_items(&c, &[one, two]).unwrap();
        assert_eq!(page(small), [(a, false)], "nobody else has it now");
    }

    #[test]
    fn a_subfolder_deleted_before_keeps_its_card() {
        let c = db::create_empty().unwrap();
        let trip = create_folder(&c, None, "Trip").unwrap();
        let day = create_folder(&c, Some(trip), "Day 1").unwrap();
        let noon = create_folder(&c, Some(day), "Noon").unwrap();
        let day2 = create_folder(&c, Some(trip), "Day 2").unwrap();
        let (a, b) = (add(&c, "a", Some(day), "image"), add(&c, "b", Some(noon), "image"));
        let (x, y, loose) = (add(&c, "x", Some(trip), "image"), add(&c, "y", Some(day2), "image"), add(&c, "loose", Some(trip), "image"));
        trash_items(&c, &[loose]).unwrap();
        trash_folder(&c, day).unwrap();
        trash_folder(&c, trip).unwrap();
        // Looking inside: only what went with it.
        let inside = |f: i64| trash_folder_items(&c, f).unwrap().iter().map(|i| i.id).collect::<HashSet<_>>();
        assert_eq!((inside(trip), inside(day)), (HashSet::from([x, y]), HashSet::from([a, b])));
        // One picture out of it: at the top, and the rest stays.
        restore_items(&c, &[y]).unwrap();
        assert_eq!((inside(trip), get_item(&c, y).unwrap().folder_id), (HashSet::from([x]), None));
        assert!(inside(9999).is_empty());

        let o = delete_folder_forever(&c, trip).unwrap();
        assert_eq!(o.media.len(), 1);
        let t = trash_view(&c).unwrap();
        assert_eq!(t.folders.iter().map(|f| (f.id, f.items)).collect::<Vec<_>>(), vec![(day, 2)]);
        assert_eq!(t.items.iter().map(|i| i.id).collect::<Vec<_>>(), vec![loose]);
        // It comes back whole, with the folder inside it.
        restore_folder(&c, day).unwrap();
        assert_eq!(find_child(&c, None, "Day 1").unwrap(), Some(day));
        assert_eq!(find_child(&c, Some(day), "Noon").unwrap(), Some(noon));
        assert_eq!((get_item(&c, a).unwrap().folder_id, get_item(&c, b).unwrap().folder_id), (Some(day), Some(noon)));
        assert!(trash_folder_items(&c, day).unwrap().is_empty(), "not in the trash");
    }

    /// Folders and items put in the trash in every possible order, then one
    /// folder after the other deleted for good: each time exactly what its card
    /// showed goes, and everything else is as it was.
    #[test]
    fn deleting_a_folder_for_good_takes_only_what_its_card_shows() {
        let mut seed = 7u64;
        let mut random = move |n: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % n
        };
        for round in 0..150 {
            let c = db::create_empty().unwrap();
            let mut folders: Vec<i64> = Vec::new();
            for k in 0..8 {
                let parent = (k > 0 && random(5) > 0).then(|| folders[random(folders.len() as u64) as usize]);
                folders.push(create_folder(&c, parent, &format!("F{k}")).unwrap());
            }
            let items: Vec<i64> = (0..16).map(|k| add(&c, &format!("i{k}"), Some(folders[random(8) as usize]), "image")).collect();
            for _ in 0..random(9) {
                // (Some are in the trash by then: that fails, as it does in the window.)
                if random(2) == 0 {
                    let _ = trash_folder(&c, folders[random(8) as usize]);
                } else {
                    trash_items(&c, &[items[random(16) as usize]]).unwrap();
                }
            }
            loop {
                let cards = trash_view(&c).unwrap();
                let Some(f) = cards.folders.get(random(8) as usize % cards.folders.len().max(1)) else { break };
                let state = || -> HashMap<i64, Option<i64>> {
                    let mut st = c.prepare("SELECT id, deleted_at FROM media").unwrap();
                    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap()
                };
                let mut want = state();
                let shown: HashSet<i64> = trash_folder_items(&c, f.id).unwrap().iter().map(|i| i.id).collect();
                assert_eq!(shown.len() as i64, f.items);
                let gone = delete_folder_forever(&c, f.id).unwrap();
                assert_eq!(gone.media.len(), shown.len(), "round {round}");
                want.retain(|id, _| !shown.contains(id));
                assert_eq!(state(), want, "round {round}");
                // The other cards: the same folders with as many items.
                let left = |v: &TrashView| v.folders.iter().filter(|x| x.id != f.id).map(|x| (x.id, x.items)).collect::<HashSet<_>>();
                assert_eq!(left(&trash_view(&c).unwrap()), left(&cards), "round {round}");
                let bad: i64 = c.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0)).unwrap();
                assert_eq!(bad, 0);
            }
        }
    }

    #[test]
    fn old_trash_is_purged() {
        let c = db::create_empty().unwrap();
        let f = create_folder(&c, None, "Old").unwrap();
        add(&c, "a", Some(f), "image");
        let fresh = add(&c, "b", None, "image");
        trash_folder(&c, f).unwrap();
        trash_items(&c, &[fresh]).unwrap();
        c.execute("UPDATE folders SET deleted_at = 1000", [])
            .unwrap();
        c.execute("UPDATE media SET deleted_at = 1000 WHERE id <> ?", [fresh])
            .unwrap();
        let o = purge_some(&c, purge_cutoff(), 100).unwrap().unwrap();
        assert_eq!(o.media.len(), 1);
        assert_eq!(purge_some(&c, purge_cutoff(), 100).unwrap(), None);
        assert_eq!(trash_view(&c).unwrap().total_items, 1);
        assert!(trash_view(&c).unwrap().folders.is_empty());
    }

    #[test]
    fn several_folders_go_to_the_trash_together_or_not_at_all() {
        let c = db::create_empty().unwrap();
        let a = create_folder(&c, None, "A").unwrap();
        let inner = create_folder(&c, Some(a), "Inner").unwrap();
        let b = create_folder(&c, None, "B").unwrap();
        let x = add(&c, "x", Some(inner), "image");
        add(&c, "y", Some(b), "image");
        assert!(trash_folders(&c, &[a, 999]).is_err());
        assert_eq!(get_item(&c, x).unwrap().deleted_at, None, "nothing happened");
        assert_eq!(all_folders(&c).unwrap().len(), 3);
        // A folder inside another one of them goes with it.
        assert_eq!(trash_folders(&c, &[a, inner, b]).unwrap(), 2);
        assert!(all_folders(&c).unwrap().is_empty());
        assert!(trash_folders(&c, &[a]).is_err(), "already there");
    }

    #[test]
    fn old_trash_goes_a_small_part_at_a_time() {
        let c = db::create_empty().unwrap();
        let f = create_folder(&c, None, "Old").unwrap();
        let sub = create_folder(&c, Some(f), "Sub").unwrap();
        for i in 0..7 {
            add(&c, &format!("{i}"), Some(if i % 2 == 0 { f } else { sub }), "image");
        }
        // An old folder that still holds something not in the trash: that comes out of it.
        let odd = create_folder(&c, None, "Odd").unwrap();
        trash_folder(&c, f).unwrap();
        trash_folder(&c, odd).unwrap();
        c.execute_batch("UPDATE folders SET deleted_at = 1000; UPDATE media SET deleted_at = 1000").unwrap();
        let late = add(&c, "late", Some(odd), "image");
        let keep = add(&c, "keep", None, "image");
        let mut sizes = Vec::new();
        while let Some(o) = purge_some(&c, purge_cutoff(), 3).unwrap() {
            sizes.push(o.media.len());
        }
        assert_eq!(sizes, vec![3, 3, 1, 0], "items in parts of 3, then the folders");
        let left: Vec<i64> = query_items(&c, &ItemFilter::default()).unwrap().iter().map(|i| i.id).collect();
        assert_eq!(HashSet::from_iter(left), HashSet::from([late, keep]));
        assert_eq!(get_item(&c, late).unwrap().folder_id, None);
        assert_eq!(c.query_row("SELECT COUNT(*) FROM folders", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    }

    /// Emptying the trash works after a folder was deleted while files were still arriving in it.
    #[test]
    fn empty_trash_with_live_things_in_a_trashed_folder() {
        let c = db::create_empty().unwrap();
        let f = create_folder(&c, None, "Trip").unwrap();
        let gone = add(&c, "before", Some(f), "image");
        trash_folder(&c, f).unwrap();
        let late = add(&c, "late", Some(f), "image");
        c.execute("INSERT INTO folders(parent_id, name, created_at) VALUES (?, 'Beach', 0)", [f]).unwrap();
        let sub = c.last_insert_rowid();
        let in_sub = add(&c, "in sub", Some(sub), "image");
        // Its name is taken at the top level.
        let beach = create_folder(&c, None, "beach").unwrap();
        let o = empty_trash(&c).unwrap();
        assert_eq!(o.media.len(), 1);
        assert!(get_item(&c, gone).is_err());
        assert_eq!(get_item(&c, late).unwrap().folder_id, None, "nothing that wasn't deleted is lost");
        assert_eq!(get_item(&c, in_sub).unwrap().folder_id, Some(sub));
        let cards = all_folders(&c).unwrap();
        let names: Vec<(i64, Option<i64>, &str)> = cards.iter().map(|f| (f.id, f.parent_id, f.name.as_str())).collect();
        assert!(names.contains(&(beach, None, "beach")) && names.contains(&(sub, None, "Beach (restored)")), "{names:?}");
        assert_eq!(cards.len(), 2);
    }

    /// `unused_only` before it was one pass over the library: one question per file.
    fn unused_one_by_one(conn: &Connection, o: &Orphans) -> Orphans {
        let used = |id: &str| -> bool {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM media WHERE object_id = ?1 OR thumb_object_id = ?1 OR preview_object_id = ?1 OR tiny_object_id = ?1) \
                 OR EXISTS(SELECT 1 FROM derived WHERE object_id = ?1)",
                [id],
                |r| r.get(0),
            )
            .unwrap()
        };
        let mut out = Orphans::default();
        for (from, to) in [(&o.media, &mut out.media), (&o.thumbs, &mut out.thumbs)] {
            for x in from {
                if !used(x) && !to.contains(x) {
                    to.push(x.clone());
                }
            }
        }
        out
    }

    /// Which stored files may go: the same answer as asking for each one, with
    /// free copies, previews, tiny clips and 3D data that share files.
    #[test]
    fn unused_files_are_found_in_one_pass_and_never_one_in_use() {
        let c = db::create_empty().unwrap();
        let mut rng = crate::extras::Rng::new(11);
        let mut pick = |n: u64| (rng.next() % n) as i64;
        // Few different names, so files are shared a lot (and some by different roles).
        for i in 1..=300i64 {
            let name = |p: &str, n: i64| format!("{p}{n:03}");
            let opt = |x: i64, s: String| match x {
                0 => None,
                1 => Some(String::new()),
                _ => Some(s),
            };
            let (a, b, d, t) = (pick(150), pick(150), pick(150), pick(150));
            let (kb, kd, kt) = (pick(6), pick(4), pick(4));
            c.execute(
                "INSERT INTO media(id, object_id, thumb_object_id, preview_object_id, tiny_object_id, kind, original_name, ext, size, sha256, imported_at, deleted_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, 'video', 'x', 'mp4', 1, 'h', 0, ?6)",
                params![i, name("o", a), opt(kb, name("t", b)), opt(kd, name("p", d)), opt(kt, name("t", t)), (pick(2) == 0).then_some(5)],
            )
            .unwrap();
            if pick(3) == 0 {
                let object = if pick(5) == 0 { name("t", pick(150)) } else { name("d", pick(80)) };
                c.execute("INSERT INTO derived VALUES (?1, 'depth', 'm', ?2, 's', 1, 0)", params![i, object]).unwrap();
            }
        }
        let gone = collect_orphans(&c, "deleted_at IS NOT NULL", &[]).unwrap();
        assert!(gone.media.len() > 100 && gone.thumbs.len() > 200);
        c.execute("DELETE FROM media WHERE deleted_at IS NOT NULL", []).unwrap();
        let want = unused_one_by_one(&c, &gone);
        let got = unused_only(&c, gone.clone()).unwrap();
        assert_eq!(got, want);
        assert!(!got.media.is_empty() && got.media.len() < gone.media.len() && !got.thumbs.is_empty() && got.thumbs.len() < gone.thumbs.len());
        // Asked with files still in use, an empty name and nothing at all.
        let all = Orphans { media: vec!["o001".into(), "nobody".into(), "".into(), "nobody".into()], thumbs: vec!["nobody".into(), "d001".into()] };
        assert_eq!(unused_only(&c, all.clone()).unwrap().media, vec!["nobody".to_string()]);
        assert_eq!(unused_only(&c, all).unwrap().thumbs[0], "nobody");
        assert_eq!(unused_only(&c, Orphans::default()).unwrap(), Orphans::default());
        // A library that can't be read keeps everything.
        c.execute_batch("ALTER TABLE derived RENAME TO elsewhere").unwrap();
        assert!(unused_only(&c, gone).is_err());
    }

    #[test]
    fn more_items_at_once_than_sqlite_takes_arguments() {
        let c = db::create_empty().unwrap();
        let f = create_folder(&c, None, "Big").unwrap();
        let to = create_folder(&c, None, "To").unwrap();
        c.execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 33000) \
             INSERT INTO media(id, object_id, folder_id, kind, original_name, ext, size, sha256, imported_at) \
             SELECT i, 'o' || i, ?1, 'image', 'x', 'jpg', 1, 'h', i FROM n",
            [f],
        )
        .unwrap();
        let ids: Vec<i64> = (1..=33_000).collect();
        set_favourite(&c, &ids, true).unwrap();
        set_weight(&c, &ids, 2.0).unwrap();
        tag_items(&c, &ids, &["all".into()]).unwrap();
        let found = query_items(&c, &ItemFilter { tags: vec!["all".into()], favourites_only: true, ..Default::default() }).unwrap();
        assert_eq!((found.len(), found[0].id, found[0].weight), (33_000, 33_000, 2.0));
        assert_eq!(move_items(&c, &ids, Some(to)).unwrap(), 33_000);
        trash_items(&c, &ids).unwrap();
        assert_eq!(restore_items(&c, &ids).unwrap(), Restored { there: 33_000, homeless: 0 });
        trash_items(&c, &ids).unwrap();
        assert_eq!(delete_forever(&c, &ids).unwrap().media.len(), 33_000);
        assert!(query_items(&c, &ItemFilter { folder: Some(Some(to)), ..Default::default() }).unwrap().is_empty());
        // No ids at all, and one.
        for ids in [vec![], vec![7]] {
            let (list, args) = id_list(&ids);
            let n: i64 = c.query_row(&format!("SELECT COUNT(*) FROM (SELECT 7 AS x) WHERE x IN ({list})"), params_from_iter(args), |r| r.get(0)).unwrap();
            assert_eq!(n, ids.len() as i64);
        }
    }

    #[test]
    fn tag_counts_leave_the_trash_out() {
        let c = db::create_empty().unwrap();
        let f = create_folder(&c, None, "A").unwrap();
        let (a, b) = (add(&c, "a", None, "image"), add(&c, "b", Some(f), "image"));
        tag_items(&c, &[a, b], &["sea".into()]).unwrap();
        tag_items(&c, &[a], &["sun".into()]).unwrap();
        assert_eq!(tag_folder(&c, f, &["sea".into()]).unwrap(), ["sea"]);
        assert!(tag_folder(&c, f, &["#Sea".into()]).unwrap().is_empty(), "it has it");
        let counts = || all_tags(&c).unwrap().iter().map(|t| (t.name.clone(), t.items, t.folders)).collect::<Vec<_>>();
        assert_eq!(counts(), vec![("sea".into(), 2, 1), ("sun".into(), 1, 0)]);
        trash_folder(&c, f).unwrap();
        assert_eq!(counts(), vec![("sea".into(), 1, 0), ("sun".into(), 1, 0)]);
        trash_items(&c, &[a]).unwrap();
        assert_eq!(counts(), vec![("sea".into(), 0, 0), ("sun".into(), 0, 0)]);
        restore_items(&c, &[a]).unwrap();
        assert_eq!(counts(), vec![("sea".into(), 1, 0), ("sun".into(), 1, 0)]);
    }

    #[test]
    fn looking_at_things_keeps_the_folder_cards() {
        let c = db::create_empty().unwrap();
        let f = create_folder(&c, None, "A").unwrap();
        let a = add(&c, "a", Some(f), "video");
        let state = || crate::util::conn_state(&c);
        let s = state();
        crate::extras::mark_viewed(&c, a).unwrap();
        set_resume(&c, a, Some(1500)).unwrap();
        crate::extras::ui_set(&c, "last", "{}").unwrap();
        set_weight(&c, &[a], 3.0).unwrap();
        crate::similar::save(&c, a, "00ff", 1.0).unwrap();
        assert_eq!(state(), s, "nothing a folder card shows");
        let i = get_item(&c, a).unwrap();
        assert_eq!((i.views, i.resume_ms, i.weight), (1, Some(1500), 3.0), "but it is all there");
        set_resume(&c, a, Some(0)).unwrap();
        assert_eq!(get_item(&c, a).unwrap().resume_ms, None);
        // What a card does show still counts.
        assert_eq!(all_folders(&c).unwrap()[0].items, 1);
        trash_items(&c, &[a]).unwrap();
        assert_ne!(state(), s);
        assert_eq!(all_folders(&c).unwrap()[0].items, 0);
    }

    #[test]
    fn a_persons_cover_follows_their_pictures() {
        let c = db::create_empty().unwrap();
        let alex = create_folder(&c, None, "Alex").unwrap();
        let other = create_folder(&c, None, "Other").unwrap();
        crate::faces::set_person(&c, alex, true).unwrap();
        let face = |media: i64, w: f64, auto: i64| {
            c.execute(
                "INSERT INTO faces(media_id, frame_ms, x, y, w, h, score, descriptor, person_id, auto) VALUES (?1, 0, 0.1, 0.1, ?2, ?2, 0.9, ?3, ?4, ?5)",
                params![media, w, vec![0u8; 512], alex, auto],
            )
            .unwrap();
        };
        let cover = || all_folders(&c).unwrap().into_iter().find(|f| f.id == alex).unwrap().cover;
        let small = add(&c, "small", Some(other), "image");
        let big = add(&c, "big", Some(other), "image");
        c.execute("UPDATE media SET thumb_object_id = NULL WHERE id = ?", [big]).unwrap();
        face(small, 0.1, 0);
        face(big, 0.4, 1);
        assert_eq!(cover(), Some(small), "the better one has no thumbnail yet");
        c.execute("UPDATE media SET thumb_object_id = 'made' WHERE id = ?", [big]).unwrap();
        assert_eq!(cover(), Some(big), "now it has");
        trash_items(&c, &[big]).unwrap();
        assert_eq!(cover(), Some(small));
        restore_items(&c, &[big]).unwrap();
        assert_eq!(cover(), Some(big));
        // Other pictures come, get thumbnails and go: the covers aren't worked out again.
        let key = person_covers_key(&c).unwrap();
        let x = add(&c, "x", Some(other), "image");
        c.execute("UPDATE media SET thumb_object_id = NULL WHERE id = ?", [x]).unwrap();
        trash_items(&c, &[x]).unwrap();
        assert_eq!(person_covers_key(&c).unwrap(), key);
    }

    #[test]
    fn name_search_ignores_case_including_turkish() {
        let c = db::create_empty().unwrap();
        let a = add(&c, "İSTANBUL_2023.jpg", None, "image");
        let b = add(&c, "ırmak kenarı.jpg", None, "image");
        add(&c, "other.png", None, "image");
        let find = |q: &[&str]| {
            query_items(
                &c,
                &ItemFilter {
                    names: q.iter().map(|s| s.to_string()).collect(),
                    ..Default::default()
                },
            )
            .unwrap()
            .iter()
            .map(|i| i.id)
            .collect::<Vec<_>>()
        };
        assert_eq!(find(&["istanbul"]), vec![a]);
        assert_eq!(find(&["IRMAK"]), vec![b]);
        assert_eq!(find(&["jpg", "2023"]), vec![a]);
        assert!(find(&["%"]).is_empty());
    }

    #[test]
    fn pins_colours_and_emoji() {
        let c = db::create_empty().unwrap();
        let f = create_folder(&c, None, "Trips").unwrap();
        set_pinned(&c, f, true).unwrap();
        set_folder_look(&c, f, Some("#2EC4B6"), Some(" 🌊 ")).unwrap();
        let card = &all_folders(&c).unwrap()[0];
        assert!(card.pinned);
        assert_eq!(card.color.as_deref(), Some("#2ec4b6"));
        assert_eq!(card.emoji.as_deref(), Some("🌊"));
        set_folder_look(&c, f, Some("red; drop table"), None).unwrap();
        let card = &all_folders(&c).unwrap()[0];
        assert_eq!(card.color, None);
        assert_eq!(card.emoji, None);
    }

    #[test]
    fn tags_of_several_items_say_on_how_many_they_are() {
        let c = db::create_empty().unwrap();
        let trip = create_folder(&c, None, "Trip").unwrap();
        let rome = create_folder(&c, Some(trip), "Rome").unwrap();
        let a = add(&c, "1", Some(rome), "image");
        let b = add(&c, "2", Some(trip), "image");
        let x = add(&c, "3", None, "image");
        let other = add(&c, "4", None, "image");
        tag_folder(&c, trip, &["Holiday".into()]).unwrap();
        tag_folder(&c, rome, &["Italy".into()]).unwrap();
        tag_items(&c, &[a, b, x], &["sun".into()]).unwrap();
        tag_items(&c, &[b], &["Beach".into()]).unwrap();
        tag_items(&c, &[other], &["elsewhere".into()]).unwrap();
        crate::organize::set_tag_color(&c, "Beach", Some("#112233")).unwrap();
        // (One of them named twice: it still counts once.)
        let t = tags_of_items(&c, &[a, b, x, b]).unwrap();
        assert_eq!(t.total, 3);
        assert_eq!(
            t.own,
            vec![
                TagOn { name: "Beach".into(), color: Some("#112233".into()), items: 1 },
                TagOn { name: "sun".into(), color: None, items: 3 },
            ]
        );
        assert_eq!(t.inherited, vec![("Holiday".to_string(), "Trip".to_string(), 2), ("Italy".to_string(), "Rome".to_string(), 1)]);
        // More than one question's worth of them (500 at a time).
        let many: Vec<i64> = (0..1100).map(|k| add(&c, &format!("m{k}"), Some(rome), "image")).collect();
        tag_items(&c, &many, &["sun".into()]).unwrap();
        let t = tags_of_items(&c, &many).unwrap();
        assert_eq!((t.total, t.own[0].items, t.inherited.len()), (1100, 1100, 2));
        assert_eq!(tags_of_items(&c, &[]).unwrap(), TagsOn { total: 0, own: vec![], inherited: vec![] });
    }

    #[test]
    fn filters_tags_favourites_weights() {
        let c = db::create_empty().unwrap();
        let alex = create_folder(&c, None, "Alex").unwrap();
        let sub = create_folder(&c, Some(alex), "Beach").unwrap();
        let m1 = add(&c, "1", Some(alex), "image");
        let m2 = add(&c, "2", Some(sub), "video");
        let m3 = add(&c, "3", None, "gif");
        tag_folder(&c, alex, &["Alex".into()]).unwrap();
        let added = tag_items(&c, &[m2, m3], &["#sunny ".into()]).unwrap();
        assert_eq!(added, vec![("sunny".to_string(), vec![m2, m3])]);
        assert_eq!(
            tag_items(&c, &[m2, m1], &["sunny".into()]).unwrap()[0].1,
            vec![m1]
        );
        assert_eq!(untag_items(&c, &[m1], "sunny").unwrap(), vec![m1]);
        set_favourite(&c, &[m1, m3], true).unwrap();
        set_weight(&c, &[m2], 5.0).unwrap();
        assert!(set_weight(&c, &[m2], -1.0).is_err());

        let ids = |f: ItemFilter| {
            query_items(&c, &f)
                .unwrap()
                .iter()
                .map(|i| i.id)
                .collect::<HashSet<_>>()
        };
        assert_eq!(
            ids(ItemFilter {
                tags: vec!["alex".into()],
                ..Default::default()
            }),
            HashSet::from([m1, m2])
        );
        assert_eq!(
            ids(ItemFilter {
                tags: vec!["alex".into(), "sunny".into()],
                ..Default::default()
            }),
            HashSet::from([m2])
        );
        assert_eq!(
            ids(ItemFilter {
                favourites_only: true,
                ..Default::default()
            }),
            HashSet::from([m1, m3])
        );
        assert_eq!(
            ids(ItemFilter {
                folder: Some(Some(alex)),
                recursive: true,
                ..Default::default()
            }),
            HashSet::from([m1, m2])
        );
        assert_eq!(
            ids(ItemFilter {
                folder: Some(Some(alex)),
                ..Default::default()
            }),
            HashSet::from([m1])
        );
        assert_eq!(
            ids(ItemFilter {
                kinds: vec!["gif".into()],
                ..Default::default()
            }),
            HashSet::from([m3])
        );
        assert_eq!(get_item(&c, m2).unwrap().weight, 5.0);

        let t = item_tags(&c, m2).unwrap();
        assert_eq!(t.own, vec!["sunny"]);
        assert_eq!(t.inherited, vec![("Alex".to_string(), "Alex".to_string())]);
        untag_items(&c, &[m2, m3], "sunny").unwrap();
        assert_eq!(all_tags(&c).unwrap().len(), 1, "unused tags are removed");
    }

    #[test]
    fn named_presets() {
        let c = db::create_empty().unwrap();
        let id = save_named(
            &c,
            "preset",
            &Named {
                id: None,
                name: "Calm".into(),
                settings: serde_json::json!({"imageSeconds": 6}),
            },
        )
        .unwrap();
        save_named(
            &c,
            "preset",
            &Named {
                id: Some(id),
                name: "Calm 2".into(),
                settings: serde_json::json!({}),
            },
        )
        .unwrap();
        assert_eq!(list_named(&c, "preset").unwrap()[0].name, "Calm 2");
        delete_named(&c, "preset", id).unwrap();
        assert!(list_named(&c, "preset").unwrap().is_empty());
        assert!(list_named(&c, "bogus").is_err());
    }
    #[test]
    fn named_free_layouts_are_kept_apart_from_saved_layouts() {
        let c = db::create_empty().unwrap();
        let n = |name: &str| Named { id: None, name: name.into(), settings: serde_json::json!({"boxes": []}) };
        save_named(&c, "freeLayout", &n("Tall + squares")).unwrap();
        save_named(&c, "layout", &n("Evening")).unwrap();
        assert_eq!(list_named(&c, "freeLayout").unwrap().len(), 1);
        assert_eq!(list_named(&c, "layout").unwrap()[0].name, "Evening");
    }
    #[test]
    fn renames_many_at_once_all_or_nothing() {
        let c = vault_core::db::create_empty().unwrap();
        let a = create_folder(&c, None, "A").unwrap();
        let b = create_folder(&c, None, "B").unwrap();
        let p = add(&c, "p.jpg", None, "image");
        // Swapping names works.
        rename_many(&c, &[(a, "B".into()), (b, "A".into())], &[(p, " Beach 01.jpg ".into())]).unwrap();
        assert_eq!(find_child(&c, None, "B").unwrap(), Some(a));
        assert_eq!(get_item(&c, p).unwrap().name, "Beach 01.jpg");
        // A bad name changes nothing.
        assert!(rename_many(&c, &[(a, "C".into())], &[(p, "x?.jpg".into())]).is_err());
        assert_eq!(find_child(&c, None, "B").unwrap(), Some(a));
        assert!(rename_many(&c, &[], &[(p, ".jpg".into())]).is_err());
        // Two folders can't end up with the same name.
        assert!(rename_many(&c, &[(a, "Same".into()), (b, "Same".into())], &[]).is_err());
        assert_eq!(find_child(&c, None, "A").unwrap(), Some(b));
    }

    #[test]
    fn extract_moves_everything_up_and_renames_clashes() {
        let c = vault_core::db::create_empty().unwrap();
        let trips = create_folder(&c, None, "Trips").unwrap();
        let beach = create_folder(&c, Some(trips), "Beach").unwrap();
        let day2 = create_folder(&c, Some(beach), "Day 2").unwrap();
        let _other_day2 = create_folder(&c, Some(trips), "Day 2").unwrap();
        let photo = add(&c, "p.jpg", Some(beach), "image");
        let x = extract_folder(&c, beach).unwrap();
        assert_eq!(x.parent, Some(trips));
        assert_eq!(x.items, vec![photo]);
        assert_eq!(x.renamed, vec![(day2, "Day 2".to_string(), "Day 2 (2)".to_string())]);
        assert_eq!(get_item(&c, photo).unwrap().folder_id, Some(trips));
        assert_eq!(find_child(&c, Some(trips), "Day 2 (2)").unwrap(), Some(day2));
        // Undo puts it all back.
        unextract_folder(&c, beach, &x).unwrap();
        assert_eq!(get_item(&c, photo).unwrap().folder_id, Some(beach));
        assert_eq!(find_child(&c, Some(beach), "Day 2").unwrap(), Some(day2));
    }

}
