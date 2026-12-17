//! Opening the library of an unlocked vault: the newest copy that decrypts
//! *and* is sound inside, upgraded to the current schema, with the pack index
//! loaded and compared with the pack files.

use std::path::PathBuf;

use rusqlite::MAIN_DB;
use zeroize::Zeroizing;

use crate::db::{self, Connection, SCHEMA_VERSION};
use crate::error::{Error, Result};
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
    /// Whether the library as it was opened was kept as a backup (see [`Vault::back_up_checked`]).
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
    let Ok(mut c) = Connection::open_in_memory() else { return false };
    c.deserialize_read_exact(MAIN_DB, bytes, bytes.len(), true).is_ok()
        && c.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0)).is_ok_and(|r| r == "ok")
}

fn open_copy(bytes: Zeroizing<Vec<u8>>, upgrading: &dyn Fn(usize)) -> std::result::Result<(Connection, usize, Option<i64>), Refused> {
    let from = saved_version(&bytes).filter(|v| *v < SCHEMA_VERSION);
    let size = bytes.len();
    let conn = match db::load(&bytes) {
        Ok(conn) => conn,
        // Made by a newer version, or there is too little memory: an older
        // copy would only hide that (and lose what is newer).
        Err(e @ Error::UnsupportedVersion(_)) => return Err(Refused::Stop(e)),
        Err(e) if is_sound(&bytes) => return Err(Refused::Stop(e)),
        Err(e) => return Err(Refused::Damaged(e)),
    };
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
/// copy that passed is also kept as a backup, before anything (an upgrade!)
/// is saved over it.
pub fn open_library(v: &Vault) -> Result<OpenLibrary> {
    open_library_with(v, &|_| {})
}

/// Like [`open_library`]; `upgrading` is told (with the size in bytes) when
/// the library is one of an older build and is upgraded now. With many faces
/// in it that can take some seconds.
pub fn open_library_with(v: &Vault, upgrading: &dyn Fn(usize)) -> Result<OpenLibrary> {
    let found = v.load_db_with(|b| open_copy(b, upgrading))?;
    let (conn, bytes, upgraded_from) = found.value;
    let kept = v.back_up_checked(upgraded_from.is_some());
    let index = v.adopt_library(&conn, false)?;
    Ok(OpenLibrary { conn, bytes, upgraded_from, backup: found.backup, why: found.why, kept, index })
}
