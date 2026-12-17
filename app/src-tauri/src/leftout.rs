//! "Leave out of the river, picks and memories": folders whose things never
//! come up by themselves (the discovery river, Today's pick, Memories, Random
//! journey and the slot machine), their subfolders included. This module alone
//! decides it; those features ask here. Opening such a folder, searching, or
//! starting a slideshow or the river from it shows everything as always.
//!
//! Kept in the library's own table `left_out` (vault-core db.rs), so a folder
//! deleted for good takes its entry along.

use std::collections::HashSet;

use rusqlite::{Connection, params};

use crate::library::{self, R};
use crate::util::{sql_err as e, whole};

/// The folders it was chosen for (not their subfolders).
pub fn chosen(conn: &Connection) -> R<HashSet<i64>> {
    conn.prepare("SELECT folder_id FROM left_out")
        .map_err(e)?
        .query_map([], |r| r.get(0))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)
}

/// Leave these folders out, or let them come up again.
pub fn set(conn: &Connection, folders: &[i64], out: bool) -> R<()> {
    whole(conn, |c| {
        for f in folders {
            let sql = if out {
                "INSERT OR IGNORE INTO left_out(folder_id) SELECT id FROM folders WHERE id = ?"
            } else {
                "DELETE FROM left_out WHERE folder_id = ?"
            };
            c.execute(sql, params![f]).map_err(e)?;
        }
        Ok(())
    })
}

/// Every folder that stays out, subfolders included. `asked`: the folders (or
/// person folders) you picked yourself, for example to start the river from:
/// what is in them shows, except folders further in that are left out.
pub fn hidden(conn: &Connection, asked: &[i64]) -> R<Vec<i64>> {
    let chosen: Vec<i64> = chosen(conn)?.into_iter().collect();
    if chosen.is_empty() {
        return Ok(Vec::new());
    }
    let kids = library::children(conn)?;
    let mut all = library::below(&kids, &chosen);
    if !asked.is_empty() {
        let inside: HashSet<i64> = library::below(&kids, asked).into_iter().collect();
        let further: Vec<i64> = chosen.into_iter().filter(|f| inside.contains(f) && !asked.contains(f)).collect();
        let again: HashSet<i64> = library::below(&kids, &further).into_iter().collect();
        all.retain(|f| !inside.contains(f) || again.contains(f));
    }
    all.sort_unstable();
    Ok(all)
}

