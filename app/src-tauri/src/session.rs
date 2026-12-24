//! Opening, creating and locking vaults. Independent of the window toolkit so
//! it can be unit-tested.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Duration, Instant};

use serde::Serialize;
use vault_core::db;
use vault_core::open::open_library_with;
use vault_core::pack::{IndexChange, IndexCheck};
use vault_core::vault::{BackupKeep, BackupMade, HeaderKey, VaultHeader};
use vault_core::{Access, Error, KdfParams, Vault, known};

use crate::dbguard::{DbGuard, Library};
use crate::diaglog::{self, Few, mb};
use crate::library::{self, Orphans};

pub const MIN_PASSWORD_CHARS: usize = 8;

/// Changes made only by background work are saved at least this often (and
/// always when the vault locks or the app closes). Each save writes the whole
/// library again, so a long face scan shouldn't do it every minute; after a
/// crash at most this much of it is done again.
pub const BACKGROUND_SAVE_EVERY: Duration = Duration::from_secs(300);

/// Looking at things (when an item was last seen, where a video was left
/// off, how the window was left) is saved with any other change, and at
/// least this often: the whole library isn't written for it every minute.
pub const SOFT_SAVE_EVERY: Duration = Duration::from_secs(5 * 60);

/// Edits made within this time after one are saved with it: every save writes the whole library.
const GATHER: Duration = Duration::from_secs(1);

/// A backup copy of the library at most this often while the app saves.
const BACKUP_EVERY: Duration = Duration::from_secs(600);

/// An unlocked vault. Shared (behind an `Arc`) between commands, the import
/// worker and the media stream; dropping the last reference wipes the master
/// key from memory.
pub struct Session {
    /// Counts the vaults opened since the app started (1, 2…): what the window worked out for one
    /// of them is never put into another (`is_still`).
    serial: u64,
    vault: RwLock<Vault>,
    db: Library,
    /// Opened with the recovery key: the user must set a new password.
    needs_new_password: AtomicBool,
    pub restored_from_backup: Option<PathBuf>,
    /// Set when the vault is locked; background work stops as soon as it sees it.
    closed: AtomicBool,
    /// The vault was let go: this session can't save any more.
    released: AtomicBool,
    dirty: AtomicBool,
    /// A save is being written: what it holds isn't on the drive yet.
    saving: AtomicBool,
    /// Unsaved changes made only by background work, all of which can be
    /// made again (thumbnails, fingerprints, sketches,
    /// dates taken, face scans): saved at most every `BACKGROUND_SAVE_EVERY`,
    /// so the whole library isn't written every few seconds while it runs.
    dirty_bg: AtomicBool,
    /// When the oldest unsaved background change was made.
    first_unsaved_bg: Mutex<Option<Instant>>,
    /// Unsaved notes about what was looked at, the oldest one's time (see `mark_dirty_soft`).
    soft: Mutex<Option<Instant>>,
    /// Saving doesn't work: since when and why (None: it does).
    trouble: Mutex<Option<SaveTrouble>>,
    stats: Mutex<SaveStats>,
    /// Why the last library backup couldn't be made (None: it was).
    backup_trouble: Mutex<Option<String>>,
    /// How library and pack files fitted together when the vault was opened.
    pub index: IndexCheck,
    /// Files without an item were looked for for a reason (a crash, an older library): say so.
    pub tell_strays: AtomicBool,
    /// When the next automatic reclaim runs (several requests share one).
    pub reclaim_due: Mutex<Option<Instant>>,
    last_change: Mutex<Instant>,
    /// A save has been asked for and not started yet.
    save_pending: AtomicBool,
    /// When the oldest unsaved change was made (None = nothing unsaved).
    first_unsaved: Mutex<Option<Instant>>,
    /// One save at a time (the watcher, imports and commands all save).
    save_lock: Mutex<()>,
    /// Counts changes (so work that follows changes can tell when there were none).
    changes: std::sync::atomic::AtomicU64,
    /// That count after the last change that wasn't only background work (see [`Session::last_real_change`]).
    real_change: std::sync::atomic::AtomicU64,
    /// Stored files that go with the next save (deleted for good, or replaced
    /// by new ones), unless something uses them by then. A crash or a failed
    /// save before that leaves library and files as they were.
    retired: Mutex<Vec<Stored>>,
    /// The vault is being changed between encrypted and not (see [`Session::is_converting`]).
    converting: std::sync::Arc<AtomicBool>,
    /// Files put into a pack twice, and the drive gave back something else both
    /// times: they stay files of their own until the vault is opened again.
    pub not_kept: Mutex<std::collections::HashSet<vault_core::ObjectId>>,
    /// How many times the library was replaced by a backup of it.
    replaced: std::sync::atomic::AtomicU64,
}

type Stored = (vault_core::ObjectKind, vault_core::ObjectId);

/// Saving the library doesn't work at the moment; the changes are only in memory.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SaveTrouble {
    /// When it began (milliseconds since 1970).
    pub since: i64,
    pub why: String,
    /// The vault's folder can't be reached (its drive was unplugged).
    pub gone: bool,
    /// The library was upgraded and the one before it can't be kept: nothing
    /// is saved until that works or the person says to go on without it.
    pub ask: bool,
}

/// Saves since the vault was opened (one line in diagnostics.log when it closes).
#[derive(Debug, Default)]
struct SaveStats {
    saves: u32,
    failed: u32,
    total: Duration,
    longest: Duration,
    bytes: u64,
    backups: u32,
}

/// A save that failed: what the window says, and what the log says (no names or paths).
struct SaveError {
    text: String,
    log: String,
    /// See [`SaveTrouble::ask`].
    ask: bool,
}

impl SaveError {
    fn new(e: Error) -> SaveError {
        let (log, ask) = (log_error(&e), matches!(e, Error::NoWayBack(_)));
        let text = if ask { friendly(e) } else { format!("Couldn't save the library: {}", friendly(e)) };
        SaveError { text, log, ask }
    }
}

/// An error for the log: what kind it is, without paths or names.
pub fn log_error(e: &Error) -> String {
    match e {
        Error::Io(x) => format!("disk error {:?} (code {})", x.kind(), x.raw_os_error().unwrap_or(0)),
        Error::NotAVault(_) => "not a vault".into(),
        Error::AlreadyExists(_) => "already exists".into(),
        Error::NotItsCopy(_) => "not this vault's second copy".into(),
        Error::SecondCopy(_) => "a second copy".into(),
        Error::NoWayBack(_) => "the library from before the upgrade can't be kept, so nothing is saved over it".into(),
        other => other.to_string(),
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    /// This opening of the vault: the window names it with what it saves later (`Session::is_still`).
    pub serial: u64,
    pub path: String,
    pub name: String,
    pub items: i64,
    pub folders: i64,
    pub needs_new_password: bool,
    /// False for a vault that opens without a password.
    pub has_password: bool,
    /// False for a vault without encryption (its files are ordinary files).
    pub encrypted: bool,
    /// "plain" or "encrypted" while the vault is being changed to that.
    pub converting: Option<String>,
    /// Set if the main database was damaged and a backup was used.
    pub restored_from_backup: Option<String>,
    /// Only right after unlocking: the previous opening and wrong passwords since.
    pub login: Option<crate::access::LoginInfo>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VaultEntry {
    pub path: String,
    pub name: String,
    /// "ready", "missing" (drive not connected / folder gone) or "notVault".
    pub status: String,
    pub size_bytes: Option<u64>,
    /// Opens without a password (no need to ask for one).
    pub passwordless: bool,
    /// False for a vault without encryption.
    pub encrypted: bool,
    /// Its vault.json is lost. "ready" then means a copy on this PC can put
    /// it back (unlocking as usual does).
    pub key_lost: bool,
    /// It is the second copy of a vault (second.rs): opened only when it is
    /// to be a vault of its own from now on.
    pub second_copy: bool,
}

const WRONG_PASSWORD: &str = "That password doesn't match this vault.";
const BAD_WORDS: &str = "Those recovery words aren't valid";

/// Whether a failed unlock (its message) was a wrong password or wrong words,
/// and not a drive, a lock or anything else in the way.
pub fn was_wrong_key(message: &str) -> bool {
    message == WRONG_PASSWORD || message.starts_with(BAD_WORDS)
}

pub fn friendly(e: Error) -> String {
    match e {
        Error::WrongKey => WRONG_PASSWORD.into(),
        Error::NoPassword => "This vault has no password. It opens without one.".into(),
        Error::BadRecoveryPhrase(m) => format!("{BAD_WORDS}: {m}."),
        Error::NotAVault(p) => format!("{} is not a Media Vault folder.", p.display()),
        Error::AlreadyExists(p) => format!("There is already a vault in {}.", p.display()),
        Error::UnsupportedVersion(v) => {
            format!(
                "This vault was made by a newer version of Media Vault (format {v}). Please update the app."
            )
        }
        Error::SecondCopy(_) => SECOND_COPY.into(),
        e if e.is_out_of_memory() => "There isn't enough free memory for this vault's library. Close other programs and try again. Nothing was changed.".into(),
        Error::NoWayBack(why) => format!("Nothing is saved yet, because the library as it was before this version can't be kept: {why}"),
        other => other.to_string(),
    }
}

const SECOND_COPY: &str = "This folder is the second copy of a vault. The app keeps it up to date from that vault, so it isn't opened by itself.";

pub fn folder_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn dir_size(path: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push(e.path()),
                Ok(_) => total += e.metadata().map(|m| m.len()).unwrap_or(0),
                Err(_) => {}
            }
        }
    }
    total
}

