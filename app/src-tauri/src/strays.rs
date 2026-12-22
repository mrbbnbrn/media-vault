//! Originals in the vault that no item points to: what was being added when
//! the app was closed the hard way, or what came after the library backup
//! that was put back. They are never deleted by themselves. The window says
//! how many there are and offers to put them in a folder "Recovered".
//!
//! Also what an older library needs so it does no harm: its trash isn't
//! emptied for a while (it doesn't know what was taken out again since).

use std::collections::HashSet;
use std::io::Read;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tauri::State;
use vault_core::{ObjectId, ObjectKind};

use crate::session::{Session, log_error};
use crate::util::sql_err as e;
use crate::{Shared, blocking, diaglog, import, library, rotate, sess, storage};

/// The folder they are put in.
const FOLDER: &str = "Recovered";
/// How many there were when "Leave them" was pressed (told again when there are more).
const LEFT_KEY: &str = "strays:left";
/// How many items without their file were told about.
const TOLD_KEY: &str = "strays:missing_told";
/// Until when the trash isn't emptied by itself (seconds since 1970).
const HOLD_KEY: &str = "trash:hold_until";
/// The time the trash goes by (seconds since 1970), see [`note_clock`].
const CLOCK_KEY: &str = "trash:clock";
/// How far that time follows the clock from one unlock to the next.
const CLOCK_STEP: i64 = 10 * 86_400;

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Strays {
    /// Originals no item points to, and their size.
    pub count: usize,
    pub bytes: u64,
    /// Items (not in the trash) whose original isn't in the vault any more.
    pub missing: usize,
    /// Worth saying now (found after a crash, or after an older library was used).
    pub tell: bool,
}

/// Names of files an older library doesn't know (written when it is put
/// back, from the library before it).
fn names_table(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS stray_files(object_id TEXT PRIMARY KEY, name TEXT NOT NULL, kind TEXT NOT NULL, \
         folder TEXT, taken_at INTEGER, file_mtime INTEGER)",
    )
    .map_err(e)
}

/// `back` takes the place of `now`: remember the names of the files only `now` knows.
pub fn keep_names(now: &Connection, back: &Connection) -> Result<(), String> {
    names_table(back)?;
    let known: HashSet<String> = back
        .prepare("SELECT DISTINCT object_id FROM media")
        .map_err(e)?
        .query_map([], |r| r.get(0))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    let mut from = now
        .prepare(
            "SELECT m.object_id, m.original_name, m.kind, f.name, m.taken_at, m.file_mtime FROM media m \
             LEFT JOIN folders f ON f.id = m.folder_id ORDER BY m.id",
        )
        .map_err(e)?;
    let mut to = back
        .prepare("INSERT OR IGNORE INTO stray_files(object_id, name, kind, folder, taken_at, file_mtime) VALUES (?1, ?2, ?3, ?4, ?5, ?6)")
        .map_err(e)?;
    let mut rows = from.query([]).map_err(e)?;
    while let Some(r) = rows.next().map_err(e)? {
        let id: String = r.get(0).map_err(e)?;
        if known.contains(&id) {
            continue;
        }
        let (name, kind, folder): (String, String, Option<String>) = (r.get(1).map_err(e)?, r.get(2).map_err(e)?, r.get(3).map_err(e)?);
        let (taken, mtime): (Option<i64>, Option<i64>) = (r.get(4).map_err(e)?, r.get(5).map_err(e)?);
        to.execute(params![id, name, kind, folder, taken, mtime]).map_err(e)?;
    }
    // (What an earlier library left behind and isn't known here either.)
    if now.query_row("SELECT 1 FROM sqlite_master WHERE name = 'stray_files'", [], |_| Ok(())).is_ok() {
        let mut st = now.prepare("SELECT object_id, name, kind, folder, taken_at, file_mtime FROM stray_files").map_err(e)?;
        let mut rows = st.query([]).map_err(e)?;
        while let Some(r) = rows.next().map_err(e)? {
            let (id, name, kind): (String, String, String) = (r.get(0).map_err(e)?, r.get(1).map_err(e)?, r.get(2).map_err(e)?);
            let (folder, taken, mtime): (Option<String>, Option<i64>, Option<i64>) = (r.get(3).map_err(e)?, r.get(4).map_err(e)?, r.get(5).map_err(e)?);
            to.execute(params![id, name, kind, folder, taken, mtime]).map_err(e)?;
        }
    }
    Ok(())
}

