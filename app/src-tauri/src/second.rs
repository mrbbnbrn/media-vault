//! Settings > Second copy: a whole copy of the vault in a folder you choose
//! (best on another drive), encrypted as the vault is and kept up to date.
//! How the copy is written, checked and repaired from is in
//! `vault_core::second`; here is when, with what manners, and what is said.
//!
//! One job at a time ("second" in the jobs ring): an update, a check of the
//! copy, or putting damaged originals of the vault right from it. It waits
//! while files are added and while the window is used, and stops at once
//! when you lock.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use tauri::State;
use vault_core::second::{self, Ask, CheckPlace, Checked, How, Outcome, Why};
use vault_core::vault::VaultHeader;
use vault_core::{Error, ObjectId, ObjectKind};

use crate::diskspace::{self, size_text};
use crate::session::{Session, friendly, log_error};
use crate::userbusy::{self, Work};
use crate::{Shared, begin_task, blocking, closing, diaglog, sess, storage, strays, throttle, util};

const KEY: &str = "second:setup";
/// Its name among the running tasks (`cancel_task`).
const TASK: &str = "second";
/// The first look after unlocking (the vault's own work comes first), and how often after that.
const FIRST_LOOK: Duration = Duration::from_secs(180);
const LOOK_EVERY: Duration = Duration::from_secs(60);
const DAY_MS: i64 = 24 * 3600 * 1000;
/// FAT32 holds no bigger file.
const FAT_LIMIT: u64 = u32::MAX as u64;

// ---- what is kept about it (in the library's settings) -----------------------------------------

/// When the copy is brought up to date by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum When {
    /// Only with the button.
    Off,
    Unlock,
    #[default]
    Day,
    Week,
}

/// A question an update ended with: nothing was changed, and no automatic
/// update runs until it is answered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Asked {
    /// An answer names the question it belongs to.
    pub id: String,
    pub text: String,
    /// What the button that goes on says.
    pub yes: String,
    /// What exactly was asked: a yes covers no more than that.
    pub about: Ask,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Setup {
    /// The copy's own id: how its folder is recognised, whatever letter its drive has.
    pub copy_id: String,
    /// Where it was last.
    pub path: String,
    pub when: When,
    /// Remind after so many days without an update (0: never).
    pub remind_days: u32,
    /// The last whole update (milliseconds since 1970). None: the first copy isn't finished.
    pub updated_at: Option<i64>,
    pub items: usize,
    pub bytes: u64,
    /// Which password and recovery words open the copy (see `key_mark`).
    pub key: String,
    pub checked_at: Option<i64>,
    /// What the last check said.
    pub check: String,
    pub check_ok: bool,
    /// Originals damaged in the vault that are good in the copy.
    pub healed: Vec<String>,
    /// Originals damaged in both.
    pub lost: usize,
    pub ask: Option<Asked>,
    /// It was answered with yes: the next updates go on with it until one is done.
    pub answered: bool,
    /// It was answered with "leave the copy as it is": no more reminders about it.
    pub left: bool,
    /// The last whole update, as the copy notes it too. When they differ, this
    /// isn't the vault the copy was made from last, and that is asked about.
    pub token: Option<String>,
    /// There is no room for an update beside the old copy.
    pub full: bool,
    /// Why the last automatic update didn't work.
    pub trouble: Option<String>,
    /// "Its drive isn't there" was said (once, until it is there again).
    pub said_missing: bool,
    pub reminded_at: i64,
    /// "The old password still opens it" was said for this header.
    pub said_key: String,
    /// Originals the checks found damaged there and in the vault, that were told about.
    pub said_bad: Vec<String>,
    /// What a check nobody asked for has to say, once someone is at the PC.
    pub say: Option<String>,
    /// That such a check didn't work was said (once, until one does).
    pub said_check: bool,
}

impl Default for Setup {
    fn default() -> Self {
        Setup {
            copy_id: String::new(),
            path: String::new(),
            when: When::default(),
            remind_days: 14,
            updated_at: None,
            items: 0,
            bytes: 0,
            key: String::new(),
            checked_at: None,
            check: String::new(),
            check_ok: true,
            healed: Vec::new(),
            lost: 0,
            ask: None,
            answered: false,
            left: false,
            token: None,
            full: false,
            trouble: None,
            said_missing: false,
            reminded_at: 0,
            said_key: String::new(),
            said_bad: Vec::new(),
            say: None,
            said_check: false,
        }
    }
}

fn read(conn: &Connection) -> Option<Setup> {
    let json: Option<String> = conn.query_row("SELECT value FROM settings WHERE key = ?", [KEY], |r| r.get(0)).optional().ok()?;
    serde_json::from_str::<Setup>(&json?).ok().filter(|st| !st.copy_id.is_empty())
}

fn write(conn: &Connection, st: &Setup) -> Result<(), String> {
    let json = serde_json::to_string(st).map_err(|e| e.to_string())?;
    util::quietly(conn, |c| {
        c.execute(
            "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [KEY, &json],
        )
    })
    .map(|_| ())
    .map_err(util::sql_err)
}

/// How far a check of the copy has come (`second::CheckPlace`).
const PLACE_KEY: &str = "second:check_place";

fn load_place(s: &Session, copy_id: &str) -> CheckPlace {
    let json: Option<String> = s.db().query_row("SELECT value FROM settings WHERE key = ?", [PLACE_KEY], |r| r.get(0)).ok();
    json.and_then(|j| serde_json::from_str::<CheckPlace>(&j).ok()).filter(|p| p.copy_id == copy_id).unwrap_or_default()
}

/// Kept in the library, unless something else holds it or it is being locked (another time then).
fn keep_place(s: &Session, place: &CheckPlace) {
    if s.is_closed() {
        return;
    }
    let (Some(db), Ok(json)) = (s.try_db(), serde_json::to_string(place)) else { return };
    util::quietly(&db, |c| {
        let _ = if place.is_begun() || place.told_missing {
            c.execute("INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", [PLACE_KEY, &json])
        } else {
            c.execute("DELETE FROM settings WHERE key = ?", [PLACE_KEY])
        };
    });
    drop(db);
    s.mark_dirty_soft();
}

fn load(s: &Session) -> Option<Setup> {
    read(&s.db())
}

/// Change what is noted (nothing, when the second copy was given up meanwhile).
fn note(s: &Session, f: impl FnOnce(&mut Setup)) {
    let db = s.db();
    if let Some(mut st) = read(&db) {
        f(&mut st);
        if write(&db, &st).is_ok() {
            s.mark_dirty_soft();
        }
    }
}

/// A library backup is put back: where the second copy is stays known.
pub fn carry_over(now: &Connection, back: &Connection) {
    match read(now) {
        Some(st) => {
            let _ = write(back, &st);
        }
        None => forget(back),
    }
}

/// The library belongs to a vault without a second copy (any more).
pub fn forget(conn: &Connection) {
    let _ = conn.execute("DELETE FROM settings WHERE key IN (?1, ?2)", [KEY, PLACE_KEY]);
}

/// Changes with the password and the recovery words.
fn key_mark(h: &VaultHeader) -> String {
    let slots = serde_json::to_vec(&(&h.password_slot, &h.recovery_slot, &h.open_slot)).unwrap_or_default();
    vault_core::stream::sha256_of(&slots[..]).map(|(hex, _)| hex).unwrap_or_default()
}

/// Why this vault can't have a second copy now (None: it can).
fn not_possible(s: &Session) -> Option<String> {
    if s.waits_for_yes() {
        return Some("The library was upgraded, but nothing is saved until you answer the question about that. Come back after it.".into());
    }
    let v = s.vault();
    if v.conversion().is_some() {
        return Some("The vault's encryption is being changed. Come back when that is done.".into());
    }
    if v.header().is_plain() {
        return Some("This vault isn't encrypted: its files are ordinary files, which any backup program can copy. The second copy is for encrypted vaults.".into());
    }
    match v.second_source() {
        Ok(_) => None,
        Err(Error::Invalid(_)) => Some("Some items of this old vault are still stored one file each. Move them into pack files first (Settings > Storage).".into()),
        Err(e) => Some(friendly(e)),
    }
}

// ---- drives ------------------------------------------------------------------------------------

fn is_it(dir: &Path, copy_id: &str) -> bool {
    second::marks(dir).is_some_and(|m| m.copy_id == copy_id)
}

/// The copy's folder: where it was last, or the same folder under another drive letter.
fn find(st: &Setup) -> Option<PathBuf> {
    let last = PathBuf::from(&st.path);
    if is_it(&last, &st.copy_id) {
        return Some(last);
    }
    drives::elsewhere(&last).into_iter().find(|p| is_it(p, &st.copy_id))
}

#[cfg(windows)]
mod drives {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};

    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW, GetVolumePathNameW};
    use windows_sys::Win32::System::Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SetThreadErrorMode};

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    fn text(w: &[u16]) -> String {
        String::from_utf16_lossy(w.split(|c| *c == 0).next().unwrap_or_default())
    }

    /// Which drive letters there are (changes when a drive comes or goes).
    pub fn letters() -> u32 {
        // SAFETY: no arguments.
        unsafe { GetLogicalDrives() }
    }

    /// `E:\x\copy` under every other letter of a fixed or removable drive.
    pub fn elsewhere(path: &Path) -> Vec<PathBuf> {
        let Some(s) = path.to_str() else { return Vec::new() };
        let mut c = s.chars();
        let (Some(letter), Some(':')) = (c.next(), c.next()) else { return Vec::new() };
        let rest = c.as_str();
        // An empty card reader must not put a Windows message on the screen.
        // SAFETY: only this thread's error mode; the old one isn't asked for.
        unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS, std::ptr::null_mut()) };
        let there = letters();
        (2u8..26)
            .filter(|i| (there >> i) & 1 == 1)
            .map(|i| (b'A' + i) as char)
            .filter(|l| !l.eq_ignore_ascii_case(&letter))
            .filter(|l| {
                let root = wide(std::ffi::OsStr::new(&format!("{l}:\\")));
                // SAFETY: a NUL-terminated path that outlives the call. (2: removable, 3: fixed.)
                matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3)
            })
            .map(|l| PathBuf::from(format!("{l}:{rest}")))
            .collect()
    }

    /// The drive (or the folder a drive is mounted in) a path is on.
    fn volume(path: &Path) -> Option<Vec<u16>> {
        let p = wide(path.as_os_str());
        let mut out = vec![0u16; p.len().max(300)];
        // SAFETY: both buffers outlive the call, and the length is the second one's.
        let ok = unsafe { GetVolumePathNameW(p.as_ptr(), out.as_mut_ptr(), out.len() as u32) };
        (ok != 0).then_some(out)
    }

    pub fn same(a: &Path, b: &Path) -> bool {
        let name = |p: &Path| volume(p).map(|v| text(&v).to_lowercase());
        matches!((name(a), name(b)), (Some(x), Some(y)) if x == y)
    }

    /// "NTFS", "exFAT", "FAT32"…
    pub fn file_system(path: &Path) -> Option<String> {
        let root = volume(path)?;
        let mut name = [0u16; 64];
        // SAFETY: the root is NUL-terminated, the name buffer has the length told; the rest isn't asked for.
        let ok = unsafe {
            GetVolumeInformationW(
                root.as_ptr(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                name.as_mut_ptr(),
                name.len() as u32,
            )
        };
        (ok != 0).then(|| text(&name))
    }
}