/// Vault sizes worked out before (adding up a vault's files takes a while
/// on a big or slow drive), so the start screen shows them straight away.
static SIZES: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());

fn known_size(path: &str) -> Option<u64> {
    SIZES.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(p, _)| p == path).map(|(_, s)| *s)
}

/// A vault in the list, with its size.
pub fn describe(path: &str) -> VaultEntry {
    let mut v = describe_quick(path);
    if v.status == "ready" {
        v.size_bytes = Some(vault_size(path));
    }
    v
}

/// A vault in the list, at once: its size only if it was worked out before
/// (`vault_size` adds it up).
pub fn describe_quick(path: &str) -> VaultEntry {
    let p = Path::new(path);
    let lost = if p.exists() { crate::headercopy::lost(p) } else { None };
    let copy = vault_core::second::marks(p);
    let (status, size) = if !p.exists() {
        ("missing", None)
    } else if copy.as_ref().is_some_and(|m| !m.whole) {
        ("notVault", None) // the first copy isn't finished
    } else if let Some(copy) = lost {
        (if copy { "ready" } else { "notVault" }, known_size(path))
    } else if !vault_core::is_vault(p) {
        ("notVault", None)
    } else {
        ("ready", known_size(path))
    };
    let header = if status == "ready" { vault_core::read_header(p).ok() } else { None };
    let passwordless = header.as_ref().is_some_and(|h| h.is_passwordless());
    let encrypted = !header.as_ref().is_some_and(|h| h.is_plain());
    VaultEntry {
        path: path.to_string(),
        name: folder_name(p),
        status: status.into(),
        size_bytes: size,
        passwordless,
        encrypted,
        key_lost: lost.is_some(),
        second_copy: copy.is_some(),
    }
}

/// Add up a vault folder's files (and remember the answer for `describe_quick`).
pub fn vault_size(path: &str) -> u64 {
    let size = dir_size(Path::new(path));
    let mut known = SIZES.lock().unwrap_or_else(|e| e.into_inner());
    known.retain(|(p, _)| p != path);
    known.push((path.to_string(), size));
    size
}

pub fn check_password(pw: &str) -> Result<(), String> {
    if pw.chars().count() < MIN_PASSWORD_CHARS {
        return Err(format!(
            "Use at least {MIN_PASSWORD_CHARS} characters. A few unrelated words make a strong, memorable password."
        ));
    }
    Ok(())
}

/// How many library backups to keep with this much free space on the drive.
fn backups_to_keep(free: Option<u64>) -> BackupKeep {
    match free {
        Some(f) if f < 5_000_000_000 => BackupKeep::FEWEST,
        Some(f) if f < 20_000_000_000 => BackupKeep::FEWER,
        _ => BackupKeep::USUAL,
    }
}

/// When more than a quarter of the library is empty pages (a lot was
/// deleted), it is made smaller: every save writes all of it. (Its size before and now.)
fn shrink(db: rusqlite::Connection) -> (rusqlite::Connection, Option<(u64, u64)>) {
    let n = |sql: &str| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap_or(0).max(0) as u64;
    let (free, before) = (n("PRAGMA freelist_count") * n("PRAGMA page_size"), db::size(&db));
    if free * 4 <= before || free < 8 << 20 {
        return (db, None);
    }
    let db = db::compacted(db);
    let now = db::size(&db);
    (db, Some((before, now)))
}

/// The start screen says that the library of an older build is being made
/// smaller (it can take some seconds, once).
fn say_upgrading(bytes: usize) {
    crate::closing::tell("library-upgrade", bytes);
}

fn open_session(mut vault: Vault, needs_new_password: bool) -> Result<Session, String> {
    let t0 = Instant::now();
    vault.set_free_space(crate::diskspace::free_bytes);
    vault.set_backup_keep(backups_to_keep(crate::diskspace::free_bytes(vault.root())));
    let failed = |e: Error| {
        diaglog::note(&format!("unlock: the library can't be opened: {}", log_error(&e)));
        friendly(e)
    };
    let lib = open_library_with(&vault, &say_upgrading).map_err(failed)?;
    let mut line = format!("unlock: library {} read and checked in {} ms, {} files in the index", mb(lib.bytes as u64), t0.elapsed().as_millis(), vault.packs().index_len());
    if let Some(v) = lib.upgraded_from {
        line.push_str(&format!("; upgraded from schema {v}, now {}", mb(db::size(&lib.conn))));
    }
    if let (Some(_), Some(why)) = (&lib.backup, &lib.why) {
        line.push_str(&format!("; the library file is damaged ({why}), a backup was used"));
    }
    if lib.index.needs_mending {
        line.push_str(&format!(
            "; it doesn't fit the pack files: {} entries out of place{}{}",
            lib.index.broken,
            if lib.index.grown { ", packs go further than it had seen" } else { "" },
            if lib.index.older { ", it is an older one" } else { "" },
        ));
    }
    diaglog::note(&line);
    let backup_trouble = match &lib.kept {
        BackupMade::Failed(why) => {
            diaglog::note("unlock: no backup copy of the library could be made");
            Some(why.clone())
        }
        _ => None,
    };
    let (conn, shrunk) = shrink(lib.conn);
    if let Some((from, to)) = shrunk {
        diaglog::note(&format!("unlock: the library had many empty pages: {} -> {}", mb(from), mb(to)));
    }
    // Upgraded, and the library before it couldn't be kept: nothing is saved
    // until it can be, or somebody said to go on without (`save_without_way_back`).
    let trouble = match &lib.kept {
        BackupMade::Failed(why) if vault.misses_way_back() => Some(SaveTrouble { since: crate::util::now_ms(), why: friendly(Error::NoWayBack(why.clone())), gone: false, ask: true }),
        _ => None,
    };
    // An upgraded library is saved at once, so it is only upgraded once.
    let save_it = lib.upgraded_from.is_some() && lib.backup.is_none() && lib.kept == BackupMade::Made;
    static OPENED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let s = Session {
        serial: OPENED.fetch_add(1, Ordering::SeqCst) + 1,
        converting: vault.converting_flag(),
        not_kept: Default::default(),
        vault: RwLock::new(vault),
        db: Library::new(conn),
        needs_new_password: AtomicBool::new(needs_new_password),
        restored_from_backup: lib.backup,
        soft: Mutex::new(None),
        trouble: Mutex::new(trouble),
        stats: Mutex::new(SaveStats::default()),
        backup_trouble: Mutex::new(backup_trouble),
        index: lib.index,
        tell_strays: AtomicBool::new(false),
        reclaim_due: Mutex::new(None),
        closed: AtomicBool::new(false),
        released: AtomicBool::new(false),
        dirty: AtomicBool::new(false),
        saving: AtomicBool::new(false),
        dirty_bg: AtomicBool::new(false),
        first_unsaved_bg: Mutex::new(None),
        last_change: Mutex::new(Instant::now()),
        first_unsaved: Mutex::new(None),
        save_pending: AtomicBool::new(false),
        save_lock: Mutex::new(()),
        retired: Mutex::new(Vec::new()),
        replaced: Default::default(),
        real_change: Default::default(),
        // Starts somewhere new for every opening (work that remembers a count from another vault never matches).
        changes: std::sync::atomic::AtomicU64::new(
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1) | 1,
        ),
    };
    if save_it {
        s.mark_dirty();
    }
    Ok(s)
}