/// An older library is used from now on: nothing leaves its trash by itself
/// for as long as things normally stay there. What was taken out of the
/// trash after that copy was made would otherwise be deleted for good.
pub fn hold_trash(conn: &Connection) {
    let until = library::now_secs() + library::TRASH_DAYS * 86_400;
    let _ = conn.execute(
        "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![HOLD_KEY, until.to_string()],
    );
}

pub fn trash_is_held(conn: &Connection) -> bool {
    setting(conn, HOLD_KEY).is_some_and(|until| library::now_secs() < until)
}

/// The PC's clock may have jumped far ahead since the vault was last open (a
/// wrong date after its battery died, another system on the same PC): the
/// trash must not be emptied for that. So the time it goes by only moves on
/// by [`CLOCK_STEP`] at each unlock. When the vault wasn't open for weeks,
/// its trash just stays a little longer. Called before anything is saved.
fn note_clock(s: &Session) {
    let now = library::now_secs();
    let file = s.vault().root().join(vault_core::vault::DB_FILE);
    let db = s.db();
    let last = setting(&db, CLOCK_KEY).or_else(|| {
        // Not noted yet: when the library was last saved.
        let t = std::fs::metadata(file).ok()?.modified().ok()?;
        Some(t.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64)
    });
    let time = now.min(last.unwrap_or(now).saturating_add(CLOCK_STEP));
    let mut noted = false;
    // (Once a day is enough.)
    if setting(&db, CLOCK_KEY).is_none_or(|t| (time - t).abs() >= 86_400) {
        crate::util::quietly(&db, |c| set_number(c, CLOCK_KEY, time));
        noted = true;
    }
    // Held by a clock that was ahead: not for longer than it is meant to be.
    let longest = now + library::TRASH_DAYS * 86_400;
    if setting(&db, HOLD_KEY).is_some_and(|until| until > longest + 86_400) {
        crate::util::quietly(&db, |c| set_number(c, HOLD_KEY, longest));
        noted = true;
    }
    drop(db);
    if noted {
        s.mark_dirty_soft();
    }
}

/// What was put in the trash before this (ms) goes for good: as
/// `library::purge_cutoff`, by the time from [`note_clock`].
pub fn purge_cutoff(conn: &Connection) -> i64 {
    let cutoff = library::purge_cutoff();
    setting(conn, CLOCK_KEY).map_or(cutoff, |t| cutoff.min((t + 86_400 - library::TRASH_DAYS * 86_400) * 1000))
}

fn set_number(conn: &Connection, key: &str, value: i64) {
    let _ = conn.execute(
        "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value.to_string()],
    );
}

fn setting(conn: &Connection, key: &str) -> Option<i64> {
    let v: Option<String> = conn.query_row("SELECT value FROM settings WHERE key = ?", [key], |r| r.get(0)).optional().ok().flatten();
    v?.parse().ok()
}

/// The originals in the vault no item points to (not the ones that are on
/// their way in or out right now, nor those that are only left in its list).
pub fn unused(s: &Session) -> Result<Vec<ObjectId>, String> {
    // The files first: one stored after this line has no row yet, and isn't in this list.
    let all = s.vault().list_objects(ObjectKind::Media).map_err(|x| x.to_string())?;
    if all.is_empty() {
        return Ok(Vec::new());
    }
    let used: HashSet<String> = {
        let db = s.db();
        let mut used: HashSet<String> = db
            .prepare("SELECT DISTINCT object_id FROM media")
            .map_err(e)?
            .query_map([], |r| r.get(0))
            .map_err(e)?
            .collect::<rusqlite::Result<_>>()
            .map_err(e)?;
        // Kept for undoing a rotation: the app removes these itself, when it can tell that they aren't needed.
        let kept = rotate::retired(&db)?.media;
        if !kept.is_empty() && !rotate::may_be_needed(s, &db)? {
            used.extend(kept);
        }
        used
    };
    let v = s.vault();
    let sizes = v.packs().sizes().map_err(|x| x.to_string())?;
    Ok(all
        .into_iter()
        .filter(|id| !used.contains(&id.to_hex()) && !v.is_stored_now(id) && !s.is_retired(id) && v.has_original(id, &sizes))
        .collect())
}

