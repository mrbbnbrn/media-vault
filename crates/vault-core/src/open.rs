//! Opening the library of an unlocked vault: the newest copy that decrypts
//! *and* is sound inside, upgraded to the current schema, with the pack index
//! loaded and compared with the pack files.

use std::path::PathBuf;

use rusqlite::MAIN_DB;
use zeroize::Zeroizing;

use crate::db::{self, Connection, SCHEMA_VERSION};
use crate::error::{Error, Result};
use crate::known;
use crate::pack::IndexCheck;
use crate::vault::{BackupMade, Refused, Vault};

pub struct OpenLibrary {
    pub conn: Connection,
    /// Its size as saved.
    pub bytes: usize,
    /// The schema it was saved with, when this build has a newer one (it is upgraded now).
    pub upgraded_from: Option<i64>,
    /// The backup that was used, because the library file itself is damaged.
    pub backup: Option<PathBuf>,
    /// What was wrong with the library file then.
    pub why: Option<String>,
    /// Whether the library as it was opened was kept as a backup (see
    /// [`Vault::back_up_checked`] and, after an upgrade, [`Vault::keep_before_upgrade`]).
    pub kept: BackupMade,
    /// Whether library and pack files fit together.
    pub index: IndexCheck,
}

/// The schema version a library was saved with (bytes 60..64 of an SQLite file).
fn saved_version(bytes: &[u8]) -> Option<i64> {
    Some(u32::from_be_bytes(bytes.get(60..64)?.try_into().ok()?) as i64)
}

/// The library is sound as it was saved (so if it can't be opened, upgrading it is what failed).
pub fn is_sound(bytes: &[u8]) -> bool {
    sound(bytes).unwrap_or(false)
}

/// None: there is too little memory to tell.
fn sound(bytes: &[u8]) -> Option<bool> {
    let look = || -> Result<bool> {
        let mut c = Connection::open_in_memory()?;
        c.deserialize_read_exact(MAIN_DB, bytes, bytes.len(), true)?;
        Ok(c.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))? == "ok")
    };
    match look() {
        Ok(good) => Some(good),
        Err(e) if e.is_out_of_memory() => None,
        Err(_) => Some(false),
    }
}

/// What a library copy that can't be loaded means. Made by a newer version,
/// or too little memory: an older copy would only hide that (and lose what is
/// newer), and the good one would be put aside as damaged.
fn refused(e: Error, sound: impl FnOnce() -> Option<bool>) -> Refused {
    if matches!(e, Error::UnsupportedVersion(_)) || e.is_out_of_memory() || sound() != Some(false) {
        Refused::Stop(e)
    } else {
        Refused::Damaged(e)
    }
}

fn open_copy(bytes: Zeroizing<Vec<u8>>, upgrading: &dyn Fn(usize)) -> std::result::Result<(Connection, usize, Option<i64>), Refused> {
    let from = saved_version(&bytes).filter(|v| *v < SCHEMA_VERSION);
    let size = bytes.len();
    let conn = db::load(&bytes).map_err(|e| refused(e, || sound(&bytes)))?;
    // Loaded: what was read from the file isn't needed next to it any more (an upgrade needs the room).
    drop(bytes);
    if from.is_some() {
        upgrading(size);
    }
    // It is sound, so an upgrade that fails is no reason to go back to an older copy either.
    let conn = db::upgrade(conn).map_err(Refused::Stop)?;
    Ok((conn, size, from))
}

/// Open the library. A copy that is damaged, by its seal or inside, is passed
/// over for the newest backup that isn't. With the vault open for writing, a
/// copy that passed is also kept as a backup, before anything is saved over
/// it. When it was upgraded, nothing is saved until that copy is there.
pub fn open_library(v: &Vault) -> Result<OpenLibrary> {
    open_library_with(v, &|_| {})
}

/// Like [`open_library`]; `upgrading` is told (with the size in bytes) when
/// the library is one of an older build and is upgraded now. With many faces
/// in it that can take some seconds.
pub fn open_library_with(v: &Vault, upgrading: &dyn Fn(usize)) -> Result<OpenLibrary> {
    let found = v.load_db_with(|b| open_copy(b, upgrading))?;
    let (conn, bytes, upgraded_from) = found.value;
    // (A new backup may push out old ones: not the ones this library says to keep.)
    v.hold_backups(known::held_backups(&conn));
    let kept = if upgraded_from.is_some() { v.keep_before_upgrade(found.backup.as_deref(), db::size(&conn)) } else { v.back_up_checked() };
    let index = v.adopt_library(&conn, false)?;
    Ok(OpenLibrary { conn, bytes, upgraded_from, backup: found.backup, why: found.why, kept, index })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_damage_is_a_reason_for_an_older_copy() {
        let stops = |e: Error, sound: Option<bool>| matches!(refused(e, || sound), Refused::Stop(_));
        let sqlite = |code: i32| Error::Db(rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(code), None));
        let broken = || Error::Corrupt("database check failed: …".into());
        assert!(!stops(broken(), Some(false)));
        assert!(!stops(sqlite(rusqlite::ffi::SQLITE_CORRUPT), Some(false)));
        assert!(stops(broken(), Some(true)), "it is fine after all");
        assert!(stops(broken(), None), "too little memory to tell");
        assert!(stops(sqlite(rusqlite::ffi::SQLITE_NOMEM), Some(false)));
        assert!(stops(Error::UnsupportedVersion(99), Some(false)));
        assert_eq!(sound(b"not a library at all, but long enough to look at"), Some(false));
        assert_eq!(sound(&db::serialize(&db::create_empty().unwrap()).unwrap()), Some(true));
    }
}
