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

fn open_copy(bytes: Zeroizing<Vec<u8>>) -> std::result::Result<(Connection, usize, Option<i64>), Refused> {
    let from = saved_version(&bytes).filter(|v| *v < SCHEMA_VERSION);
    match db::deserialize(&bytes) {
        Ok(conn) => Ok((conn, bytes.len(), from)),
        // Made by a newer version, or the upgrade failed: an older copy would
        // only hide that (and lose what is newer).
        Err(e @ Error::UnsupportedVersion(_)) => Err(Refused::Stop(e)),
        Err(e) if is_sound(&bytes) => Err(Refused::Stop(e)),
        Err(e) => Err(Refused::Damaged(e)),
    }
}

/// Open the library. A copy that is damaged, by its seal or inside, is passed
/// over for the newest backup that isn't. With the vault open for writing, a
/// copy that passed is also kept as a backup, before anything (an upgrade!)
/// is saved over it.
pub fn open_library(v: &Vault) -> Result<OpenLibrary> {
    let found = v.load_db_with(open_copy)?;
    let (conn, bytes, upgraded_from) = found.value;
    let kept = v.back_up_checked(upgraded_from.is_some());
    let index = v.adopt_library(&conn, false)?;
    Ok(OpenLibrary { conn, bytes, upgraded_from, backup: found.backup, why: found.why, kept, index })
}