/// Count them (and the items whose original is gone).
pub fn look(s: &Session) -> Result<Strays, String> {
    let ids = unused(s)?;
    let bytes = {
        let v = s.vault();
        ids.iter().filter_map(|id| v.object_location(ObjectKind::Media, id)).map(|(_, _, len)| len).sum()
    };
    let missing = storage::missing_originals(s, &|| s.is_closed())?.len();
    let left = setting(&s.db(), LEFT_KEY).unwrap_or(0).max(0) as usize;
    let tell = s.tell_strays.load(Ordering::SeqCst) && (ids.len() > left || missing > 0);
    Ok(Strays { count: ids.len(), bytes, missing, tell })
}

/// Right after unlocking, in the background: when library and pack files
/// don't fit together, they are compared, and what was found is told.
/// Until this is done no space can be reclaimed.
pub fn after_unlock(s: &Arc<Session>) {
    note_clock(s);
    let older = s.index.older || s.restored_from_backup.is_some();
    if older {
        hold_trash(&s.db());
        s.mark_dirty_own();
    }
    if vault_core::known::load(&s.db()).is_none() {
        // A library from before this was noted: noted with a save soon, so a
        // crash while the first files are added leaves nothing unnoticed.
        s.mark_dirty_own();
    }
    match storage::mend(s) {
        Ok(m) => {
            // What came from the phone just before a crash gets its place back by itself.
            crate::transfer::bring_back(s);
            let strangers = m.is_some_and(|m| m.strangers > 0);
            if strangers && !older {
                // A crash, or an older library nothing else gives away: to be on
                // the safe side, what is in its trash stays for now as well.
                hold_trash(&s.db());
                s.mark_dirty_own();
            }
            if older || strangers {
                tell(s);
            }
        }
        Err(x) if s.is_closed() => drop(x),
        Err(x) => diaglog::note(&format!("the pack files couldn't be compared with the library: {x}")),
    }
}

/// Look, and tell the window when there is something to tell.
pub fn tell(s: &Session) {
    s.tell_strays.store(true, Ordering::SeqCst);
    if let Err(x) = crate::once::mend(s) {
        diaglog::note(&format!("items whose file is gone couldn't be helped: {x}"));
    }
    match look(s) {
        Ok(found) => {
            if found.count > 0 || found.missing > 0 {
                diaglog::note(&format!(
                    "files without an item: {} ({}); items whose file is gone: {}",
                    found.count,
                    diaglog::mb(found.bytes),
                    found.missing
                ));
            }
            if found.missing > 0 {
                set_number(&s.db(), TOLD_KEY, found.missing as i64); // (see `tell_missing`)
                s.mark_dirty_soft();
            }
            if found.tell {
                crate::closing::tell("strays-found", found);
            }
        }
        Err(x) => diaglog::note(&format!("files without an item couldn't be counted: {x}")),
    }
}

/// The type of a file from its first bytes: its usual extension.
fn sniff(head: &[u8]) -> &'static str {
    let at = |i: usize, b: &[u8]| head.len() >= i + b.len() && &head[i..i + b.len()] == b;
    if at(0, b"\xFF\xD8\xFF") {
        "jpg"
    } else if at(0, b"\x89PNG\r\n\x1A\n") {
        "png"
    } else if at(0, b"GIF8") {
        "gif"
    } else if at(0, b"RIFF") && at(8, b"WEBP") {
        "webp"
    } else if at(0, b"RIFF") && at(8, b"AVI ") {
        "avi"
    } else if at(0, b"RIFF") && at(8, b"WAVE") {
        "wav"
    } else if at(4, b"ftyp") {
        match head.get(8..12).unwrap_or_default() {
            b"avif" | b"avis" => "avif",
            b"heic" | b"heix" | b"hevc" | b"mif1" | b"msf1" | b"heim" | b"heis" => "heic",
            b"qt  " => "mov",
            b"M4A " | b"M4B " => "m4a",
            _ => "mp4",
        }
    } else if at(0, b"\x1A\x45\xDF\xA3") {
        if head.windows(4).take(64).any(|w| w == b"webm") { "webm" } else { "mkv" }
    } else if at(0, b"BM") {
        "bmp"
    } else if at(0, b"%PDF") {
        "pdf"
    } else if at(0, b"ID3") || (head.len() > 1 && head[0] == 0xFF && head[1] & 0xE6 == 0xE2) {
        "mp3"
    } else if at(0, b"fLaC") {
        "flac"
    } else if at(0, b"OggS") {
        "ogg"
    } else if at(0, b"PK\x03\x04") {
        "zip"
    } else if at(0, b"7z\xBC\xAF\x27\x1C") {
        "7z"
    } else {
        "bin"
    }
}