impl Session {
    pub fn vault(&self) -> RwLockReadGuard<'_, Vault> {
        self.vault.read().unwrap_or_else(|e| e.into_inner())
    }

    /// Someone has the vault right now (locking would have to wait).
    #[cfg(test)]
    pub fn vault_is_held(&self) -> bool {
        self.vault.try_write().is_err()
    }

    pub fn vault_mut(&self) -> RwLockWriteGuard<'_, Vault> {
        self.vault.write().unwrap_or_else(|e| e.into_inner())
    }

    /// The library. Held until the guard is dropped (a long hold is noted in
    /// diagnostics.log with the caller's place, see dbguard.rs).
    #[track_caller]
    pub fn db(&self) -> DbGuard<'_> {
        self.db.lock()
    }

    /// A copy of the vault's header (salts and wrapped keys), for the copy
    /// kept outside the vault.
    pub fn header(&self) -> VaultHeader {
        self.vault().header().clone()
    }

    /// The library if nothing else holds it right now (locking never waits for it).
    #[track_caller]
    pub fn try_db(&self) -> Option<DbGuard<'_>> {
        self.db.try_lock()
    }

    /// False for a vault that opens without a password (it never locks by itself).
    pub fn has_password(&self) -> bool {
        self.vault().header().has_password()
    }

    pub fn needs_new_password(&self) -> bool {
        self.needs_new_password.load(Ordering::SeqCst)
    }

    pub fn set_needs_new_password(&self, v: bool) {
        self.needs_new_password.store(v, Ordering::SeqCst)
    }

    /// Work begun for the opening `serial` (SessionInfo) is for this one: not when that vault was
    /// closed and another one opened meanwhile, where the same item number is something else.
    pub fn is_still(&self, serial: u64) -> Result<(), String> {
        if self.serial == serial && !self.is_closed() { Ok(()) } else { Err("The vault was closed meanwhile.".into()) }
    }

    /// As `vault().conversion().is_some()`, without waiting for the vault.
    /// What asks while it writes to a pack (every "stop?" does) must never
    /// wait for the vault: someone who has it may be waiting for that pack,
    /// and behind someone who wants to change it nobody gets it any more.
    pub fn is_converting(&self) -> bool {
        self.converting.load(Ordering::SeqCst)
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst)
    }

    /// After closing (and the last save): the vault's lock file is let go at
    /// once, so it can be opened again straight away even while some
    /// background work still holds this session; that work can't write any more.
    pub fn release(&self) {
        self.released.store(true, Ordering::SeqCst);
        self.vault_mut().release();
    }

    /// Record that the library changed; it is saved shortly afterwards.
    pub fn mark_dirty(&self) {
        let count = self.changes.fetch_add(1, Ordering::SeqCst) + 1;
        self.real_change.fetch_max(count, Ordering::SeqCst);
        let now = Instant::now();
        *self.last_change.lock().unwrap_or_else(|e| e.into_inner()) = now;
        self.first_unsaved.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(now);
        self.dirty.store(true, Ordering::SeqCst);
    }

    /// Record a change the app made by itself after unlocking, worth saving as
    /// soon as your own edits. While the library from before an upgrade isn't
    /// kept, it doesn't count as yours: it is made again the next time, and
    /// locking has nothing to ask about.
    pub fn mark_dirty_own(&self) {
        if self.waits_for_yes() { self.mark_dirty_bg() } else { self.mark_dirty() }
    }

    /// Record a change made by background work that can always be made
    /// again (see `dirty_bg`). Saved with the next save of your own edits, or
    /// within `BACKGROUND_SAVE_EVERY`.
    pub fn mark_dirty_bg(&self) {
        self.changes.fetch_add(1, Ordering::SeqCst);
        self.first_unsaved_bg.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(Instant::now());
        self.dirty_bg.store(true, Ordering::SeqCst);
    }

    /// Something was noted that only tells what was looked at (written with
    /// `util::quiet`): nothing shown depends on it, and it is saved with the
    /// next other change or after `SOFT_SAVE_EVERY`.
    pub fn mark_dirty_soft(&self) {
        self.soft.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(Instant::now());
    }

    /// Why saving doesn't work at the moment (None: it does).
    pub fn save_trouble(&self) -> Option<SaveTrouble> {
        self.trouble.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Why the last library backup couldn't be made (None: it was).
    pub fn backup_trouble(&self) -> Option<String> {
        self.backup_trouble.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// One line about the saves of this session, for the log.
    pub fn save_summary(&self) -> String {
        let st = self.stats.lock().unwrap_or_else(|e| e.into_inner());
        format!(
            "saves: {} ({} failed), {} ms on average, the longest {} ms, library {}, {} backups made",
            st.saves,
            st.failed,
            if st.saves > 0 { st.total.as_millis() / st.saves as u128 } else { 0 },
            st.longest.as_millis(),
            mb(st.bytes),
            st.backups
        )
    }

    /// Stored files waiting to be removed with the next save.
    pub fn is_retired(&self, id: &vault_core::ObjectId) -> bool {
        self.retired.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(_, o)| o == id)
    }

    /// Remove this stored file with the next save (see `retired`).
    pub fn delete_after_save(&self, kind: vault_core::ObjectKind, id: vault_core::ObjectId) {
        self.retired.lock().unwrap_or_else(|e| e.into_inner()).push((kind, id));
    }

    /// These stay after all (a library that lists them is being put back).
    /// Returns those that were waiting to go.
    pub fn keep_waiting(&self, listed: &std::collections::HashSet<vault_core::ObjectId>) -> Vec<(vault_core::ObjectKind, vault_core::ObjectId)> {
        let mut waiting = self.retired.lock().unwrap_or_else(|e| e.into_inner());
        let (stay, go) = waiting.drain(..).partition(|(_, id)| listed.contains(id));
        *waiting = go;
        stay
    }

    /// Save in the background a second from now: what is asked for until then
    /// goes with it, and when something else saved it all meanwhile, nothing
    /// is written again. (Locking saves by itself, at once.)
    pub fn save_soon(self: &std::sync::Arc<Self>) {
        if self.save_pending.swap(true, Ordering::SeqCst) {
            return;
        }
        let s = self.clone();
        std::thread::spawn(move || {
            let asked = Instant::now();
            while asked.elapsed() < GATHER {
                if s.is_closed() {
                    return; // (nothing of the vault is kept for this)
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            s.save_pending.store(false, Ordering::SeqCst);
            if !s.is_closed() {
                let _ = s.save_unsaved();
            }
        });
    }

    /// Holds back every other save while it is kept. Stored files only go with
    /// a save, and packs are only deleted while this is held, so whoever holds
    /// it (putting a library backup back) finds the vault's files unchanged.
    pub fn hold_saves(&self) -> MutexGuard<'_, ()> {
        self.save_lock.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Save, and go on holding the library exactly as it was saved.
    pub fn save_and_hold(&self, _saves: &MutexGuard<'_, ()>) -> Result<DbGuard<'_>, String> {
        match self.save_lib(true) {
            Ok(Some(db)) => Ok(db),
            Ok(None) => Ok(self.db()),
            Err(e) => Err(e.text),
        }
    }

    /// The library was replaced by a backup of it (work that checked the one before checks again).
    pub fn library_replaced(&self) {
        self.replaced.fetch_add(1, Ordering::SeqCst);
    }

    pub fn times_replaced(&self) -> u64 {
        self.replaced.load(Ordering::SeqCst)
    }

    /// How many changes there have been (grows with every change).
    pub fn changes(&self) -> u64 {
        self.changes.load(Ordering::SeqCst)
    }

    /// What `changes` was after the last change that background work didn't
    /// make by itself (a picture turned, say). Since then only things that can
    /// be made again came or went: thumbnails, fingerprints, faces.
    pub fn last_real_change(&self) -> u64 {
        self.real_change.load(Ordering::SeqCst)
    }

    /// Which opening of a vault this is (never the same twice while the app runs).
    pub fn serial(&self) -> u64 {
        self.serial
    }

    /// Anything unsaved at all (your edits, background work, what was looked
    /// at, files that go with the next save, what is being written right now).
    pub fn is_dirty(&self) -> bool {
        self.dirty.load(Ordering::SeqCst)
            || self.dirty_bg.load(Ordering::SeqCst)
            || self.is_saving()
            || self.soft.lock().unwrap_or_else(|e| e.into_inner()).is_some()
            || !self.retired.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
    }

    pub fn is_saving(&self) -> bool {
        self.saving.load(Ordering::SeqCst)
    }

    /// Unsaved edits of your own (saved within seconds).
    pub fn has_user_changes(&self) -> bool {
        self.dirty.load(Ordering::SeqCst)
    }

    /// Encrypt and save the library database now.
    pub fn save(&self) -> Result<(), String> {
        // (Also when background work saves: your own changes, and locking, wait for it.)
        let _fast = crate::analyse::full_speed();
        let _one_at_a_time = self.hold_saves();
        self.save_in_turn()
    }

    /// Like [`Session::save`], unless the save this waited for (or one before
    /// it) left nothing unsaved.
    fn save_unsaved(&self) -> Result<(), String> {
        let _fast = crate::analyse::full_speed();
        let _one_at_a_time = self.hold_saves();
        if self.is_dirty() { self.save_in_turn() } else { Ok(()) }
    }

    /// The save itself, with `save_lock` held.
    fn save_in_turn(&self) -> Result<(), String> {
        static FAILED_LINES: Few = Few::per_minute(6);
        if self.released.load(Ordering::SeqCst) {
            // Background work that still holds this session: not a failure to tell anyone about.
            return Err("The vault is locked.".into());
        }
        let r = self.save_now();
        let mut trouble = self.trouble.lock().unwrap_or_else(|e| e.into_inner());
        match r {
            Ok(()) => {
                if trouble.take().is_some() {
                    diaglog::note("save: works again");
                }
                Ok(())
            }
            Err(e) => {
                self.stats.lock().unwrap_or_else(|x| x.into_inner()).failed += 1;
                let gone = !self.vault().root().is_dir();
                if FAILED_LINES.allow(Instant::now()) {
                    diaglog::note(&format!("save: FAILED: {}{}", e.log, if gone { " (the vault's folder can't be reached)" } else { "" }));
                }
                let why = if gone {
                    "The vault's drive isn't there any more (was it unplugged or disconnected?). Connect it again and saving carries on by itself.".to_string()
                } else {
                    e.text
                };
                let since = trouble.as_ref().map_or_else(crate::util::now_ms, |t| t.since);
                *trouble = Some(SaveTrouble { since, why: why.clone(), gone, ask: e.ask && !gone });
                Err(why)
            }
        }
    }

    /// Nothing is saved until the library from before an upgrade is kept (see `SaveTrouble::ask`).
    pub fn waits_for_yes(&self) -> bool {
        self.vault().misses_way_back()
    }

    /// The person was asked and goes on without a way back to older builds.
    pub fn save_without_way_back(&self) -> Result<(), String> {
        self.vault().go_on_without_way_back();
        diaglog::note("save: goes on without the library from before the upgrade, as asked");
        self.mark_dirty();
        self.save()
    }

    /// Whether the next save is likely to fail (the last one did, or the
    /// vault's folder can't be reached).
    pub fn in_trouble(&self) -> bool {
        self.save_trouble().is_some() || !self.vault().root().is_dir()
    }

    fn save_now(&self) -> Result<(), SaveError> {
        self.save_lib(false).map(|_| ())
    }

    /// Of the stored files waiting for this save: those nothing uses. Their
    /// places leave the library that is about to be saved; with them comes
    /// what puts those back, should the save fail.
    fn let_go(&self, db: &rusqlite::Connection, waiting: &[Stored]) -> Result<(Vec<Stored>, Vec<IndexChange>), Error> {
        use vault_core::{ObjectId, ObjectKind};
        if waiting.is_empty() {
            return Ok(Default::default());
        }
        let hex = |kind: ObjectKind| -> Vec<String> { waiting.iter().filter(|(k, _)| *k == kind).map(|(_, id)| id.to_hex()).collect() };
        let unused = library::unused_only(db, Orphans { media: hex(ObjectKind::Media), thumbs: hex(ObjectKind::Thumbnail) }).map_err(Error::Invalid)?;
        let ids = |kind: ObjectKind, list: Vec<String>| list.into_iter().filter_map(move |x| ObjectId::from_hex(&x).ok().map(|id| (kind, id)));
        let gone: Vec<Stored> = ids(ObjectKind::Media, unused.media).chain(ids(ObjectKind::Thumbnail, unused.thumbs)).collect();
        let packs = self.vault().packs();
        let back = gone.iter().filter_map(|(_, id)| packs.location(id).map(|l| IndexChange::Put(*id, l))).collect();
        let removed: Vec<_> = gone.iter().map(|(_, id)| IndexChange::Remove(*id)).collect();
        crate::util::quietly(db, |c| db::apply_index_changes(c, &removed))?;
        Ok((gone, back))
    }

    /// `hold`: the library stays held when this is done (and is returned).
    fn save_lib(&self, hold: bool) -> Result<Option<DbGuard<'_>>, SaveError> {
        static SLOW_LINES: Few = Few::per_minute(6);
        let t0 = Instant::now();
        // Before the library is copied for nothing, and before anything that is
        // unsaved counts as being saved (asked again by every save, see `SaveTrouble::ask`).
        if self.vault().misses_way_back() {
            let size = db::size(&self.db());
            let ready = self.vault().ready_to_save(size);
            ready.map_err(SaveError::new)?;
        }
        // Unsaved until it is on the drive (when it fails, `dirty` is set again first).
        struct Saving<'a>(&'a AtomicBool);
        impl Drop for Saving<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        self.saving.store(true, Ordering::SeqCst);
        let _saving = Saving(&self.saving);
        // Taken now: changes made while this save runs make the next one.
        let user = self.dirty.swap(false, Ordering::SeqCst);
        let bg = self.dirty_bg.swap(false, Ordering::SeqCst);
        let first = self.first_unsaved.lock().unwrap_or_else(|e| e.into_inner()).take();
        let first_bg = self.first_unsaved_bg.lock().unwrap_or_else(|e| e.into_inner()).take();
        let soft = self.soft.lock().unwrap_or_else(|e| e.into_inner()).take();
        // A failed save: everything it held is unsaved again. It is tried
        // again soon, also when only background work made the changes.
        let restore_first = || {
            if user || bg {
                self.dirty.store(true, Ordering::SeqCst);
            }
            if bg {
                self.dirty_bg.store(true, Ordering::SeqCst);
            }
            if let Some(f) = first.or(first_bg) {
                self.first_unsaved.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(f);
            }
            if let Some(f) = first_bg {
                self.first_unsaved_bg.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(f);
            }
            if let Some(f) = soft {
                self.soft.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(f);
            }
        };
        // Files retired before this point go once this save is done (until
        // then they stay on the list, so nobody takes them for lost ones).
        let retired: Vec<Stored> = self.retired.lock().unwrap_or_else(|e| e.into_inner()).clone();
        // Where new encrypted files landed in the packs goes into the database
        // too, and how far the packs went just before (in this order).
        let known = self.vault().known_packs();
        let changes = self.vault().drain_index_changes();
        // (Files from the phone noted by now are in the library that is copied below.)
        let noted = self.vault().notes_so_far();
        // The library is held only while it is copied into memory; encrypting
        // and writing the copy happen after it is let go, so the window and
        // background work carry on meanwhile.
        let (bytes, gone, back, held) = {
            let db = self.db();
            // (Where files are in the packs: nothing shown depends on it.)
            if let Err(e) = crate::util::quietly(&db, |c| db::apply_index_changes(c, &changes)) {
                self.vault().restore_index_changes(changes);
                restore_first();
                return Err(SaveError::new(e));
            }
            if let Some(k) = known {
                // (Not being able to note it only means the packs are looked through once more.)
                let _ = crate::util::quietly(&db, |c| known::store(c, &k));
            }
            let (gone, back) = match self.let_go(&db, &retired) {
                Ok((gone, back)) => (Some(gone), back),
                Err(e) => {
                    // (It can't be told whether they are used: next time.)
                    diaglog::note(&format!("save: files to delete are kept for now: {}", log_error(&e)));
                    (None, Vec::new())
                }
            };
            let bytes = db::serialize(&db);
            match bytes {
                Ok(b) => (b, gone, back, hold.then_some(db)),
                Err(e) => {
                    self.vault().restore_index_changes(back);
                    restore_first();
                    return Err(SaveError { log: log_error(&e), text: friendly(e), ask: false });
                }
            }
        };
        let copied = t0.elapsed();
        let restore_first = || {
            self.vault().restore_index_changes(back.clone());
            restore_first();
        };
        // A full drive: say so plainly (the library stays in memory, nothing is lost yet).
        let root = self.vault().root().to_path_buf();
        let need = bytes.len() as u64;
        // A backup copy now and then (saving happens after every change);
        // none while space is short (the save itself comes first). Then old
        // copies go before anything is refused: they are only thinned out with
        // a new one otherwise, and deleting files gives nothing back without a save.
        let enough = || crate::diskspace::has_room(&root, need * 2, 64 << 20);
        let mut room = enough();
        if !room {
            let gone = self.vault().thin_backups();
            if gone > 0 {
                diaglog::note(&format!("save: the drive is nearly full, {gone} old library backups were deleted"));
                room = enough();
            }
        }
        if !crate::diskspace::has_room(&root, need, 8 << 20) {
            restore_first();
            return Err(SaveError {
                log: format!("the drive is full (the library is {})", mb(need)),
                text: format!(
                    "The vault's drive is full, so the library couldn't be saved. Free up at least {} there (Settings → Free up space shows what the vault can do without, such as library backups); your changes are kept while the app stays open.",
                    crate::diskspace::size_text(need + (8 << 20))
                ),
                ask: false,
            });
        }
        self.vault().set_backup_keep(backups_to_keep(crate::diskspace::free_bytes(&root)));
        // (On a line of its own: `restore_first` asks for the vault again, and that
        // would wait for ever behind someone who waits to change it.)
        let made = self.vault().save_db_with(&bytes, room.then_some(BACKUP_EVERY));
        let made = made.map_err(|e| {
            restore_first();
            SaveError::new(e)
        })?;
        drop(bytes);
        if let Some(noted) = noted {
            self.vault().forget_notes(noted);
        }
        let made = if room { made } else { BackupMade::Failed("The drive is nearly full.".into()) };
        self.note_backup(&made);
        let took = t0.elapsed();
        {
            let mut st = self.stats.lock().unwrap_or_else(|e| e.into_inner());
            st.saves += 1;
            st.total += took;
            st.longest = st.longest.max(took);
            st.bytes = need;
            st.backups += u32::from(made == BackupMade::Made);
        }
        if took >= Duration::from_millis(300) && SLOW_LINES.allow(Instant::now()) {
            diaglog::note(&format!("save: {} in {} ms (of it {} ms holding the library)", mb(need), took.as_millis(), copied.as_millis()));
        }
        if let Some(gone) = gone.filter(|_| !retired.is_empty()) {
            // (The library that was just saved has no place for them any more.)
            let left = self.vault().forget_saved(&gone);
            if !left.is_empty() {
                diaglog::note(&format!("save: {} deleted files are still open in another program; they go with the next save", left.len()));
            }
            // (Those stay on the list: off it, they would count as files without an item.)
            let mut waiting = self.retired.lock().unwrap_or_else(|e| e.into_inner());
            waiting.drain(..retired.len());
            waiting.extend(left);
        }
        Ok(held)
    }

    /// What became of the library's backup copy: kept for Settings, noted once in the log.
    fn note_backup(&self, made: &BackupMade) {
        let mut t = self.backup_trouble.lock().unwrap_or_else(|e| e.into_inner());
        match made {
            BackupMade::Made => *t = None,
            BackupMade::NotDue => {}
            BackupMade::Failed(why) => {
                if t.is_none() {
                    diaglog::note("save: no backup copy of the library could be made (the library itself was saved)");
                }
                *t = Some(why.clone());
            }
        }
    }

    /// Save your edits once they have settled for `settle` (so a burst of
    /// edits is written once) — but never later than `max_wait` after the
    /// first unsaved one. Changes made only by background work wait up to
    /// `bg_wait` (they are written with your edits when there are some).
    pub fn save_if_settled(&self, settle: Duration, max_wait: Duration, bg_wait: Duration) -> Result<(), String> {
        let age = self
            .last_change
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .elapsed();
        let waiting = self
            .first_unsaved
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map(|t| t.elapsed())
            .unwrap_or_default();
        let waiting_bg = self
            .first_unsaved_bg
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map(|t| t.elapsed())
            .unwrap_or_default();
        let user_due = self.has_user_changes() && (age >= settle || waiting >= max_wait);
        let bg_due = self.dirty_bg.load(Ordering::SeqCst) && waiting_bg >= bg_wait;
        let soft_due = self.soft.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|t| t.elapsed() >= SOFT_SAVE_EVERY);
        if user_due || bg_due || soft_due { self.save_unsaved() } else { Ok(()) }
    }

    pub fn info(&self) -> SessionInfo {
        let db = self.db();
        let count = |sql: &str| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap_or(0);
        let root = self.vault().root().to_path_buf();
        SessionInfo {
            serial: self.serial,
            path: root.display().to_string(),
            name: folder_name(&root),
            items: count("SELECT COUNT(*) FROM media WHERE deleted_at IS NULL"),
            folders: count("SELECT COUNT(*) FROM folders WHERE deleted_at IS NULL"),
            needs_new_password: self.needs_new_password(),
            has_password: self.has_password(),
            encrypted: !self.vault().header().is_plain(),
            converting: self.vault().conversion().map(str::to_string),
            restored_from_backup: self
                .restored_from_backup
                .as_ref()
                .map(|p| p.display().to_string()),
            login: None,
        }
    }
}