/// " AND IFNULL(<column>, -1) NOT IN (…)" for a query on items: without what
/// is in those folders (empty when there are none).
pub fn sql(conn: &Connection, column: &str, asked: &[i64]) -> R<String> {
    let list = hidden(conn, asked)?;
    if list.is_empty() {
        return Ok(String::new());
    }
    Ok(format!(" AND IFNULL({column}, -1) NOT IN ({})", crate::util::id_list(&list)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{ItemFilter, all_folders, create_folder, delete_folder_forever, query_items, trash_folder};
    use crate::{extras, riverfaces};
    use vault_core::db;

    fn add(c: &Connection, folder: Option<i64>) -> i64 {
        c.execute(
            "INSERT INTO media(object_id, thumb_object_id, folder_id, kind, original_name, ext, size, sha256, imported_at, width, height) \
             VALUES (lower(hex(randomblob(16))), 'thumb', ?, 'image', 'x.jpg', 'jpg', 10, 'h', 0, 800, 600)",
            [folder],
        )
        .unwrap();
        c.last_insert_rowid()
    }

    fn face(c: &Connection, media: i64, person: i64) {
        c.execute(
            "INSERT INTO faces(media_id, frame_ms, x, y, w, h, score, descriptor, person_id) VALUES (?1, 0, 0.1, 0.2, 0.1, 0.25, 0.9, x'00', ?2)",
            [media, person],
        )
        .unwrap();
    }

    /// Photos > Trips > 2019, Photos > Papers > Bills, Ann (a person); one picture in each, one at the top.
    struct Lib {
        c: Connection,
        photos: i64,
        trips: i64,
        papers: i64,
        bills: i64,
        ann: i64,
        /// In Photos, Trips, Trips > 2019, Papers, Bills, Ann, and at the top level.
        pics: [i64; 7],
    }

    fn lib() -> Lib {
        let c = db::create_empty().unwrap();
        let photos = create_folder(&c, None, "Photos").unwrap();
        let trips = create_folder(&c, Some(photos), "Trips").unwrap();
        let y2019 = create_folder(&c, Some(trips), "2019").unwrap();
        let papers = create_folder(&c, Some(photos), "Papers").unwrap();
        let bills = create_folder(&c, Some(papers), "Bills").unwrap();
        let ann = create_folder(&c, None, "Ann").unwrap();
        let pics = [Some(photos), Some(trips), Some(y2019), Some(papers), Some(bills), Some(ann), None].map(|f| add(&c, f));
        Lib { c, photos, trips, papers, bills, ann, pics }
    }

    fn up(l: &Lib, f: ItemFilter) -> Vec<i64> {
        let mut v: Vec<i64> = query_items(&l.c, &ItemFilter { surprise: true, ..f }).unwrap().iter().map(|i| i.id).collect();
        v.sort_unstable();
        v
    }

    #[test]
    fn subfolders_stay_out_too_until_you_ask_for_the_folder_itself() {
        let l = lib();
        let [top, trip, y2019, paper, bill, ann, loose] = l.pics;
        let all = ItemFilter::default;
        assert_eq!(up(&l, all()).len(), 7);
        set(&l.c, &[l.papers], true).unwrap();
        assert_eq!(up(&l, all()), [top, trip, y2019, ann, loose]);
        // Without `surprise` (an ordinary page) nothing is missing.
        assert_eq!(query_items(&l.c, &all()).unwrap().len(), 7);
        let from = |id: i64| ItemFilter { folder: Some(Some(id)), recursive: true, ..Default::default() };
        assert_eq!(up(&l, from(l.photos)), [top, trip, y2019], "the river of the folder around it");
        assert_eq!(up(&l, from(l.papers)), [paper, bill], "asked for itself");
        assert_eq!(up(&l, from(l.bills)), [bill], "or for a folder in it");
        // One further in that is left out on its own stays out.
        set(&l.c, &[l.bills], true).unwrap();
        assert_eq!(up(&l, from(l.papers)), [paper]);
        set(&l.c, &[l.papers, l.bills], false).unwrap();
        assert_eq!(up(&l, all()).len(), 7);
    }

    #[test]
    fn picks_and_journeys_never_go_there() {
        let l = lib();
        set(&l.c, &[l.photos, l.ann], true).unwrap();
        let loose = l.pics[6];
        for day in 0..60 {
            assert_eq!(extras::todays_pick(&l.c, day).unwrap().unwrap().id, loose);
            assert_eq!(extras::random_journey(&l.c).unwrap().unwrap().item, loose);
        }
        l.c.execute("DELETE FROM media WHERE id = ?", [loose]).unwrap();
        assert!(extras::todays_pick(&l.c, 1).unwrap().is_none());
        assert_eq!(extras::random_journey(&l.c).unwrap(), None);
    }

    #[test]
    fn the_slot_machine_deals_from_there_only_when_started_there() {
        let l = lib();
        let [top, trip, y2019, paper, bill, ann, loose] = l.pics;
        set(&l.c, &[l.papers], true).unwrap();
        let dealt = |folder: Option<i64>| {
            let mut v: Vec<i64> = crate::slots::slot_data(&l.c, folder).unwrap().items.iter().map(|i| i.id).collect();
            v.sort_unstable();
            v
        };
        assert_eq!(dealt(None), [top, trip, y2019, ann, loose]);
        assert_eq!(dealt(Some(l.photos)), [top, trip, y2019]);
        assert_eq!(dealt(Some(l.papers)), [paper, bill]);
    }

    #[test]
    fn a_person_left_out_has_no_bubbles_unless_chosen() {
        let l = lib();
        let bob = create_folder(&l.c, None, "Bob").unwrap();
        let [top, _, _, paper, _, ann, _] = l.pics;
        face(&l.c, ann, l.ann);
        face(&l.c, top, l.ann);
        face(&l.c, top, bob);
        face(&l.c, paper, bob);
        set(&l.c, &[l.papers, l.ann], true).unwrap();
        let of = |people: &[i64]| riverfaces::list(&l.c, people).unwrap().iter().map(|f| (f.media, f.person)).collect::<Vec<_>>();
        assert_eq!(of(&[]), [(top, bob)]);
        assert_eq!(of(&[l.ann]), [(ann, l.ann), (top, l.ann)]);
        assert_eq!(of(&[bob]), [(top, bob)], "never out of a folder left out");
    }

    #[test]
    fn cards_say_where_it_was_set_and_a_deleted_folder_takes_it_along() {
        let l = lib();
        set(&l.c, &[l.papers, l.papers, 9999], true).unwrap();
        let at = |id: i64| all_folders(&l.c).unwrap().into_iter().find(|f| f.id == id).unwrap().left_out;
        assert_eq!([l.photos, l.papers, l.bills, l.trips].map(at), [None, Some(l.papers), Some(l.papers), None]);
        set(&l.c, &[l.bills], true).unwrap();
        assert_eq!(at(l.bills), Some(l.bills), "its own comes first");
        // SQLite gives a number out again once the newest folder is gone for good: the new one starts clean.
        let last = create_folder(&l.c, None, "Last").unwrap();
        set(&l.c, &[last], true).unwrap();
        trash_folder(&l.c, last).unwrap();
        delete_folder_forever(&l.c, last).unwrap();
        assert_eq!(create_folder(&l.c, None, "New").unwrap(), last);
        assert_eq!(at(last), None);
    }
}
