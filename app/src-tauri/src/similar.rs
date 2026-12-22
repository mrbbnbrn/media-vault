//! Look-alikes: finding pictures that look the same (burst shots, the same
//! pose taken again, re-saved or resized copies), the same way as the
//! "similar photos" finder of the user's Baro Alarm app.
//!
//! The window makes a fingerprint of each thumbnail once: a 64-bit
//! perceptual hash (pHash) and a sharpness score. Two pictures are alike when
//! few bits differ.

use std::collections::HashMap;

use rusqlite::{Connection, params, params_from_iter};
use serde::Serialize;

use crate::library::{self, Item, R};

use crate::util::{quietly, sql_err as e};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FpTask {
    pub id: i64,
    pub kind: String,
}

const KINDS: &str = "('image', 'gif', 'video')";

/// An item that looks like the one asked about, with how alike it is (0–1).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hit {
    pub item: Item,
    pub score: f32,
}

/// Items whose fingerprint still has to be made (they need a thumbnail first).
pub fn needed(conn: &Connection, limit: i64) -> R<Vec<FpTask>> {
    conn.prepare_cached(&format!(
        "SELECT id, kind FROM media WHERE phash_state = 0 AND deleted_at IS NULL AND IFNULL(thumb_object_id, '') <> '' \
         AND kind IN {KINDS} ORDER BY {}id DESC LIMIT ?",
        crate::focus::order()
    ))
    .map_err(e)?
    .query_map([limit], |r| Ok(FpTask { id: r.get(0)?, kind: r.get(1)? }))
    .map_err(e)?
    .collect::<rusqlite::Result<Vec<_>>>()
    .map_err(e)
}

/// `hash` is the 64-bit fingerprint as 16 hex digits.
pub fn save(conn: &Connection, id: i64, hash: &str, sharpness: f64) -> R<()> {
    let Ok(h) = u64::from_str_radix(hash, 16) else {
        return failed(conn, id);
    };
    let sharp = if sharpness.is_finite() { sharpness.max(0.0) } else { 0.0 };
    quietly(conn, |c| c.execute("UPDATE media SET phash = ?1, sharpness = ?2, phash_state = 1 WHERE id = ?3", params![h as i64, sharp, id]))
        .map_err(e)?;
    Ok(())
}

pub fn failed(conn: &Connection, id: i64) -> R<()> {
    quietly(conn, |c| c.execute("UPDATE media SET phash_state = -1 WHERE id = ?", [id])).map_err(e)?;
    Ok(())
}

/// A new thumbnail: make the fingerprint again.
pub fn reset(conn: &Connection, id: i64) -> R<()> {
    conn.execute("UPDATE media SET phash = NULL, sharpness = NULL, phash_state = 0 WHERE id = ?", [id]).map_err(e)?;
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FpStatus {
    pub total: i64,
    pub done: i64,
}

pub fn status(conn: &Connection) -> R<FpStatus> {
    let one = |sql: &str| -> R<i64> { conn.query_row(sql, [], |r| r.get(0)).map_err(e) };
    Ok(FpStatus {
        total: one(&format!(
            "SELECT COUNT(*) FROM media WHERE deleted_at IS NULL AND kind IN {KINDS} AND IFNULL(thumb_object_id, 'x') <> ''"
        ))?,
        done: one(&format!("SELECT COUNT(*) FROM media WHERE deleted_at IS NULL AND kind IN {KINDS} AND phash_state <> 0"))?,
    })
}

pub fn distance(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

/// Strict, normal or loose: the most bits that may differ (as in Baro Alarm).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Level {
    Strict,
    Normal,
    Loose,
}

impl Level {
    pub fn parse(s: &str) -> Level {
        match s {
            "strict" => Level::Strict,
            "loose" => Level::Loose,
            _ => Level::Normal,
        }
    }
    fn bits(self) -> u32 {
        match self {
            Level::Strict => 5,
            Level::Normal => 9,
            Level::Loose => 14,
        }
    }
}

struct Fp {
    hash: u64,
    sharp: f64,
}

fn fingerprints(conn: &Connection) -> R<HashMap<i64, Fp>> {
    conn.prepare("SELECT id, phash, IFNULL(sharpness, 0) FROM media WHERE phash_state = 1 AND phash IS NOT NULL AND deleted_at IS NULL")
        .map_err(e)?
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, Fp { hash: r.get::<_, i64>(1)? as u64, sharp: r.get(2)? })))
        .map_err(e)?
        .collect::<rusqlite::Result<HashMap<_, _>>>()
        .map_err(e)
}