/// Giving space back by itself stops as long as items miss their file: said
/// once in the window (with the button that helps), again only when there are more.
pub fn tell_missing(s: &Session) {
    let Ok(missing) = storage::missing_originals(s, &|| s.is_closed()) else { return };
    let missing = missing.len() as i64;
    let told = setting(&s.db(), TOLD_KEY).unwrap_or(0);
    if missing != told {
        set_number(&s.db(), TOLD_KEY, missing);
        s.mark_dirty_soft();
    }
    if missing > told {
        tell(s);
    }
}

/// Enough of a file to tell its type and the date in a picture.
const HEAD: usize = 256 * 1024;

/// Put every original no item points to in the folder "Recovered", with its
/// old name where one is known, and there in a folder named like its old one. Every byte is read once (so a damaged one
/// isn't offered as fine). Returns how many came back, and how many are damaged.
pub fn recover(s: &Session, cancel: &AtomicBool, progress: &mut dyn FnMut(usize, usize)) -> Result<(usize, usize), String> {
    put_in_folder(s, unused(s)?, cancel, progress)
}

/// These originals, taken from the second copy, get items in "Recovered"
/// (those no item points to). Returns how many.
pub fn bring_back(s: &Session, ids: &[ObjectId]) -> Result<usize, String> {
    let ids = {
        let db = s.db();
        let mut used = db.prepare("SELECT 1 FROM media WHERE object_id = ?").map_err(e)?;
        let mut out = Vec::new();
        for id in ids {
            if !used.exists([id.to_hex()]).map_err(e)? && !s.is_retired(id) {
                out.push(*id);
            }
        }
        out
    };
    Ok(put_in_folder(s, ids, &AtomicBool::new(false), &mut |_, _| {})?.0)
}

fn put_in_folder(s: &Session, ids: Vec<ObjectId>, cancel: &AtomicBool, progress: &mut dyn FnMut(usize, usize)) -> Result<(usize, usize), String> {
    let stop = || cancel.load(Ordering::SeqCst) || s.is_closed();
    if ids.is_empty() {
        return Ok((0, 0));
    }
    let folder = {
        let db = s.db();
        names_table(&db)?;
        library::get_or_create_folder(&db, None, FOLDER)?
    };
    let (mut back, mut damaged) = (0, 0);
    let total = ids.len();
    for (i, id) in ids.into_iter().enumerate() {
        if stop() {
            break;
        }
        match read_whole(s, &id, &stop) {
            Ok(Some((size, sha, head))) => {
                add_row(s, folder, &id, size, &sha, &head, back + 1)?;
                s.mark_dirty();
                back += 1;
            }
            Ok(None) => break, // stopped
            Err(vault_core::Error::Io(x)) if x.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("The vault's drive stopped answering ({x}). {back} files are back; try again later for the rest."));
            }
            Err(x) => {
                diaglog::note(&format!("recovering files without an item: one can't be read: {}", log_error(&x)));
                damaged += 1;
            }
        }
        progress(i + 1, total);
    }
    s.save()?;
    Ok((back, damaged))
}

/// Size, SHA-256 and the first bytes. None: stopped.
pub(crate) fn read_whole(s: &Session, id: &ObjectId, stop: &dyn Fn() -> bool) -> vault_core::Result<Option<(u64, String, Vec<u8>)>> {
    let mut r = s.vault().open_object(ObjectKind::Media, id)?;
    r.check_length()?;
    let (mut sha, mut head, mut size) = (Sha256::new(), Vec::new(), 0u64);
    let mut buf = vec![0u8; 1 << 20];
    loop {
        if stop() {
            return Ok(None);
        }
        // (Its seals are checked as it is read.)
        let n = r.read(&mut buf).map_err(vault_core::stream::damaged_or_unreadable)?;
        if n == 0 {
            return Ok(Some((size, hex::encode(sha.finalize()), head)));
        }
        sha.update(&buf[..n]);
        head.extend_from_slice(&buf[..n.min(HEAD.saturating_sub(head.len()))]);
        size += n as u64;
    }
}