#[cfg(not(windows))]
mod drives {
    use std::path::{Path, PathBuf};

    pub fn letters() -> u32 {
        0
    }

    pub fn elsewhere(_path: &Path) -> Vec<PathBuf> {
        Vec::new()
    }

    pub fn same(a: &Path, b: &Path) -> bool {
        use std::os::unix::fs::MetadataExt;
        let dev = |p: &Path| p.ancestors().find_map(|p| std::fs::metadata(p).ok()).map(|m| m.dev());
        matches!((dev(a), dev(b)), (Some(x), Some(y)) if x == y)
    }

    pub fn file_system(_path: &Path) -> Option<String> {
        None
    }
}

fn max_file(dir: &Path) -> Option<u64> {
    drives::file_system(dir).filter(|f| f.to_uppercase().starts_with("FAT")).map(|_| FAT_LIMIT)
}

/// (The tests have only one drive: there it counts as another one, unless the folder's name says otherwise.)
fn same_drive(a: &Path, b: &Path) -> bool {
    drives::same(a, b) && (!cfg!(test) || b.ends_with("same drive"))
}

/// How fast a drive takes a big file (bytes a second): a moment's writing of
/// random bytes into a file that is removed again.
fn speed(dir: &Path) -> Option<f64> {
    use std::io::Write;
    let file = dir.join("media-vault-speed-test.tmp");
    let block = vault_core::crypto::random_bytes::<{ 1 << 16 }>().repeat(64); // 4 MB
    let t0 = Instant::now();
    let written = std::fs::File::create(&file).and_then(|mut f| {
        let mut n = 0u64;
        while n < 64 << 20 && t0.elapsed() < Duration::from_millis(1500) {
            f.write_all(&block)?;
            n += block.len() as u64;
        }
        f.sync_all()?;
        Ok(n)
    });
    let took = t0.elapsed().as_secs_f64();
    let _ = std::fs::remove_file(&file);
    written.ok().filter(|n| *n > 0).map(|n| n as f64 / took.max(0.001))
}

// ---- choosing the folder ---------------------------------------------------------------------------

/// What a second copy in the chosen folder would be like, before anything is made.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Offer {
    /// The folder the copy goes in (a new one inside the chosen one).
    pub path: String,
    /// It is this vault's second copy already: only what is new gets copied.
    pub again: bool,
    /// What a whole copy takes, and what is free there.
    pub bytes: u64,
    pub free: Option<u64>,
    /// About how long the first copy takes.
    pub seconds: Option<u64>,
    /// Why it can't go there.
    pub refused: Option<String>,
}

fn plain_path(p: &Path) -> PathBuf {
    // (Windows' own answer starts with \\?\, which nobody wants to read.)
    let full = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    match full.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(s) if !s.starts_with("UNC\\") => PathBuf::from(s),
        Some(_) => p.to_path_buf(),
        None => full,
    }
}

/// Where in the chosen folder the copy goes, or why it can't.
fn place(root: &Path, vault_id: &str, chosen: &Path) -> Result<(PathBuf, bool), String> {
    if !chosen.is_dir() {
        return Err("That folder isn't there.".into());
    }
    let (root, chosen) = (plain_path(root), plain_path(chosen));
    if chosen.starts_with(&root) {
        return Err("That folder is inside the vault. Choose one on another drive.".into());
    }
    if let Some(m) = second::marks(&chosen) {
        return if m.vault_id == vault_id { Ok((chosen, true)) } else { Err("That folder is the second copy of another vault. Choose another folder.".into()) };
    }
    if vault_core::is_vault(&chosen) {
        return Err("That folder is a vault itself. Choose the folder the second copy should go into.".into());
    }
    let name = format!("{} - second copy", crate::session::folder_name(&root));
    for n in 1..100 {
        let p = chosen.join(if n == 1 { name.clone() } else { format!("{name} {n}") });
        if second::marks(&p).is_some_and(|m| m.vault_id == vault_id) {
            return Ok((p, true));
        }
        if !p.exists() || std::fs::read_dir(&p).is_ok_and(|mut d| d.next().is_none()) {
            return Ok((p, false));
        }
    }
    Err("There are too many second copies in that folder already.".into())
}

fn look(s: &Session, chosen: &Path, measure: bool) -> Result<Offer, String> {
    if let Some(why) = not_possible(s) {
        return Err(why);
    }
    let root = s.vault().root().to_path_buf();
    let (src, waiting) = {
        let v = s.vault();
        (v.second_source().map_err(friendly)?, v.own_files(false).map_err(friendly)?)
    };
    let mut size = src.size().map_err(friendly)?;
    // (Files from the phone that go into a pack before the copy is made.)
    for (_, _, file) in waiting {
        let n = std::fs::metadata(file).map_or(0, |m| m.len());
        size.bytes += n;
        size.biggest = size.biggest.max(n);
    }
    let mut o = Offer { bytes: size.bytes, free: diskspace::free_bytes(chosen), ..Offer::default() };
    match place(&root, src.vault_id(), chosen) {
        Ok((path, again)) => (o.path, o.again) = (path.display().to_string(), again),
        Err(why) => {
            o.path = chosen.display().to_string();
            o.refused = Some(why);
            return Ok(o);
        }
    }
    if same_drive(&root, chosen) {
        o.refused = Some("This is the drive the vault is on: if it fails, both are gone, and it would only fill up. Choose a folder on another drive.".into());
        return Ok(o);
    }
    if max_file(chosen).is_some_and(|max| size.biggest > max) {
        o.refused = Some(too_big(size.biggest));
        return Ok(o);
    }
    if !o.again {
        // (A little more than the vault: its library is there twice for a moment.)
        let need = size.bytes + size.bytes / 100 + (64 << 20);
        if let Some(free) = o.free.filter(|f| *f < need) {
            o.refused = Some(format!("There isn't enough space: the copy takes {}, and {} is free there.", size_text(need), size_text(free)));
            return Ok(o);
        }
        if measure {
            o.seconds = speed(chosen).map(|v| (size.bytes as f64 / v).ceil() as u64);
            if o.seconds.is_none() {
                o.refused = Some("Nothing can be written in that folder. Choose another one.".into());
                return Ok(o);
            }
        }
    }
    Ok(o)
}

fn too_big(bytes: u64) -> String {
    format!(
        "This drive can't hold files over 4 GB (it is formatted as FAT32), and the vault has one of {}. Choose another drive, or format this one as exFAT or NTFS first (that empties it).",
        size_text(bytes)
    )
}

// ---- the job -----------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum What {
    Update,
    Check,
    Repair,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Running {
    pub what: What,
    /// Counts up with every job (the window knows by it what came late, after locking).
    pub run: u64,
    /// You started it (not by itself).
    pub by_hand: bool,
    /// Bytes (for a repair: files).
    pub done: u64,
    pub total: u64,
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

fn running() -> Option<Running> {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// What the window hears when a job ends, or when something is to be said.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Said {
    /// Something to show (None: only look at the page again).
    pub text: Option<String>,
    pub error: bool,
    /// A button next to it: "update", "repair" or "open" (the Settings page).
    pub button: Option<&'static str>,
    /// Items put right in the vault.
    pub repaired: Vec<i64>,
}

impl Said {
    fn ok(text: impl Into<String>) -> Said {
        Said { text: Some(text.into()), ..Said::default() }
    }

    fn error(text: impl Into<String>) -> Said {
        Said { text: Some(text.into()), error: true, ..Said::default() }
    }

    fn with(mut self, button: &'static str) -> Said {
        self.button = Some(button);
        self
    }
}

fn files(n: usize) -> String {
    if n == 1 { "1 file".into() } else { format!("{n} files") }
}

/// What a job is done with.
struct Job<'a> {
    s: &'a Session,
    st: Setup,
    dir: PathBuf,
    stop: &'a dyn Fn() -> bool,
    between: &'a dyn Fn(),
    progress: &'a dyn Fn(u64, u64),
}

/// How a job ended.
#[derive(Debug, PartialEq)]
enum End {
    Done(Said),
    Asks(Asked),
    Stopped,
}