/// The best picture of a group first: favourite, then the big ones (a resized
/// copy, clearly smaller than the biggest, loses; its compression noise can
/// look "sharp"), then sharpest, then the most pixels, then the most viewed,
/// then the oldest.
fn best_first(items: &mut [Item], sharp: &HashMap<i64, f64>) {
    let s = |i: &Item| sharp.get(&i.id).copied().unwrap_or(0.0);
    let px = |i: &Item| i.width.unwrap_or(0) * i.height.unwrap_or(0);
    let biggest = |fav: bool| items.iter().filter(|i| i.favourite == fav).map(px).max().unwrap_or(0) as f64;
    let most = [biggest(false), biggest(true)];
    let big = |i: &Item| px(i) as f64 * 1.15 >= most[i.favourite as usize];
    items.sort_by(|a, b| {
        b.favourite
            .cmp(&a.favourite)
            .then(big(b).cmp(&big(a)))
            .then(s(b).total_cmp(&s(a)))
            .then(px(b).cmp(&px(a)))
            .then(b.views.cmp(&a.views))
            .then(a.taken_at.cmp(&b.taken_at))
            .then(a.id.cmp(&b.id))
    });
}

/// Put the best of these first (same rule as look-alike groups). Only reads
/// these items' sharpness, not the whole library's.
pub fn rank_best(conn: &Connection, items: &mut [Item]) -> R<()> {
    let (list, args) = library::id_list(&items.iter().map(|i| i.id).collect::<Vec<_>>());
    let sharp: HashMap<i64, f64> = conn
        .prepare(&format!(
            "SELECT id, IFNULL(sharpness, 0) FROM media WHERE phash_state = 1 AND phash IS NOT NULL AND deleted_at IS NULL AND id IN ({list})"
        ))
        .map_err(e)?
        .query_map(params_from_iter(args), |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    best_first(items, &sharp);
    Ok(())
}

/// Exact copies: items with the same content (SHA-256), biggest group first,
/// best first. Free copies of one stored file count once.
pub fn exact_groups(conn: &Connection, folder: Option<i64>) -> R<Vec<Vec<Item>>> {
    let items = library::query_items(
        conn,
        &library::ItemFilter { folder: folder.map(Some), recursive: folder.is_some(), ..Default::default() },
    )?;
    let keys: HashMap<i64, (String, String)> = conn
        .prepare("SELECT id, sha256, object_id FROM media WHERE deleted_at IS NULL")
        .map_err(e)?
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, (r.get::<_, String>(1)?, r.get::<_, String>(2)?))))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    let mut by_sha: HashMap<String, Vec<Item>> = HashMap::new();
    let mut seen_objects = std::collections::HashSet::new();
    for it in items {
        if let Some((sha, obj)) = keys.get(&it.id)
            && seen_objects.insert(obj.clone())
        {
            by_sha.entry(sha.clone()).or_default().push(it);
        }
    }
    let mut out: Vec<Vec<Item>> = by_sha.into_values().filter(|g| g.len() > 1).collect();
    let sharp: HashMap<i64, f64> = fingerprints(conn)?.into_iter().map(|(id, f)| (id, f.sharp)).collect();
    for g in &mut out {
        best_first(g, &sharp);
    }
    out.sort_by(|a, b| b.len().cmp(&a.len()).then(a[0].id.cmp(&b[0].id)));
    Ok(out)
}

fn find(p: &mut [usize], mut x: usize) -> usize {
    while p[x] != x {
        p[x] = p[p[x]];
        x = p[x];
    }
    x
}

/// What grouping needs, read from the library (so the slow part runs
/// without holding the library open for everyone else).
pub struct Data {
    items: Vec<Item>,
    /// Item → stored file: free copies of one file are not look-alikes.
    objects: HashMap<i64, String>,
    fps: HashMap<i64, Fp>,
}

pub fn load(conn: &Connection, folder: Option<i64>) -> R<Data> {
    Ok(Data {
        items: library::query_items(
            conn,
            &library::ItemFilter { folder: folder.map(Some), recursive: folder.is_some(), ..Default::default() },
        )?,
        objects: conn
            .prepare("SELECT id, object_id FROM media WHERE deleted_at IS NULL")
            .map_err(e)?
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .map_err(e)?
            .collect::<rusqlite::Result<_>>()
            .map_err(e)?,
        fps: fingerprints(conn)?,
    })
}

