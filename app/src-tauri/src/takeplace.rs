//! "Convert… and replace the original": the new item takes the original's
//! place in the library. It gets what you said about the original (favourite,
//! how often, note, bookmarks, tags), where a video was left off, the named
//! faces when they still fit, and whatever pointed at the original: folder
//! covers and banners, free copies, "is the viewable copy of". The original goes
//! to the trash. All of it can be undone and done again.

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::library::{self, R};
use crate::organize::{self, Links};
use crate::transfer::playable;
use crate::util::{sql_err as e, whole};

/// One original and what stands in its place (kept by the window for Ctrl+Z).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Swap {
    pub old: i64,
    pub new: i64,
    /// `new` was made for this. (False: the very same file was there before; undoing leaves it alone.)
    pub made: bool,
    /// Folders whose cover, and whose banner, the original was.
    pub covers: Vec<i64>,
    pub banners: Vec<i64>,
    /// Originals whose viewable copy it was.
    pub viewable_for: Vec<i64>,
    /// How its free copies were linked (none: it had none).
    pub links: Vec<(i64, Option<i64>)>,
}

fn ids(conn: &Connection, sql: &str, id: i64) -> R<Vec<i64>> {
    conn.prepare(sql).map_err(e)?.query_map([id], |r| r.get(0)).map_err(e)?.collect::<rusqlite::Result<_>>().map_err(e)
}

/// Is it still in the library, in the trash or not?
fn known(conn: &Connection, id: i64) -> R<bool> {
    conn.query_row("SELECT 1 FROM media WHERE id = ?", [id], |_| Ok(())).optional().map_err(e).map(|x| x.is_some())
}

/// `new` takes the place of `old`, and `old` goes to the trash. `shape`: the
/// new picture's size, when it is known.
pub fn take(conn: &Connection, old: i64, new: i64, made: bool, shape: Option<(u32, u32)>) -> R<Swap> {
    whole(conn, |c| {
        playable::carry_marks(c, old, new).map_err(e)?;
        c.execute("INSERT OR IGNORE INTO media_tags(media_id, tag_id) SELECT ?2, tag_id FROM media_tags WHERE media_id = ?1", params![old, new])
            .map_err(e)?;
        c.execute(
            "UPDATE media SET (views, last_viewed_at, resume_ms) = (SELECT media.views + o.views, \
             NULLIF(MAX(IFNULL(media.last_viewed_at, 0), IFNULL(o.last_viewed_at, 0)), 0), \
             IFNULL(media.resume_ms, CASE WHEN media.kind = 'video' THEN o.resume_ms END) FROM media o WHERE o.id = ?1) WHERE id = ?2",
            params![old, new],
        )
        .map_err(e)?;
        faces(c, old, new, shape)?;
        point(c, old, new, made)
    })
}