impl Job<'_> {
    fn how(&self) -> How<'_> {
        How {
            stop: self.stop,
            between: self.between,
            progress: self.progress,
            free: &diskspace::free_bytes,
            max_file: max_file(&self.dir),
            ..How::until(self.stop)
        }
    }

    fn explain(&self, e: Error) -> String {
        match e {
            Error::NotItsCopy(_) => "That folder isn't the second copy of this vault any more (it was opened as a vault of its own, or something else is there). Choose a folder again.".into(),
            Error::NoSpace { need, free } => format!(
                "The second copy's drive is too full: an update needs {}, and {} is free there, so {} is missing. The old copy stays until the new one is whole.",
                size_text(need),
                size_text(free),
                size_text(need - free.min(need))
            ),
            Error::FileTooBig(n) => too_big(n),
            Error::Waiting(n) => format!(
                "The old copy isn't deleted yet: {} from your phone still {} to go into a pack file first (the vault's drive may be too full for that). Free some space on the vault's drive and update again.",
                files(n),
                if n == 1 { "has" } else { "have" }
            ),
            Error::Invalid(m) if m.contains("already open") => "The second copy is open in another program. Close it there and try again.".into(),
            Error::Io(_) if !self.s.vault().root().is_dir() => "The vault's drive isn't there any more.".into(),
            Error::Io(_) if !is_it(&self.dir, &self.st.copy_id) => "The second copy's drive isn't there any more. What was copied is kept; the next update goes on from there.".into(),
            Error::Io(e) if diskspace::is_full_error(&e.to_string()) => "The second copy's drive is full.".into(),
            e => friendly(e),
        }
    }

    /// `answer`: yes to the question with this id. `start_over`: when there is
    /// no room beside the old copy, that one is deleted first.
    fn update(&self, answer: Option<&str>, start_over: bool) -> Result<End, String> {
        let s = self.s;
        if let Some(why) = not_possible(s) {
            return Err(why);
        }
        if start_over && !self.st.healed.is_empty() {
            return Err("Some files are damaged or missing in the vault and only good in the second copy. Repair them from it first.".into());
        }
        let answered = self.st.ask.as_ref().filter(|a| self.st.answered || answer == Some(a.id.as_str()));
        if answered.is_some() {
            note(s, |st| (st.answered, st.left) = (true, false));
        }
        if s.vault().packs().needs_mending() {
            storage::mend(s)?;
        }
        let packed = storage::pack_apart(s, self.stop)?;
        if (self.stop)() {
            return Ok(End::Stopped);
        }
        if s.is_dirty() {
            s.save()?;
        }
        let (src, key, left_out) = {
            let v = s.vault();
            let waiting = v.own_files(false).map_err(friendly)?;
            (v.second_source().map_err(friendly)?, key_mark(v.header()), waiting.iter().filter(|f| !s.is_retired(&f.1)).count())
        };
        // (On its own line: the vault must not be held while the copy is made, or locking would wait for it.)
        let older = s.vault().packs().is_older();
        let t0 = Instant::now();
        let out = second::update(&src, &self.dir, &self.st.copy_id, &How {
            token: self.st.token.as_deref(),
            older,
            answer: answered.map(|a| &a.about),
            start_over,
            ..self.how()
        });
        let secs = t0.elapsed().as_secs_f64();
        match out {
            Ok(Outcome::Done(u)) => {
                diaglog::note(&format!(
                    "second copy: up to date after {secs:.1} s, {} copied, {} packs removed, {} damaged in the vault but good there, {} damaged",
                    size_text(u.copied),
                    u.packs_removed,
                    u.healed.len(),
                    u.lost.len()
                ));
                note(s, |st| {
                    st.updated_at = Some(util::now_ms());
                    (st.items, st.bytes, st.key, st.lost) = (u.items, u.bytes, key, u.lost.len());
                    // (What was deleted since is nothing to repair.)
                    let packs = s.vault().packs();
                    st.healed.retain(|h| ObjectId::from_hex(h).is_ok_and(|id| packs.contains(&id)));
                    for id in &u.healed {
                        let hex = id.to_hex();
                        if !st.healed.contains(&hex) {
                            st.healed.push(hex);
                        }
                    }
                    (st.ask, st.trouble, st.said_missing) = (None, None, false);
                    (st.answered, st.left, st.full, st.token) = (false, false, false, Some(u.token.clone()));
                });
                // At once: a crash before the vault knows of this update means a needless question.
                let _ = s.save();
                let repairable = load(s).map_or(0, |st| st.healed.len());
                let mut text = format!("The second copy is up to date: {}, {}.", files(u.items), size_text(u.bytes));
                // (One that came just now is no trouble.)
                let stuck = left_out > 0 && (packed.no_room > 0 || packed.failed > 0 || packed.bad > 0);
                if left_out > 0 {
                    text.push_str(&not_in_it(left_out, &packed));
                }
                if u.lost.is_empty() && repairable == 0 && !stuck {
                    return Ok(End::Done(Said::ok(text)));
                }
                if !u.lost.is_empty() {
                    text.push_str(&format!(" {} damaged in the vault and couldn't be copied: “Check for damage” shows which.", is_are(u.lost.len())));
                }
                if repairable > 0 {
                    text.push_str(&format!(" {} damaged or missing in the vault, but good in the second copy.", is_are(repairable)));
                    return Ok(End::Done(Said::error(text).with("repair")));
                }
                Ok(End::Done(Said::error(text)))
            }
            Ok(Outcome::Stopped) => {
                diaglog::note(&format!("second copy: update stopped after {secs:.1} s"));
                Ok(End::Stopped)
            }
            Ok(Outcome::Asks(a)) => {
                diaglog::note("second copy: not updated, a question first");
                Ok(End::Asks(question(a)))
            }
            Err(e) => {
                diaglog::note(&format!("second copy: update FAILED after {secs:.1} s: {}", log_error(&e)));
                let full = matches!(e, Error::NoSpace { .. }) && self.st.updated_at.is_some();
                note(s, |st| st.full = full);
                Err(self.explain(e))
            }
        }
    }

    /// Files from the phone go into a pack first (why they can't is told by the next update).
    fn pack_first(&self) {
        if let Err(e) = storage::pack_apart(self.s, self.stop)
            && !self.s.is_closed()
        {
            diaglog::note(&format!("second copy: files from the phone couldn't be put into a pack: {e}"));
        }
    }

    /// Going on from where the last check stopped. `most`: one nobody asked for,
    /// that leaves the rest for another time after so many bytes.
    fn check(&self, most: Option<u64>) -> Result<End, String> {
        self.pack_first();
        let src = self.s.vault().second_source().map_err(friendly)?;
        let t0 = Instant::now();
        let mut place = load_place(self.s, &self.st.copy_id);
        let told_missing = place.told_missing;
        let c = second::check_on(&src, &self.dir, &self.st.copy_id, &self.how(), &mut place, most, &|p| keep_place(self.s, p));
        // (Also when it was stopped or went wrong: what was read counts.)
        keep_place(self.s, &place);
        let c = c.map_err(|e| {
            diaglog::note(&format!("second copy: check FAILED: {}", log_error(&e)));
            self.explain(e)
        })?;
        diaglog::note(&format!(
            "second copy: {} files ({}) checked in {:.0} s, {} written again, {} damaged in both{}{}{}",
            c.objects,
            size_text(c.bytes),
            t0.elapsed().as_secs_f64(),
            c.mended,
            c.damaged.len() + c.made_damaged,
            if c.needs_update { ", something missing" } else { "" },
            if c.drive.is_some() { ", THE DRIVE STOPPED ANSWERING" } else { "" },
            if c.stopped { ", stopped" } else if c.more { ", the rest another time" } else { "" },
        ));
        if c.stopped {
            return Ok(End::Stopped);
        }
        if let Some(why) = &c.drive {
            return Err(format!("The second copy's drive stopped answering, so the check couldn't finish ({why}). Is it connected well?"));
        }
        // What is missing there is copied again at once. (By itself only when updates run by themselves.)
        let may = most.is_none() || (self.st.when != When::Off && self.st.ask.is_none());
        let refilled = match (c.needs_update && may).then(|| self.update(None, false)).transpose()? {
            Some(End::Stopped) => return Ok(End::Stopped),
            Some(End::Asks(a)) => return Ok(End::Asks(a)),
            other => other.is_some(),
        };
        let bad: Vec<String> = c.damaged.iter().map(|id| id.to_hex()).collect();
        let missing = c.needs_update && !refilled;
        // (That something is missing: once for the whole check, not after every part.)
        if most.is_some() && (missing && !told_missing || bad.iter().any(|b| !self.st.said_bad.contains(b))) {
            let mut text = "The second copy was checked by itself.".to_string();
            if !bad.is_empty() {
                text.push_str(&format!(" {} damaged there and in the vault: “Check for damage” shows which.", is_are(bad.len())));
            }
            if missing {
                text.push_str(" Something is missing there: an update copies it again.");
            }
            note(self.s, |st| st.say = Some(text));
        }
        if missing && !told_missing && most.is_some() && (c.more || c.objects == 0) {
            place.told_missing = true;
            keep_place(self.s, &place);
        }
        if c.more {
            note(self.s, |st| st.said_bad.extend(bad.into_iter().filter(|b| !self.st.said_bad.contains(b))));
            return Ok(End::Stopped);
        }
        // Its library was damaged, so there was nothing to go by: now there is (the next check reads it all).
        if c.needs_update && c.objects == 0 {
            note(self.s, |st| st.checked_at = None);
            let text = "The second copy's list of files was damaged";
            return Ok(End::Done(if refilled { Said::ok(format!("{text}, and was written again. Check it once more.")) } else { Said::error(format!("{text}. Update the copy, then check it again.")) }));
        }
        let (mut text, mut ok) = verdict(&c, refilled);
        if missing {
            (text, ok) = (format!("{text} Something is missing there: update it."), false);
        }
        note(self.s, |st| {
            st.checked_at = Some(util::now_ms());
            (st.check, st.check_ok) = (text.clone(), ok);
            st.said_bad = bad;
        });
        Ok(End::Done(if ok { Said::ok(text) } else { Said::error(text) }))
    }

    /// Originals of the vault that are damaged or gone: from the copy. `only`:
    /// these items. Without: those the updates found.
    fn repair(&self, only: Option<&[i64]>) -> Result<End, String> {
        let s = self.s;
        let hexes: Vec<String> = match only {
            None => self.st.healed.clone(),
            Some([]) => Vec::new(),
            Some(ids) => {
                let db = s.db();
                let mut st = db.prepare(&format!("SELECT DISTINCT object_id FROM media WHERE id IN ({})", util::id_list(ids))).map_err(util::sql_err)?;
                st.query_map([], |r| r.get(0)).map_err(util::sql_err)?.collect::<rusqlite::Result<_>>().map_err(util::sql_err)?
            }
        };
        let objects: Vec<ObjectId> = hexes.iter().filter_map(|h| ObjectId::from_hex(h).ok()).collect();
        self.pack_first();
        let src = s.vault().second_source().map_err(friendly)?;
        let r = second::repair(&src, &self.dir, &objects, &self.how()).map_err(|e| {
            diaglog::note(&format!("second copy: repair FAILED: {}", log_error(&e)));
            self.explain(e)
        });
        // (Also after an error: what was put right until then has a new place.)
        s.mark_dirty();
        let saved = s.save();
        let r = r?;
        saved?;
        // (A damaged one that was still a file of its own: the good one in a pack takes its place.)
        self.pack_first();
        diaglog::note(&format!("second copy: {} originals put right from it, {} were fine, {} not good there either, {} couldn't be read", r.put_right.len(), r.fine.len(), r.not.len(), r.unreadable.len()));
        let right: Vec<String> = r.put_right.iter().map(|id| id.to_hex()).collect();
        // Whatever was looked at is good now, or can't be helped.
        let left: Vec<String> = if r.stopped { self.st.healed.iter().filter(|h| !right.contains(h)).cloned().collect() } else { r.unreadable.iter().map(|id| id.to_hex()).collect() };
        note(s, |st| st.healed.retain(|h| left.contains(h) || !hexes.contains(h)));
        let repaired = items_of(s, &right)?;
        if r.stopped && right.is_empty() {
            return Ok(End::Stopped);
        }
        let mut text = match right.len() {
            0 => "Nothing was put right.".to_string(),
            n => format!("{} good again, from the second copy.", is_are(n)),
        };
        if !r.not.is_empty() {
            text.push_str(&format!(" {} damaged or missing in the second copy too.", is_are(r.not.len())));
        }
        text.push_str(&couldnt_read(&r));
        let said = if r.not.is_empty() && r.unreadable.is_empty() { Said::ok(text) } else { Said::error(text) };
        Ok(End::Done(Said { repaired, ..said }))
    }

    /// Originals only the copy has are stored in the vault again, and come in
    /// the folder "Recovered" with their old names. Nothing in the vault changes otherwise.
    fn bring(&self) -> Result<End, String> {
        let s = self.s;
        let src = s.vault().second_source().map_err(friendly)?;
        let theirs = second::copys_library(&src, &self.dir, &self.st.copy_id).map_err(|e| self.explain(e))?;
        let ids = originals_in(&theirs)?;
        let mut need = 0u64;
        let mut missing = Vec::new();
        {
            let v = s.vault();
            let sizes = v.packs().sizes().map_err(friendly)?;
            for (id, size) in ids {
                if !v.has_original(&id, &sizes) {
                    need += size;
                    missing.push(id);
                }
            }
        }
        // (1 GB stays free: the vault has to be able to save.)
        let need = need + need / 100 + (1 << 30);
        if let Some(free) = diskspace::free_bytes(s.vault().root()).filter(|f| *f < need) {
            return Err(format!("The vault's drive is too full for them: {} is needed there, and {} is free.", size_text(need), size_text(free)));
        }
        strays::keep_names(&theirs, &s.db())?;
        drop(theirs);
        let r = second::repair(&src, &self.dir, &missing, &self.how()).map_err(|e| self.explain(e));
        s.mark_dirty();
        s.save()?;
        let r = r?;
        // (Some are still in the vault's packs, although their items were deleted for good.)
        let here: Vec<ObjectId> = r.put_right.iter().chain(&r.fine).copied().collect();
        let back = strays::bring_back(s, &here)?;
        diaglog::note(&format!("second copy: {} originals brought into the vault from it, {} were still there, {} not good there, {} couldn't be read", r.put_right.len(), r.fine.len(), r.not.len(), r.unreadable.len()));
        if r.stopped {
            return Ok(End::Stopped);
        }
        // What is left of the question? (Not while the copy may have something that couldn't be read just now.)
        if r.unreadable.is_empty()
            && let Ok(End::Asks(a)) = self.update(None, false)
        {
            ask(s, a);
        }
        let mut text = format!("{} back in the vault{}.", is_are(here.len()), if back > 0 { ", in the folder “Recovered”" } else { "" });
        if !r.not.is_empty() {
            text.push_str(&format!(" {} damaged in the second copy.", is_are(r.not.len())));
        }
        text.push_str(&couldnt_read(&r));
        Ok(End::Done(if r.not.is_empty() && r.unreadable.is_empty() { Said::ok(text) } else { Said::error(text) }))
    }
}