/// Groups of look-alikes, biggest group first, each with its best picture first.
///
/// Every pair within the limit is linked (A~B and B~C: A, B and C, as in Baro
/// Alarm), but a picture only stays in a group when it is also alike to the
/// best one, which is what is kept of the group. (Chains of pictures that look
/// a little like the next one used to put unrelated ones together.) The others
/// make groups of their own.
pub fn group(data: Data, level: Level, videos: bool) -> Vec<Vec<Item>> {
    let Data { items, objects, fps } = data;
    let mut seen = std::collections::HashSet::new();
    let items: Vec<Item> = items.into_iter().filter(|i| objects.get(&i.id).is_none_or(|o| seen.insert(o.clone()))).collect();
    let sharp: HashMap<i64, f64> = fps.iter().map(|(id, f)| (*id, f.sharp)).collect();
    let wanted = |i: &Item| i.kind == "image" || i.kind == "gif" || (videos && i.kind == "video");
    let list: Vec<(Item, u64)> =
        items.into_iter().filter(|i| wanted(i)).filter_map(|i| fps.get(&i.id).map(|f| (i, f.hash))).collect();
    let max = level.bits();
    let mut parent: Vec<usize> = (0..list.len()).collect();
    for a in 0..list.len() {
        for b in a + 1..list.len() {
            if distance(list[a].1, list[b].1) <= max {
                let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
                if ra != rb {
                    parent[rb] = ra;
                }
            }
        }
    }
    let hash: HashMap<i64, u64> = list.iter().map(|(i, h)| (i.id, *h)).collect();
    let mut by_root: HashMap<usize, Vec<Item>> = HashMap::new();
    for (k, (item, _)) in list.into_iter().enumerate() {
        let r = find(&mut parent, k);
        by_root.entry(r).or_default().push(item);
    }
    let mut out: Vec<Vec<Item>> = Vec::new();
    for mut rest in by_root.into_values() {
        best_first(&mut rest, &sharp);
        while rest.len() > 1 {
            let best = hash[&rest[0].id];
            let (group, others): (Vec<Item>, Vec<Item>) = rest.into_iter().partition(|i| distance(hash[&i.id], best) <= max);
            if group.len() > 1 {
                out.push(group);
            }
            rest = others;
        }
    }
    out.sort_by(|a, b| b.len().cmp(&a.len()).then(a[0].id.cmp(&b[0].id)));
    out
}

#[cfg(test)]
fn groups(conn: &Connection, level: Level, folder: Option<i64>, videos: bool) -> R<Vec<Vec<Item>>> {
    Ok(group(load(conn, folder)?, level, videos))
}