/// When to try a failed save again: after 2 s, 5 s, 15 s, then once a
/// minute (a removed drive shouldn't be tried every 2 s for ever).
#[derive(Debug, Default)]
pub struct SaveBackoff {
    failures: u32,
    next: Option<Instant>,
}

impl SaveBackoff {
    const STEPS: [u64; 4] = [2, 5, 15, 60];

    /// Whether a save may be tried now.
    pub fn due(&self, now: Instant) -> bool {
        self.next.is_none_or(|t| now >= t)
    }

    /// A save failed; true the first time (tell the window once).
    pub fn failed(&mut self, now: Instant) -> bool {
        let wait = Self::STEPS[(self.failures as usize).min(Self::STEPS.len() - 1)];
        self.failures += 1;
        self.next = Some(now + Duration::from_secs(wait));
        self.failures == 1
    }

    /// A save worked (or there was nothing to save).
    pub fn ok(&mut self) {
        *self = Self::default();
    }
}

/// Create a vault in `parent/name`. Returns the open session and the 24 words.
pub fn create(
    parent: &str,
    name: &str,
    password: &str,
    kdf: KdfParams,
) -> Result<(Session, Vec<String>), String> {
    create_with(parent, name, Some(password), kdf)
}

/// Like [`create`], but the vault has no password: it opens without asking,
/// for anyone who has the folder.
pub fn create_without_password(
    parent: &str,
    name: &str,
    kdf: KdfParams,
) -> Result<(Session, Vec<String>), String> {
    create_with(parent, name, None, kdf)
}