fn add_row(s: &Session, folder: i64, id: &ObjectId, size: u64, sha: &str, head: &[u8], n: usize) -> Result<(), String> {
    type Known = (String, String, Option<i64>, Option<i64>, Option<String>);
    let db = s.db();
    let object = id.to_hex();
    let known: Option<Known> = db
        .query_row("SELECT name, kind, taken_at, file_mtime, folder FROM stray_files WHERE object_id = ?", [&object], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
        .optional()
        .map_err(e)?;
    let (name, kind, taken, mtime, was_in) = known.map(|(name, kind, taken, mtime, was_in)| {
        // (An older library may have noted the camera's clock for it; without a file date it came from the phone.)
        let taken = taken.map(|t| if mtime.is_some() { crate::meta::noted_date(&import::ext_of(&name), head, t) } else { t });
        (name, kind, taken, mtime, was_in)
    }).unwrap_or_else(|| {
        let name = format!("Recovered {n:04}.{}", sniff(head));
        let kind = if sniff(head) == "webp" && import::is_animated_webp(head) { "gif" } else { import::stored_kind(&name) };
        let taken = crate::meta::media_date::<std::io::Cursor<&[u8]>>(&import::ext_of(&name), head, None);
        (name, kind.to_string(), taken, None, None)
    });
    // (A name no folder can have any more: then not in one.)
    let folder = was_in.and_then(|f| library::get_or_create_folder(&db, Some(folder), &f).ok()).unwrap_or(folder);
    db.execute(
        "INSERT INTO media(object_id, folder_id, kind, original_name, ext, size, sha256, imported_at, taken_at, file_mtime, thumb_object_id) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![object, folder, kind, name, import::ext_of(&name), size as i64, sha, library::now_secs(), taken, mtime, import::first_thumb(&kind)],
    )
    .map_err(e)?;
    db.execute("DELETE FROM stray_files WHERE object_id = ?", [&object]).map_err(e)?;
    Ok(())
}

/// Items whose original isn't in the vault any more go to the trash (asked
/// for in the window). Nothing is deleted.
pub fn missing_to_trash(s: &Session) -> Result<usize, String> {
    let ids: Vec<i64> = storage::missing_originals(s, &|| s.is_closed())?.into_iter().map(|m| m.0).collect();
    for part in ids.chunks(500) {
        library::trash_items(&s.db(), part)?;
    }
    if !ids.is_empty() {
        s.mark_dirty();
        s.save()?;
    }
    Ok(ids.len())
}

// ---- commands ------------------------------------------------------------------------------

#[tauri::command]
pub async fn strays_info(state: State<'_, Shared>) -> Result<Strays, String> {
    let s = sess(&state)?;
    blocking(move || look(&s)).await
}

/// "Leave them": not told again until there are more.
#[tauri::command]
pub async fn strays_leave(state: State<'_, Shared>) -> Result<(), String> {
    let s = sess(&state)?;
    blocking(move || {
        let n = unused(&s)?.len();
        s.tell_strays.store(false, Ordering::SeqCst);
        s.db()
            .execute(
                "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![LEFT_KEY, n.to_string()],
            )
            .map_err(e)?;
        s.mark_dirty();
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{import, session};
    use vault_core::KdfParams;

    fn names(s: &Session, folder: &str) -> Vec<String> {
        s.db()
            .prepare("SELECT m.original_name FROM media m JOIN folders f ON f.id = m.folder_id WHERE f.name = ? AND m.deleted_at IS NULL ORDER BY m.original_name")
            .unwrap()
            .query_map([folder], |r| r.get(0))
            .unwrap()
            .map(|x| x.unwrap())
            .collect()
    }

    #[test]
    fn files_being_added_when_the_app_died_are_found_and_put_in_recovered() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", KdfParams::TEST_ONLY).unwrap();
        let root = s.vault().root().to_path_buf();
        import::add_bytes(&s, None, "saved.jpg", &[1u8; 9000]).unwrap();
        s.save().unwrap();
        let mut lost = b"\xFF\xD8\xFF\xE0".to_vec();
        lost.resize(5000, 7);
        import::add_bytes(&s, None, "lost.jpg", &lost).unwrap();
        // On their way in: never counted as left behind.
        assert!(unused(&s).unwrap().is_empty());
        drop(s); // the app died before the save

        let s = Arc::new(session::unlock(root.to_str().unwrap(), "long enough pw").unwrap());
        assert!(s.vault().packs().needs_mending());
        after_unlock(&s);
        let found = look(&s).unwrap();
        assert_eq!((found.count, found.missing, found.tell), (1, 0, true));
        assert_eq!(recover(&s, &AtomicBool::new(false), &mut |_, _| {}).unwrap(), (1, 0));
        assert_eq!(names(&s, FOLDER), ["Recovered 0001.jpg"]);
        assert_eq!(look(&s).unwrap().count, 0);
        let (hex, kind, sha): (String, String, String) =
            s.db().query_row("SELECT object_id, kind, sha256 FROM media WHERE original_name LIKE 'Recovered%'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!(kind, "image");
        assert_eq!(sha, hex::encode(Sha256::digest(&lost)));
        assert_eq!(s.vault().read_object(ObjectKind::Media, &ObjectId::from_hex(&hex).unwrap()).unwrap()[..], lost[..]);
        // Nothing to look for at the next unlock.
        drop(s);
        let s = session::unlock(root.to_str().unwrap(), "long enough pw").unwrap();
        assert!(!s.index.needs_mending, "{:?}", s.index);
    }

    #[test]
    fn recovered_files_are_in_folders_named_like_their_old_ones_and_damaged_ones_are_told_apart() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", KdfParams::TEST_ONLY).unwrap();
        s.save().unwrap();
        let before = vault_core::db::deserialize(&vault_core::db::serialize(&s.db()).unwrap()).unwrap();
        let trip = library::create_folder(&s.db(), None, "Trip").unwrap();
        for (i, folder) in [Some(trip), Some(trip), None, Some(trip)].into_iter().enumerate() {
            import::add_bytes(&s, folder, &format!("{i}.jpg"), &vec![i as u8 + 1; 9000]).unwrap();
        }
        keep_names(&s.db(), &before).unwrap();
        let ids = s.vault().list_objects(ObjectKind::Media).unwrap();
        let bad: String = s.db().query_row("SELECT object_id FROM media WHERE original_name = '3.jpg'", [], |r| r.get(0)).unwrap();
        let (path, at, len) = s.vault().object_location(ObjectKind::Media, &ObjectId::from_hex(&bad).unwrap()).unwrap();
        let mut raw = std::fs::read(&path).unwrap();
        raw[(at + len / 2) as usize] ^= 1;
        std::fs::write(&path, raw).unwrap();
        // The library from before is used again: it knows the files' names, not the files.
        keep_names(&before, &s.db()).unwrap();
        s.db().execute_batch("DELETE FROM media; DELETE FROM folders;").unwrap();
        assert_eq!(put_in_folder(&s, ids, &AtomicBool::new(false), &mut |_, _| {}).unwrap(), (3, 1), "the damaged one is damage, not a drive that is gone");
        assert_eq!(names(&s, "Trip"), ["0.jpg", "1.jpg"]);
        assert_eq!(names(&s, FOLDER), ["2.jpg"]);
        let top: i64 = s.db().query_row("SELECT COUNT(*) FROM folders WHERE parent_id IS NULL", [], |r| r.get(0)).unwrap();
        assert_eq!(top, 1, "Trip is inside Recovered");
    }

    #[test]
    fn missing_files_are_told_once_and_again_when_there_are_more() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", KdfParams::TEST_ONLY).unwrap();
        for i in 0..3u8 {
            import::add_bytes(&s, None, &format!("{i}.jpg"), &[i + 1; 9000]).unwrap();
        }
        let told = || s.tell_strays.swap(false, Ordering::SeqCst);
        tell_missing(&s);
        assert!(!told());
        let lose = |name: &str| s.db().execute("UPDATE media SET object_id = lower(hex(randomblob(16))) WHERE original_name = ?", [name]).unwrap();
        lose("0.jpg");
        tell_missing(&s);
        assert!(told());
        tell_missing(&s);
        assert!(!told(), "once");
        lose("1.jpg");
        tell_missing(&s);
        assert!(told());
        missing_to_trash(&s).unwrap();
        tell_missing(&s);
        lose("2.jpg");
        tell_missing(&s);
        assert!(told(), "after it was settled, a new one is news");
    }

    fn open(root: &std::path::Path) -> Arc<Session> {
        let s = Arc::new(session::unlock(root.to_str().unwrap(), "long enough pw").unwrap());
        after_unlock(&s);
        s
    }

    /// The app dies right after something was deleted for good, or the save
    /// of that fails at first: it is gone all the same, and not offered again.
    #[test]
    fn what_was_deleted_for_good_is_not_offered_after_a_crash() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", KdfParams::TEST_ONLY).unwrap();
        let root = s.vault().root().to_path_buf();
        for i in 0..4u8 {
            import::add_bytes(&s, None, &format!("{i}.jpg"), &[i + 1; 9000]).unwrap();
        }
        s.save().unwrap();
        let delete = |s: &Session, name: &str| {
            let id: i64 = s.db().query_row("SELECT id FROM media WHERE original_name = ?", [name], |r| r.get(0)).unwrap();
            library::trash_items(&s.db(), &[id]).unwrap();
            crate::cmd_library::delete_for_good(s, |c| library::delete_forever(c, &[id]))
        };
        delete(&s, "0.jpg").unwrap();
        drop(s); // the app died

        let s = open(&root);
        assert_eq!(s.vault().list_objects(ObjectKind::Media).unwrap().len(), 3);
        assert_eq!(look(&s).unwrap().count, 0);
        let in_the_way = root.join("meta.db.enc.tmp");
        std::fs::create_dir(&in_the_way).unwrap();
        assert!(delete(&s, "1.jpg").is_err());
        assert_eq!(s.vault().list_objects(ObjectKind::Media).unwrap().len(), 3, "the library on the drive still lists it");
        assert_eq!(look(&s).unwrap().count, 0);
        std::fs::remove_dir(&in_the_way).unwrap();
        s.save().unwrap();
        drop(s);

        let s = open(&root);
        assert_eq!(s.vault().list_objects(ObjectKind::Media).unwrap().len(), 2);
        assert_eq!(look(&s).unwrap().count, 0);
    }

    #[test]
    fn a_crash_during_the_first_import_of_a_new_vault_is_noticed() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", KdfParams::TEST_ONLY).unwrap();
        let root = s.vault().root().to_path_buf();
        import::add_bytes(&s, None, "a.jpg", &[1; 9000]).unwrap();
        drop(s); // the app died before the first save
        assert_eq!(look(&open(&root)).unwrap().count, 1);
    }

    /// The library knows a place for a file that isn't there any more, and
    /// no item: there is nothing to offer.
    #[test]
    fn what_is_not_in_the_vault_any_more_is_not_offered() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", KdfParams::TEST_ONLY).unwrap();
        let root = s.vault().root().to_path_buf();
        let ms = s.vault().back_up_now().unwrap();
        import::add_bytes(&s, None, "a.jpg", &[1; 9000]).unwrap();
        s.save().unwrap();
        drop(s);
        for f in std::fs::read_dir(root.join("packs")).unwrap().flatten() {
            std::fs::remove_file(f.path()).unwrap();
        }
        let s = open(&root);
        assert_eq!(look(&s).unwrap().missing, 1);
        // The library from before it was added.
        let name = crate::restore::list(&s).unwrap().into_iter().find(|b| b.at_ms == ms).unwrap().name;
        crate::restore::restore(&s, &name).unwrap();
        let found = look(&s).unwrap();
        assert_eq!((found.count, found.missing), (0, 0));
    }

    /// A library that hasn't seen all of the packs may be an older one, also
    /// when nothing else says so: nothing leaves its trash by itself.
    #[test]
    fn a_library_that_is_behind_the_packs_keeps_its_trash() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", KdfParams::TEST_ONLY).unwrap();
        let root = s.vault().root().to_path_buf();
        let id = import::add_bytes(&s, None, "a.jpg", &[1; 9000]).unwrap();
        library::trash_items(&s.db(), &[id]).unwrap();
        s.db().execute("UPDATE media SET deleted_at = 1000", []).unwrap();
        s.save().unwrap();
        let old = std::fs::read(root.join("meta.db.enc")).unwrap();
        library::restore_items(&s.db(), &[id]).unwrap();
        import::add_bytes(&s, None, "b.jpg", &[2; 9000]).unwrap();
        s.save().unwrap();
        drop(s);
        // Put back by something that gives it today's date.
        std::fs::write(root.join("meta.db.enc"), old).unwrap();
        let s = open(&root);
        assert!(!s.index.older);
        assert!(!crate::cmd_library::purge_old_trash(&s).unwrap());
        assert_eq!(s.vault().list_objects(ObjectKind::Media).unwrap().len(), 2);
    }

    /// The clock jumps ahead by a year (seen from the vault: it was last open a year ago).
    #[test]
    fn a_clock_that_jumped_ahead_does_not_empty_the_trash() {
        const DAY: i64 = 86_400;
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", KdfParams::TEST_ONLY).unwrap();
        let s = Arc::new(s);
        let now = library::now_secs();
        let id = import::add_bytes(&s, None, "a.jpg", &[1; 9000]).unwrap();
        library::trash_items(&s.db(), &[id]).unwrap();
        let trashed = |days: i64| s.db().execute("UPDATE media SET deleted_at = ?", [(now - days * DAY) * 1000]).unwrap();
        // Put there the day before the vault was last open.
        trashed(366);
        set_number(&s.db(), CLOCK_KEY, now - 365 * DAY);
        after_unlock(&s);
        assert!(!crate::cmd_library::purge_old_trash(&s).unwrap(), "one day old, not a year");
        assert_eq!(setting(&s.db(), CLOCK_KEY), Some(now - 355 * DAY));
        // The clock is right again: it goes by that at once.
        set_number(&s.db(), CLOCK_KEY, now + 365 * DAY);
        set_number(&s.db(), HOLD_KEY, now + 395 * DAY);
        trashed(29);
        note_clock(&s);
        assert!((now..=now + 60).contains(&setting(&s.db(), CLOCK_KEY).unwrap()));
        assert!(setting(&s.db(), HOLD_KEY).unwrap() <= now + 60 + library::TRASH_DAYS * DAY, "nor held for a year");
        s.db().execute("DELETE FROM settings WHERE key = ?", [HOLD_KEY]).unwrap();
        assert!(!crate::cmd_library::purge_old_trash(&s).unwrap());
        // Day by day it goes when its time has come.
        set_number(&s.db(), CLOCK_KEY, now - 3 * DAY);
        trashed(31);
        note_clock(&s);
        assert!(crate::cmd_library::purge_old_trash(&s).unwrap());
        // Nothing noted yet: when the library was saved last counts.
        s.save().unwrap();
        s.db().execute("DELETE FROM settings WHERE key = ?", [CLOCK_KEY]).unwrap();
        let file = std::fs::OpenOptions::new().write(true).open(s.vault().root().join("meta.db.enc")).unwrap();
        file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(100 * 86_400)).unwrap();
        note_clock(&s);
        let noted = setting(&s.db(), CLOCK_KEY).unwrap();
        assert!((noted - (now - 90 * DAY)).abs() < 120, "{}", noted - now);
    }

    #[test]
    fn a_library_from_before_packs_were_noted_is_saved_soon() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", KdfParams::TEST_ONLY).unwrap();
        let root = s.vault().root().to_path_buf();
        s.save().unwrap();
        s.db().execute("DELETE FROM settings WHERE key = 'packs:known'", []).unwrap();
        let bytes = vault_core::db::serialize(&s.db()).unwrap();
        s.vault().save_db(&bytes).unwrap();
        drop(s);
        let s = open(&root);
        assert!(s.has_user_changes());
        s.save().unwrap();
        drop(s);
        assert!(!open(&root).is_dirty());
    }

    #[test]
    fn an_old_librarys_trash_is_not_emptied_by_itself_for_a_while() {
        let c = vault_core::db::create_empty().unwrap();
        assert!(!trash_is_held(&c));
        hold_trash(&c);
        assert!(trash_is_held(&c));
        c.execute("UPDATE settings SET value = ?1 WHERE key = ?2", params![(library::now_secs() - 1).to_string(), HOLD_KEY]).unwrap();
        assert!(!trash_is_held(&c));
    }

    #[test]
    fn tells_types_by_their_first_bytes() {
        assert_eq!(sniff(b"\x00\x00\x00\x18ftypheic"), "heic");
        assert_eq!(sniff(b"\x00\x00\x00\x18ftypisom"), "mp4");
        assert_eq!(sniff(b"\x1A\x45\xDF\xA3\x01\x00\x00\x00\x42\x82\x84webm"), "webm");
        assert_eq!(sniff(b"\x1A\x45\xDF\xA3\x01\x00\x00\x00\x42\x82\x88matroska"), "mkv");
        assert_eq!(sniff(b"RIFF\x00\x00\x00\x00WEBPVP8 "), "webp");
        assert_eq!(sniff(b"GIF89a"), "gif");
        assert_eq!(sniff(b""), "bin");
        assert_eq!(sniff(b"hello"), "bin");
    }
}