/// What to say about those the copy's drive didn't give this time.
/// Files from the phone that couldn't go into a pack, so the copy doesn't have them yet, and why.
fn not_in_it(n: usize, p: &storage::Packed) -> String {
    let (are, they) = if n == 1 { ("isn't", "it") } else { ("aren't", "them") };
    let why = if p.no_room > 0 {
        format!("the vault's drive is too full to put {they} into a pack file ({} has to be free there)", size_text(p.no_room))
    } else if p.bad > 0 {
        "the vault's drive gave back something else than was written to it. Check that drive or its cable".to_string()
    } else if p.failed > 0 {
        format!("the vault's drive can't read {they}. “Check for damage” shows which")
    } else {
        "the next update copies ".to_string() + they
    };
    format!(" {} from your phone {are} in it yet: {why}.", files(n))
}

fn couldnt_read(r: &second::Repaired) -> String {
    match r.unreadable.len() {
        0 => String::new(),
        n => format!(" {n} couldn't be read from the second copy this time: try again."),
    }
}

/// The originals a library's items name, with their sizes.
fn originals_in(conn: &Connection) -> Result<Vec<(ObjectId, u64)>, String> {
    let mut st = conn.prepare("SELECT object_id, MAX(size) FROM media GROUP BY object_id").map_err(util::sql_err)?;
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))).map_err(util::sql_err)?;
    let all = rows.collect::<rusqlite::Result<Vec<_>>>().map_err(util::sql_err)?;
    Ok(all.into_iter().filter_map(|(h, n)| Some((ObjectId::from_hex(&h).ok()?, n.max(0) as u64))).collect())
}

/// A question is kept until it is answered; no automatic update runs until then.
fn ask(s: &Session, a: Asked) {
    note(s, |st| {
        // (The same again, after "leave it": still left.)
        let same = st.ask.as_ref().is_some_and(|b| b.about.why == a.about.why && b.about.gone == a.about.gone);
        (st.left, st.answered, st.reminded_at) = (st.left && same, false, util::now_ms());
        st.ask = Some(a);
    });
}

fn is_are(n: usize) -> String {
    format!("{} {}", files(n), if n == 1 { "is" } else { "are" })
}

fn items_of(s: &Session, objects: &[String]) -> Result<Vec<i64>, String> {
    let db = s.db();
    let mut st = db.prepare("SELECT id FROM media WHERE object_id = ?").map_err(util::sql_err)?;
    let mut out = Vec::new();
    for o in objects {
        out.extend(st.query_map([o], |r| r.get::<_, i64>(0)).map_err(util::sql_err)?.flatten());
    }
    Ok(out)
}

/// What a check says, and whether all is well now.
fn verdict(c: &Checked, refilled: bool) -> (String, bool) {
    let bad = c.damaged.len();
    let mut text = if bad == 0 { "The second copy is good".to_string() } else { "Most of the second copy is good".to_string() };
    text.push_str(&format!(": {} read back.", size_text(c.bytes)));
    if c.mended > 0 {
        text.push_str(&format!(" {} damaged there and {} written again from the vault.", is_are(c.mended), if c.mended == 1 { "was" } else { "were" }));
    }
    if refilled {
        text.push_str(" Something was missing there and was copied again.");
    }
    if bad > 0 {
        text.push_str(&format!(" {} damaged there and in the vault: “Check for damage” shows which.", is_are(bad)));
    }
    if c.made_damaged > 0 {
        text.push_str(" (Some thumbnails are damaged too; the app makes those again.)");
    }
    (text, bad == 0)
}

fn question(a: Ask) -> Asked {
    let (n, it) = (a.gone.items, if a.gone.items == 1 { "it" } else { "them" });
    let mut text = match a.why {
        Why::Fewer => format!(
            "{n} of the second copy's {} ({}) {} in the vault any more. If you didn't delete {it}, leave the copy as it is.",
            files(a.gone.of),
            size_text(a.gone.bytes),
            if n == 1 { "isn't" } else { "aren't" },
        ),
        Why::Apart => "This isn't the vault the second copy was made from last: the vault was put back from an older folder or library, another PC updated the copy, or the last update wasn't noted.".into(),
        Why::Changed => "The second copy was changed by something else since its last update (opened as a vault, or put back from somewhere).".into(),
        Why::Unreadable => "The second copy's list of files is gone or can't be read any more, so nobody can tell what only the copy has. Making it like the vault copies everything anew.".into(),
    };
    if a.why != Why::Unreadable {
        if n > 0 {
            let size = if a.why == Why::Fewer { String::new() } else { format!(" ({})", size_text(a.gone.bytes)) };
            text.push_str(&format!(" Making the copy like the vault deletes {}{size} for good that only the copy has.", files(n)));
        } else {
            text.push_str(" The copy has no file the vault lacks, but its folders, names and faces may be newer.");
        }
        if a.new > 0 && a.why != Why::Fewer {
            text.push_str(&format!(" {} only in the vault.", is_are(a.new)));
        }
    }
    Asked { id: hex::encode(vault_core::crypto::random_bytes::<8>()), text, yes: "Make the copy like the vault".into(), about: a }
}

const OWN_VAULT: &str = "The second copy was opened as a vault of its own, so it isn't updated any more. Choose a folder for a new second copy, or stop keeping one (Settings > Second copy).";

/// The folder is there, but without its mark: it was taken over as a vault.
fn is_own_vault(s: &Session, st: &Setup) -> bool {
    vault_core::read_header(Path::new(&st.path)).is_ok_and(|h| h.second_copy.is_none() && h.vault_id == s.vault().header().vault_id)
}

/// The copy's folder (its drive may have another letter now).
fn arrive(s: &Session) -> Result<(Setup, PathBuf), String> {
    let st = load(s).ok_or("No second copy is set up.")?;
    let dir = find(&st).ok_or_else(|| match is_own_vault(s, &st) {
        true => OWN_VAULT,
        false => "The second copy's drive isn't connected (or its folder was moved: then choose it again).",
    })?;
    let path = dir.display().to_string();
    if path != st.path {
        note(s, |st| st.path = path);
    }
    Ok((st, dir))
}

/// Run a job to its end and tell the window. `by_hand`: you pressed a button
/// (it waits less for the window, and says when all went well). `only_while`:
/// it ends as soon as this doesn't hold any more, instead of waiting for the window.
fn run(inner: &Shared, s: &Arc<Session>, cancel: &AtomicBool, what: What, by_hand: bool, only_while: Option<&dyn Fn() -> bool>, job: impl FnOnce(&Job) -> Result<End, String>) -> Result<End, String> {
    static RUNS: AtomicU64 = AtomicU64::new(0);
    let number = RUNS.fetch_add(1, Ordering::SeqCst) + 1;
    let tell = Mutex::new(throttle::Throttle::new());
    let progress = |done: u64, total: u64| {
        if s.is_closed() {
            return;
        }
        let r = Running { what, run: number, by_hand, done, total };
        *RUNNING.lock().unwrap_or_else(|e| e.into_inner()) = Some(r.clone());
        if tell.lock().unwrap_or_else(|e| e.into_inner()).ready(done >= total) {
            closing::tell("second-progress", r);
        }
    };
    let stop = || cancel.load(Ordering::SeqCst) || s.is_closed() || s.is_converting() || only_while.is_some_and(|w| !w());
    let between = || {
        // A repair holds the imports' turn itself.
        let adding = || what != What::Repair && !inner.imports.lock().unwrap_or_else(|e| e.into_inner()).is_empty();
        while adding() && !stop() {
            std::thread::sleep(Duration::from_millis(300));
        }
        // (Background work that is paused: what you start by hand still runs.)
        if only_while.is_none() && !(by_hand && userbusy::now().paused) {
            userbusy::give_way_for(if by_hand { Work::Asked } else { Work::Quiet }, &stop);
        }
    };
    progress(0, 0);
    let ended = arrive(s).and_then(|(st, dir)| job(&Job { s, st, dir, stop: &stop, between: &between, progress: &progress }));
    *RUNNING.lock().unwrap_or_else(|e| e.into_inner()) = None;
    inner.tasks.lock().unwrap_or_else(|e| e.into_inner()).remove(TASK);
    if let Ok(End::Asks(a)) = &ended {
        ask(s, a.clone());
    }
    if s.vault().packs().take_held_back() && !s.is_closed() {
        // Space that couldn't be given back while the packs were being read.
        storage::reclaim_soon(inner.clone(), s.clone(), Duration::from_secs(5));
    }
    ended
}

