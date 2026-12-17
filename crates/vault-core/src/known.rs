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
//! Kept in the library's `settings` table (key `packs:known`).

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::pack::Location;
use crate::stream::ObjectKind;

const KEY: &str = "packs:known";

/// The highest pack of each kind, and where that pack ended.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownPacks {
    pub media: (u32, u64),
    pub thumbs: (u32, u64),
    /// Entries of the index whose object is in none of the packs, looked for
    /// and not found (so the next unlock doesn't look for them again).
    #[serde(default)]
    pub lost: usize,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_what_the_library_had_seen() {
        let at = |kind, pack, offset| Location { kind, pack, offset, len: 10 };
        let k = KnownPacks { media: (3, 1000), thumbs: (1, 50), lost: 0 };
        assert!(k.covers(&at(ObjectKind::Media, 2, 999_999)));
        assert!(k.covers(&at(ObjectKind::Media, 3, 999)));
        assert!(!k.covers(&at(ObjectKind::Media, 3, 1000)));
        assert!(!k.covers(&at(ObjectKind::Media, 4, 44)));
        assert!(!k.covers(&at(ObjectKind::Thumbnail, 2, 44)));
        assert!(KnownPacks { media: (3, 1001), thumbs: (1, 50), lost: 0 }.beyond(&k, ObjectKind::Media));
        assert!(!KnownPacks { media: (3, 1001), thumbs: (1, 50), lost: 0 }.beyond(&k, ObjectKind::Thumbnail));
        assert!(!KnownPacks { media: (2, 9999), thumbs: (1, 50), lost: 0 }.beyond(&k, ObjectKind::Media));
    }

    #[test]
    fn is_kept_in_the_library_and_written_only_when_it_changes() {
        let c = crate::db::create_empty().unwrap();
        assert_eq!(load(&c), None);
        let k = KnownPacks { media: (3, 1000), thumbs: (1, 50), lost: 0 };
        store(&c, &k).unwrap();
        assert_eq!(load(&c), Some(k));
        let before = c.total_changes();
        store(&c, &k).unwrap();
        assert_eq!(c.total_changes(), before, "the same again writes nothing");
    }
}
