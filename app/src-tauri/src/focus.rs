//! What the window is showing (the open folder and the items on screen), so
//! background work (thumbnails, fingerprints, faces; the
//! native analysis pass and the window's own loops) does those first.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Focus {
    /// The open folder (None = the top level).
    pub folder: Option<i64>,
    /// Whether a folder is open at all (search results, People: only `ids`).
    pub in_folder: bool,
    /// Items on screen.
    pub ids: Vec<i64>,
}

/// At most this many items on screen are put first.
const MAX_IDS: usize = 400;

/// The ORDER BY start for what is shown now, made once when it changes (not
/// at every query), so queries using it keep the same text and stay prepared.
static ORDER: Mutex<String> = Mutex::new(String::new());
/// The same for "is it on screen" alone ("" = nothing is).
static SCREEN: Mutex<String> = Mutex::new(String::new());
/// Counts the changes: work that waits looks again at what is needed first.
static CHANGES: AtomicU64 = AtomicU64::new(0);

pub fn set(f: Option<Focus>) {
    let f = f.map(|mut f| {
        f.ids.truncate(MAX_IDS);
        f
    });
    let screen = f.as_ref().filter(|f| !f.ids.is_empty()).map(|f| format!("id IN ({})", crate::util::id_list(&f.ids))).unwrap_or_default();
    let order = order_for(f.as_ref());
    *SCREEN.lock().unwrap_or_else(|x| x.into_inner()) = screen;
    let mut kept = ORDER.lock().unwrap_or_else(|x| x.into_inner());
    if *kept != order {
        *kept = order;
        CHANGES.fetch_add(1, Ordering::SeqCst);
    }
}

/// SQL: the item is on screen now (None: no items are).
pub fn on_screen() -> Option<String> {
    let s = SCREEN.lock().unwrap_or_else(|x| x.into_inner()).clone();
    (!s.is_empty()).then_some(s)
}

/// How often what is shown has changed (compare two answers).
pub fn changes() -> u64 {
    CHANGES.load(Ordering::SeqCst)
}

/// The start of an ORDER BY over media rows ("…, " or nothing): items on
/// screen first, then the rest of the open folder. The queues it orders
/// read only the items waiting (partial indexes), and with their LIMIT
/// SQLite keeps just the first few while reading, so this stays quick.
pub fn order() -> String {
    ORDER.lock().unwrap_or_else(|x| x.into_inner()).clone()
}

pub fn order_for(f: Option<&Focus>) -> String {
    let Some(f) = f else { return String::new() };
    let mut parts = Vec::new();
    if !f.ids.is_empty() {
        // Only numbers go into the SQL.
        let list = f.ids.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",");
        parts.push(format!("WHEN id IN ({list}) THEN 0"));
    }
    if f.in_folder {
        parts.push(format!("WHEN IFNULL(folder_id, 0) = {} THEN 1", f.folder.unwrap_or(0)));
    }
    if parts.is_empty() {
        return String::new();
    }
    format!("CASE {} ELSE 2 END, ", parts.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn items_on_screen_then_the_folder_come_first() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE media(id INTEGER PRIMARY KEY, folder_id INTEGER); \
             INSERT INTO media VALUES (1, NULL), (2, 5), (3, 5), (4, 7), (5, NULL), (6, 7);",
        )
        .unwrap();
        let ids = |f: Option<&Focus>| -> Vec<i64> {
            c.prepare(&format!("SELECT id FROM media ORDER BY {}id DESC", order_for(f)))
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        assert_eq!(ids(None), vec![6, 5, 4, 3, 2, 1]);
        let f = Focus { folder: Some(5), in_folder: true, ids: vec![4] };
        assert_eq!(ids(Some(&f)), vec![4, 3, 2, 6, 5, 1]);
        let top = Focus { folder: None, in_folder: true, ids: vec![] };
        assert_eq!(ids(Some(&top)), vec![5, 1, 6, 4, 3, 2]);
        let search = Focus { folder: None, in_folder: false, ids: vec![2, 6] };
        assert_eq!(ids(Some(&search)), vec![6, 2, 5, 4, 3, 1]);
        assert_eq!(order_for(Some(&Focus::default())), "");
    }
}