/// How a job you started ended, for the window.
fn said(ended: Result<End, String>) -> Said {
    match ended {
        Ok(End::Done(x)) => x,
        Ok(End::Asks(a)) => Said::error(format!("The second copy wasn't updated. {}", a.text)).with("open"),
        Ok(End::Stopped) => Said::ok("Stopped. What was done so far is kept."),
        Err(e) => Said::error(e),
    }
}

fn by_hand(inner: &Shared, s: &Arc<Session>, what: What, job: impl FnOnce(&Job) -> Result<End, String> + Send + 'static) -> Result<(), String> {
    let cancel = begin_task(inner, TASK)?;
    let (inner, s) = (inner.clone(), s.clone());
    std::thread::spawn(move || {
        // A repair writes into the vault's packs: not while files are added.
        let _turn = (what == What::Repair).then(|| storage::take_turn(&inner.import_gate));
        let ended = run(&inner, &s, &cancel, what, true, None, job);
        // Told in every case: a job without an end would keep the next vault open.
        closing::tell("second-done", if s.is_closed() { Said::default() } else { said(ended) });
    });
    Ok(())
}

/// A check nobody asked for found these items damaged (away.rs): those the
/// copy has good are put right from it, when its drive is there and nothing
/// else is being done with it. (Every part is authenticated before it is
/// taken, and what was stored is read back.) It ends as soon as `go` doesn't
/// hold any more. Returns the items that are good now.
pub(crate) fn repair_by_itself(inner: &Shared, s: &Arc<Session>, items: &[i64], go: &dyn Fn() -> bool) -> Vec<i64> {
    let there = load(s).is_some_and(|st| st.updated_at.is_some() && find(&st).is_some());
    if !there || running().is_some() || not_possible(s).is_some() {
        return Vec::new();
    }
    // It writes into the vault's packs: not while files are added (or anything
    // else has that turn: another time then), and not for longer than nobody needs it.
    if !go() {
        return Vec::new();
    }
    let _turn = match inner.import_gate.try_lock() {
        Ok(g) => g,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return Vec::new(),
    };
    let Ok(cancel) = begin_task(inner, TASK) else { return Vec::new() };
    let ended = run(inner, s, &cancel, What::Repair, false, Some(go), |j| j.repair(Some(items)));
    let repaired = match ended {
        Ok(End::Done(x)) => x.repaired,
        _ => Vec::new(),
    };
    // (Without a word: away.rs says it.)
    closing::tell("second-done", if s.is_closed() { Said::default() } else { Said { repaired: repaired.clone(), ..Said::default() } });
    repaired
}

/// After this long the whole copy is read back again, a part at a time.
const CHECK_EVERY: i64 = 30 * DAY_MS;

fn check_due(st: &Setup, begun: bool, now: i64) -> bool {
    // (A date in the future: the clock was wrong then.)
    st.updated_at.is_some() && (begun || st.checked_at.is_none_or(|at| now - at >= CHECK_EVERY || at > now + DAY_MS))
}

/// A part of the copy is read back while nobody is at the PC (away.rs), when
/// it is time for that and its drive is there; `go`: as long as this holds.
/// `looked`: when it wasn't there, it is only looked for again once a drive
/// has come (or an hour has passed), so no other drive is kept awake for it.
/// None: there was nothing to do. False: it didn't work.
pub(crate) fn check_by_itself(inner: &Shared, s: &Arc<Session>, looked: &mut Option<(u32, Instant)>, go: &dyn Fn() -> bool) -> Option<bool> {
    let st = load(s)?;
    if !check_due(&st, load_place(s, &st.copy_id).is_begun(), util::now_ms()) || running().is_some() || not_possible(s).is_some() {
        return None;
    }
    let letters = drives::letters();
    if looked.is_some_and(|(l, at)| l == letters && at.elapsed() < Duration::from_secs(3600)) {
        return None;
    }
    *looked = None;
    if find(&st).is_none() {
        *looked = Some((letters, Instant::now()));
        return None;
    }
    let cancel = begin_task(inner, TASK).ok()?;
    let ended = run(inner, s, &cancel, What::Check, false, Some(go), |j| j.check(Some(crate::away::part_of(st.bytes))));
    if !s.is_closed() {
        match &ended {
            Ok(End::Asks(a)) => note(s, |st| (st.say, st.said_check) = (Some(format!("The second copy wasn't updated. {}", a.text)), false)),
            Ok(_) if st.said_check => note(s, |st| st.said_check = false),
            // (Pulled out in the middle: nothing to say.)
            Err(e) if !st.said_check && find(&st).is_some() => note(s, |st| (st.say, st.said_check) = (Some(format!("The second copy couldn't be checked. {e}")), true)),
            _ => {}
        }
    }
    // (Without a word: `news` has it, for when someone is there.)
    closing::tell("second-done", Said::default());
    Some(ended.is_ok())
}

/// What a check nobody asked for has to say, once.
pub(crate) fn news(s: &Session) -> Option<Said> {
    let text = load(s)?.say?;
    note(s, |st| st.say = None);
    Some(Said::error(text).with("open"))
}

/// Before the vault's files are all written anew (its encryption is taken
/// off): a running job ends, and lets go of the pack files.
pub fn stop_and_wait(inner: &crate::Inner, s: &Session) {
    if let Some(c) = inner.tasks.lock().unwrap_or_else(|e| e.into_inner()).get(TASK) {
        c.store(true, Ordering::SeqCst);
    }
    let end = Instant::now() + Duration::from_secs(20);
    while s.vault().packs().is_pinned() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
    }
}

// ---- by itself --------------------------------------------------------------------------------------

/// What this opening of the vault has seen so far.
#[derive(Default)]
struct Watch {
    /// "After each unlock": it was.
    done: bool,
    /// Not again before this.
    rest: Option<Instant>,
    /// The drive letters when the copy wasn't found (looked for again when they change).
    missing_at: Option<(u32, Instant)>,
}

/// Is it time to bring the copy up to date?
fn due(st: &Setup, now: i64, done: bool, key: &str) -> bool {
    if st.when == When::Off || (st.ask.is_some() && !st.answered) {
        return false;
    }
    if st.answered {
        return true; // what you said yes to isn't done yet
    }
    let Some(at) = st.updated_at else { return true }; // the first copy was cut short
    // (A new password, or a clock that was wrong.)
    if st.key != key || at > now + DAY_MS {
        return true;
    }
    match st.when {
        When::Off => false,
        When::Unlock => !done,
        When::Day => now - at >= DAY_MS,
        When::Week => now - at >= 7 * DAY_MS,
    }
}

/// Days since the last update, when it is time to say so.
fn late(st: &Setup, now: i64) -> Option<i64> {
    let days = (now - st.updated_at?) / DAY_MS;
    (st.remind_days > 0 && days >= st.remind_days as i64 && now - st.reminded_at >= DAY_MS).then_some(days)
}

/// While the vault is open: updates the copy when it's time, and says (once)
/// when it can't be.
pub fn start(inner: Shared, s: Arc<Session>) {
    if crate::selftest::enabled() {
        return;
    }
    std::thread::spawn(move || {
        let mut w = Watch::default();
        let mut wait = FIRST_LOOK;
        loop {
            let next = Instant::now() + wait;
            while Instant::now() < next {
                std::thread::sleep(Duration::from_millis(500));
                if s.is_closed() {
                    return;
                }
            }
            wait = LOOK_EVERY;
            if let Some(said) = look_after(&inner, &s, &mut w) {
                closing::tell("second-done", if s.is_closed() { Said::default() } else { said });
            }
        }
    });
}

/// One look: an update when it is due. Returns what there is to say.
fn look_after(inner: &Shared, s: &Arc<Session>, w: &mut Watch) -> Option<Said> {
    let st = load(s)?;
    let now = util::now_ms();
    let key = key_mark(s.vault().header());
    let held = running().is_some() || s.in_trouble() || not_possible(s).is_some();
    if due(&st, now, w.done, &key) && !held && w.rest.is_none_or(|t| Instant::now() >= t) {
        let letters = drives::letters();
        let looked = w.missing_at.is_some_and(|(l, at)| l == letters && at.elapsed() < Duration::from_secs(600));
        let here = !looked && find(&st).is_some();
        if here {
            w.missing_at = None;
            let cancel = begin_task(inner, TASK).ok()?;
            let ended = run(inner, s, &cancel, What::Update, false, None, |j| j.update(None, false));
            return match ended {
                Ok(End::Done(x)) => {
                    w.done = true;
                    // All well, or nothing that wasn't said before: the page shows it.
                    let news = load(s).is_some_and(|now| (now.lost, &now.healed) != (st.lost, &st.healed));
                    Some(if x.error && news { x } else { Said::default() })
                }
                Ok(End::Stopped) => {
                    w.done = true;
                    w.rest = Some(Instant::now() + Duration::from_secs(12 * 3600));
                    Some(Said::default())
                }
                asks @ Ok(End::Asks(_)) => Some(said(asks)),
                Err(e) => {
                    w.rest = Some(Instant::now() + Duration::from_secs(1800));
                    // Said once, until an update works again.
                    let before = load(s).and_then(|st| st.trouble);
                    note(s, |st| st.trouble = Some(e.clone()));
                    Some(if before.is_none() { Said::error(format!("The second copy couldn't be updated. {e}")).with("open") } else { Said::default() })
                }
            };
        }
        if !looked {
            w.missing_at = Some((letters, Instant::now()));
        }
        if !st.said_missing {
            note(s, |st| (st.said_missing, st.reminded_at) = (true, now));
            let text = if is_own_vault(s, &st) { OWN_VAULT } else { "The second copy's drive isn't connected. It is updated when it is." };
            return Some(Said::ok(text).with("open"));
        }
    }
    if held {
        return None;
    }
    if let Some(days) = late(&st, now) {
        note(s, |st| st.reminded_at = now);
        return Some(Said::ok(format!("The second copy was last updated {days} days ago.")).with(if st.ask.is_some() { "open" } else { "update" }));
    }
    // No update runs until the question is answered: said again every week, also without reminders.
    if st.ask.is_some() && !st.answered && !st.left && now - st.reminded_at >= 7 * DAY_MS {
        note(s, |st| st.reminded_at = now);
        return Some(Said::ok("The second copy isn't updated: there is a question about it first.").with("open"));
    }
    if st.when == When::Off && st.updated_at.is_some() && st.key != key && st.said_key != key {
        note(s, |st| st.said_key = key);
        return Some(Said::ok("The second copy still opens with the password from before. It gets the new one with its next update.").with("update"));
    }
    None
}

