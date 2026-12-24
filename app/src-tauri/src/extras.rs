//! Smaller library features: statistics, view counts, random picks
//! (random journey, today's pick), folder card samples and video bookmarks.

use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use serde::{Deserialize, Serialize};

use crate::library::{self, Item, R};

use crate::util::{quietly, sql_err as e, whole};

// ---- statistics ------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct KindStat {
    pub kind: String,
    pub items: i64,
    pub bytes: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FolderStat {
    pub id: Option<i64>,
    pub name: String,
    pub items: i64,
    pub bytes: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MonthStat {
    /// "2026-10"
    pub month: String,
    pub items: i64,
    pub bytes: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    pub items: i64,
    pub bytes: i64,
    pub folders: i64,
    pub tags: i64,
    pub favourites: i64,
    pub never_viewed: i64,
    pub total_views: i64,
    pub trash_items: i64,
    pub trash_bytes: i64,
    pub by_kind: Vec<KindStat>,
    /// Top-level folders (everything inside counted), biggest first.
    pub by_folder: Vec<FolderStat>,
    /// Imports per month, oldest first.
    pub by_month: Vec<MonthStat>,
    pub most_viewed: Vec<Item>,
}

/// Items whose stored file is counted with another item: free copies share one
/// file, which counts once, for the first item that isn't in the trash. (As a
/// JSON list, for `NOT_AGAIN`.)
fn counted_with_another(conn: &Connection) -> R<String> {
    let mut seen = std::collections::HashSet::new();
    let mut again: Vec<i64> = Vec::new();
    let mut st = conn
        .prepare(
            "SELECT id, object_id FROM media WHERE object_id IN (SELECT object_id FROM media WHERE copy_of IS NOT NULL) \
             ORDER BY deleted_at IS NOT NULL, id",
        )
        .map_err(e)?;
    for row in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))).map_err(e)? {
        let (id, object) = row.map_err(e)?;
        if !seen.insert(object) {
            again.push(id);
        }
    }
    Ok(format!("[{}]", crate::util::id_list(&again)))
}

/// An item's size, or 0 when its file is counted with another item (see `counted_with_another`, the query's ?1).
const NOT_AGAIN: &str = "CASE WHEN id IN (SELECT value FROM json_each(?1)) THEN 0 ELSE size END";