/// Like [`create`], but the vault has **no encryption**: media are ordinary
/// files under `Files/`; no password, no recovery key.
pub fn create_plain(parent: &str, name: &str, kdf: KdfParams) -> Result<Session, String> {
    create_inner(parent, name, None, kdf, true).map(|(s, _)| s)
}

fn create_with(
    parent: &str,
    name: &str,
    password: Option<&str>,
    kdf: KdfParams,
) -> Result<(Session, Vec<String>), String> {
    create_inner(parent, name, password, kdf, false)
}

fn create_inner(
    parent: &str,
    name: &str,
    password: Option<&str>,
    kdf: KdfParams,
    plain: bool,
) -> Result<(Session, Vec<String>), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the vault a name.".into());
    }
    if name
        .chars()
        .any(|c| r#"<>:"/\|?*"#.contains(c) || c.is_control())
        || name.ends_with('.')
    {
        return Err("A vault name can't contain < > : \" / \\ | ? * or end with a dot.".into());
    }
    if let Some(pw) = password {
        check_password(pw)?;
    }
    let parent = Path::new(parent);
    if !parent.is_dir() {
        return Err(format!("The folder {} doesn't exist.", parent.display()));
    }
    let root = parent.join(name);
    if plain {
        let vault = Vault::create_plain(&root, kdf).map_err(friendly)?;
        return Ok((open_session(vault, false)?, Vec::new()));
    }
    let (vault, phrase) = match password {
        Some(pw) => Vault::create(&root, pw, kdf),
        None => Vault::create_without_password(&root, kdf),
    }
    .map_err(friendly)?;
    let words = phrase.words().iter().map(|w| w.to_string()).collect();
    Ok((open_session(vault, false)?, words))
}

/// vault.json is lost, and no copy on this PC opens with what was typed.
const KEY_LOST: &str = "This vault's key file (vault.json) is missing or damaged, and what you typed doesn't open the copy kept on this PC. Try again, or put vault.json back from a backup of the vault folder.";

/// A second copy isn't opened by accident (also when its vault.json is lost,
/// which is what says so otherwise).
fn not_a_copy(path: &str) -> Result<(), String> {
    if vault_core::second::marks(Path::new(path)).is_some() { Err(SECOND_COPY.into()) } else { Ok(()) }
}

