//! How far a saved library had seen the pack files.
//!
//! Each save notes the highest pack of each kind and how long it was. When
//! the vault is opened again, anything in the packs beyond that place was
//! stored *after* this library was saved: a save that never happened (a
//! crash), or a library older than the vault's files (a backup was used, or
//! an old copy of meta.db.enc was put back). Objects there that the library
//! doesn't list are files it has never heard of, not files it deleted, so
//! reclaiming space must never throw them away.
//!
//! Kept in the library's `settings` table (key `packs:known`). Also there:
//! library backups that stay for a while whatever their age (`backups:held`).

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::pack::Location;
use crate::stream::ObjectKind;

const KEY: &str = "packs:known";

/// The highest pack of each kind, and where that pack ended.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownPacks {
    pub media: (u32, u64),
    pub thumbs: (u32, u64),
    /// Entries of the index whose object is in none of the packs, looked for
    /// and not found (so the next unlock doesn't look for them again).
    #[serde(default)]
    pub lost: usize,
    /// Packs (kind, number) that were damaged part way before this library
    /// knew all they hold: there may be files behind the damage it has never
    /// heard of, so these packs are never deleted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub doubtful: Vec<(u8, u32)>,
}

impl KnownPacks {
    pub fn of(&self, kind: ObjectKind) -> (u32, u64) {
        if kind == ObjectKind::Media { self.media } else { self.thumbs }
    }

    pub fn set(&mut self, kind: ObjectKind, end: (u32, u64)) {
        if kind == ObjectKind::Media {
            self.media = end;
        } else {
            self.thumbs = end;
        }
    }

    /// Whether this place was already written when the library was saved
    /// (packs are only ever added to at the end of the newest one).
    pub fn covers(&self, l: &Location) -> bool {
        let (n, end) = self.of(l.kind);
        l.pack < n || (l.pack == n && l.offset < end)
    }

    /// Whether `self` goes further than `seen` for this kind.
    pub fn beyond(&self, seen: &KnownPacks, kind: ObjectKind) -> bool {
        self.of(kind) > seen.of(kind)
    }
}

/// What this library had seen (None: saved by a build that didn't note it).
pub fn load(conn: &Connection) -> Option<KnownPacks> {
    let v: Option<String> = conn.query_row("SELECT value FROM settings WHERE key = ?", [KEY], |r| r.get(0)).optional().ok()?;
    serde_json::from_str(&v?).ok()
}

/// Note how far the packs go (written only when it changed).
pub fn store(conn: &Connection, k: &KnownPacks) -> Result<()> {
    let v = serde_json::to_string(k)?;
    conn.execute(
        "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value WHERE value <> excluded.value",
        rusqlite::params![KEY, v],
    )?;
    Ok(())
}

const HELD_KEY: &str = "backups:held";

/// Library backups (when they were made, in milliseconds) that stay until a
/// time (ms) whatever their age: the library as it was before another one took its place.
pub fn held_backups(conn: &Connection) -> Vec<(u64, u64)> {
    let v: Option<String> = conn.query_row("SELECT value FROM settings WHERE key = ?", [HELD_KEY], |r| r.get(0)).optional().ok().flatten();
    v.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default()
}

pub fn hold_backups(conn: &Connection, held: &[(u64, u64)]) -> Result<()> {
    conn.execute(
        "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        rusqlite::params![HELD_KEY, serde_json::to_string(held)?],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_what_the_library_had_seen() {
        let at = |kind, pack, offset| Location { kind, pack, offset, len: 10 };
        let k = KnownPacks { media: (3, 1000), thumbs: (1, 50), ..Default::default() };
        assert!(k.covers(&at(ObjectKind::Media, 2, 999_999)));
        assert!(k.covers(&at(ObjectKind::Media, 3, 999)));
        assert!(!k.covers(&at(ObjectKind::Media, 3, 1000)));
        assert!(!k.covers(&at(ObjectKind::Media, 4, 44)));
        assert!(!k.covers(&at(ObjectKind::Thumbnail, 2, 44)));
        assert!(KnownPacks { media: (3, 1001), thumbs: (1, 50), ..Default::default() }.beyond(&k, ObjectKind::Media));
        assert!(!KnownPacks { media: (3, 1001), thumbs: (1, 50), ..Default::default() }.beyond(&k, ObjectKind::Thumbnail));
        assert!(!KnownPacks { media: (2, 9999), thumbs: (1, 50), ..Default::default() }.beyond(&k, ObjectKind::Media));
    }

    #[test]
    fn is_kept_in_the_library_and_written_only_when_it_changes() {
        let c = crate::db::create_empty().unwrap();
        assert_eq!(load(&c), None);
        let k = KnownPacks { media: (3, 1000), thumbs: (1, 50), ..Default::default() };
        store(&c, &k).unwrap();
        assert_eq!(load(&c).as_ref(), Some(&k));
        let before = c.total_changes();
        store(&c, &k).unwrap();
        assert_eq!(c.total_changes(), before, "the same again writes nothing");
        // What a build that knew less wrote can be read.
        c.execute("UPDATE settings SET value = '{\"media\":[3,1000],\"thumbs\":[1,50]}' WHERE key = ?", [KEY]).unwrap();
        assert_eq!(load(&c).as_ref(), Some(&k));
        let k = KnownPacks { doubtful: vec![(1, 2)], ..k };
        store(&c, &k).unwrap();
        assert_eq!(load(&c).as_ref(), Some(&k));
    }

    #[test]
    fn held_backups_are_kept_in_the_library() {
        let c = crate::db::create_empty().unwrap();
        assert!(held_backups(&c).is_empty());
        hold_backups(&c, &[(5, 10)]).unwrap();
        hold_backups(&c, &[(5, 10), (6, 11)]).unwrap();
        assert_eq!(held_backups(&c), [(5, 10), (6, 11)]);
    }
}