pub fn stats(conn: &Connection) -> R<Stats> {
    let one = |sql: &str| -> R<i64> { conn.query_row(sql, [], |r| r.get(0)).map_err(e) };
    let again = counted_with_another(conn)?;
    let (items, bytes): (i64, i64) = conn
        .query_row(
            &format!("SELECT COUNT(*), IFNULL(SUM({NOT_AGAIN}), 0) FROM media WHERE deleted_at IS NULL"),
            [&again],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(e)?;
    let (trash_items, trash_bytes): (i64, i64) = conn
        .query_row(
            &format!("SELECT COUNT(*), IFNULL(SUM({NOT_AGAIN}), 0) FROM media WHERE deleted_at IS NOT NULL"),
            [&again],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(e)?;
    let by_kind = conn
        .prepare(&format!(
            "SELECT kind, COUNT(*), IFNULL(SUM({NOT_AGAIN}), 0) FROM media WHERE deleted_at IS NULL GROUP BY kind ORDER BY 3 DESC"
        ))
        .map_err(e)?
        .query_map([&again], |r| {
            Ok(KindStat {
                kind: r.get(0)?,
                items: r.get(1)?,
                bytes: r.get(2)?,
            })
        })
        .map_err(e)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(e)?;

    // Sum each folder's own items, then roll them up to the top-level folder.
    let folders = library::kept_folders(conn)?;
    let mut own: std::collections::HashMap<Option<i64>, (i64, i64)> = Default::default();
    {
        let mut st = conn
            .prepare(&format!("SELECT folder_id, COUNT(*), IFNULL(SUM({NOT_AGAIN}), 0) FROM media WHERE deleted_at IS NULL GROUP BY folder_id"))
            .map_err(e)?;
        for row in st
            .query_map([&again], |r| {
                Ok((
                    r.get::<_, Option<i64>>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })
            .map_err(e)?
        {
            let (f, n, b) = row.map_err(e)?;
            own.insert(f, (n, b));
        }
    }
    let mut by_folder: Vec<FolderStat> = folders
        .iter()
        .filter(|f| f.parent_id.is_none())
        .map(|top| {
            let (mut n, mut b) = (0, 0);
            for f in folders
                .iter()
                .filter(|f| f.id == top.id || f.path.iter().any(|c| c.id == top.id))
            {
                if let Some((a, c)) = own.get(&Some(f.id)) {
                    n += a;
                    b += c;
                }
            }
            FolderStat {
                id: Some(top.id),
                name: top.name.clone(),
                items: n,
                bytes: b,
            }
        })
        .collect();
    if let Some((n, b)) = own.get(&None).copied().filter(|(n, _)| *n > 0) {
        by_folder.push(FolderStat {
            id: None,
            name: "Not in a folder".into(),
            items: n,
            bytes: b,
        });
    }
    by_folder.sort_by_key(|f| std::cmp::Reverse(f.bytes));

    let by_month = conn
        .prepare(&format!(
            "SELECT strftime('%Y-%m', imported_at, 'unixepoch'), COUNT(*), IFNULL(SUM({NOT_AGAIN}), 0) FROM media \
             WHERE deleted_at IS NULL GROUP BY 1 ORDER BY 1"
        ))
        .map_err(e)?
        .query_map([&again], |r| {
            Ok(MonthStat {
                month: r.get(0)?,
                items: r.get(1)?,
                bytes: r.get(2)?,
            })
        })
        .map_err(e)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(e)?;

    // (Not the whole library as items just to keep twelve of them.)
    let top: Vec<i64> = conn
        .prepare("SELECT id FROM media WHERE deleted_at IS NULL AND views > 0 ORDER BY views DESC, id DESC LIMIT 12")
        .map_err(e)?
        .query_map([], |r| r.get(0))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    let mut most_viewed = library::items_by_ids(conn, &top)?;
    most_viewed.sort_by(|a, b| b.views.cmp(&a.views).then(b.id.cmp(&a.id)));

    Ok(Stats {
        items,
        bytes,
        folders: one("SELECT COUNT(*) FROM folders WHERE deleted_at IS NULL")?,
        tags: one("SELECT COUNT(*) FROM tags")?,
        favourites: one("SELECT COUNT(*) FROM media WHERE favourite = 1 AND deleted_at IS NULL")?,
        never_viewed: one("SELECT COUNT(*) FROM media WHERE views = 0 AND deleted_at IS NULL")?,
        total_views: one("SELECT IFNULL(SUM(views), 0) FROM media WHERE deleted_at IS NULL")?,
        trash_items,
        trash_bytes,
        by_kind,
        by_folder,
        by_month,
        most_viewed,
    })
}

pub fn mark_viewed(conn: &Connection, id: i64) -> R<()> {
    quietly(conn, |c| c.execute("UPDATE media SET views = views + 1, last_viewed_at = ? WHERE id = ?", params![library::now_secs(), id]))
        .map_err(e)?;
    Ok(())
}

/// What `forget_viewed` took away from an item, to put it back.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Viewed {
    pub id: i64,
    /// When it was last looked at (seconds).
    pub at: Option<i64>,
    /// How often, and where a video was left off (only when those were forgotten too).
    pub views: i64,
    pub resume_ms: Option<i64>,
}

/// "Recently viewed" forgets these items (None: all of them, also in the
/// trash). `everything`: also how often they were opened and where videos were
/// left off. Returns what was there.
pub fn forget_viewed(conn: &Connection, ids: Option<&[i64]>, everything: bool) -> R<Vec<Viewed>> {
    let (only, args) = match ids {
        Some(ids) => {
            let (list, args) = library::id_list(ids);
            (format!(" AND id IN ({list})"), args)
        }
        None => Default::default(),
    };
    let which = format!("(last_viewed_at IS NOT NULL{}){only}", if everything { " OR views <> 0 OR resume_ms IS NOT NULL" } else { "" });
    let set = if everything { "last_viewed_at = NULL, views = 0, resume_ms = NULL" } else { "last_viewed_at = NULL" };
    quietly(conn, |c| {
        whole(c, |c| {
            let was = c
                .prepare(&format!("SELECT id, last_viewed_at, views, resume_ms FROM media WHERE {which}"))
                .map_err(e)?
                .query_map(params_from_iter(args.iter()), |r| {
                    let (views, resume_ms) = if everything { (r.get(2)?, r.get(3)?) } else { (0, None) };
                    Ok(Viewed { id: r.get(0)?, at: r.get(1)?, views, resume_ms })
                })
                .map_err(e)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(e)?;
            c.execute(&format!("UPDATE media SET {set} WHERE {which}"), params_from_iter(args.iter())).map_err(e)?;
            Ok(was)
        })
    })
}

/// Undo of `forget_viewed`. What was looked at since then stays counted.
pub fn restore_viewed(conn: &Connection, was: &[Viewed]) -> R<()> {
    quietly(conn, |c| {
        whole(c, |c| {
            let mut st = c
                .prepare(
                    "UPDATE media SET last_viewed_at = MAX(IFNULL(last_viewed_at, ?2), IFNULL(?2, last_viewed_at)), \
                     views = views + ?3, resume_ms = IFNULL(resume_ms, ?4) WHERE id = ?1",
                )
                .map_err(e)?;
            for v in was {
                st.execute(params![v.id, v.at, v.views, v.resume_ms]).map_err(e)?;
            }
            Ok(())
        })
    })
}

/// Remember something about the window in this vault (cmd_misc.rs `ui_set`).
pub fn ui_set(conn: &Connection, key: &str, value: &str) -> R<()> {
    quietly(conn, |c| {
        c.execute(
            "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![format!("ui:{key}"), value],
        )
    })
    .map_err(e)?;
    Ok(())
}

// ---- random picks ----------------------------------------------------------------------

/// Small deterministic generator (xorshift*), so "today's pick" stays the
/// same all day without storing anything.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn seeded_now() -> Self {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(1);
        Rng::new(t)
    }
    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    /// Uniform in [0, 1).
    pub fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// Pick an index with probability proportional to its weight (0 = never).
pub fn weighted_index(weights: &[f64], rng: &mut Rng) -> Option<usize> {
    let total: f64 = weights.iter().filter(|w| **w > 0.0).sum();
    if total <= 0.0 {
        return None;
    }
    let mut x = rng.unit() * total;
    for (i, w) in weights.iter().enumerate() {
        if *w <= 0.0 {
            continue;
        }
        if x < *w {
            return Some(i);
        }
        x -= w;
    }
    weights.iter().rposition(|w| *w > 0.0)
}

/// Candidates for picks: pictures, GIFs and videos that can be shown, and
/// aren't in a folder left out of this (leftout.rs).
fn pickable(conn: &Connection) -> R<Vec<(i64, Option<i64>, f64)>> {
    conn.prepare(&format!(
        "SELECT id, folder_id, weight FROM media WHERE deleted_at IS NULL AND kind IN ('image', 'gif', 'video') \
         AND thumb_object_id IS NOT NULL AND thumb_object_id <> ''{} ORDER BY id",
        crate::leftout::sql(conn, "folder_id", &[])?
    ))
    .map_err(e)?
    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
    .map_err(e)?
    .collect::<rusqlite::Result<Vec<_>>>()
    .map_err(e)
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Pick {
    pub folder: Option<i64>,
    pub item: i64,
}

/// Random journey: a random folder (each folder equally likely), then a
/// random item in it. Weight 0 means "never" here too (unless everything has it).
pub fn random_journey(conn: &Connection) -> R<Option<Pick>> {
    let mut all = pickable(conn)?;
    if all.iter().any(|(_, _, w)| *w > 0.0) {
        all.retain(|(_, _, w)| *w > 0.0);
    }
    let mut folders: Vec<Option<i64>> = all.iter().map(|(_, f, _)| *f).collect();
    folders.sort();
    folders.dedup();
    let mut rng = Rng::seeded_now();
    let Some(folder) = folders
        .get((rng.next() % folders.len().max(1) as u64) as usize)
        .copied()
    else {
        return Ok(None);
    };
    let inside: Vec<i64> = all
        .iter()
        .filter(|(_, f, _)| *f == folder)
        .map(|(i, _, _)| *i)
        .collect();
    let item = inside[(rng.next() % inside.len() as u64) as usize];
    Ok(Some(Pick { folder, item }))
}

/// Today's pick: weighted random, the same all day (local day number).
pub fn todays_pick(conn: &Connection, day: i64) -> R<Option<Item>> {
    let all = pickable(conn)?;
    let weights: Vec<f64> = all.iter().map(|(_, _, w)| *w).collect();
    let mut rng = Rng::new(day as u64 ^ 0x0005_EED0_FDA7);
    rng.next();
    match weighted_index(&weights, &mut rng) {
        Some(i) => library::get_item(conn, all[i].0).map(Some),
        None => Ok(None),
    }
}

/// A few items from inside a folder (and its subfolders) for the living
/// folder card, in random order.
pub fn folder_samples(conn: &Connection, folder: i64, n: i64) -> R<Vec<i64>> {
    let (list, mut args) = library::id_list(&library::descendants(conn, &[folder])?);
    args.push(n.max(0).into());
    conn.prepare(&format!(
        "SELECT id FROM media WHERE deleted_at IS NULL AND thumb_object_id IS NOT NULL AND thumb_object_id <> '' \
         AND folder_id IN ({list}) ORDER BY random() LIMIT ?"
    ))
    .map_err(e)?
    .query_map(params_from_iter(args), |r| r.get(0))
    .map_err(e)?
    .collect::<rusqlite::Result<_>>()
    .map_err(e)
}

// ---- bookmarks -------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Bookmark {
    pub id: i64,
    pub position_ms: i64,
    pub note: String,
}

pub fn bookmarks(conn: &Connection, media: i64) -> R<Vec<Bookmark>> {
    conn.prepare(
        "SELECT id, position_ms, note FROM bookmarks WHERE media_id = ? ORDER BY position_ms, id",
    )
    .map_err(e)?
    .query_map([media], |r| {
        Ok(Bookmark {
            id: r.get(0)?,
            position_ms: r.get(1)?,
            note: r.get(2)?,
        })
    })
    .map_err(e)?
    .collect::<rusqlite::Result<Vec<_>>>()
    .map_err(e)
}

fn clean_note(note: &str) -> String {
    note.trim().chars().take(500).collect()
}

pub fn add_bookmark(conn: &Connection, media: i64, position_ms: i64, note: &str) -> R<i64> {
    let exists: Option<i64> = conn
        .query_row("SELECT 1 FROM media WHERE id = ?", [media], |r| r.get(0))
        .optional()
        .map_err(e)?;
    if exists.is_none() {
        return Err("That item no longer exists.".into());
    }
    conn.execute(
        "INSERT INTO bookmarks(media_id, position_ms, note, created_at) VALUES (?, ?, ?, ?)",
        params![
            media,
            position_ms.max(0),
            clean_note(note),
            library::now_secs()
        ],
    )
    .map_err(e)?;
    Ok(conn.last_insert_rowid())
}

pub fn update_bookmark(conn: &Connection, id: i64, position_ms: i64, note: &str) -> R<()> {
    conn.execute(
        "UPDATE bookmarks SET position_ms = ?, note = ? WHERE id = ?",
        params![position_ms.max(0), clean_note(note), id],
    )
    .map_err(e)?;
    Ok(())
}

pub fn delete_bookmark(conn: &Connection, id: i64) -> R<()> {
    conn.execute("DELETE FROM bookmarks WHERE id = ?", [id])
        .map_err(e)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vault_core::db;

    fn add(conn: &Connection, folder: Option<i64>, weight: f64) -> i64 {
        conn.execute(
            "INSERT INTO media(object_id, folder_id, kind, original_name, ext, size, sha256, imported_at, thumb_object_id, weight) \
             VALUES (lower(hex(randomblob(16))), ?1, 'image', 'x.jpg', 'jpg', 100, 'h', 0, 't', ?2)",
            params![folder, weight],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    #[test]
    fn weighted_pick_follows_weights() {
        let mut rng = Rng::new(7);
        let w = [1.0, 0.0, 4.0];
        let mut counts = [0; 3];
        for _ in 0..50_000 {
            counts[weighted_index(&w, &mut rng).unwrap()] += 1;
        }
        assert_eq!(counts[1], 0);
        let ratio = counts[2] as f64 / counts[0] as f64;
        assert!((3.6..4.4).contains(&ratio), "{ratio}");
        assert!(weighted_index(&[0.0, 0.0], &mut rng).is_none());
    }

    #[test]
    fn recently_viewed_is_last_first_and_can_be_forgotten() {
        let c = db::create_empty().unwrap();
        let [a, b, v, never] = [None; 4].map(|f| add(&c, f, 1.0));
        for (id, at) in [(a, 100), (b, 300), (v, 200)] {
            mark_viewed(&c, id).unwrap();
            c.execute("UPDATE media SET last_viewed_at = ?2 WHERE id = ?1", [id, at]).unwrap();
        }
        library::set_resume(&c, v, Some(9000)).unwrap();
        let list = || library::query_items(&c, &library::ItemFilter { viewed: true, ..Default::default() }).unwrap();
        let ids = || list().iter().map(|i| i.id).collect::<Vec<_>>();
        let item = |id: i64| library::get_item(&c, id).unwrap();
        assert_eq!((ids(), list()[0].last_viewed_at, item(never).last_viewed_at), (vec![b, v, a], Some(300), None));

        // One taken off the list: how often it was opened stays.
        let was = forget_viewed(&c, Some(&[b, never]), false).unwrap();
        assert_eq!(was, [Viewed { id: b, at: Some(300), views: 0, resume_ms: None }]);
        assert_eq!((ids(), item(b).views), (vec![v, a], 1));
        restore_viewed(&c, &was).unwrap();
        assert_eq!((ids(), item(b).views), (vec![b, v, a], 1));

        // Everything, also what is in the trash; then back, with what was looked at meanwhile.
        library::trash_items(&c, &[a]).unwrap();
        let was = forget_viewed(&c, None, true).unwrap();
        assert_eq!(was.len(), 3);
        library::restore_items(&c, &[a]).unwrap();
        assert_eq!((ids(), item(a).views, item(v).views, item(v).resume_ms), (vec![], 0, 0, None));
        assert!(forget_viewed(&c, None, true).unwrap().is_empty());
        mark_viewed(&c, a).unwrap();
        restore_viewed(&c, &was).unwrap();
        assert_eq!((ids(), item(a).views, item(v).views, item(v).resume_ms), (vec![a, b, v], 2, 1, Some(9000)));
    }

    #[test]
    fn recently_viewed_reads_only_what_was_viewed() {
        let c = db::create_empty().unwrap();
        let plan: Vec<String> = c
            .prepare("EXPLAIN QUERY PLAN SELECT m.id FROM media m WHERE m.deleted_at IS NULL AND m.last_viewed_at IS NOT NULL ORDER BY m.last_viewed_at DESC, m.id DESC LIMIT 5000")
            .unwrap()
            .query_map([], |r| r.get(3))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(plan.len() == 1 && plan[0].contains("media_viewed"), "no sorting, no other index: {plan:?}");
    }

    #[test]
    fn todays_pick_is_stable_for_a_day_and_skips_weight_zero() {
        let c = db::create_empty().unwrap();
        let never = add(&c, None, 0.0);
        for _ in 0..20 {
            add(&c, None, 1.0);
        }
        let a = todays_pick(&c, 20_000).unwrap().unwrap();
        assert_eq!(todays_pick(&c, 20_000).unwrap().unwrap().id, a.id);
        let picks: std::collections::HashSet<i64> = (0..40)
            .map(|d| todays_pick(&c, 20_000 + d).unwrap().unwrap().id)
            .collect();
        assert!(picks.len() > 5, "different days give different picks");
        assert!(!picks.contains(&never));
    }

    #[test]
    fn stats_views_bookmarks_and_journey() {
        let c = db::create_empty().unwrap();
        let f = library::create_folder(&c, None, "People").unwrap();
        let sub = library::create_folder(&c, Some(f), "Ayşe").unwrap();
        let a = add(&c, Some(sub), 1.0);
        let b = add(&c, None, 1.0);
        mark_viewed(&c, a).unwrap();
        mark_viewed(&c, a).unwrap();
        let s = stats(&c).unwrap();
        assert_eq!(s.items, 2);
        assert_eq!(s.never_viewed, 1);
        assert_eq!(s.most_viewed[0].id, a);
        assert_eq!(s.most_viewed[0].views, 2);
        assert_eq!(
            s.by_folder.iter().find(|x| x.id == Some(f)).unwrap().items,
            1,
            "subfolders roll up"
        );
        assert!(s.by_folder.iter().any(|x| x.id.is_none()));

        let bm = add_bookmark(&c, a, 61_500, "  the good part ").unwrap();
        add_bookmark(&c, a, 1_000, "").unwrap();
        let list = bookmarks(&c, a).unwrap();
        assert_eq!(
            list.iter().map(|x| x.position_ms).collect::<Vec<_>>(),
            vec![1_000, 61_500]
        );
        assert_eq!(list[1].note, "the good part");
        update_bookmark(&c, bm, 62_000, "edited").unwrap();
        delete_bookmark(&c, list[0].id).unwrap();
        assert_eq!(bookmarks(&c, a).unwrap().len(), 1);

        for _ in 0..20 {
            let p = random_journey(&c).unwrap().unwrap();
            assert!(p.item == a && p.folder == Some(sub) || p.item == b && p.folder.is_none());
        }
        assert_eq!(folder_samples(&c, f, 5).unwrap(), vec![a]);

        // Weight 0 is never visited, nor a folder that holds nothing else…
        library::set_weight(&c, &[a], 0.0).unwrap();
        for _ in 0..20 {
            assert_eq!(random_journey(&c).unwrap().unwrap(), Pick { folder: None, item: b });
        }
        // …unless everything has it (a journey still goes somewhere).
        library::set_weight(&c, &[b], 0.0).unwrap();
        assert!(random_journey(&c).unwrap().is_some());
    }

    #[test]
    fn folder_samples_are_different_pictures_that_can_be_shown() {
        let c = db::create_empty().unwrap();
        let f = library::create_folder(&c, None, "A").unwrap();
        let sub = library::create_folder(&c, Some(f), "B").unwrap();
        let mut can: std::collections::HashSet<i64> = (0..30).map(|i| add(&c, Some(if i % 2 == 0 { f } else { sub }), 1.0)).collect();
        for (i, gone) in can.clone().into_iter().take(9).enumerate() {
            let set = ["thumb_object_id = NULL", "thumb_object_id = ''", "deleted_at = 5"][i % 3];
            c.execute(&format!("UPDATE media SET {set} WHERE id = ?"), [gone]).unwrap();
            can.remove(&gone);
        }
        add(&c, None, 1.0);
        let mut seen = std::collections::HashSet::new();
        for _ in 0..40 {
            let s = folder_samples(&c, f, 8).unwrap();
            let s: std::collections::HashSet<i64> = s.into_iter().collect();
            assert!(s.len() == 8 && s.is_subset(&can));
            seen.extend(s);
        }
        assert!(seen.len() > 15, "not the same ones each time");
        assert_eq!(folder_samples(&c, f, 100).unwrap().len(), 21);
        assert!(folder_samples(&c, f, 0).unwrap().is_empty());
    }

    #[test]
    fn a_file_shared_by_free_copies_is_counted_once() {
        let c = db::create_empty().unwrap();
        let a = library::create_folder(&c, None, "A").unwrap();
        let b = library::create_folder(&c, None, "B").unwrap();
        let one = add(&c, Some(a), 1.0);
        add(&c, Some(b), 1.0);
        let copies = crate::organize::free_copy(&c, &[one, one], Some(b)).unwrap();
        let sizes = || {
            let s = stats(&c).unwrap();
            let folder = |id: i64| s.by_folder.iter().find(|f| f.id == Some(id)).map(|f| (f.items, f.bytes)).unwrap();
            let sum = |v: Vec<i64>| v.into_iter().sum::<i64>();
            assert_eq!(sum(s.by_kind.iter().map(|k| k.bytes).collect()), s.bytes);
            assert_eq!(sum(s.by_month.iter().map(|m| m.bytes).collect()), s.bytes);
            assert_eq!(sum(s.by_folder.iter().map(|m| m.bytes).collect()), s.bytes);
            ((s.items, s.bytes), folder(a), folder(b), (s.trash_items, s.trash_bytes))
        };
        assert_eq!(sizes(), ((4, 200), (1, 100), (3, 100), (0, 0)));
        // The original in the trash: its file is still in use by the copies.
        library::trash_items(&c, &[one]).unwrap();
        assert_eq!(sizes(), ((3, 200), (0, 0), (3, 200), (1, 0)));
        // All of them there: deleting them for good frees it once.
        library::trash_items(&c, &copies).unwrap();
        assert_eq!(sizes(), ((1, 100), (0, 0), (1, 100), (3, 100)));
    }
}