/// What opens a vault.
pub enum Key<'a> {
    Password(&'a str),
    Words(&'a str),
    /// It has no password.
    Nothing,
}

/// Open the second copy of a vault as a vault of its own from now on (the
/// vault it was made from is lost, say). That one leaves it alone afterwards.
pub fn take_over(path: &str, key: Key) -> Result<Session, String> {
    let root = Path::new(path);
    if crate::headercopy::lost(root).is_some() {
        let back = match &key {
            Key::Password(p) => crate::headercopy::put_back(root, &HeaderKey::Password(p)),
            Key::Words(w) => crate::headercopy::put_back(root, &HeaderKey::Words(w)),
            Key::Nothing => false,
        };
        if !back {
            return Err(KEY_LOST.into());
        }
    }
    let vault = match key {
        Key::Password(p) => Vault::unlock(root, p, Access::TakeOver),
        Key::Words(w) => Vault::unlock_with_recovery(root, w, Access::TakeOver),
        Key::Nothing => Vault::open_without_password(root, Access::TakeOver),
    }
    .map_err(friendly)?;
    let needs_new = matches!(key, Key::Words(_)) && vault.header().has_password();
    let s = open_session(vault, needs_new)?;
    crate::second::forget(&s.db());
    s.mark_dirty();
    s.save()?;
    // Only now the mark goes: until here it is a second copy like before.
    s.vault_mut().end_second_copy().map_err(friendly)?;
    diaglog::note("unlock: a second copy is a vault of its own from now on");
    Ok(s)
}

pub fn unlock(path: &str, password: &str) -> Result<Session, String> {
    let t0 = Instant::now();
    not_a_copy(path)?;
    if crate::headercopy::lost(Path::new(path)).is_some() && !crate::headercopy::put_back(Path::new(path), &HeaderKey::Password(password)) {
        return Err(KEY_LOST.into());
    }
    let vault = Vault::unlock(Path::new(path), password, Access::ReadWrite).map_err(friendly)?;
    diaglog::note(&format!("unlock: password checked in {} ms", t0.elapsed().as_millis()));
    open_session(vault, false)
}

/// Open a vault that has no password.
pub fn open_without_password(path: &str) -> Result<Session, String> {
    let vault = Vault::open_without_password(Path::new(path), Access::ReadWrite).map_err(friendly)?;
    open_session(vault, false)
}

pub fn unlock_with_recovery(path: &str, phrase: &str) -> Result<Session, String> {
    not_a_copy(path)?;
    if crate::headercopy::lost(Path::new(path)).is_some() && !crate::headercopy::put_back(Path::new(path), &HeaderKey::Words(phrase)) {
        return Err(KEY_LOST.into());
    }
    let vault = Vault::unlock_with_recovery(Path::new(path), phrase, Access::ReadWrite)
        .map_err(friendly)?;
    // A vault without a password has no password to replace.
    let needs_new = vault.header().has_password();
    open_session(vault, needs_new)
}

/// Verify `current` against the vault on disk (slow on purpose, like unlocking).
pub fn verify_password(path: &Path, current: &str) -> Result<(), String> {
    Vault::unlock(path, current, Access::ReadOnly)
        .map(|_| ())
        .map_err(|e| match e {
            Error::WrongKey => "Your current password is not correct.".into(),
            other => friendly(other),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closed_vault_opens_again_while_something_still_holds_it() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = create_without_password(t.path().to_str().unwrap(), "V", KdfParams::TEST_ONLY).unwrap();
        let path = s.vault().root().display().to_string();
        let held = std::sync::Arc::new(s);
        let background = held.clone(); // e.g. a thumbnail job still running
        assert!(open_without_password(&path).is_err(), "open: locked");
        held.close();
        held.release();
        let again = open_without_password(&path).expect("opens again at once");
        // The old one can't write any more.
        assert!(background.vault().add_object(vault_core::ObjectKind::Thumbnail, &b"x"[..]).is_err());
        assert!(background.save().is_err());
        drop(again);
    }

    const KDF: KdfParams = KdfParams::TEST_ONLY;

    #[test]
    fn a_burst_of_edits_is_one_save_and_nothing_is_saved_twice() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = create(t.path().to_str().unwrap(), "V", "long enough pw", KDF).unwrap();
        let s = std::sync::Arc::new(s);
        let saves = || s.stats.lock().unwrap().saves;
        let wait_until_saved = || {
            let end = Instant::now() + Duration::from_secs(60);
            while (s.is_dirty() || s.save_pending.load(Ordering::SeqCst)) && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(10));
            }
            drop(s.hold_saves());
        };
        let before = saves();
        for _ in 0..20 {
            s.mark_dirty();
            s.save_soon();
        }
        assert_eq!(saves(), before, "gathered first");
        wait_until_saved();
        assert_eq!((saves(), s.is_dirty()), (before + 1, false));
        // One that has to be on the drive now doesn't wait, and the one asked for before has nothing left to do.
        s.mark_dirty();
        s.save_soon();
        s.save().unwrap();
        assert_eq!((saves(), s.is_dirty()), (before + 2, false));
        wait_until_saved();
        assert_eq!(saves(), before + 2);
        // A save that waited its turn finds everything saved.
        s.mark_dirty();
        std::thread::scope(|x| {
            let turn = s.hold_saves();
            let jobs: Vec<_> = (0..4).map(|_| x.spawn(|| s.save_unsaved())).collect();
            std::thread::sleep(Duration::from_millis(50));
            drop(turn);
            jobs.into_iter().for_each(|j| j.join().unwrap().unwrap());
        });
        assert_eq!((saves(), s.is_dirty()), (before + 3, false));
        // Asked for by hand it is always written.
        s.save().unwrap();
        assert_eq!(saves(), before + 4);
    }

    #[test]
    fn on_a_full_drive_old_library_backups_go_before_a_save_is_refused() {
        let _turn = crate::diskspace::TEST_TURN.lock().unwrap_or_else(|e| e.into_inner());
        let t = tempfile::tempdir().unwrap();
        let (s, _) = create(t.path().to_str().unwrap(), "V", "long enough pw", KDF).unwrap();
        s.save().unwrap();
        let root = s.vault().root().to_path_buf();
        let now = crate::util::now_ms() as u64;
        for day in [20u64, 9, 8, 6, 5, 4, 3] {
            let what = if day == 20 { "-before-upgrade" } else { "" };
            std::fs::copy(root.join("meta.db.enc"), root.join("meta-backups").join(format!("meta-{:015}{what}.db.enc", now - day * 86_400_000))).unwrap();
        }
        let before = s.vault().db_backups().unwrap().len();
        s.mark_dirty();
        crate::diskspace::set_test_free(t.path(), Some(1000));
        let err = s.save().unwrap_err();
        crate::diskspace::set_test_free(t.path(), None);
        assert!(err.contains("Free up space") && err.contains("library backups"), "{err}");
        let left = s.vault().db_backups().unwrap();
        assert!(left.len() < before && left.len() >= 3, "{before} -> {}", left.len());
        assert!(left.iter().any(|p| vault_core::vault::is_before_upgrade(p)));
        s.save().unwrap();
    }

    #[test]
    fn busy_background_work_does_not_stop_saving() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = create(t.path().to_str().unwrap(), "V", "long enough pw", KDF).unwrap();
        let path = s.vault().root().to_path_buf();
        s.db().execute("INSERT INTO folders(parent_id, name, created_at) VALUES (NULL, 'Alex', 0)", []).unwrap();
        s.mark_dirty();
        // Changes keep coming (last change is always fresh): settling alone never saves…
        s.mark_dirty();
        let hour = Duration::from_secs(3600);
        s.save_if_settled(hour, hour, hour).unwrap();
        assert!(s.is_dirty());
        // …but the longest wait does.
        std::thread::sleep(Duration::from_millis(20));
        s.mark_dirty();
        s.save_if_settled(hour, Duration::from_millis(10), hour).unwrap();
        assert!(!s.is_dirty());
        drop(s);
        let s = unlock(path.to_str().unwrap(), "long enough pw").unwrap();
        let n: i64 = s.db().query_row("SELECT COUNT(*) FROM folders WHERE name = 'Alex'", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1, "the folder was saved");
    }

    #[test]
    fn background_changes_wait_for_their_own_longer_turn() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = create(t.path().to_str().unwrap(), "V", "long enough pw", KDF).unwrap();
        let path = s.vault().root().to_path_buf();
        let before = s.changes();
        s.db().execute("INSERT INTO folders(parent_id, name, created_at) VALUES (NULL, 'Thumbs', 0)", []).unwrap();
        s.mark_dirty_bg();
        assert!(s.changes() > before, "background changes count as changes");
        assert!(s.is_dirty() && !s.has_user_changes());
        // Settled and past the usual wait: not yet saved (the background wait is longer).
        std::thread::sleep(Duration::from_millis(20));
        s.save_if_settled(Duration::ZERO, Duration::ZERO, Duration::from_secs(3600)).unwrap();
        assert!(s.is_dirty());
        // An edit of yours takes the background changes with it.
        s.mark_dirty();
        s.save_if_settled(Duration::ZERO, Duration::ZERO, Duration::from_secs(3600)).unwrap();
        assert!(!s.is_dirty());
        // Background only, once its wait is over.
        s.mark_dirty_bg();
        std::thread::sleep(Duration::from_millis(20));
        s.save_if_settled(Duration::from_secs(3600), Duration::from_secs(3600), Duration::from_millis(10)).unwrap();
        assert!(!s.is_dirty());
        // A failed save keeps it unsaved (the vault was closed and let go).
        s.mark_dirty_bg();
        s.close();
        s.release();
        assert!(s.save().is_err());
        assert!(s.is_dirty() && !s.has_user_changes());
        drop(s);
        let s = unlock(path.to_str().unwrap(), "long enough pw").unwrap();
        let n: i64 = s.db().query_row("SELECT COUNT(*) FROM folders WHERE name = 'Thumbs'", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn looking_at_things_is_no_reason_to_write_the_library() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = create(t.path().to_str().unwrap(), "V", "long enough pw", KDF).unwrap();
        s.save().unwrap();
        let written = || std::fs::metadata(s.vault().root().join("meta.db.enc")).unwrap().modified().unwrap();
        let (before, state, count) = (written(), crate::util::conn_state(&s.db()), s.changes());
        crate::util::quietly(&s.db(), |c| c.execute("INSERT INTO settings(key, value) VALUES ('ui:x', '1')", []).unwrap());
        s.mark_dirty_soft();
        assert_eq!((crate::util::conn_state(&s.db()), s.changes()), (state, count), "nothing remembered is thrown away");
        std::thread::sleep(Duration::from_millis(20));
        s.save_if_settled(Duration::ZERO, Duration::ZERO, Duration::ZERO).unwrap();
        assert_eq!(written(), before, "not written for that alone");
        assert!(s.is_dirty(), "but not forgotten");
        s.mark_dirty();
        s.save_if_settled(Duration::ZERO, Duration::ZERO, Duration::ZERO).unwrap();
        assert!(!s.is_dirty());
        assert_ne!(written(), before);
    }

    #[test]
    fn a_save_that_fails_stays_known_until_one_works() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = create(t.path().to_str().unwrap(), "V", "long enough pw", KDF).unwrap();
        let _turn = crate::diskspace::TEST_TURN.lock().unwrap_or_else(|e| e.into_inner());
        s.mark_dirty();
        crate::diskspace::set_test_free(t.path(), Some(1000));
        assert!(s.save().is_err());
        let first = s.save_trouble().unwrap();
        assert!(!first.gone && first.why.contains("full") && s.in_trouble());
        assert!(s.save().is_err());
        assert_eq!(s.save_trouble().unwrap().since, first.since, "since the first one");
        crate::diskspace::set_test_free(t.path(), None);
        s.save().unwrap();
        assert!(s.save_trouble().is_none());
        assert!(s.save_summary().contains("2 failed"), "{}", s.save_summary());
    }

    #[test]
    fn a_full_drive_keeps_changes_and_makes_no_backup() {
        let _turn = crate::diskspace::TEST_TURN.lock().unwrap_or_else(|e| e.into_inner());
        let t = tempfile::tempdir().unwrap();
        let (s, _) = create(t.path().to_str().unwrap(), "V", "long enough pw", KDF).unwrap();
        let backups = |s: &Session| s.vault().db_backups().unwrap().len();
        let before = backups(&s);
        s.mark_dirty();
        crate::diskspace::set_test_free(t.path(), Some(1000));
        let err = s.save().unwrap_err();
        assert!(err.contains("drive is full"), "{err}");
        assert!(s.has_user_changes(), "still unsaved");
        // Room for the library but not for a backup copy as well: saved, no copy.
        let need = vault_core::db::serialize(&s.db()).unwrap().len() as u64;
        crate::diskspace::set_test_free(t.path(), Some(need + (9 << 20)));
        s.save().unwrap();
        crate::diskspace::set_test_free(t.path(), None);
        assert!(!s.is_dirty());
        assert_eq!(backups(&s), before);
        let dir = s.vault().root().join("meta-backups");
        let parts = std::fs::read_dir(&dir).map(|d| d.flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".part")).count()).unwrap_or(0);
        assert_eq!(parts, 0, "no half-made copy is left");
    }

    /// The library of a build from before schema v23, with a few faces, saved in the vault.
    fn as_before_v23(s: &Session) {
        {
            let db = s.db();
            db.execute_batch(
                "INSERT INTO media(id, object_id, kind, original_name, ext, size, sha256, imported_at) VALUES (1, 'x', 'image', 'a', 'jpg', 1, 'h', 0);",
            )
            .unwrap();
            for i in 0..20u32 {
                let print: Vec<u8> = (0..512u32).flat_map(|k| (((k * 37 + i * 11) % 101) as f32 / 1000.0 - 0.05).to_le_bytes()).collect();
                db.execute("INSERT INTO faces(media_id, x, y, w, h, score, descriptor, model) VALUES (1, 0, 0, 1, 1, 1, ?, 1)", [print]).unwrap();
            }
            db.pragma_update(None, "user_version", 22).unwrap();
        }
        s.save().unwrap();
    }

    #[test]
    fn an_upgraded_library_is_saved_by_itself_once() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = create(t.path().to_str().unwrap(), "V", "long enough pw", KDF).unwrap();
        let path = s.info().path;
        as_before_v23(&s);
        let print = |s: &Session| -> i64 { s.db().query_row("SELECT MAX(length(descriptor)) FROM faces", [], |r| r.get(0)).unwrap() };
        assert_eq!(print(&s), 2048);
        drop(s);
        let s = unlock(&path, "long enough pw").unwrap();
        assert_eq!(print(&s), 517);
        assert!(s.has_user_changes(), "the watcher saves it within seconds");
        s.save().unwrap();
        drop(s);
        let s = unlock(&path, "long enough pw").unwrap();
        assert_eq!((print(&s), s.is_dirty()), (517, false), "upgraded once");
        // No copy of the old library could be made: it isn't saved over unasked.
        s.db().pragma_update(None, "user_version", 22).unwrap();
        s.save().unwrap();
        let backups = s.vault().root().join("meta-backups");
        drop(s);
        std::fs::remove_dir_all(&backups).unwrap();
        std::fs::write(&backups, b"in the way").unwrap();
        let s = unlock(&path, "long enough pw").unwrap();
        assert!(!s.is_dirty() && s.backup_trouble().is_some());
        // Told at once, and no later change gets past it.
        assert!(s.save_trouble().is_some_and(|t| t.ask && t.why.contains("can't be kept")));
        let file = s.vault().root().join("meta.db.enc");
        let old = std::fs::read(&file).unwrap();
        s.mark_dirty_soft();
        s.save().unwrap_err();
        s.mark_dirty();
        s.save().unwrap_err();
        assert!(!s.is_saving(), "nothing is being written");
        assert!(s.is_dirty() && s.has_user_changes() && s.save_trouble().is_some_and(|t| t.ask));
        assert_eq!(std::fs::read(&file).unwrap(), old);
        // The person says to go on without it.
        s.save_without_way_back().unwrap();
        assert!(!s.is_dirty() && s.save_trouble().is_none());
        assert_ne!(std::fs::read(&file).unwrap(), old);
    }

    #[test]
    fn the_copy_from_before_an_upgrade_is_made_as_soon_as_there_is_room() {
        let _turn = crate::diskspace::TEST_TURN.lock().unwrap_or_else(|e| e.into_inner());
        let t = tempfile::tempdir().unwrap();
        let (s, _) = create(t.path().to_str().unwrap(), "V", "long enough pw", KDF).unwrap();
        let path = s.info().path;
        as_before_v23(&s);
        drop(s);
        crate::diskspace::set_test_free(t.path(), Some(50 << 20));
        let s = unlock(&path, "long enough pw").unwrap();
        s.mark_dirty();
        let r = s.save();
        crate::diskspace::set_test_free(t.path(), None);
        assert!(r.unwrap_err().contains("nearly full"));
        s.save().unwrap();
        assert!(s.save_trouble().is_none());
        let kept = s.vault().db_backups().unwrap();
        assert_eq!(kept.iter().filter(|p| vault_core::vault::is_before_upgrade(p)).count(), 1);
    }

    /// A drive that fails while something waits to change the vault (locking does).
    #[test]
    fn a_failed_save_does_not_wait_for_itself() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = create(t.path().to_str().unwrap(), "V", "long enough pw", KdfParams::TEST_ONLY).unwrap();
        std::fs::create_dir(s.vault().root().join("meta.db.enc.tmp")).unwrap();
        fails_without_waiting(s);
        // The same while the library from before an upgrade can't be kept.
        let (s, _) = create(t.path().to_str().unwrap(), "W", "long enough pw", KDF).unwrap();
        let backups = s.vault().root().join("meta-backups");
        std::fs::remove_dir_all(&backups).unwrap();
        std::fs::write(&backups, b"in the way").unwrap();
        s.vault().keep_before_upgrade(None, 0);
        assert!(s.waits_for_yes());
        fails_without_waiting(s);
    }

    fn fails_without_waiting(s: Session) {
        let s = std::sync::Arc::new(s);
        let (tx, rx) = std::sync::mpsc::channel();
        let (s2, over) = (s.clone(), std::sync::Arc::new(AtomicBool::new(false)));
        let over2 = over.clone();
        std::thread::spawn(move || {
            while !over2.load(Ordering::SeqCst) {
                drop(s2.vault_mut());
            }
        });
        std::thread::spawn(move || {
            for _ in 0..300 {
                s.mark_dirty();
                assert!(s.save().is_err());
            }
            let _ = tx.send(());
        });
        let done = rx.recv_timeout(Duration::from_secs(60));
        over.store(true, Ordering::SeqCst);
        assert!(done.is_ok(), "the save and the one that waits stand still");
    }

    #[test]
    fn what_is_being_written_counts_as_unsaved() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = create(t.path().to_str().unwrap(), "V", "long enough pw", KdfParams::TEST_ONLY).unwrap();
        s.mark_dirty();
        std::thread::scope(|x| {
            let held = s.db();
            let job = x.spawn(|| s.save());
            let end = Instant::now() + Duration::from_secs(60);
            while s.has_user_changes() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(5));
            }
            let unsaved = s.is_dirty() && !s.has_user_changes();
            drop(held);
            job.join().unwrap().unwrap();
            assert!(unsaved);
        });
        assert!(!s.is_dirty());
    }

    /// Files from the phone are saved as background work; when that fails,
    /// the next try comes as soon as after an edit of your own.
    #[test]
    fn a_failed_save_of_background_work_is_tried_again_soon() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = create(t.path().to_str().unwrap(), "V", "long enough pw", KDF).unwrap();
        s.save().unwrap();
        s.mark_dirty_bg();
        let in_the_way = s.vault().root().join("meta.db.enc.tmp");
        std::fs::create_dir(&in_the_way).unwrap();
        assert!(s.save().is_err());
        std::fs::remove_dir(&in_the_way).unwrap();
        s.save_if_settled(Duration::ZERO, Duration::ZERO, Duration::from_secs(3600)).unwrap();
        assert!(!s.is_dirty(), "saved, long before background work usually is");
    }

    #[test]
    fn failed_saves_wait_longer_each_time() {
        let t0 = Instant::now();
        let mut b = SaveBackoff::default();
        assert!(b.due(t0));
        assert!(b.failed(t0), "the first failure is told");
        assert!(!b.due(t0 + Duration::from_secs(1)) && b.due(t0 + Duration::from_secs(2)));
        let t1 = t0 + Duration::from_secs(2);
        assert!(!b.failed(t1), "told only once");
        assert!(!b.due(t1 + Duration::from_secs(4)) && b.due(t1 + Duration::from_secs(5)));
        let t2 = t1 + Duration::from_secs(5);
        b.failed(t2);
        let t3 = t2 + Duration::from_secs(15);
        assert!(b.due(t3));
        b.failed(t3);
        b.failed(t3);
        assert!(!b.due(t3 + Duration::from_secs(59)) && b.due(t3 + Duration::from_secs(60)), "then once a minute");
        b.ok();
        assert!(b.due(t3) && b.failed(t3), "told again after it worked");
    }

    #[test]
    fn create_lock_unlock_and_recover() {
        let t = tempfile::tempdir().unwrap();
        let parent = t.path().to_str().unwrap();
        let (s, words) = create(parent, "Photos", "long enough pw", KDF).unwrap();
        assert_eq!(words.len(), 24);
        let info = s.info();
        assert_eq!(info.name, "Photos");
        assert_eq!(info.items, 0);
        let path = info.path.clone();
        drop(s); // lock

        assert_eq!(
            unlock(&path, "wrong password").err().unwrap(),
            "That password doesn't match this vault."
        );
        let s = unlock(&path, "long enough pw").unwrap();
        assert!(!s.info().needs_new_password);
        drop(s);

        let s = unlock_with_recovery(&path, &words.join(" ")).unwrap();
        assert!(s.info().needs_new_password);
        s.vault_mut().change_password("a brand new one").unwrap();
        drop(s);
        assert!(unlock(&path, "a brand new one").is_ok());
    }

    #[test]
    fn rejects_bad_names_and_short_passwords() {
        let t = tempfile::tempdir().unwrap();
        let parent = t.path().to_str().unwrap();
        assert!(create(parent, "", "long enough pw", KDF).is_err());
        assert!(create(parent, "a/b", "long enough pw", KDF).is_err());
        assert!(
            create(parent, "ok", "short", KDF)
                .err()
                .unwrap()
                .contains("at least 8")
        );
        assert!(create(&format!("{parent}/missing"), "ok", "long enough pw", KDF).is_err());
    }

    #[test]
    fn describes_vault_states() {
        let t = tempfile::tempdir().unwrap();
        let parent = t.path().to_str().unwrap();
        let (s, _) = create(parent, "V", "long enough pw", KDF).unwrap();
        let p = s.info().path;
        drop(s);

        let d = describe(&p);
        assert_eq!(d.status, "ready");
        assert!(d.size_bytes.unwrap() > 0);
        // Quick: no adding up, but a size worked out before is shown.
        let q = describe_quick(&p);
        assert_eq!((q.status.as_str(), q.size_bytes), ("ready", d.size_bytes));
        assert_eq!(describe_quick(&format!("{parent}/nope")).size_bytes, None);
        assert_eq!(describe(&format!("{parent}/nope")).status, "missing");
        assert_eq!(describe(parent).status, "notVault");
    }

    #[test]
    fn passwordless_vault_opens_without_asking_and_round_trips() {
        let t = tempfile::tempdir().unwrap();
        let parent = t.path().to_str().unwrap();
        let (s, words) = create_without_password(parent, "Open", KDF).unwrap();
        assert!(!s.has_password());
        assert!(!s.info().has_password);
        s.db().execute("INSERT INTO folders(parent_id, name, created_at) VALUES (NULL, 'Kept', 0)", []).unwrap();
        s.mark_dirty();
        s.save().unwrap();
        let path = s.info().path;
        drop(s);

        let d = describe(&path);
        assert!(d.passwordless && d.status == "ready");
        assert_eq!(
            unlock(&path, "long enough pw").err().unwrap(),
            "This vault has no password. It opens without one."
        );
        let s = open_without_password(&path).unwrap();
        let kept = |s: &Session| -> i64 {
            s.db().query_row("SELECT COUNT(*) FROM folders WHERE name = 'Kept'", [], |r| r.get(0)).unwrap()
        };
        assert_eq!(kept(&s), 1);
        // Set a password: now it asks.
        s.vault_mut().change_password("long enough pw").unwrap();
        assert!(s.has_password());
        drop(s);
        assert!(!describe(&path).passwordless);
        assert!(open_without_password(&path).is_err());
        let s = unlock(&path, "long enough pw").unwrap();
        assert_eq!(kept(&s), 1);
        // And off again.
        s.vault_mut().turn_password_off().unwrap();
        drop(s);
        assert!(describe(&path).passwordless);
        assert!(unlock(&path, "long enough pw").is_err());
        let s = open_without_password(&path).unwrap();
        assert_eq!(kept(&s), 1);
        drop(s);

        // The recovery key opens it, and there is no password to replace.
        let s = unlock_with_recovery(&path, &words.join(" ")).unwrap();
        assert!(!s.needs_new_password());
        assert_eq!(kept(&s), 1);
    }

    #[test]
    fn verify_password_works() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = create(t.path().to_str().unwrap(), "V", "long enough pw", KDF).unwrap();
        let root = s.vault().root().to_path_buf();
        assert!(verify_password(&root, "long enough pw").is_ok());
        assert!(verify_password(&root, "nope nope nope").is_err());
    }
}
