//! The library's Filter button: which of a page's items are shown. Every
//! choice is a condition in the page's own query (library.rs `query_items`),
//! so the window only ever gets the items that match.

use rusqlite::{Connection, types::Value};
use serde::Deserialize;

use crate::library::{self, R};
use crate::util::sql_err as e;

/// From (that one too), up to (that one not any more). None: no limit on that side.
pub type Span = (Option<i64>, Option<i64>);

/// What was chosen; nothing chosen (the default) shows everything.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Narrow {
    /// Any of these kinds ("image", "gif", "video", "text", "pdf", "audio", "file").
    pub kinds: Vec<String>,
    /// Only favourites, or only the others.
    pub favourite: Option<bool>,
    /// No tag of its own and none from its folders.
    pub untagged: bool,
    /// Has a note.
    pub noted: bool,
    /// Opened before (`views`), or never.
    pub opened: Option<bool>,
    /// "upright", "sideways" or "square" (sides at most 5% apart).
    pub shape: Option<String>,
    /// "never" (0), "less" (under 1), "usual" (1) or "more".
    pub weight: Option<String>,
    /// Bytes.
    pub size: Span,
    /// How long it plays (ms); things that don't play never match.
    pub length: Span,
    /// The item's date (seconds): taken, else the file's, else added.
    pub taken: Span,
}

const KINDS: [&str; 7] = ["image", "gif", "video", "text", "pdf", "audio", "file"];
/// The date a page sorts by (the same as `Item::taken_at`).
const DATE: &str = "COALESCE(NULLIF(m.taken_at, 0), NULLIF(m.file_mtime, 0), m.imported_at)";

impl Narrow {
    /// Adds the conditions (on `media m`) and their arguments.
    pub fn add_to(&self, conn: &Connection, wh: &mut Vec<String>, args: &mut Vec<Value>) -> R<()> {
        // (Only names from the list go into the SQL text.)
        let kinds: Vec<String> = KINDS.iter().filter(|k| self.kinds.iter().any(|x| x == *k)).map(|k| format!("'{k}'")).collect();
        if !kinds.is_empty() {
            wh.push(format!("m.kind IN ({})", kinds.join(", ")));
        }
        match self.favourite {
            Some(true) => wh.push("m.favourite = 1".into()),
            Some(false) => wh.push("m.favourite = 0".into()),
            None => {}
        }
        if self.untagged {
            wh.push("NOT EXISTS (SELECT 1 FROM media_tags mt WHERE mt.media_id = m.id)".into());
            let tagged = tagged_folders(conn)?;
            if !tagged.is_empty() {
                wh.push(format!("IFNULL(m.folder_id, -1) NOT IN ({})", crate::util::id_list(&tagged)));
            }
        }
        if self.noted {
            wh.push("IFNULL(m.note, '') <> ''".into());
        }
        match self.opened {
            Some(true) => wh.push("m.views > 0".into()),
            Some(false) => wh.push("m.views = 0".into()),
            None => {}
        }
        const SQUARE: &str = "ABS(m.width - m.height) * 20 <= MAX(m.width, m.height)";
        match self.shape.as_deref() {
            Some("square") => wh.push(format!("m.width > 0 AND m.height > 0 AND {SQUARE}")),
            Some("upright") => wh.push(format!("m.width > 0 AND m.height > m.width AND NOT ({SQUARE})")),
            Some("sideways") => wh.push(format!("m.height > 0 AND m.width > m.height AND NOT ({SQUARE})")),
            _ => {}
        }
        match self.weight.as_deref() {
            Some("never") => wh.push("m.weight <= 0".into()),
            Some("less") => wh.push("m.weight > 0 AND m.weight < 1".into()),
            Some("usual") => wh.push("m.weight = 1".into()),
            Some("more") => wh.push("m.weight > 1".into()),
            _ => {}
        }
        for (what, (from, to)) in [("m.size", self.size), ("m.duration_ms", self.length), (DATE, self.taken)] {
            if let Some(v) = from {
                wh.push(format!("{what} >= ?"));
                args.push(Value::Integer(v));
            }
            if let Some(v) = to {
                wh.push(format!("{what} < ?"));
                args.push(Value::Integer(v));
            }
        }
        // (A song whose length isn't known yet has none, not 0 seconds.)
        if self.length != (None, None) {
            wh.push("m.duration_ms > 0".into());
        }
        Ok(())
    }
}