/// The faces found in the original, with their names, are in the new one too
/// when it is the same kind of picture in the same shape. Else it is looked at
/// again (if the original had been).
fn faces(c: &Connection, old: i64, new: i64, shape: Option<(u32, u32)>) -> R<()> {
    type Row = (String, Option<i64>, Option<i64>, i64, bool);
    let (kind, w, h, state, shown): Row = c
        .query_row("SELECT kind, width, height, faces_state, IFNULL(thumb_object_id, 'x') <> '' FROM media WHERE id = ?", [old], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .map_err(e)?;
    let count = |id: i64| -> R<i64> { c.query_row("SELECT COUNT(*) FROM faces WHERE media_id = ?", [id], |r| r.get(0)).map_err(e) };
    let (new_kind, new_state): (String, i64) =
        c.query_row("SELECT kind, faces_state FROM media WHERE id = ?", [new], |r| Ok((r.get(0)?, r.get(1)?))).map_err(e)?;
    if state == 0 || new_state == 1 || count(new)? > 0 {
        return Ok(());
    }
    let same_shape = match (w.zip(h), shape) {
        (Some((w, h)), Some((nw, nh))) if h > 0 && nh > 0 => (w as f64 / h as f64 / (nw as f64 / nh as f64) - 1.0).abs() < 0.02,
        // (A video's size isn't measured here; converting one keeps its shape and its length.)
        _ => kind == "video",
    };
    if count(old)? > 0 && kind == new_kind && same_shape {
        crate::faces::copy_faces(c, old, new)?;
        c.execute(
            "UPDATE media SET (faces_state, faces_model) = (SELECT faces_state, faces_model FROM media WHERE id = ?1) WHERE id = ?2",
            params![old, new],
        )
        .map_err(e)?;
    } else if shown {
        // (One the window can't show counts as looked at, but never was.)
        c.execute("UPDATE media SET faces_state = 2 WHERE id = ?", [new]).map_err(e)?;
    }
    Ok(())
}

/// Everything that points at `old` points at `new`; `old` goes to the trash.
fn point(c: &Connection, old: i64, new: i64, made: bool) -> R<Swap> {
    let mut s = Swap {
        old,
        new,
        made,
        covers: ids(c, "SELECT id FROM folders WHERE cover_media_id = ?", old)?,
        banners: ids(c, "SELECT id FROM folders WHERE banner_media_id = ?", old)?,
        viewable_for: playable::linked_originals(c, old).map_err(e)?,
        links: Vec::new(),
    };
    c.execute("UPDATE folders SET cover_media_id = ?2 WHERE cover_media_id = ?1", params![old, new]).map_err(e)?;
    c.execute("UPDATE folders SET banner_media_id = ?2 WHERE banner_media_id = ?1", params![old, new]).map_err(e)?;
    for id in &s.viewable_for {
        playable::link_copy(c, *id, new).map_err(e)?;
    }
    // Its free copies stay as they are (the old file, kept for them); one of them is the original from now on.
    if let Some(first) = ids(c, "SELECT id FROM media WHERE copy_of = ? AND deleted_at IS NULL ORDER BY id LIMIT 1", old)?.first() {
        s.links = organize::promote(c, old, *first)?.items;
    }
    library::trash_items(c, &[old])?;
    Ok(s)
}

/// Undo a conversion: the originals are back in their places, and what was
/// made goes to the trash. `made`: new items that replaced nothing. Nothing
/// happens at all when an original isn't there any more.
pub fn undo(conn: &Connection, swaps: &[Swap], made: &[i64]) -> R<()> {
    whole(conn, |c| {
        for s in swaps.iter().rev() {
            if !known(c, s.old)? {
                return Err("The original was deleted for good, so the new one stays.".into());
            }
            library::restore_items(c, &[s.old])?;
            for (column, folders) in [("cover_media_id", &s.covers), ("banner_media_id", &s.banners)] {
                for f in folders {
                    // (Not when another one was chosen since.)
                    c.execute(&format!("UPDATE folders SET {column} = ?1 WHERE id = ?2 AND {column} = ?3"), params![s.old, f, s.new]).map_err(e)?;
                }
            }
            for id in &s.viewable_for {
                playable::link_copy(c, *id, s.old).map_err(e)?;
            }
            organize::restore_links(c, &Links { items: s.links.clone() })?;
            if s.made {
                library::trash_items(c, &[s.new])?;
            }
        }
        library::trash_items(c, made)?;
        Ok(())
    })
}

/// Do an undone conversion again: the new items are back and take the places again.
pub fn redo(conn: &Connection, swaps: &[Swap], made: &[i64]) -> R<Vec<Swap>> {
    whole(conn, |c| {
        library::restore_items(c, made)?;
        let mut out = Vec::new();
        for s in swaps {
            if !known(c, s.old)? || !known(c, s.new)? {
                return Err("One of them was deleted for good.".into());
            }
            if s.made {
                library::restore_items(c, &[s.new])?;
            }
            out.push(point(c, s.old, s.new, s.made)?);
        }
        Ok(out)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use vault_core::db;

    fn add(c: &Connection, name: &str, object: &str, folder: i64) -> i64 {
        let ext = crate::import::ext_of(name);
        c.execute(
            "INSERT INTO media(object_id, folder_id, kind, original_name, ext, size, sha256, imported_at, width, height, faces_state) \
             VALUES (?1, ?2, ?3, ?4, ?5, 1, ?1, 1, 400, 300, 0)",
            params![object, folder, crate::import::kind_by_ext(name).unwrap(), name, ext],
        )
        .unwrap();
        c.last_insert_rowid()
    }

    fn one<T: rusqlite::types::FromSql>(c: &Connection, sql: &str, id: i64) -> T {
        c.query_row(sql, [id], |r| r.get(0)).unwrap()
    }

    fn in_trash(c: &Connection, id: i64) -> bool {
        one(c, "SELECT deleted_at IS NOT NULL FROM media WHERE id = ?", id)
    }

    /// A folder with a.png (loved, noted, named, its cover and banner) and the a.jpg made from it.
    fn world() -> (Connection, i64, i64, i64, i64) {
        let c = db::create_empty().unwrap();
        let f = library::create_folder(&c, None, "Trip").unwrap();
        let anna = library::create_folder(&c, None, "Anna").unwrap();
        let old = add(&c, "a.png", "o1", f);
        library::tag_items(&c, &[old], &["sea".into()]).unwrap();
        c.execute("UPDATE media SET favourite = 1, weight = 3, note = 'pier', views = 4, last_viewed_at = 77, faces_state = 1 WHERE id = ?", [old]).unwrap();
        c.execute("INSERT INTO bookmarks(media_id, position_ms, note, created_at) VALUES (?, 1500, 'here', 1)", [old]).unwrap();
        c.execute("INSERT INTO faces(media_id, x, y, w, h, score, descriptor, person_id) VALUES (?1, 0.1, 0.1, 0.2, 0.2, 1, x'00', ?2)", params![old, anna]).unwrap();
        c.execute("UPDATE folders SET cover_media_id = ?1, banner_media_id = ?1, banner_y = 0.3 WHERE id = ?2", params![old, f]).unwrap();
        let new = add(&c, "a.jpg", "o2", f);
        (c, f, anna, old, new)
    }

    #[test]
    fn the_new_one_takes_over_everything_and_undo_puts_it_back() {
        let (c, f, anna, old, new) = world();
        let free = organize::free_copy(&c, &[old], None).unwrap()[0];
        let heic = add(&c, "a.gif", "o3", f);
        playable::link_copy(&c, heic, old).unwrap();
        let s = take(&c, old, new, true, Some((800, 600))).unwrap();
        type Marks = (i64, f64, String, i64, i64, i64);
        let marks: Marks = c
            .query_row("SELECT favourite, weight, note, views, last_viewed_at, faces_state FROM media WHERE id = ?", [new], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
            })
            .unwrap();
        assert_eq!(marks, (1, 3.0, "pier".into(), 4, 77, 1));
        assert_eq!(library::item_tags(&c, new).unwrap().own, vec!["sea".to_string()]);
        assert_eq!(one::<i64>(&c, "SELECT position_ms FROM bookmarks WHERE media_id = ?", new), 1500);
        assert_eq!(one::<i64>(&c, "SELECT person_id FROM faces WHERE media_id = ?", new), anna);
        let places = || -> (i64, i64, f64) {
            c.query_row("SELECT cover_media_id, banner_media_id, banner_y FROM folders WHERE id = ?", [f], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap()
        };
        assert_eq!(places(), (new, new, 0.3));
        assert_eq!(playable::linked_copy(&c, heic).unwrap(), Some(new));
        // The free copy is an original of its own now (its file is still the old one).
        assert_eq!(one::<Option<i64>>(&c, "SELECT copy_of FROM media WHERE id = ?", free), None);
        assert_eq!((in_trash(&c, old), in_trash(&c, new), in_trash(&c, free)), (true, false, false));

        undo(&c, std::slice::from_ref(&s), &[]).unwrap();
        assert_eq!(places(), (old, old, 0.3));
        assert_eq!(playable::linked_copy(&c, heic).unwrap(), Some(old));
        assert_eq!(one::<Option<i64>>(&c, "SELECT copy_of FROM media WHERE id = ?", free), Some(old));
        assert_eq!((in_trash(&c, old), in_trash(&c, new)), (false, true));

        let again = redo(&c, std::slice::from_ref(&s), &[]).unwrap();
        assert_eq!(again, vec![s]);
        assert_eq!((places(), in_trash(&c, old), in_trash(&c, new)), ((new, new, 0.3), true, false));
        assert_eq!(one::<i64>(&c, "SELECT COUNT(*) FROM bookmarks WHERE media_id = ?", new), 1);
    }

    #[test]
    fn undo_never_trashes_the_last_one_or_one_that_was_there_before() {
        let (c, f, _, old, new) = world();
        // The same file was in the folder already: undoing leaves it there.
        let s = take(&c, old, new, false, None).unwrap();
        undo(&c, &[s], &[]).unwrap();
        assert_eq!((in_trash(&c, old), in_trash(&c, new)), (false, false));
        // The original is gone for good: the new one stays, and so does everything else.
        let s = take(&c, old, new, true, None).unwrap();
        let extra = add(&c, "b.jpg", "o4", f);
        library::delete_forever(&c, &[old]).unwrap();
        assert!(undo(&c, &[s], &[extra]).is_err());
        assert_eq!((in_trash(&c, new), in_trash(&c, extra)), (false, false));
        // One that replaced nothing: into the trash, and back.
        undo(&c, &[], &[extra]).unwrap();
        assert!(in_trash(&c, extra));
        redo(&c, &[], &[extra]).unwrap();
        assert!(!in_trash(&c, extra));
    }

    #[test]
    fn a_cover_chosen_since_stays_and_other_shapes_are_looked_at_again() {
        let (c, f, _, old, new) = world();
        let s = take(&c, old, new, true, Some((300, 300))).unwrap();
        // Another shape: the boxes don't fit, so faces are looked for again.
        assert_eq!(one::<i64>(&c, "SELECT COUNT(*) FROM faces WHERE media_id = ?", new), 0);
        assert_eq!(one::<i64>(&c, "SELECT faces_state FROM media WHERE id = ?", new), 2);
        let mine = add(&c, "c.jpg", "o5", f);
        c.execute("UPDATE folders SET cover_media_id = ?1 WHERE id = ?2", params![mine, f]).unwrap();
        undo(&c, &[s], &[]).unwrap();
        assert_eq!(one::<i64>(&c, "SELECT cover_media_id FROM folders WHERE id = ?", f), mine);
        // A video goes on where it was left off; a picture has no such place.
        let (va, vb, still) = (add(&c, "v.webm", "o6", f), add(&c, "v.mp4", "o7", f), add(&c, "v.gif", "o8", f));
        c.execute("UPDATE media SET resume_ms = 9000 WHERE id = ?", [va]).unwrap();
        take(&c, va, vb, true, None).unwrap();
        assert_eq!(one::<Option<i64>>(&c, "SELECT resume_ms FROM media WHERE id = ?", vb), Some(9000));
        take(&c, vb, still, true, None).unwrap();
        assert_eq!(one::<Option<i64>>(&c, "SELECT resume_ms FROM media WHERE id = ?", still), None);
    }
}