// ---- commands --------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// Why this vault can't have one (None: it can).
    not_possible: Option<String>,
    /// None: not set up.
    copy: Option<CopyInfo>,
    running: Option<Running>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CopyInfo {
    path: String,
    /// Its drive is connected.
    here: bool,
    when: When,
    remind_days: u32,
    updated_at: Option<i64>,
    items: usize,
    bytes: u64,
    checked_at: Option<i64>,
    check: String,
    check_ok: bool,
    /// A check stopped part way: the next one goes on from there.
    check_begun: bool,
    /// The password (or the recovery words) changed since: the one from before opens the copy.
    old_password: bool,
    /// Originals damaged in the vault that the copy has good.
    repairable: usize,
    lost: usize,
    ask: Option<Question>,
    /// No room for an update: the copy can be started over.
    full: bool,
    trouble: Option<String>,
}

/// A question, for the window.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    id: String,
    text: String,
    yes: String,
    copy_at: Option<u64>,
    vault_at: Option<u64>,
    copy_items: Option<usize>,
    vault_items: usize,
    /// Originals only the copy has: they can be brought into the vault.
    only_copy: usize,
    only_vault: usize,
    /// You said to leave the copy as it is.
    left: bool,
}

fn status(s: &Session) -> Status {
    let copy = load(s).map(|st| {
        let found = find(&st);
        CopyInfo {
            here: found.is_some(),
            path: found.map(|p| p.display().to_string()).unwrap_or(st.path),
            old_password: st.updated_at.is_some() && st.key != key_mark(s.vault().header()),
            when: st.when,
            remind_days: st.remind_days,
            updated_at: st.updated_at,
            items: st.items,
            bytes: st.bytes,
            checked_at: st.checked_at,
            check: st.check,
            check_ok: st.check_ok,
            check_begun: load_place(s, &st.copy_id).is_begun(),
            repairable: st.healed.len(),
            lost: st.lost,
            ask: st.ask.filter(|_| !st.answered).map(|a| Question {
                id: a.id,
                text: a.text,
                yes: a.yes,
                copy_at: a.about.copy_at,
                vault_at: a.about.vault_at,
                copy_items: a.about.copy_items,
                vault_items: a.about.vault_items,
                only_copy: a.about.gone.items,
                only_vault: a.about.new,
                left: st.left,
            }),
            full: st.full,
            trouble: st.trouble,
        }
    });
    Status { not_possible: not_possible(s), copy, running: running() }
}

#[tauri::command]
pub async fn second_status(state: State<'_, Shared>) -> Result<Status, String> {
    let s = sess(state.inner())?;
    blocking(move || Ok(status(&s))).await
}

/// What a second copy in this folder would take (writes a small file there
/// for a moment, to see how fast it is).
#[tauri::command]
pub async fn second_look(state: State<'_, Shared>, folder: String) -> Result<Offer, String> {
    let s = sess(state.inner())?;
    blocking(move || look(&s, Path::new(&folder), true)).await
}

/// Set the second copy up in this folder, or find it there again.
fn set(s: &Session, folder: &str) -> Result<(), String> {
    let o = look(s, Path::new(folder), false)?;
    if let Some(why) = o.refused {
        return Err(why);
    }
    let dir = PathBuf::from(&o.path);
    let copy_id = second::begin(&dir, &s.vault().header().vault_id).map_err(friendly)?;
    let db = s.db();
    let before = read(&db);
    let mut st = before.unwrap_or_default();
    if st.copy_id != copy_id {
        // (How you like it stays; what was known about the other one doesn't.)
        st = Setup { when: st.when, remind_days: st.remind_days, copy_id, ..Setup::default() };
    }
    st.path = o.path;
    (st.said_missing, st.trouble) = (false, None);
    write(&db, &st)?;
    drop(db);
    s.mark_dirty();
    Ok(())
}

/// Make the second copy in this folder: the first copy starts.
#[tauri::command]
pub async fn second_set(state: State<'_, Shared>, folder: String) -> Result<(), String> {
    let inner = state.inner().clone();
    let s = sess(&inner)?;
    blocking(move || {
        if running().is_some() {
            return Err("The second copy is being worked on. Stop that first.".into());
        }
        set(&s, &folder)?;
        s.save_soon();
        by_hand(&inner, &s, What::Update, |j| j.update(None, false))
    })
    .await
}

/// Update the copy now. `answer`: yes to the question with this id.
/// `start_over`: delete the old copy first when there isn't room for both.
#[tauri::command]
pub fn second_update(state: State<'_, Shared>, answer: Option<String>, start_over: Option<bool>) -> Result<(), String> {
    let s = sess(state.inner())?;
    by_hand(state.inner(), &s, What::Update, move |j| j.update(answer.as_deref(), start_over == Some(true)))
}

/// "Leave the copy as it is": nothing is updated, and it isn't brought up again.
#[tauri::command]
pub async fn second_leave(state: State<'_, Shared>) -> Result<(), String> {
    let s = sess(state.inner())?;
    blocking(move || {
        note(&s, |st| (st.left, st.answered) = (st.ask.is_some(), false));
        s.mark_dirty();
        Ok(())
    })
    .await
}

/// Bring what only the copy has into the vault.
#[tauri::command]
pub fn second_bring(state: State<'_, Shared>) -> Result<(), String> {
    let s = sess(state.inner())?;
    by_hand(state.inner(), &s, What::Repair, |j| j.bring())
}

/// Items whose file isn't in the vault any more: what the second copy can do about them.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Missing {
    /// There is a second copy, and its drive is connected.
    set: bool,
    here: bool,
    /// The items it has the file of.
    items: Vec<i64>,
}

fn missing(s: &Session) -> Result<Missing, String> {
    let Some(st) = load(s).filter(|st| st.updated_at.is_some()) else { return Ok(Missing::default()) };
    let Some(dir) = find(&st) else { return Ok(Missing { set: !is_own_vault(s, &st), ..Missing::default() }) };
    let ids: Vec<i64> = storage::missing_originals(s, &|| s.is_closed())?.into_iter().map(|m| m.0).collect();
    Ok(Missing { set: true, here: true, items: in_the_copy(s, &st, &dir, &ids)?.0 })
}

/// Which of these items the copy has the original of, and those originals.
fn in_the_copy(s: &Session, st: &Setup, dir: &Path, items: &[i64]) -> Result<(Vec<i64>, Vec<ObjectId>), String> {
    if items.is_empty() {
        return Ok(Default::default());
    }
    let objects: Vec<(i64, ObjectId)> = {
        let db = s.db();
        let mut q = db.prepare(&format!("SELECT id, object_id FROM media WHERE id IN ({})", util::id_list(items))).map_err(util::sql_err)?;
        let rows = q.query_map([], |r| Ok((r.get(0)?, r.get::<_, String>(1)?))).map_err(util::sql_err)?;
        rows.flatten().filter_map(|(i, h)| Some((i, ObjectId::from_hex(&h).ok()?))).collect()
    };
    let src = s.vault().second_source().map_err(friendly)?;
    let ids: Vec<ObjectId> = objects.iter().map(|o| o.1).collect();
    let there = second::has(&src, dir, &st.copy_id, &ids).map_err(friendly)?;
    Ok((objects.iter().filter(|o| there.contains(&o.1)).map(|o| o.0).collect(), there))
}

#[tauri::command]
pub async fn second_missing(state: State<'_, Shared>) -> Result<Missing, String> {
    let s = sess(state.inner())?;
    blocking(move || missing(&s)).await
}

/// Before the 30-day clean-up: items in the trash whose file is missing in the
/// vault are the last that know of it. What the second copy has of them comes
/// back (and stays in the trash for another 30 days). Is its drive away, they wait a day.
pub fn rescue_trash(s: &Session, cutoff: i64) -> Result<usize, String> {
    let Some(st) = load(s).filter(|st| st.updated_at.is_some() && !is_own_vault(s, st)) else { return Ok(0) };
    let old: Vec<(i64, ObjectId)> = {
        let db = s.db();
        let mut q = db.prepare("SELECT id, object_id FROM media WHERE deleted_at IS NOT NULL AND deleted_at < ?").map_err(util::sql_err)?;
        let rows = q.query_map([cutoff], |r| Ok((r.get(0)?, r.get::<_, String>(1)?))).map_err(util::sql_err)?;
        rows.flatten().filter_map(|(i, h)| Some((i, ObjectId::from_hex(&h).ok()?))).collect()
    };
    let gone: Vec<i64> = {
        let v = s.vault();
        let sizes = v.packs().sizes().map_err(friendly)?;
        if v.writes_plain() {
            return Ok(0); // (Without encryption the copy isn't kept up any more.)
        }
        old.iter().filter(|(_, o)| !v.has_original(o, &sizes) && !matches!(v.packs().open(ObjectKind::Media, o), Ok(Some(_)))).map(|o| o.0).collect()
    };
    if gone.is_empty() {
        return Ok(0);
    }
    let until = |ids: &[i64], at: i64| -> Result<(), String> {
        if !ids.is_empty() {
            let n = s.db().execute(&format!("UPDATE media SET deleted_at = ? WHERE id IN ({})", util::id_list(ids)), [at]);
            n.map_err(util::sql_err)?;
            s.mark_dirty();
        }
        Ok(())
    };
    let got = match find(&st) {
        None => Err("its drive isn't connected".to_string()),
        Some(dir) => in_the_copy(s, &st, &dir, &gone).and_then(|(items, objects)| {
            let src = s.vault().second_source().map_err(friendly)?;
            let stop = || s.is_closed();
            let r = second::repair(&src, &dir, &objects, &How::until(&stop)).map_err(friendly)?;
            if r.stopped { Err("stopped".into()) } else { Ok((items, r)) }
        }),
    };
    match got {
        Ok((items, r)) => {
            let right: Vec<String> = r.put_right.iter().map(|id| id.to_hex()).collect();
            let back: Vec<i64> = items_of(s, &right)?.into_iter().filter(|i| items.contains(i)).collect();
            // One bad moment of the drive doesn't make a file gone.
            let later: Vec<String> = r.unreadable.iter().map(|id| id.to_hex()).collect();
            let later: Vec<i64> = items_of(s, &later)?.into_iter().filter(|i| items.contains(i)).collect();
            until(&later, cutoff + DAY_MS)?;
            until(&back, util::now_ms())?;
            if !back.is_empty() {
                diaglog::note(&format!("second copy: {} originals of old trash were missing in the vault and came back from it", back.len()));
                s.save()?;
            }
            Ok(back.len())
        }
        Err(why) => {
            diaglog::note(&format!("{} items of old trash miss their file; they wait for the second copy ({})", gone.len(), if find(&st).is_some() { "couldn't be read" } else { "not connected" }));
            drop(why);
            until(&gone, cutoff + DAY_MS)?;
            Ok(0)
        }
    }
}