/// Folders whose tag counts for what is in them: their own tag, or one of a folder around them.
fn tagged_folders(conn: &Connection) -> R<Vec<i64>> {
    let own: Vec<i64> = conn
        .prepare("SELECT DISTINCT folder_id FROM folder_tags")
        .map_err(e)?
        .query_map([], |r| r.get(0))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    if own.is_empty() {
        return Ok(own);
    }
    library::descendants(conn, &own)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{ItemFilter, count_items, create_folder, query_items, tag_folder, tag_items, trash_items};
    use rusqlite::params;
    use vault_core::db;

    /// Adds an item; `more` sets further columns ("weight = 3, views = 2").
    fn add(c: &Connection, folder: Option<i64>, kind: &str, more: &str) -> i64 {
        c.execute(
            "INSERT INTO media(object_id, folder_id, kind, original_name, ext, size, sha256, imported_at) \
             VALUES (lower(hex(randomblob(16))), ?1, ?2, 'x', 'x', 1000, 'h', 5000)",
            params![folder, kind],
        )
        .unwrap();
        let id = c.last_insert_rowid();
        if !more.is_empty() {
            c.execute(&format!("UPDATE media SET {more} WHERE id = {id}"), []).unwrap();
        }
        id
    }

    fn ids(c: &Connection, n: Narrow) -> Vec<i64> {
        of(c, ItemFilter { narrow: n, ..Default::default() })
    }

    fn of(c: &Connection, f: ItemFilter) -> Vec<i64> {
        let mut v: Vec<i64> = query_items(c, &f).unwrap().iter().map(|i| i.id).collect();
        v.sort_unstable();
        assert_eq!(count_items(c, &f).unwrap(), v.len() as i64, "the count agrees: {f:?}");
        v
    }

    #[test]
    fn each_choice_shows_what_it_says() {
        let c = db::create_empty().unwrap();
        let a = add(&c, None, "image", "favourite = 1, views = 2, width = 600, height = 800, weight = 0, taken_at = 100");
        let b = add(&c, None, "image", "width = 800, height = 600, weight = 0.5, size = 2000000, file_mtime = 200, taken_at = 0");
        let v = add(&c, None, "video", "width = 1000, height = 980, weight = 3, duration_ms = 45000, note = 'hi'");
        let s = add(&c, None, "audio", "duration_ms = 200000, views = 1");
        let z = add(&c, None, "file", "size = 999999, duration_ms = 0");
        let one = |f: fn(&mut Narrow)| {
            let mut n = Narrow::default();
            f(&mut n);
            assert_ne!(n, Narrow::default());
            ids(&c, n)
        };
        assert_eq!(ids(&c, Narrow::default()), [a, b, v, s, z]);
        assert_eq!(one(|n| n.kinds = vec!["video".into(), "file".into()]), [v, z]);
        assert_eq!(one(|n| n.kinds = vec!["audio".into(), "x') OR ('1".into()]), [s]);
        assert_eq!(one(|n| n.favourite = Some(true)), [a]);
        assert_eq!(one(|n| n.favourite = Some(false)), [b, v, s, z]);
        assert_eq!(one(|n| n.opened = Some(false)), [b, v, z]);
        assert_eq!(one(|n| n.opened = Some(true)), [a, s]);
        assert_eq!(one(|n| n.noted = true), [v]);
        assert_eq!(one(|n| n.shape = Some("upright".into())), [a]);
        assert_eq!(one(|n| n.shape = Some("sideways".into())), [b]);
        assert_eq!(one(|n| n.shape = Some("square".into())), [v]);
        assert_eq!(one(|n| n.weight = Some("never".into())), [a]);
        assert_eq!(one(|n| n.weight = Some("less".into())), [b]);
        assert_eq!(one(|n| n.weight = Some("usual".into())), [s, z]);
        assert_eq!(one(|n| n.weight = Some("more".into())), [v]);
        assert_eq!(one(|n| n.size = (Some(999_999), Some(2_000_000))), [z], "from is in, to is not");
        assert_eq!(one(|n| n.size = (None, Some(999_999))), [a, v, s]);
        assert_eq!(one(|n| n.length = (None, Some(60_000))), [v], "what has no length isn't short");
        assert_eq!(one(|n| n.length = (Some(60_000), None)), [s]);
        assert_eq!(one(|n| n.taken = (None, Some(5000))), [a, b], "the file's date when there is none taken");
        assert_eq!(one(|n| n.taken = (Some(5000), None)), [v, s, z], "else when it was added");
        // Several together: all of them.
        assert_eq!(one(|n| (n.opened, n.favourite) = (Some(false), Some(false))), [b, v, z]);
        assert_eq!(one(|n| (n.opened, n.weight) = (Some(false), Some("more".into()))), [v]);
    }

    #[test]
    fn untagged_counts_the_tags_of_the_folders_around_it() {
        let c = db::create_empty().unwrap();
        let trips = create_folder(&c, None, "Trips").unwrap();
        let y2019 = create_folder(&c, Some(trips), "2019").unwrap();
        let other = create_folder(&c, None, "Other").unwrap();
        let [top, inside, plain, own] = [None, Some(y2019), Some(other), Some(other)].map(|f| add(&c, f, "image", ""));
        let untagged = || Narrow { untagged: true, ..Default::default() };
        assert_eq!(ids(&c, untagged()), [top, inside, plain, own]);
        tag_items(&c, &[own], &["sea".into()]).unwrap();
        tag_folder(&c, trips, &["travel".into()]).unwrap();
        assert_eq!(ids(&c, untagged()), [top, plain]);
    }

    #[test]
    fn goes_together_with_the_page_it_is_on() {
        let c = db::create_empty().unwrap();
        let trips = create_folder(&c, None, "Trips").unwrap();
        let y2019 = create_folder(&c, Some(trips), "2019").unwrap();
        let a = add(&c, Some(trips), "video", "original_name = 'Sea one'");
        let b = add(&c, Some(y2019), "video", "original_name = 'Sea two'");
        add(&c, Some(y2019), "image", "original_name = 'Sea three'");
        let gone = add(&c, Some(trips), "video", "original_name = 'Sea four'");
        add(&c, None, "video", "original_name = 'Sea five'");
        trash_items(&c, &[gone]).unwrap();
        let videos = || Narrow { kinds: vec!["video".into()], ..Default::default() };
        assert_eq!(of(&c, ItemFilter { folder: Some(Some(trips)), narrow: videos(), ..Default::default() }), [a]);
        // A search inside this folder (and its subfolders).
        let within = |narrow: Narrow| ItemFilter { folder: Some(Some(trips)), recursive: true, names: vec!["SEA".into()], narrow, ..Default::default() };
        assert_eq!(of(&c, within(videos())), [a, b]);
        assert_eq!(of(&c, within(Narrow::default())).len(), 3);
        // Only among these (pages with an order of their own).
        assert_eq!(of(&c, ItemFilter { ids: Some(vec![b, gone, 777]), narrow: videos(), ..Default::default() }), [b]);
        assert_eq!(of(&c, ItemFilter { ids: Some(vec![]), ..Default::default() }), [0i64; 0]);
    }

    #[test]
    fn comes_from_the_window_as_it_writes_it() {
        let n: Narrow = serde_json::from_str(r#"{"kinds":["gif"],"favourite":false,"size":[1000000,null],"length":[null,30000],"shape":"upright","newer":1}"#).unwrap();
        let want = Narrow { kinds: vec!["gif".into()], favourite: Some(false), size: (Some(1_000_000), None), length: (None, Some(30_000)), shape: Some("upright".into()), ..Default::default() };
        assert_eq!(n, want);
        assert_eq!(serde_json::from_str::<ItemFilter>("{}").unwrap().narrow, Narrow::default());
    }
}