/// Items that look like this one, most alike first (not including itself).
pub fn similar_to(conn: &Connection, id: i64, limit: usize) -> R<Vec<Hit>> {
    // (Only pictures, GIFs and videos get a fingerprint.)
    let fps = fingerprints(conn)?;
    let Some(me) = fps.get(&id) else {
        return Err("This item hasn't been compared yet. That happens in the background; try again in a moment.".into());
    };
    let mut scored: Vec<(i64, u32)> = fps
        .iter()
        .filter(|(k, _)| **k != id)
        .map(|(k, f)| (*k, distance(me.hash, f.hash)))
        .filter(|(_, d)| *d <= 18)
        .collect();
    scored.sort_by_key(|&(k, d)| (d, k));
    scored.truncate(limit);
    // The items themselves only for what is shown, not for the whole library.
    let mut items: HashMap<i64, Item> =
        library::items_by_ids(conn, &scored.iter().map(|(k, _)| *k).collect::<Vec<_>>())?.into_iter().map(|i| (i.id, i)).collect();
    Ok(scored.into_iter().filter_map(|(k, d)| items.remove(&k).map(|item| Hit { item, score: 1.0 - d as f32 / 64.0 })).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vault_core::db;

    fn add(conn: &Connection, name: &str, w: i64, fav: bool) -> i64 {
        conn.execute(
            "INSERT INTO media(object_id, folder_id, kind, original_name, ext, size, sha256, imported_at, thumb_object_id, width, height, favourite) \
             VALUES (lower(hex(randomblob(16))), NULL, 'image', ?1, 'jpg', 1, 'h', 0, 't', ?2, ?2, ?3)",
            params![name, w, fav as i64],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    #[test]
    fn groups_look_alikes_best_first() {
        let c = db::create_empty().unwrap();
        let a = add(&c, "a", 100, false);
        let b = add(&c, "b", 100, false);
        let cc = add(&c, "c", 100, false);
        let far = add(&c, "far", 100, false);
        let lone = add(&c, "lone", 100, false);
        assert_eq!(needed(&c, 10).unwrap().len(), 5);
        // a~b (4 bits), b~c (4 bits), a and c 8 bits apart: one group at "normal".
        save(&c, a, "0000000000000000", 10.0).unwrap();
        save(&c, b, "000000000000000f", 50.0).unwrap();
        save(&c, cc, "00000000000000ff", 20.0).unwrap();
        save(&c, far, "ffffffffffffffff", 1.0).unwrap();
        save(&c, lone, "zz", 1.0).unwrap(); // broken = failed
        assert!(needed(&c, 10).unwrap().is_empty());
        let st = status(&c).unwrap();
        assert_eq!((st.total, st.done), (5, 5));

        let g = groups(&c, Level::Normal, None, false).unwrap();
        assert_eq!(g.len(), 1);
        let ids: Vec<i64> = g[0].iter().map(|i| i.id).collect();
        assert_eq!(ids, vec![b, cc, a], "sharpest first");
        // Strict: 4 bits is still within 5, so a~b~c still link.
        assert_eq!(groups(&c, Level::Strict, None, false).unwrap()[0].len(), 3);

        // A clearly bigger copy wins over a sharper-looking small one.
        c.execute("UPDATE media SET width = 400, height = 400 WHERE id = ?", [cc]).unwrap();
        assert_eq!(groups(&c, Level::Normal, None, false).unwrap()[0][0].id, cc);
        // A favourite wins over everything.
        c.execute("UPDATE media SET favourite = 1 WHERE id = ?", [a]).unwrap();
        assert_eq!(groups(&c, Level::Normal, None, false).unwrap()[0][0].id, a);

        let hits = similar_to(&c, a, 10).unwrap();
        assert_eq!(hits.iter().map(|h| h.item.id).collect::<Vec<_>>(), vec![b, cc]);

        reset(&c, a).unwrap();
        assert_eq!(needed(&c, 10).unwrap().len(), 1);
    }

    #[test]
    fn a_picture_only_stays_with_a_best_one_it_looks_like() {
        let c = db::create_empty().unwrap();
        // A chain on "loose": each 12 bits from the one before, the ends far apart.
        let ids: Vec<i64> = (0..5).map(|k| add(&c, &format!("p{k}"), 100, false)).collect();
        for (k, id) in ids.iter().enumerate() {
            let hash = if k == 0 { 0 } else { u64::MAX >> (64 - 12 * k) };
            save(&c, *id, &format!("{hash:016x}"), 50.0 - k as f64).unwrap();
        }
        let g = groups(&c, Level::Loose, None, false).unwrap();
        let of: Vec<Vec<i64>> = g.iter().map(|g| g.iter().map(|i| i.id).collect()).collect();
        assert_eq!(of, vec![vec![ids[0], ids[1]], vec![ids[2], ids[3]]], "the last one is on its own");
        // Whatever the chains are like, everything in a group is alike to its first.
        let mut x = 88172645463325252u64;
        for k in 0..400 {
            let id = add(&c, &format!("r{k}"), 100 + k % 7 * 20, k % 50 == 0);
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            // A few scenes, with some of the bits changed.
            let scene = [0x0f0f_1234_5678_9abcu64, 0x00ff_1234_5678_9abc, 0xffff_0000_aaaa_5555][k as usize % 3];
            save(&c, id, &format!("{:016x}", scene ^ (x & x.rotate_left(17) & x.rotate_left(31))), (x % 97) as f64).unwrap();
        }
        let hash = |id: i64| c.query_row("SELECT phash FROM media WHERE id = ?", [id], |r| r.get::<_, i64>(0)).unwrap() as u64;
        let g = groups(&c, Level::Loose, None, false).unwrap();
        assert!(g.iter().any(|g| g.len() > 20));
        assert!(g.iter().all(|g| g.iter().all(|i| distance(hash(i.id), hash(g[0].id)) <= 14)));
        let mut all: Vec<i64> = g.iter().flatten().map(|i| i.id).collect();
        let n = all.len();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), n, "each picture is in one group");
    }
}