/// Read the copy back and check it, from where the last check stopped or from the start.
#[tauri::command]
pub fn second_check(state: State<'_, Shared>, from_start: Option<bool>) -> Result<(), String> {
    let s = sess(state.inner())?;
    by_hand(state.inner(), &s, What::Check, move |j| {
        if from_start == Some(true) {
            j.s.db().execute("DELETE FROM settings WHERE key = ?", [PLACE_KEY]).map_err(util::sql_err)?;
        }
        j.check(None)
    })
}

/// Put originals of the vault right from the copy: these items, or (none
/// given) those the updates found damaged.
#[tauri::command]
pub fn second_repair(state: State<'_, Shared>, ids: Option<Vec<i64>>) -> Result<(), String> {
    let s = sess(state.inner())?;
    by_hand(state.inner(), &s, What::Repair, move |j| j.repair(ids.as_deref()))
}

#[tauri::command]
pub async fn second_settings(state: State<'_, Shared>, when: When, remind_days: u32) -> Result<(), String> {
    let s = sess(state.inner())?;
    blocking(move || {
        note(&s, |st| (st.when, st.remind_days) = (when, remind_days.min(365)));
        s.mark_dirty();
        Ok(())
    })
    .await
}

/// No second copy any more. Its folder stays as it is.
#[tauri::command]
pub async fn second_forget(state: State<'_, Shared>) -> Result<(), String> {
    let s = sess(state.inner())?;
    blocking(move || {
        if running().is_some() {
            return Err("The second copy is being worked on. Stop that first.".into());
        }
        forget(&s.db());
        s.mark_dirty();
        s.save_soon();
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session;
    use vault_core::KdfParams;

    const PW: &str = "long enough pw";

    fn add(s: &Session, n: u64, len: usize) -> (i64, ObjectId) {
        let bytes: Vec<u8> = (0..len).map(|k| (k as u64 * 31 + n * 7 + k as u64 / 256) as u8).collect();
        let (id, w) = s.vault().add_object(ObjectKind::Media, &bytes[..]).unwrap();
        s.db()
            .execute(
                "INSERT INTO media(object_id, kind, original_name, ext, size, sha256, imported_at) VALUES (?1, 'image', ?2, 'jpg', ?3, ?4, 0)",
                rusqlite::params![id.to_hex(), format!("{n}.jpg"), len as i64, w.sha256_hex],
            )
            .unwrap();
        s.mark_dirty();
        let row = s.db().last_insert_rowid();
        (row, id)
    }

    struct Home {
        t: tempfile::TempDir,
        s: Arc<Session>,
    }

    fn home() -> Home {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir(t.path().join("drive")).unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", PW, KdfParams::TEST_ONLY).unwrap();
        Home { t, s: Arc::new(s) }
    }

    impl Home {
        fn drive(&self) -> PathBuf {
            self.t.path().join("drive")
        }

        fn set(&self) -> PathBuf {
            set(&self.s, self.drive().to_str().unwrap()).unwrap();
            PathBuf::from(load(&self.s).unwrap().path)
        }

        fn job<T>(&self, f: impl FnOnce(&Job) -> T) -> T {
            let st = load(&self.s).unwrap();
            let dir = find(&st).unwrap();
            f(&Job { s: &self.s, st, dir, stop: &|| false, between: &|| {}, progress: &|_, _| {} })
        }

        fn update(&self) -> End {
            self.job(|j| j.update(None, false)).unwrap()
        }
    }

    fn damage(s: &Session, id: &ObjectId) {
        use std::io::{Seek, SeekFrom, Write};
        let (path, at, len) = s.vault().object_location(ObjectKind::Media, id).unwrap();
        let mut f = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        f.seek(SeekFrom::Start(at + len - 40)).unwrap();
        f.write_all(&[7; 20]).unwrap();
    }

    #[test]
    fn set_up_updated_checked_and_repaired_from() {
        let h = home();
        let s = &h.s;
        let (one, first) = add(s, 1, 5000);
        add(s, 2, 9000);
        assert!(load(s).is_none());
        let offer = look(s, &h.drive(), true).unwrap();
        assert!(offer.refused.is_none() && !offer.again && offer.bytes > 14_000 && offer.seconds.is_some());
        assert_eq!(std::fs::read_dir(h.drive()).unwrap().count(), 0, "looking leaves nothing behind");
        let copy = h.set();
        assert!(copy.ends_with("V - second copy"));
        let End::Done(x) = h.update() else { panic!() };
        assert!(!x.error && x.text.unwrap().contains("2 files"));
        let st = load(s).unwrap();
        assert!(st.updated_at.is_some() && st.items == 2 && st.key == key_mark(&s.header()));
        assert!(look(s, &h.drive(), true).unwrap().again, "found again in the folder around it");
        assert!(look(s, &copy, true).unwrap().again);

        let End::Done(x) = h.job(|j| j.check(None)).unwrap() else { panic!() };
        assert!(!x.error && load(s).unwrap().check_ok);

        // Damaged in the vault: taken from the copy, for the items asked for.
        damage(s, &first);
        assert!(s.vault().verify_object(ObjectKind::Media, &first).is_err());
        let End::Done(x) = h.job(|j| j.repair(Some(&[one]))).unwrap() else { panic!() };
        assert_eq!((x.error, x.repaired), (false, vec![one]));
        s.vault().verify_object(ObjectKind::Media, &first).unwrap();
        assert!(!s.has_user_changes(), "its new place is saved");
        let End::Done(x) = h.job(|j| j.repair(None)).unwrap() else { panic!() };
        assert!(x.repaired.is_empty());
    }

    /// Files that came from the phone while the pack was busy: one is damaged,
    /// one doesn't fit into a pack. The rest is copied all the same.
    #[test]
    fn files_that_wait_beside_the_packs_never_stop_the_second_copy() {
        let _turn = diskspace::TEST_TURN.lock().unwrap_or_else(|e| e.into_inner());
        let h = home();
        let s = &h.s;
        let (_, good) = add(s, 1, 5000);
        let (_, broken) = add(s, 2, 9000);
        damage(s, &broken);
        storage::as_from_the_phone(s, &broken);
        assert!(s.vault().is_apart(&broken));
        h.set();
        let End::Done(x) = h.update() else { panic!() };
        assert!(x.error && x.text.as_deref().unwrap().contains("1 file is damaged in the vault"), "{:?}", x.text);
        assert!(s.vault().is_packed(&broken) && !s.vault().is_apart(&broken));
        assert_eq!(load(s).unwrap().items, 2);

        let (_, late) = add(s, 3, 7000);
        storage::as_from_the_phone(s, &late);
        let root = s.vault().root().to_path_buf();
        diskspace::set_test_free(&root, Some(200 << 20));
        let full = h.job(|j| j.update(None, false));
        let looked = h.job(|j| j.check(None));
        let waits = h.job(|j| j.explain(Error::Waiting(1)));
        assert!(waits.contains("1 file from your phone still has to go"), "{waits}");
        diskspace::set_test_free(&root, None);
        let End::Done(x) = full.unwrap() else { panic!() };
        assert!(x.error && x.text.as_deref().unwrap().contains("1 file from your phone isn't in it yet: the vault's drive is too full"), "{:?}", x.text);
        assert!(matches!(looked, Ok(End::Done(_))), "{looked:?}");
        s.vault().verify_object(ObjectKind::Media, &late).unwrap();

        // With room it goes into a pack before a check too, and is in the copy after the next update.
        assert!(matches!(h.job(|j| j.check(None)), Ok(End::Done(_))));
        assert!(s.vault().is_packed(&late) && !s.vault().is_apart(&late));
        assert!(matches!(h.update(), End::Done(_)));
        assert_eq!(load(s).unwrap().items, 3);
        s.vault().verify_object(ObjectKind::Media, &good).unwrap();
    }

    #[test]
    fn a_question_is_kept_and_no_automatic_update_runs_until_it_is_answered() {
        let h = home();
        for i in 0..30 {
            add(&h.s, i, 400);
        }
        h.set();
        assert!(matches!(h.update(), End::Done(_)));
        let ids: Vec<ObjectId> = h.s.vault().packs().ids(ObjectKind::Media);
        for id in &ids[..25] {
            h.s.db().execute("DELETE FROM media WHERE object_id = ?", [id.to_hex()]).unwrap();
            h.s.vault().delete_object(ObjectKind::Media, id).unwrap();
        }
        h.s.mark_dirty();
        let End::Asks(a) = h.update() else { panic!() };
        assert!(a.text.contains("25 of the second copy's 30 files"), "{}", a.text);
        let now = util::now_ms();
        let id = a.id.clone();
        note(&h.s, |st| (st.ask, st.when) = (Some(a), When::Unlock));
        let st = load(&h.s).unwrap();
        assert!(!due(&st, now, false, &st.key));
        assert!(matches!(h.job(|j| j.update(Some("another question"), false)).unwrap(), End::Asks(_)));
        assert!(matches!(h.job(|j| j.update(Some(&id), false)).unwrap(), End::Done(_)));
        let st = load(&h.s).unwrap();
        assert!(st.ask.is_none() && st.items == 5 && due(&st, now, false, &st.key));
    }

    #[test]
    fn the_vault_can_be_locked_while_the_copy_is_made() {
        let h = home();
        add(&h.s, 1, 3000);
        h.set();
        let st = load(&h.s).unwrap();
        let dir = find(&st).unwrap();
        let held = AtomicBool::new(false);
        let stop = || {
            if h.s.vault_is_held() {
                held.store(true, Ordering::SeqCst);
            }
            false
        };
        let j = Job { s: &h.s, st, dir, stop: &stop, between: &|| {}, progress: &|_, _| {} };
        assert!(matches!(j.update(None, false).unwrap(), End::Done(_)));
        assert!(matches!(j.check(None).unwrap(), End::Done(_)));
        assert!(!held.load(Ordering::SeqCst));
    }

    #[test]
    fn what_only_the_copy_has_comes_back_into_the_vault() {
        let h = home();
        let items: Vec<(i64, ObjectId)> = (0..5).map(|i| add(&h.s, i, 3000)).collect();
        h.set();
        h.update();
        // The vault doesn't know of the last update any more, nor of three files: as if put back from an older folder.
        for (row, id) in &items[..3] {
            h.s.db().execute("DELETE FROM media WHERE id = ?", [row]).unwrap();
            h.s.vault().delete_object(ObjectKind::Media, id).unwrap();
        }
        note(&h.s, |st| st.token = Some("older".into()));
        h.s.mark_dirty();
        h.s.save().unwrap();
        let End::Asks(a) = h.update() else { panic!() };
        assert!(a.about.gone.items == 3 && a.text.contains("deletes 3 files"), "{}", a.text);
        ask(&h.s, a);
        let End::Done(x) = h.job(|j| j.bring()).unwrap() else { panic!() };
        assert!(!x.error && x.text.as_deref().unwrap().contains("3 files are back"), "{:?}", x.text);
        let n: i64 = h.s.db().query_row("SELECT COUNT(*) FROM media m JOIN folders f ON f.id = m.folder_id WHERE f.name = 'Recovered' AND m.original_name IN ('0.jpg', '1.jpg', '2.jpg')", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 3, "with their names");
        for (_, id) in &items {
            h.s.vault().verify_object(ObjectKind::Media, id).unwrap();
        }
        let st = load(&h.s).unwrap();
        assert_eq!(st.ask.unwrap().about.gone.items, 0, "nothing would go any more; still asked");
    }

    #[test]
    fn a_missing_file_is_taken_from_the_copy_before_its_item_goes_for_good() {
        let h = home();
        let items: Vec<(i64, ObjectId)> = (0..3).map(|i| add(&h.s, i, 3000)).collect();
        assert_eq!(missing(&h.s).unwrap(), Missing::default(), "no second copy");
        let copy = h.set();
        h.update();
        let cutoff = crate::library::purge_cutoff();
        // Two files are gone from the vault, one item of them is in the trash for long.
        for (_, id) in &items[..2] {
            h.s.vault().delete_object(ObjectKind::Media, id).unwrap();
        }
        h.s.db().execute("UPDATE media SET deleted_at = 1000 WHERE id = ?", [items[0].0]).unwrap();
        assert_eq!(missing(&h.s).unwrap(), Missing { set: true, here: true, items: vec![items[1].0] });
        let deleted = || h.s.db().query_row("SELECT deleted_at FROM media WHERE id = ?", [items[0].0], |r| r.get::<_, i64>(0)).unwrap();
        let away = h.t.path().join("away");
        std::fs::rename(&copy, &away).unwrap();
        assert_eq!(rescue_trash(&h.s, cutoff), Ok(0));
        assert_eq!(deleted(), cutoff + DAY_MS, "it waits for the drive");
        assert!(missing(&h.s).unwrap().set && !missing(&h.s).unwrap().here);
        std::fs::rename(&away, &copy).unwrap();
        h.s.db().execute("UPDATE media SET deleted_at = 1000 WHERE id = ?", [items[0].0]).unwrap();
        assert_eq!(rescue_trash(&h.s, cutoff), Ok(1));
        assert!(deleted() > cutoff + 29 * DAY_MS, "30 more days");
        h.s.vault().verify_object(ObjectKind::Media, &items[0].1).unwrap();
        assert_eq!(rescue_trash(&h.s, cutoff), Ok(0));
        let End::Done(x) = h.job(|j| j.repair(Some(&[items[1].0]))).unwrap() else { panic!() };
        assert_eq!(x.repaired, [items[1].0]);
        assert!(missing(&h.s).unwrap().items.is_empty());
    }

    #[test]
    fn when_it_is_due_and_when_it_is_late() {
        let now = 100 * DAY_MS;
        let st = |when, at: Option<i64>| Setup { copy_id: "x".into(), when, updated_at: at, key: "k".into(), ..Setup::default() };
        assert!(!due(&st(When::Off, None), now, false, "k"));
        assert!(due(&st(When::Week, None), now, true, "k"), "the first copy goes on");
        let yes = Setup { answered: true, ..st(When::Week, Some(now - 1000)) };
        assert!(due(&yes, now, false, "k"), "what was said yes to is done to its end");
        assert!(due(&st(When::Unlock, Some(now - 1000)), now, false, "k"));
        assert!(!due(&st(When::Unlock, Some(now - 1000)), now, true, "k"));
        assert!(!due(&st(When::Day, Some(now - DAY_MS + 1)), now, false, "k"));
        assert!(due(&st(When::Day, Some(now - DAY_MS)), now, true, "k"));
        assert!(!due(&st(When::Week, Some(now - 6 * DAY_MS)), now, false, "k"));
        assert!(due(&st(When::Week, Some(now - 7 * DAY_MS)), now, false, "k"));
        assert!(due(&st(When::Week, Some(now - 1000)), now, true, "another password"));
        assert!(!due(&st(When::Off, Some(now - 1000)), now, true, "another password"));
        assert!(due(&st(When::Week, Some(now + 3 * DAY_MS)), now, true, "k"), "the clock was wrong");

        assert_eq!(late(&st(When::Off, Some(now - 16 * DAY_MS)), now), Some(16));
        assert_eq!(late(&st(When::Off, Some(now - 13 * DAY_MS)), now), None);
        assert_eq!(late(&Setup { reminded_at: now - 1000, ..st(When::Off, Some(0)) }, now), None, "once a day");
        assert_eq!(late(&Setup { remind_days: 0, ..st(When::Off, Some(0)) }, now), None);
        // What an older or newer build wrote still loads.
        let some: Setup = serde_json::from_str(r#"{"copyId":"a","path":"p","somethingNew":1}"#).unwrap();
        assert_eq!((some.when, some.remind_days), (When::Day, 14));
    }

    fn app(dir: &Path) -> Shared {
        Arc::new(crate::Inner {
            config_dir: dir.to_path_buf(),
            config: Mutex::default(),
            session: Mutex::default(),
            activity: Mutex::new(crate::activity::Activity::new(Instant::now())),
            kdf: KdfParams::TEST_ONLY,
            local: Default::default(),
            imports: Mutex::default(),
            import_gate: Mutex::default(),
            next_job: Default::default(),
            selftest: Mutex::default(),
            tasks: Mutex::default(),
            engine: crate::engine::EngineInfo { mode: "system".into(), available: false, version: None, build: "dev".into() },
        })
    }

    #[test]
    fn by_itself_it_updates_when_due_and_says_once_that_its_drive_is_away() {
        let h = home();
        let (inner, mut w) = (app(h.t.path()), Watch::default());
        add(&h.s, 1, 3000);
        assert_eq!(look_after(&inner, &h.s, &mut w), None, "nothing at all until it is set up");
        let copy = h.set();
        assert_eq!(look_after(&inner, &h.s, &mut w), Some(Said::default()), "the first copy, without a word");
        assert!(load(&h.s).unwrap().updated_at.is_some() && vault_core::is_vault(&copy));
        assert_eq!(look_after(&inner, &h.s, &mut w), None, "not twice a day");

        let away = h.t.path().join("away");
        std::fs::rename(&copy, &away).unwrap();
        let now = util::now_ms();
        note(&h.s, |st| st.updated_at = Some(now - 2 * DAY_MS));
        assert!(look_after(&inner, &h.s, &mut w).unwrap().text.unwrap().contains("isn't connected"));
        assert_eq!(look_after(&inner, &h.s, &mut w), None, "said once");
        note(&h.s, |st| (st.updated_at, st.reminded_at) = (Some(now - 20 * DAY_MS), 0));
        let x = look_after(&inner, &h.s, &mut w).unwrap();
        assert!(x.text.unwrap().contains("20 days ago") && x.button == Some("update"));
        assert_eq!(look_after(&inner, &h.s, &mut w), None, "once a day");

        // Connected again (the next time the vault is opened).
        std::fs::rename(&away, &copy).unwrap();
        assert_eq!(look_after(&inner, &h.s, &mut Watch::default()), Some(Said::default()));
        let st = load(&h.s).unwrap();
        assert!(st.updated_at.unwrap() >= now && !st.said_missing);
        assert!(inner.tasks.lock().unwrap().is_empty() && running().is_none());
    }

    #[test]
    fn places_that_will_not_do() {
        let h = home();
        add(&h.s, 1, 100);
        let root = h.s.vault().root().to_path_buf();
        let refused = |p: &Path| look(&h.s, p, true).unwrap().refused;
        assert!(refused(&root).unwrap().contains("inside the vault"));
        assert!(refused(&root.join("packs")).unwrap().contains("inside the vault"));
        assert!(refused(&h.t.path().join("nowhere")).is_some());
        std::fs::create_dir(h.t.path().join("same drive")).unwrap();
        assert!(refused(&h.t.path().join("same drive")).unwrap().contains("the drive the vault is on"));
        // Another vault, and another vault's copy.
        let (other, _) = session::create(h.drive().to_str().unwrap(), "W", PW, KdfParams::TEST_ONLY).unwrap();
        let w = other.vault().root().to_path_buf();
        assert!(refused(&w).unwrap().contains("a vault itself"));
        let o = Arc::new(other);
        set(&o, h.drive().to_str().unwrap()).unwrap();
        assert!(refused(&PathBuf::from(load(&o).unwrap().path)).unwrap().contains("another vault"));
        // Something else has the name already.
        let taken = h.drive().join("V - second copy");
        std::fs::create_dir(&taken).unwrap();
        std::fs::write(taken.join("letter.txt"), b"x").unwrap();
        assert!(look(&h.s, &h.drive(), false).unwrap().path.ends_with("V - second copy 2"));
        // Too little space.
        let _turn = diskspace::TEST_TURN.lock().unwrap_or_else(|e| e.into_inner());
        diskspace::set_test_free(h.t.path(), Some(1 << 20));
        let r = refused(&h.drive());
        diskspace::set_test_free(h.t.path(), None);
        assert!(r.unwrap().contains("enough space"));
    }

    #[test]
    fn a_copy_is_opened_as_a_vault_only_when_asked_for() {
        let h = home();
        add(&h.s, 1, 3000);
        let copy = h.set();
        h.update();
        let path = copy.to_str().unwrap();
        let e = session::describe(path);
        assert!(e.second_copy && e.status == "ready");
        assert!(!session::describe(h.s.vault().root().to_str().unwrap()).second_copy);
        assert!(session::unlock(path, PW).err().unwrap().contains("second copy"));
        assert!(session::take_over(path, session::Key::Password("not the password")).is_err());
        assert!(session::describe(path).second_copy, "a wrong password changes nothing");

        let taken = session::take_over(path, session::Key::Password(PW)).unwrap();
        assert!(load(&taken).is_none(), "it isn't its own second copy");
        drop(taken);
        assert!(!session::describe(path).second_copy);
        let again = session::unlock(path, PW).unwrap();
        assert_eq!(again.info().items, 1);
        // The vault it was made from doesn't touch it any more.
        add(&h.s, 2, 3000);
        assert!(find(&load(&h.s).unwrap()).is_none());
        drop(again);
        assert_eq!(session::unlock(path, PW).unwrap().info().items, 1);
    }

    #[test]
    fn putting_a_library_backup_back_keeps_the_second_copy() {
        let h = home();
        h.set();
        let (now, back) = (h.s.db(), vault_core::db::create_empty().unwrap());
        carry_over(&now, &back);
        assert_eq!(read(&back), read(&now));
        assert!(read(&now).is_some());
        carry_over(&vault_core::db::create_empty().unwrap(), &back);
        assert!(read(&back).is_none());
    }
}
