//! A second copy of a whole vault in another folder (on another drive),
//! encrypted exactly as the vault is.
//!
//! The copy is an ordinary vault folder: the same password opens it, in the
//! app, with vault-export and with the reference decrypter. Its pack files are
//! the vault's own, byte for byte as far as anything in them is still used, so
//! the vault's library fits them as it is. Packs only grow at the end or are
//! replaced by new ones, so an update only copies what came after the last one.
//!
//! **Whole at every moment.** An update adds to the copy first (new packs, and
//! what came at the end of the others), flushes it, then puts the new library
//! in the place of the old one in one step, then the header (which changes
//! with the password), and only then removes packs the new library doesn't
//! name. Stopped anywhere, by a pulled cable or a crash, the copy opens: with
//! the old library, which still finds all it names, or with the new one. The
//! very first copy has no vault.json until everything is there.
//!
//! **Never worse than it was.** Everything is checked against its seal while
//! it is copied. What is damaged in the vault is taken from the copy itself
//! when that still has it good; nothing good in the copy is ever written over.
//! A vault that suddenly holds much less than the copy asks first.
//!
//! A pack of the vault can have the name of another one in the copy (the vault
//! was put back from an older folder, or got a new key). It is copied next to
//! that one and takes its place at the very end, see [`NEW`].
//!
//! The marks of a second copy: `"second_copy"` in its vault.json (the copy's
//! own id), so it isn't opened as a vault by accident, and `second-copy.json`,
//! which notes how far the copy has come. See FORMAT.md.

use std::cell::{Cell, OnceCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::MAIN_DB;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::crypto::{self, Key};
use crate::db::{self, Connection};
use crate::error::{Error, Result};
use crate::pack::{
    ENTRY_HEADER_LEN, Location, PACK_DIR, PACK_HEADER_LEN, PackStore, Slice, entry_header, pack_file_name, pack_header,
    parse_pack_name, read_entry_header, scan_pack,
};
use crate::stream::{HEADER_LEN, ObjectId, ObjectKind, ObjectReader, damaged_or_unreadable};
use crate::vault::{
    BACKUP_DIR, DB_FILE, DB_OBJECT_ID, FORMAT_DOC, FORMAT_DOC_FILE, HEADER_BACKUP_FILE, HEADER_FILE, VaultHeader, backup_ms,
    held_elsewhere, list_backups, lock_folder, now_millis, read_header,
};

/// How far a second copy has come (in the copy's folder).
pub const STATE_FILE: &str = "second-copy.json";
const STATE_FORMAT: &str = "media-vault-second-copy";
const STATE_VERSION: u32 = 1;
const STATE_NOTE: &str = "This folder is the second copy of a Media Vault. The app keeps it up to date from the vault: don't change anything in it.";
/// The library that is about to take its place in the copy.
const NEXT_DB: &str = "meta.db.enc.next";
/// A pack that will replace a different one of the same name, which the copy's
/// library still needs: "media-000001.pack.new" until all is there.
const NEW: &str = ".new";
/// The replaced one then gets a number from here on, until the new library is
/// in place (objects are found by their id in any pack).
const ASIDE: u32 = 900_000;
/// What was copied is flushed, and noted as there, at least this often.
const CHECKPOINT: u64 = 256 << 20;
const PIECE: u64 = 2 << 20;
/// Earlier libraries kept in the copy.
const KEPT_LIBRARIES: usize = 2;
/// Reading failed for this many objects in a row: it's the drive, not the objects.
const IN_A_ROW: u32 = 5;

// ---- what it is made from ------------------------------------------------------------------

/// The vault a second copy belongs to: its pack files and its key. A long job
/// keeps this instead of the vault, so nothing waits for it. From
/// [`crate::Vault::second_source`].
pub struct Source {
    root: PathBuf,
    header: VaultHeader,
    master: Key,
    packs: Arc<PackStore>,
}

/// How much a whole copy takes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Size {
    pub bytes: u64,
    /// The biggest single file (FAT32 holds none over 4 GB).
    pub biggest: u64,
}

/// What an update, a check or a repair has to mind.
pub struct How<'a> {
    /// Asked all the time; what was finished until then counts, and the next
    /// time goes on from there.
    pub stop: &'a dyn Fn() -> bool,
    /// Called every few megabytes while nothing is held: the place to wait for
    /// someone more important.
    pub between: &'a dyn Fn(),
    /// Bytes done, and in all.
    pub progress: &'a dyn Fn(u64, u64),
    /// Free space on the drive with this folder (None: not known).
    pub free: &'a dyn Fn(&Path) -> Option<u64>,
    /// No file can be bigger than this on the copy's drive.
    pub max_file: Option<u64>,
    /// The question ([`Ask`]) was answered: go on.
    pub go_on: bool,
}

impl<'a> How<'a> {
    /// Nothing to mind but when to stop.
    pub fn until(stop: &'a dyn Fn() -> bool) -> How<'a> {
        How { stop, between: &|| {}, progress: &|_, _| {}, free: &|_| None, max_file: None, go_on: false }
    }
}

/// How one stored object is.
enum Look {
    Good,
    Bad,
    Unreadable(io::Error),
    Stopped,
}

fn look_at(slice: Slice, master: &Key, kind: ObjectKind, id: ObjectId, stop: &dyn Fn() -> bool) -> Look {
    match ObjectReader::open(slice, master, id, Some(kind)).and_then(|mut r| r.verify_until(stop)) {
        Ok(true) => Look::Good,
        Ok(false) => Look::Stopped,
        Err(Error::Io(e)) if e.kind() != io::ErrorKind::NotFound => Look::Unreadable(e),
        Err(_) => Look::Bad,
    }
}

impl Source {
    pub(crate) fn new(root: &Path, header: &VaultHeader, master: &Key, packs: Arc<PackStore>) -> Source {
        Source { root: root.to_path_buf(), header: header.clone(), master: master.clone(), packs }
    }

    pub fn vault_id(&self) -> &str {
        &self.header.vault_id
    }

    /// The vault's folder is there and can be read (a drive that went away is not damage).
    fn answers(&self) -> bool {
        fs::read(self.root.join(HEADER_FILE)).is_ok() || fs::read_dir(&self.root).is_ok_and(|mut d| d.next().is_some())
    }

    /// What a whole copy takes at the moment.
    pub fn size(&self) -> Result<Size> {
        let mut out = Size::default();
        for u in self.packs.usage()?.iter().filter(|u| u.objects > 0) {
            out.bytes += u.size;
            out.biggest = out.biggest.max(u.size);
        }
        out.bytes += fs::metadata(self.root.join(DB_FILE)).map(|m| m.len()).unwrap_or(0);
        Ok(out)
    }

    /// An object as the vault has it now, wherever that is.
    fn look(&self, kind: ObjectKind, id: &ObjectId, stop: &dyn Fn() -> bool) -> Look {
        match self.packs.open(kind, id) {
            Ok(Some(s)) => look_at(s, &self.master, kind, *id, stop),
            Ok(None) => Look::Bad,
            Err(Error::Io(e)) if e.kind() != io::ErrorKind::NotFound => Look::Unreadable(e),
            Err(_) => Look::Bad,
        }
    }
}

// ---- the copy's marks ----------------------------------------------------------------------

/// The last object of a pack that is in the copy for sure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Part {
    /// The object's id, and where its first byte is.
    last: String,
    offset: u64,
    /// Where it ends: up to here the pack was written and flushed.
    end: u64,
    /// Fingerprint of what the library names up to there (see [`names_of`]).
    #[serde(default)]
    names: String,
}

impl Part {
    fn of((id, l): &Place) -> Part {
        Part { last: id.to_hex(), offset: l.offset, end: l.offset + l.len, names: String::new() }
    }
}

/// The objects of a pack up to `end`, as a short fingerprint: the same next
/// time means that nothing has to be looked up in the copy (which takes long
/// on a slow drive with many objects).
fn names_of(live: &[Place], end: u64) -> String {
    let mut h = Sha256::new();
    for (id, l) in live.iter().take_while(|(_, l)| end_of(l) <= end) {
        h.update(id.0);
        h.update(l.offset.to_le_bytes());
        h.update(l.len.to_le_bytes());
    }
    hex::encode(&h.finalize()[..16])
}

/// second-copy.json.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct State {
    format: String,
    version: u32,
    #[serde(default)]
    note: String,
    vault_id: String,
    copy_id: String,
    /// When the vault was as the copy is now (milliseconds since 1970). None: the first copy isn't finished.
    #[serde(default)]
    updated_at: Option<u64>,
    /// The library in the copy: the header of its file (different with every save).
    #[serde(default)]
    library: Option<String>,
    /// The one about to take its place.
    #[serde(default)]
    next: Option<String>,
    /// How many originals that library names.
    #[serde(default)]
    items: Option<usize>,
    /// How far each pack is there (by file name).
    #[serde(default)]
    packs: BTreeMap<String, Part>,
    /// Packs the copy's library calls by one name that have another one, just
    /// until the new library is in place (the new pack has their name).
    #[serde(default)]
    moved: BTreeMap<String, String>,
    /// Originals that are damaged in the vault and weren't good anywhere: tried again each time.
    #[serde(default)]
    lost: Vec<String>,
}

impl State {
    fn new(vault_id: &str, copy_id: &str) -> State {
        State {
            format: STATE_FORMAT.into(),
            version: STATE_VERSION,
            note: STATE_NOTE.into(),
            vault_id: vault_id.into(),
            copy_id: copy_id.into(),
            ..State::default()
        }
    }
}

/// None: there is none, or it can't be read any more (what it noted is then found out again).
fn read_state(dir: &Path) -> Result<Option<State>> {
    let bytes = match fs::read(dir.join(STATE_FILE)) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let Ok(s) = serde_json::from_slice::<State>(&bytes) else { return Ok(None) };
    if s.format != STATE_FORMAT {
        return Ok(None);
    }
    if s.version > STATE_VERSION {
        return Err(Error::UnsupportedVersion(s.version));
    }
    Ok(Some(s))
}

/// Whose second copy a folder is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marks {
    pub copy_id: String,
    pub vault_id: String,
    /// The first copy was finished (only then it can be opened).
    pub whole: bool,
}

/// What a folder says about itself. None: it isn't a second copy (not any
/// more: one that became a vault of its own has no mark).
pub fn marks(dir: &Path) -> Option<Marks> {
    match read_header(dir) {
        Ok(h) => h.second_copy.map(|copy_id| Marks { copy_id, vault_id: h.vault_id, whole: true }),
        // No vault.json yet (or both copies of it are damaged).
        Err(_) => {
            let s = read_state(dir).ok()??;
            Some(Marks { copy_id: s.copy_id, vault_id: s.vault_id, whole: s.library.is_some() })
        }
    }
}

/// Make `dir` (new, or empty) the second copy of this vault, still without
/// anything in it, or find that it is one already. Returns the copy's id.
pub fn begin(dir: &Path, vault_id: &str) -> Result<String> {
    if let Some(m) = marks(dir) {
        return if m.vault_id == vault_id { Ok(m.copy_id) } else { Err(Error::NotItsCopy(dir.to_path_buf())) };
    }
    if dir.exists() && fs::read_dir(dir)?.next().is_some() {
        return Err(Error::Invalid(format!("folder is not empty: {}", dir.display())));
    }
    fs::create_dir_all(dir.join(PACK_DIR))?;
    let state = State::new(vault_id, &hex::encode(crypto::random_bytes::<16>()));
    write_whole(&dir.join(STATE_FILE), &serde_json::to_vec_pretty(&state)?)?;
    Ok(state.copy_id)
}

/// The copy is an ordinary vault now: what only a copy has goes.
pub(crate) fn forget_marks(root: &Path) {
    for name in [STATE_FILE, NEXT_DB] {
        let _ = fs::remove_file(root.join(name));
    }
}

/// Before a copy is opened as a vault of its own: what an update that was cut
/// short left half done. Nothing is deleted: packs that were to take another
/// one's place get a number of their own, so what came in with them is found.
pub(crate) fn settle(root: &Path, master: &Key) -> Result<()> {
    let packs = root.join(PACK_DIR);
    if let Some(mut state) = read_state(root)? {
        let main = root.join(DB_FILE);
        let here = library_id(&main);
        // (The new library in place, and this key opens it: the new packs are the right ones.)
        let done = here.is_some() && here == state.next && opens(&main, master);
        if !done && !state.moved.is_empty() {
            undo_moves(&packs, &mut state)?;
            write_whole(&root.join(STATE_FILE), &serde_json::to_vec_pretty(&state)?)?;
        }
    }
    if !packs.is_dir() {
        return Ok(());
    }
    for e in fs::read_dir(&packs)? {
        let e = e?;
        if let Some((kind, _)) = e.file_name().to_str().and_then(|s| parse_pack_name(s.strip_suffix(NEW)?)) {
            put_in_place(&e.path(), &packs.join(pack_file_name(kind, free_number(&packs, kind)?)))?;
        }
    }
    Ok(())
}

// ---- files -----------------------------------------------------------------------------------

/// Another program (a virus scanner, a sync app) may hold a file for a moment.
fn patiently<T>(mut f: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut tries = 0;
    loop {
        match f() {
            Err(e) if tries < 15 && held_elsewhere(&e) => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
            r => return r,
        }
    }
}

/// What was renamed or made in this folder is on the disk (Windows does that with the file itself).
fn sync_dir(dir: &Path) {
    if cfg!(unix)
        && let Ok(d) = File::open(dir)
    {
        let _ = d.sync_all();
    }
}

fn put_in_place(from: &Path, to: &Path) -> io::Result<()> {
    patiently(|| fs::rename(from, to))?;
    if let Some(dir) = to.parent() {
        sync_dir(dir);
    }
    Ok(())
}

/// All of it or nothing, and on the disk.
fn write_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut f = patiently(|| File::create(&tmp))?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    put_in_place(&tmp, path)
}

/// The header of a library file (hex): every save makes a new one. None: there is no such file.
fn library_id(path: &Path) -> Option<String> {
    let mut head = Vec::new();
    File::open(path).ok()?.take(HEADER_LEN).read_to_end(&mut head).ok()?;
    Some(hex::encode(head))
}

/// The key belongs to this library file.
fn opens(path: &Path, master: &Key) -> bool {
    File::open(path)
        .and_then(Slice::whole)
        .is_ok_and(|f| ObjectReader::open(f, master, DB_OBJECT_ID, Some(ObjectKind::Database)).is_ok())
}

/// An object and where it is.
type Place = (ObjectId, Location);

/// What a saved library says about the packs.
struct Library {
    /// Every object, in the order of kind, pack and place.
    index: Vec<Place>,
    /// Originals that items point to, but that have no place in the index.
    homeless: Vec<ObjectId>,
}

/// Read a library file: it authenticates and is sound inside, or it is an error.
fn read_library(path: &Path, master: &Key) -> Result<Library> {
    let mut r = ObjectReader::open(Slice::whole(File::open(path)?)?, master, DB_OBJECT_ID, Some(ObjectKind::Database))?;
    let mut bytes = Zeroizing::new(Vec::with_capacity(r.len() as usize));
    r.read_to_end(&mut bytes).map_err(damaged_or_unreadable)?;
    let mut conn = Connection::open_in_memory()?;
    conn.execute_batch("PRAGMA temp_store = MEMORY;")?;
    conn.deserialize_read_exact(MAIN_DB, &bytes[..], bytes.len(), true)?;
    drop(bytes);
    let sound: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    if sound != "ok" {
        return Err(Error::Corrupt(format!("database check failed: {sound}")));
    }
    let mut index = db::load_index(&conn)?;
    index.sort_unstable_by_key(|(_, l)| (l.kind as u8, l.pack, l.offset));
    let placed: HashSet<ObjectId> = index.iter().map(|(id, _)| *id).collect();
    let mut st = conn.prepare("SELECT DISTINCT object_id FROM media")?;
    let mut homeless = Vec::new();
    for hex in st.query_map([], |r| r.get::<_, String>(0))? {
        if let Ok(id) = ObjectId::from_hex(&hex?)
            && !placed.contains(&id)
        {
            homeless.push(id);
        }
    }
    drop(st);
    Ok(Library { index, homeless })
}

/// The objects of one pack (the index is sorted).
fn part_of(index: &[Place], kind: ObjectKind, n: u32) -> &[Place] {
    let key = |l: &Location| (l.kind as u8, l.pack);
    let from = index.partition_point(|(_, l)| key(l) < (kind as u8, n));
    let to = index.partition_point(|(_, l)| key(l) <= (kind as u8, n));
    &index[from..to]
}

fn end_of(l: &Location) -> u64 {
    l.offset.saturating_add(l.len)
}

/// A pack's numbers for the copy's own use start at [`ASIDE`].
fn free_number(packs: &Path, kind: ObjectKind) -> io::Result<u32> {
    let mut top = ASIDE;
    for e in fs::read_dir(packs)? {
        if let Some((k, n)) = e?.file_name().to_str().and_then(parse_pack_name)
            && k == kind
        {
            top = top.max(n);
        }
    }
    Ok(top + 1)
}

/// Packs moved aside for a new library that isn't in place: back to their
/// names. (One that isn't there under its other name wasn't moved yet, or is back already.)
fn undo_moves(packs: &Path, state: &mut State) -> Result<()> {
    for (name, aside) in &state.moved {
        let (at, from) = (packs.join(name), packs.join(aside));
        if from.is_file() {
            if at.is_file() {
                put_in_place(&at, &packs.join(format!("{name}{NEW}")))?;
            }
            put_in_place(&from, &at)?;
        }
    }
    state.moved.clear();
    Ok(())
}

// ---- an update ---------------------------------------------------------------------------------

/// Something to ask before the copy is changed. Nothing was changed yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// The vault holds much less than the copy: what it no longer has would go from the copy too.
    Fewer(Fewer),
    /// The copy's library isn't the one that was put there (it was opened and changed as a vault).
    Changed,
    /// The copy's library can't be read (the vault's encryption was changed
    /// since, or it is damaged), and it held much more than the vault does now.
    Unreadable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fewer {
    /// Originals the copy has and the vault doesn't, and their size.
    pub items: usize,
    pub bytes: u64,
    /// How many the copy has in all.
    pub of: usize,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Updated {
    /// Bytes copied into packs.
    pub copied: u64,
    /// What the copy holds now: originals, and the size of everything.
    pub items: usize,
    pub bytes: u64,
    pub packs_removed: usize,
    /// Originals that are damaged in the vault, but good in the copy.
    pub healed: Vec<ObjectId>,
    /// Originals that are damaged in the vault and nowhere good.
    pub lost: Vec<ObjectId>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Done(Updated),
    Asks(Ask),
    Stopped,
}

/// Why a job ended before its end.
enum End {
    Stopped,
    Failed(Error),
}

impl From<Error> for End {
    fn from(e: Error) -> Self {
        End::Failed(e)
    }
}

impl From<io::Error> for End {
    fn from(e: io::Error) -> Self {
        End::Failed(e.into())
    }
}

type Run<T> = std::result::Result<T, End>;

/// Does the vault hold so much less than the copy that it should be asked about?
fn fewer(old: &[Place], new: &[Place]) -> Option<Fewer> {
    let originals = |i: &[Place]| i.iter().filter(|(_, l)| l.kind == ObjectKind::Media).map(|(id, l)| (*id, l.len)).collect::<HashMap<_, _>>();
    let (old, new) = (originals(old), originals(new));
    let of_bytes: u64 = old.values().sum();
    let mut f = Fewer { items: 0, bytes: 0, of: old.len() };
    for (id, len) in &old {
        if !new.contains_key(id) {
            f.items += 1;
            f.bytes += len;
        }
    }
    let a_lot = f.items >= 20 && (f.items * 10 >= f.of || f.bytes.saturating_mul(10) >= of_bytes);
    (a_lot || (f.items > 0 && new.is_empty())).then_some(f)
}

/// What is written to a pack of the copy.
struct Sink<'a> {
    w: BufWriter<File>,
    at: u64,
    since: u64,
    /// Writing failed: an error is the copy's, not the vault's.
    failed: bool,
    count: &'a Counted<'a>,
}

/// Progress, and who goes first.
struct Counted<'a> {
    how: &'a How<'a>,
    done: Cell<u64>,
    total: Cell<u64>,
    since: Cell<u64>,
}

impl Counted<'_> {
    fn add(&self, n: u64) {
        self.done.set(self.done.get() + n);
        self.since.set(self.since.get() + n);
        if self.since.get() >= 4 * PIECE {
            self.since.set(0);
            (self.how.progress)(self.done.get().min(self.total.get()), self.total.get());
            (self.how.between)();
        }
    }
}

impl Sink<'_> {
    fn put(&mut self, b: &[u8]) -> Result<()> {
        if let Err(e) = self.w.write_all(b) {
            self.failed = true;
            return Err(e.into());
        }
        self.at += b.len() as u64;
        self.since += b.len() as u64;
        self.count.add(b.len() as u64);
        Ok(())
    }

    /// Forget what was written after `to`.
    fn back_to(&mut self, to: u64) -> io::Result<()> {
        self.w.flush()?;
        self.w.get_ref().set_len(to)?;
        self.w.seek(SeekFrom::Start(to))?;
        self.at = to;
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.w.flush()?;
        self.since = 0;
        self.w.get_ref().sync_all()
    }
}

/// How an object got into the copy.
enum Kept {
    Good,
    /// From the copy itself: the vault's is damaged.
    Healed,
    /// Damaged, as it is in the vault.
    Lost,
}

/// Something to copy into one pack.
struct Fill<'i> {
    kind: ObjectKind,
    n: u32,
    /// The file it is copied to (see [`NEW`]).
    to: String,
    live: &'i [Place],
    /// Where the copy's pack is good up to now, and what is there.
    from: u64,
    part: Option<Part>,
}

struct Job<'a> {
    src: &'a Source,
    dir: &'a Path,
    how: &'a How<'a>,
    count: Rc<Counted<'a>>,
    state: State,
    /// What the copy's own library says (None: there is none that can be read).
    old: Option<Rc<Library>>,
    /// The library in the copy can't be read: everything there may be needed.
    old_unknown: bool,
    old_store: OnceCell<PackStore>,
    /// Packs that are complete, or will be, as "….pack.new".
    replace: Vec<String>,
    /// Objects in a row the vault's drive couldn't read.
    silent: Cell<u32>,
    out: Updated,
    _lock: File,
}

/// The copy's folder, locked, and how far it has come.
fn enter<'a>(src: &'a Source, dir: &'a Path, copy_id: &str, how: &'a How<'a>) -> Result<Job<'a>> {
    if !dir.is_dir() {
        return Err(Error::Io(io::Error::new(io::ErrorKind::NotFound, "the second copy's folder isn't there")));
    }
    if marks(dir).is_none_or(|m| m.copy_id != copy_id || m.vault_id != src.header.vault_id) {
        return Err(Error::NotItsCopy(dir.to_path_buf()));
    }
    let lock = lock_folder(dir)?;
    let state = match read_state(dir)?.filter(|s| s.copy_id == copy_id) {
        Some(s) => s,
        None => {
            // Its notes are lost: what is there is found out again.
            let s = State::new(&src.header.vault_id, copy_id);
            write_whole(&dir.join(STATE_FILE), &serde_json::to_vec_pretty(&s)?)?;
            s
        }
    };
    Ok(Job {
        src,
        dir,
        how,
        count: Rc::new(Counted { how, done: Cell::new(0), total: Cell::new(0), since: Cell::new(0) }),
        state,
        old: None,
        old_unknown: false,
        old_store: OnceCell::new(),
        replace: Vec::new(),
        silent: Cell::new(0),
        out: Updated::default(),
        _lock: lock,
    })
}

/// Bring the copy up to date with the vault's library as it was last saved
/// (save it first). The vault is only read; see the top of this file for the
/// order in which the copy changes.
pub fn update(src: &Source, dir: &Path, copy_id: &str, how: &How) -> Result<Outcome> {
    let mut job = enter(src, dir, copy_id, how)?;
    // From before the library is read: what it names stays where it is.
    let _pin = src.packs.pin();
    match job.update() {
        Ok(o) => Ok(o),
        Err(End::Stopped) => Ok(Outcome::Stopped),
        Err(End::Failed(e)) => Err(e),
    }
}

impl Job<'_> {
    /// Asked before every step that changes something.
    fn step(&self) -> Run<()> {
        if (self.how.stop)() { Err(End::Stopped) } else { Ok(()) }
    }

    fn save_state(&self) -> Run<()> {
        self.step()?;
        write_whole(&self.dir.join(STATE_FILE), &serde_json::to_vec_pretty(&self.state).map_err(Error::from)?)?;
        Ok(())
    }

    fn pack(&self, name: &str) -> PathBuf {
        self.dir.join(PACK_DIR).join(name)
    }

    fn update(&mut self) -> Run<Outcome> {
        let now = now_millis() as u64;
        let main = self.dir.join(DB_FILE);
        let here = library_id(&main);
        // Cut short right after the new library took its place: finish that first.
        if here.is_some() && here == self.state.next && here != self.state.library {
            if opens(&main, &self.src.master) {
                self.finish(here.clone())?;
            } else {
                // (The vault has another key since: this header wouldn't open it.)
                self.settled(here.clone())?;
            }
        }
        let changed = here.is_some() && here != self.state.library;
        if changed && !self.how.go_on {
            return Ok(Outcome::Asks(Ask::Changed));
        }
        // Cut short while new packs took the place of others: as it was before.
        if !self.state.moved.is_empty() {
            self.step()?;
            undo_moves(&self.dir.join(PACK_DIR), &mut self.state)?;
            self.save_state()?;
        }
        if changed {
            // The notes are about another library: how far the packs go is found out again.
            self.state.packs.clear();
            self.settled(here.clone())?;
        }
        if here.is_some() {
            match read_library(&main, &self.src.master) {
                Ok(l) => self.old = Some(Rc::new(l)),
                Err(Error::Io(e)) => return Err(e.into()),
                Err(_) => {
                    self.old_unknown = true;
                    let backups = list_backups(self.dir)?;
                    self.old = backups.iter().rev().find_map(|b| read_library(b, &self.src.master).ok()).map(Rc::new);
                }
            }
        }

        // The vault's library as it was saved last. When the copy has that one already, only its packs are looked at.
        let same = here.is_some() && !self.old_unknown && library_id(&self.src.root.join(DB_FILE)) == here;
        let (id, new) = match (&self.old, same) {
            (Some(old), true) => (here.clone(), old.clone()),
            _ => {
                let (id, l) = self.fetch_library()?;
                (Some(id), Rc::new(l))
            }
        };
        let items = new.index.iter().filter(|(_, l)| l.kind == ObjectKind::Media).count();
        if !self.how.go_on {
            let ask = match &self.old {
                Some(old) => fewer(&old.index, &new.index).map(Ask::Fewer),
                // Only how many it named is known.
                None => here.is_some().then_some(Ask::Unreadable).filter(|_| {
                    let gone = self.state.items.map(|of| (of.saturating_sub(items), of));
                    gone.is_none_or(|(gone, of)| (gone >= 20 && gone * 10 >= of) || (items == 0 && of > 0))
                }),
            };
            if let Some(ask) = ask {
                let _ = fs::remove_file(self.dir.join(NEXT_DB));
                return Ok(Outcome::Asks(ask));
            }
        }

        // What has to be copied.
        let mut fills: Vec<Fill> = Vec::new();
        for live in new.index.chunk_by(|a, b| (a.1.kind, a.1.pack) == (b.1.kind, b.1.pack)) {
            fills.extend(self.plan(live));
        }
        let mut need = 2 * fs::metadata(self.dir.join(NEXT_DB)).map(|m| m.len()).unwrap_or(0) + (16 << 20);
        let mut total = 0;
        for f in &fills {
            let end = f.live.last().map_or(0, |(_, l)| end_of(l));
            if self.how.max_file.is_some_and(|max| end > max) {
                return Err(Error::FileTooBig(end).into());
            }
            total += end.saturating_sub(f.from);
            let size = fs::metadata(self.pack(&f.to)).map(|m| m.len()).unwrap_or(0);
            need += end.saturating_sub(size);
        }
        if let Some(free) = (self.how.free)(self.dir)
            && !fills.is_empty()
            && free < need
        {
            return Err(Error::NoSpace { need, free }.into());
        }
        self.count.total.set(total);
        (self.how.progress)(0, total);
        for f in &fills {
            self.fill(f)?;
        }
        drop(fills);
        self.retry_lost(&new.index)?;

        // Everything it names is there: the new library takes its place.
        self.state.updated_at = Some(now);
        self.state.items = Some(items);
        if same {
            if !self.replace.is_empty() {
                self.take_places()?;
            }
            self.finish(id)?;
        } else {
            self.switch(id)?;
        }
        self.tidy(&new)?;
        self.out.items = items;
        self.out.bytes = new.index.iter().map(|(_, l)| l.len).sum();
        Ok(Outcome::Done(std::mem::take(&mut self.out)))
    }

    /// Copy the vault's library file next to the copy's, and check that copy.
    fn fetch_library(&self) -> Run<(String, Library)> {
        let (from, to) = (self.src.root.join(DB_FILE), self.dir.join(NEXT_DB));
        let mut tries = 0;
        loop {
            self.step()?;
            // Read in one go: a save that wants to replace the file isn't kept waiting by a slow copy.
            let (bytes, saved_at) = patiently(|| {
                let mut f = File::open(&from)?;
                let mut b = Vec::new();
                f.read_to_end(&mut b)?;
                Ok((b, f.metadata()?.modified()))
            })?;
            let mut dst = patiently(|| File::create(&to))?;
            for part in bytes.chunks(PIECE as usize) {
                self.step()?;
                dst.write_all(part)?;
            }
            drop(bytes);
            // It keeps when its content was saved.
            if let Ok(t) = saved_at {
                let _ = dst.set_modified(t);
            }
            dst.sync_all()?;
            drop(dst);
            match read_library(&to, &self.src.master) {
                Ok(l) => return Ok((library_id(&to).unwrap_or_default(), l)),
                Err(e) if tries >= 2 => return Err(e.into()),
                Err(_) => {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(300));
                }
            }
        }
    }

    /// What is missing of one pack (None: nothing).
    fn plan<'i>(&mut self, live: &'i [Place]) -> Option<Fill<'i>> {
        let (_, last) = live.last()?;
        let (kind, n) = (last.kind, last.pack);
        let name = pack_file_name(kind, n);
        let size = fs::metadata(self.pack(&name)).map(|m| m.len()).unwrap_or(0);
        // What the copy's library names in there.
        let old = self.old.clone().filter(|_| !self.old_unknown);
        let old = old.as_ref().map_or(&[][..], |o| part_of(&o.index, kind, n));
        let (from, part) = self.good_up_to(&name, live, old, size);
        if end_of(last) <= from {
            return None;
        }
        // Something it names would be written over?
        let needed = if self.old_unknown { size } else { old.iter().map(|(_, l)| end_of(l)).filter(|e| *e <= size).max().unwrap_or(0) };
        if from >= needed || size <= PACK_HEADER_LEN {
            return Some(Fill { kind, n, to: name, live, from, part });
        }
        // A pack of its own then, which takes the other one's place at the end.
        let to = format!("{name}{NEW}");
        self.replace.push(name);
        let size = fs::metadata(self.pack(&to)).map(|m| m.len()).unwrap_or(0);
        let (from, part) = self.good_up_to(&to, live, &[], size);
        (end_of(last) > from).then_some(Fill { kind, n, to, live, from, part })
    }

    /// How far this file of the copy is the vault's pack, byte for byte, and
    /// what its last object there is. Packs only grow at the end, and every
    /// object has an id of its own: an object at the same place in both means
    /// that what is before it is the same too. `old`: what the copy's library
    /// names in it.
    fn good_up_to(&self, name: &str, live: &[Place], old: &[Place], size: u64) -> (u64, Option<Part>) {
        let Some((_, Location { kind, pack, .. })) = live.first().copied() else { return (0, None) };
        let Ok(mut file) = File::open(self.pack(name)) else { return (0, None) };
        let mut has = |p: &Part| {
            p.end <= size
                && p.offset >= PACK_HEADER_LEN + ENTRY_HEADER_LEN
                && matches!(read_entry_header(&mut file, p.offset - ENTRY_HEADER_LEN),
                    Ok(Some((id, len))) if id.to_hex() == p.last && p.offset.checked_add(len) == Some(p.end))
        };
        // As noted, or (when the notes are lost) what the copy's library names: that was there before it was.
        let noted = self.state.packs.get(name).cloned();
        let named = old.iter().rev().find(|(_, l)| end_of(l) <= size).map(Part::of);
        let Some(part) = [noted, named].into_iter().flatten().find(|p| has(p)) else { return (0, None) };
        // What the vault's library names of that has to be there. (Seen before: what the copy's library names too.)
        let before = live.partition_point(|(_, l)| end_of(l) <= part.end);
        let there = if part.names == names_of(live, part.end) {
            before
        } else {
            live[..before]
                .iter()
                .take_while(|(id, l)| {
                    old.binary_search_by_key(&l.offset, |(_, o)| o.offset).is_ok_and(|i| old[i] == (*id, *l))
                        || has(&Part::of(&(*id, *l)))
                        || self.state.lost.contains(&id.to_hex())
                })
                .count()
        };
        if there == before {
            if before == live.len() {
                return (part.end, Some(part)); // all there
            }
            // The vault goes on where the copy ends?
            let follows = live[before].1.offset >= part.end + ENTRY_HEADER_LEN;
            let same = live[..before].iter().any(|(id, l)| l.offset == part.offset && id.to_hex() == part.last)
                || File::open(self.src.packs.path(kind, pack))
                    .and_then(|mut f| read_entry_header(&mut f, part.offset - ENTRY_HEADER_LEN))
                    .is_ok_and(|e| e.is_some_and(|(id, len)| id.to_hex() == part.last && part.offset + len == part.end));
            if follows && same {
                return (part.end, Some(part));
            }
        }
        live[..there].last().map_or((0, None), |p| (end_of(&p.1), Some(Part::of(p))))
    }

    /// The copy's packs as its own library (the old one) knows them: whatever
    /// is damaged in the vault may still be good there.
    fn old_store(&self) -> Option<&PackStore> {
        let old = self.old.as_ref()?;
        Some(self.old_store.get_or_init(|| {
            let p = PackStore::new(self.dir, false);
            p.load_index(old.index.iter().copied());
            p
        }))
    }

    /// The places the copy's library names, with the packs' names of the
    /// moment (an update was cut short while new ones took their place).
    fn where_they_are(&self, index: &[Place]) -> Vec<Place> {
        let mut moved = HashMap::new();
        for (name, to) in &self.state.moved {
            if let (Some((kind, n)), Some((_, m))) = (parse_pack_name(name), parse_pack_name(to))
                && self.pack(to).is_file()
            {
                moved.insert((kind as u8, n), m);
            }
        }
        index.iter().map(|(id, l)| (*id, Location { pack: moved.get(&(l.kind as u8, l.pack)).copied().unwrap_or(l.pack), ..*l })).collect()
    }

    /// An object as the copy's library knows it.
    fn old_one(&self, kind: ObjectKind, id: &ObjectId) -> Option<Slice> {
        let store = self.old_store()?;
        store.location(id)?;
        store.open(kind, id).ok().flatten()
    }

    fn fill(&mut self, f: &Fill) -> Run<()> {
        let name = &f.to;
        let path = self.pack(name);
        if self.state.packs.get(name) != f.part.as_ref() {
            // What is about to be written over isn't counted as there any more.
            match &f.part {
                Some(p) => self.state.packs.insert(name.clone(), p.clone()),
                None => self.state.packs.remove(name),
            };
            self.save_state()?;
        }
        self.step()?;
        if f.from == 0 {
            // With its header at once: one that isn't a pack would stop everyone who looks through the packs.
            write_whole(&path, &pack_header(f.kind))?;
        }
        let from = f.from.max(PACK_HEADER_LEN);
        let mut file = patiently(|| OpenOptions::new().read(true).write(true).open(&path))?;
        file.set_len(from)?;
        file.seek(SeekFrom::Start(from))?;
        let count = self.count.clone();
        let mut sink = Sink { w: BufWriter::with_capacity(PIECE as usize, file), at: from, since: 0, failed: false, count: &count };
        let there = match patiently(|| File::open(self.src.packs.path(f.kind, f.n))) {
            Ok(x) => Some(x),
            Err(e) if e.kind() == io::ErrorKind::NotFound && self.src.answers() => None,
            Err(e) => return Err(e.into()),
        };
        let size = there.as_ref().and_then(|x| x.metadata().ok()).map_or(0, |m| m.len());
        let start = sink.at;
        let mut last = f.part.clone();
        for (id, loc) in f.live.iter().filter(|(_, l)| end_of(l) > f.from) {
            self.step()?;
            // Not in the vault where it should be: worth a place here only if it is good somewhere.
            let fits = loc.offset >= sink.at + ENTRY_HEADER_LEN;
            if !fits || (end_of(loc) > size && !self.good_elsewhere(id, loc)?) {
                self.note_lost(id, loc);
                continue;
            }
            self.raw(&mut sink, there.as_ref(), loc.offset - ENTRY_HEADER_LEN)?;
            sink.put(&entry_header(id, loc.len))?;
            match self.put_object(&mut sink, there.as_ref(), id, loc)? {
                Kept::Good => {}
                Kept::Healed if loc.kind == ObjectKind::Media => self.out.healed.push(*id),
                Kept::Healed => {}
                Kept::Lost => self.note_lost(id, loc),
            }
            last = Some(Part::of(&(*id, *loc)));
            if sink.since >= CHECKPOINT {
                sink.flush()?;
                self.got_to(name, f.live, last.clone())?;
            }
        }
        sink.flush()?;
        self.out.copied += sink.at - start;
        self.got_to(name, f.live, last)
    }

    /// A pack was written and flushed up to this object.
    fn got_to(&mut self, name: &str, live: &[Place], last: Option<Part>) -> Run<()> {
        if let Some(p) = last {
            self.state.packs.insert(name.into(), Part { names: names_of(live, p.end), ..p });
        }
        self.save_state()
    }

    fn note_lost(&mut self, id: &ObjectId, loc: &Location) {
        if loc.kind == ObjectKind::Media {
            self.out.lost.push(*id);
            let hex = id.to_hex();
            if !self.state.lost.contains(&hex) {
                self.state.lost.push(hex);
            }
        }
    }

    /// The vault's drive couldn't read something: is it the drive itself?
    fn unreadable(&self, e: io::Error) -> Run<()> {
        self.silent.set(self.silent.get() + 1);
        if self.silent.get() >= IN_A_ROW || !self.src.answers() {
            return Err(e.into());
        }
        Ok(())
    }

    /// An object that isn't where the vault's library says: good anywhere else?
    fn good_elsewhere(&self, id: &ObjectId, loc: &Location) -> Run<bool> {
        for in_vault in [true, false] {
            let slice = if in_vault { self.src.packs.open(loc.kind, id).ok().flatten() } else { self.old_one(loc.kind, id) };
            let Some(slice) = slice.filter(|s| s.size() == loc.len) else { continue };
            match look_at(slice, &self.src.master, loc.kind, *id, self.how.stop) {
                Look::Good => return Ok(true),
                Look::Stopped => return Err(End::Stopped),
                Look::Unreadable(e) if in_vault => self.unreadable(e)?,
                _ => {}
            }
        }
        Ok(false)
    }

    /// Write one object to the copy: from its place in the vault (read twice
    /// if need be: a loose cable gives wrong bytes too), from wherever else
    /// the vault has it, or from the copy itself. Damaged everywhere: as it is.
    fn put_object(&self, sink: &mut Sink, there: Option<&File>, id: &ObjectId, loc: &Location) -> Run<Kept> {
        let start = sink.at;
        for way in 0..4 {
            let slice = match way {
                0 | 1 => there.and_then(|f| f.try_clone().ok()).map(|f| Slice::new(f, loc.offset, loc.len)),
                2 => self.src.packs.open(loc.kind, id).ok().flatten(),
                _ => self.old_one(loc.kind, id),
            };
            let Some(slice) = slice.filter(|s| s.size() == loc.len) else { continue };
            let copied = ObjectReader::open(slice, &self.src.master, *id, Some(loc.kind))
                .and_then(|mut r| r.copy_sealed(self.how.stop, &mut |b| sink.put(b)));
            match copied {
                Ok(true) => {
                    self.silent.set(0);
                    return Ok(if way == 3 { Kept::Healed } else { Kept::Good });
                }
                Ok(false) => return Err(End::Stopped),
                Err(e) if sink.failed => return Err(e.into()),
                Err(Error::Io(e)) if e.kind() != io::ErrorKind::NotFound => self.unreadable(e)?,
                Err(_) => {}
            }
            sink.back_to(start)?;
        }
        self.raw(sink, there, start + loc.len)?;
        Ok(Kept::Lost)
    }

    /// The vault's bytes as they are up to `to` (what can't be read: zeros).
    fn raw(&self, sink: &mut Sink, there: Option<&File>, to: u64) -> Run<()> {
        let mut buf = vec![0u8; to.saturating_sub(sink.at).min(PIECE) as usize];
        while sink.at < to {
            self.step()?;
            let n = (to - sink.at).min(PIECE) as usize;
            let read = there.is_some_and(|mut f| f.seek(SeekFrom::Start(sink.at)).is_ok() && f.read_exact(&mut buf[..n]).is_ok());
            if !read {
                buf[..n].fill(0);
            }
            sink.put(&buf[..n])?;
        }
        Ok(())
    }

    /// What was damaged in the vault when it was copied: good there by now?
    fn retry_lost(&mut self, index: &[Place]) -> Run<()> {
        let before: Vec<ObjectId> =
            self.state.lost.iter().filter_map(|h| ObjectId::from_hex(h).ok()).filter(|id| !self.out.lost.contains(id)).collect();
        let places: HashMap<ObjectId, Location> = index.iter().filter(|(id, _)| before.contains(id)).copied().collect();
        for id in before {
            self.step()?;
            let Some(loc) = places.get(&id) else { continue };
            if !self.good_in_copy(&id, loc)? && !self.mend_in_place(&id, loc)? {
                self.out.lost.push(id);
            }
        }
        self.state.lost = self.out.lost.iter().map(|id| id.to_hex()).collect();
        Ok(())
    }

    /// The file of the copy this place is in (a new pack may not have its name yet).
    fn file_of(&self, loc: &Location) -> PathBuf {
        let name = pack_file_name(loc.kind, loc.pack);
        if self.replace.contains(&name) { self.pack(&format!("{name}{NEW}")) } else { self.pack(&name) }
    }

    /// How an object in the copy is (None: its pack is gone or cut short).
    fn look_in_copy(&self, id: &ObjectId, loc: &Location) -> Option<Look> {
        let mut f = match File::open(self.file_of(loc)) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
            Err(e) => return Some(Look::Unreadable(e)),
        };
        match f.metadata() {
            Ok(m) if m.len() < end_of(loc) => return None,
            Ok(_) => {}
            Err(e) => return Some(Look::Unreadable(e)),
        }
        match read_entry_header(&mut f, loc.offset.saturating_sub(ENTRY_HEADER_LEN)) {
            Ok(Some(e)) if e == (*id, loc.len) => {}
            Ok(_) => return Some(Look::Bad),
            Err(e) => return Some(Look::Unreadable(e)),
        }
        Some(look_at(Slice::new(f, loc.offset, loc.len), &self.src.master, loc.kind, *id, self.how.stop))
    }

    fn good_in_copy(&self, id: &ObjectId, loc: &Location) -> Run<bool> {
        match self.look_in_copy(id, loc) {
            Some(Look::Good) => Ok(true),
            Some(Look::Stopped) => Err(End::Stopped),
            _ => Ok(false),
        }
    }

    /// An object in the copy is damaged: write the vault's over it, where it
    /// is (the same bytes, when both are good). True: it is good now.
    fn mend_in_place(&self, id: &ObjectId, loc: &Location) -> Run<bool> {
        let path = self.file_of(loc);
        if loc.offset < PACK_HEADER_LEN + ENTRY_HEADER_LEN || fs::metadata(&path).map_or(true, |m| m.len() < end_of(loc)) {
            return Ok(false);
        }
        let Some(from) = self.src.packs.open(loc.kind, id).ok().flatten().filter(|s| s.size() == loc.len) else { return Ok(false) };
        let Ok(mut r) = ObjectReader::open(from, &self.src.master, *id, Some(loc.kind)) else { return Ok(false) };
        self.step()?;
        let mut f = OpenOptions::new().write(true).open(&path)?;
        f.seek(SeekFrom::Start(loc.offset - ENTRY_HEADER_LEN))?;
        f.write_all(&entry_header(id, loc.len))?;
        let mut failed = false;
        let done = r.copy_sealed(self.how.stop, &mut |b| {
            f.write_all(b).map_err(|e| {
                failed = true;
                Error::Io(e)
            })
        });
        match done {
            Ok(true) => {}
            Ok(false) => return Err(End::Stopped),
            // The copy's drive refuses (a bad spot), or the vault's object is damaged too.
            Err(Error::Io(e)) if !failed => self.unreadable(e)?,
            Err(_) => {}
        }
        let _ = f.sync_all();
        drop(f);
        self.good_in_copy(id, loc)
    }

    /// The new library takes the old one's place, and just before that the
    /// new packs those of their name.
    fn switch(&mut self, id: Option<String>) -> Run<()> {
        let (main, next) = (self.dir.join(DB_FILE), self.dir.join(NEXT_DB));
        if self.state.library == id {
            // The one in the copy is damaged and gets written again: cut short from
            // here on, the next update takes it for the new one (see `update`).
            self.state.library = None;
        }
        self.state.next = id.clone();
        self.take_places()?;
        if main.is_file() {
            self.step()?;
            self.back_up(&main)?;
        }
        self.step()?;
        put_in_place(&next, &main)?;
        // (Its new name too is on the disk before anything is removed.)
        if let Ok(f) = OpenOptions::new().write(true).open(&main) {
            f.sync_all()?;
        }
        if library_id(&main) != id {
            return Err(Error::Corrupt("the copy's library isn't what was written".into()).into());
        }
        self.finish(id)
    }

    /// Packs as "….pack.new" get their names. What had them is still there
    /// under another number (noted before), and the new ones are whole: the
    /// copy's library finds all it names at every moment.
    fn take_places(&mut self) -> Run<()> {
        let packs = self.dir.join(PACK_DIR);
        let mut numbers: BTreeMap<u8, u32> = BTreeMap::new();
        for name in std::mem::take(&mut self.replace) {
            let Some((kind, _)) = parse_pack_name(&name) else { continue };
            let n = match numbers.get(&(kind as u8)) {
                Some(n) => n + 1,
                None => free_number(&packs, kind)?,
            };
            numbers.insert(kind as u8, n);
            self.state.moved.insert(name, pack_file_name(kind, n));
        }
        self.save_state()?;
        for (name, aside) in self.state.moved.clone() {
            self.step()?;
            put_in_place(&packs.join(&name), &packs.join(aside))?;
            self.step()?;
            put_in_place(&packs.join(format!("{name}{NEW}")), &packs.join(name))?;
        }
        Ok(())
    }

    /// The copy's library is kept under another name: should the new one be
    /// damaged by its drive, this one is there (and whoever opens the copy
    /// with the old password before the header is written gets it too).
    fn back_up(&self, main: &Path) -> Run<()> {
        let dir = self.dir.join(BACKUP_DIR);
        fs::create_dir_all(&dir)?;
        let newest = list_backups(self.dir)?.last().and_then(|p| backup_ms(p));
        let name = dir.join(format!("meta-{:015}.db.enc", (now_millis() as u64).max(newest.map_or(0, |n| n + 1))));
        if fs::hard_link(main, &name).is_err() {
            let part = dir.join("second-copy.part");
            fs::copy(main, &part)?;
            OpenOptions::new().write(true).open(&part)?.sync_all()?;
            put_in_place(&part, &name)?;
        }
        sync_dir(&dir);
        Ok(())
    }

    /// The header as the vault has it now, with the copy's mark.
    fn header(&self) -> Run<Vec<u8>> {
        let mut h = self.src.header.clone();
        h.second_copy = Some(self.state.copy_id.clone());
        Ok(serde_json::to_vec_pretty(&h).map_err(Error::from)?)
    }

    /// The header follows the library, and then the note that all is done.
    fn finish(&mut self, id: Option<String>) -> Run<()> {
        self.step()?;
        let json = self.header()?;
        for (name, bytes) in [(HEADER_FILE, &json[..]), (HEADER_BACKUP_FILE, &json[..]), (FORMAT_DOC_FILE, FORMAT_DOC.as_bytes())] {
            let path = self.dir.join(name);
            if fs::read(&path).ok().as_deref() != Some(bytes) {
                write_whole(&path, bytes)?;
            }
        }
        self.settled(id)
    }

    /// The library in place is this one; what was moved aside for it isn't needed any more.
    fn settled(&mut self, id: Option<String>) -> Run<()> {
        self.state.library = id;
        self.state.next = None;
        for name in std::mem::take(&mut self.state.moved).into_keys() {
            match self.state.packs.remove(&format!("{name}{NEW}")) {
                Some(p) => self.state.packs.insert(name, p),
                None => self.state.packs.remove(&name),
            };
        }
        self.save_state()
    }

    /// Only now: what the new library doesn't name goes.
    fn tidy(&mut self, new: &Library) -> Run<()> {
        let keep: HashSet<(u8, u32)> = new.index.iter().map(|(_, l)| (l.kind as u8, l.pack)).collect();
        for e in fs::read_dir(self.dir.join(PACK_DIR))? {
            let e = e?;
            let name = e.file_name();
            if name.to_str().is_some_and(|s| s.ends_with(".pack.tmp") || s.ends_with(NEW) || s.ends_with(".new.tmp")) {
                let _ = fs::remove_file(e.path()); // begun for an update that came out otherwise
                continue;
            }
            let Some((name, (kind, n))) = name.to_str().and_then(|s| Some((s, parse_pack_name(s)?))) else { continue };
            if keep.contains(&(kind as u8, n)) {
                continue;
            }
            // Originals the library has no place for (their pack was lost in the vault) may be in this one.
            if !new.homeless.is_empty()
                && scan_pack(&e.path()).map_or(true, |(_, _, entries, _)| entries.iter().any(|(id, _)| new.homeless.contains(id)))
            {
                continue;
            }
            self.step()?;
            // (One that can't be removed now goes next time.)
            if patiently(|| fs::remove_file(e.path())).is_ok() {
                self.out.packs_removed += 1;
                self.state.packs.remove(name);
            }
        }
        // Earlier libraries: the newest few, and only those this vault's key opens.
        let backups = list_backups(self.dir)?;
        let spare = backups.len().saturating_sub(KEPT_LIBRARIES);
        for (i, b) in backups.iter().enumerate() {
            if i < spare || !opens(b, &self.src.master) {
                self.step()?;
                let _ = fs::remove_file(b);
            }
        }
        let _ = fs::remove_file(self.dir.join(NEXT_DB));
        self.save_state()
    }
}

// ---- is the copy good? -------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Checked {
    /// Everything that was read back, and its size.
    pub objects: usize,
    pub bytes: u64,
    /// Damaged in the copy, and written again from the vault.
    pub mended: usize,
    /// Originals that are damaged in the copy and in the vault.
    pub damaged: Vec<ObjectId>,
    /// The same for thumbnails and other data the app makes itself.
    pub made_damaged: usize,
    /// A pack is missing or cut short, or the library is damaged: the next update puts that right.
    pub needs_update: bool,
    /// The copy's drive stopped answering: the check ended there (why).
    pub drive: Option<String>,
    pub stopped: bool,
}

/// Read the whole copy back and check every object against its seal. What is
/// damaged there and good in the vault is written again.
pub fn check(src: &Source, dir: &Path, copy_id: &str, how: &How) -> Result<Checked> {
    let mut job = enter(src, dir, copy_id, how)?;
    let _pin = src.packs.pin();
    let mut out = Checked::default();
    match job.check(&mut out) {
        Ok(()) => {}
        Err(End::Stopped) => out.stopped = true,
        Err(End::Failed(e)) => return Err(e),
    }
    Ok(out)
}

impl Job<'_> {
    fn check(&mut self, out: &mut Checked) -> Run<()> {
        if self.state.library.is_none() && !self.dir.join(DB_FILE).is_file() {
            return Err(Error::Invalid("the first copy isn't finished yet".into()).into());
        }
        let main = self.dir.join(DB_FILE);
        let library = match read_library(&main, &self.src.master).or_else(|e| match e {
            Error::Io(e) => Err(Error::Io(e)),
            _ => read_library(&main, &self.src.master),
        }) {
            Ok(l) => l,
            Err(Error::Io(e)) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
            Err(_) => {
                out.needs_update = true;
                return Ok(());
            }
        };
        self.check_headers()?;
        // (Cut short just before an update was done: the library is the new one already.)
        let here = library_id(&main);
        let noted = here.is_some() && here == self.state.library;
        let index = if here == self.state.next { library.index } else { self.where_they_are(&library.index) };
        self.count.total.set(index.iter().map(|(_, l)| l.len).sum());
        (self.how.progress)(0, self.count.total.get());
        let mut in_a_row = 0;
        for (id, loc) in &index {
            self.step()?;
            // (Deleted in the vault since: it goes with the next update.)
            let wanted = self.src.packs.contains(id);
            let bad = match self.look_in_copy(id, loc) {
                Some(Look::Good) => {
                    in_a_row = 0;
                    false
                }
                Some(Look::Stopped) => return Err(End::Stopped),
                // Read once more: a loose cable gives wrong bytes too.
                Some(Look::Bad) => !self.good_in_copy(id, loc)?,
                None if self.dir.join(STATE_FILE).is_file() => {
                    out.needs_update |= wanted;
                    self.forget(loc);
                    self.count.add(loc.len);
                    continue;
                }
                unreadable => {
                    in_a_row += 1;
                    if in_a_row >= IN_A_ROW || !self.dir.join(STATE_FILE).is_file() {
                        out.drive = Some(match unreadable {
                            Some(Look::Unreadable(e)) => e.to_string(),
                            _ => "the second copy's folder isn't there any more".into(),
                        });
                        return Ok(());
                    }
                    std::thread::sleep(Duration::from_millis(500));
                    !self.good_in_copy(id, loc)?
                }
            };
            if bad && wanted {
                let that_pack = (noted && self.state.packs.contains_key(&pack_file_name(loc.kind, loc.pack))) || self.is_that_pack(&index, loc);
                if !that_pack {
                    // Something else altogether is in its place: all of it is copied again.
                    out.needs_update = true;
                    self.forget(loc);
                } else if self.mend_in_place(id, loc)? {
                    out.mended += 1;
                } else if loc.kind == ObjectKind::Media {
                    out.damaged.push(*id);
                } else {
                    out.made_damaged += 1;
                }
            }
            out.objects += 1;
            out.bytes += loc.len;
            self.count.add(loc.len);
        }
        (self.how.progress)(self.count.total.get(), self.count.total.get());
        if out.needs_update {
            self.save_state()?;
        }
        Ok(())
    }

    /// What is noted of a pack isn't so: the next update looks how far it is there.
    fn forget(&mut self, loc: &Location) {
        self.state.packs.remove(&pack_file_name(loc.kind, loc.pack));
    }

    /// (When the notes don't say.) At least one object of this pack is where
    /// the copy's library has it: it is that pack, only damaged.
    fn is_that_pack(&self, index: &[Place], loc: &Location) -> bool {
        let Ok(mut f) = File::open(self.pack(&pack_file_name(loc.kind, loc.pack))) else { return false };
        index
            .iter()
            .filter(|(_, l)| (l.kind, l.pack) == (loc.kind, loc.pack) && l.offset >= ENTRY_HEADER_LEN)
            .any(|(id, l)| read_entry_header(&mut f, l.offset - ENTRY_HEADER_LEN).is_ok_and(|e| e == Some((*id, l.len))))
    }

    /// vault.json and its copy: one that can't be read is written again from
    /// the other (both: from the vault's, whose key opens this library).
    fn check_headers(&self) -> Run<()> {
        let read = |name: &str| fs::read(self.dir.join(name)).ok().filter(|b| serde_json::from_slice::<VaultHeader>(b).is_ok());
        match (read(HEADER_FILE), read(HEADER_BACKUP_FILE)) {
            (Some(_), Some(_)) => {}
            (Some(b), None) => write_whole(&self.dir.join(HEADER_BACKUP_FILE), &b)?,
            (None, Some(b)) => write_whole(&self.dir.join(HEADER_FILE), &b)?,
            (None, None) => {
                let b = self.header()?;
                write_whole(&self.dir.join(HEADER_FILE), &b)?;
                write_whole(&self.dir.join(HEADER_BACKUP_FILE), &b)?;
            }
        }
        Ok(())
    }
}

// ---- repairing the vault from the copy -----------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Repaired {
    /// Good in the vault again (save the library: they have a new place).
    pub put_right: Vec<ObjectId>,
    /// There was nothing wrong with these.
    pub fine: usize,
    /// Not good in the copy either.
    pub not: Vec<ObjectId>,
    pub stopped: bool,
}

/// Take these originals from the copy where the vault's are damaged or
/// missing. They are added to the vault's packs like new files, every part
/// only after its seal was checked; what was there stays until its space is
/// reclaimed. The copy is only read.
pub fn repair(src: &Source, dir: &Path, ids: &[ObjectId], how: &How) -> Result<Repaired> {
    let mut out = Repaired::default();
    if read_header(dir)?.vault_id != src.header.vault_id {
        return Err(Error::NotItsCopy(dir.to_path_buf()));
    }
    let store = PackStore::new(dir, false);
    if let Ok(l) = read_library(&dir.join(DB_FILE), &src.master) {
        store.load_index(l.index);
    }
    let total = ids.len() as u64;
    for (i, id) in ids.iter().enumerate() {
        (how.progress)(i as u64, total);
        (how.between)();
        if (how.stop)() {
            out.stopped = true;
            return Ok(out);
        }
        match src.look(ObjectKind::Media, id, how.stop) {
            Look::Good => {
                out.fine += 1;
                continue;
            }
            Look::Stopped => {
                out.stopped = true;
                return Ok(out);
            }
            Look::Unreadable(e) if !src.answers() => return Err(e.into()),
            _ => {}
        }
        let copy = match store.open(ObjectKind::Media, id) {
            Ok(Some(s)) => ObjectReader::open(s, &src.master, *id, Some(ObjectKind::Media)),
            Ok(None) => Err(Error::NotFound(id.to_hex())),
            Err(e) => Err(e),
        };
        match copy.and_then(|mut r| src.packs.append_sealed(ObjectKind::Media, *id, &mut r, how.stop)) {
            Ok(true) if matches!(src.look(ObjectKind::Media, id, &|| false), Look::Good) => out.put_right.push(*id),
            Ok(false) => {
                out.stopped = true;
                return Ok(out);
            }
            // The vault can't be written to (its drive is full), or one of the drives is gone: no use going on.
            Err(Error::Io(e)) if e.kind() == io::ErrorKind::StorageFull || !dir.join(DB_FILE).is_file() || !src.answers() => return Err(e.into()),
            _ => out.not.push(*id),
        }
    }
    (how.progress)(total, total);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(items: &[(u8, u64)]) -> Vec<Place> {
        items
            .iter()
            .map(|(i, len)| (ObjectId([*i; 16]), Location { kind: ObjectKind::Media, pack: 1, offset: 44, len: *len }))
            .collect()
    }

    #[test]
    fn asks_about_a_vault_that_lost_a_lot_but_not_about_tidying_up() {
        let all: Vec<(u8, u64)> = (0..100).map(|i| (i, 10)).collect();
        let old = index(&all);
        assert_eq!(fewer(&old, &old), None);
        assert_eq!(fewer(&old, &index(&all[19..])), None, "a few");
        assert_eq!(fewer(&old, &index(&all[20..])), Some(Fewer { items: 20, bytes: 200, of: 100 }));
        assert_eq!(fewer(&index(&all[..3]), &index(&all[..1])), None, "a small vault");
        assert_eq!(fewer(&index(&all[..3]), &index(&[])), Some(Fewer { items: 3, bytes: 30, of: 3 }), "an empty one");
        assert_eq!(fewer(&index(&[]), &index(&[])), None);
        // Few items, but most of the bytes.
        let mut big = all.clone();
        big.extend((100..250).map(|i| (i as u8, 10)));
        big[..20].iter_mut().for_each(|x| x.1 = 10_000);
        assert!(fewer(&index(&big), &index(&big[20..])).is_some());
    }

    #[test]
    fn one_packs_part_of_the_index() {
        let at = |kind, pack, offset| (ObjectId::random(), Location { kind, pack, offset, len: 5 });
        let mut i = vec![
            at(ObjectKind::Thumbnail, 1, 44),
            at(ObjectKind::Media, 3, 44),
            at(ObjectKind::Media, 1, 80),
            at(ObjectKind::Media, 1, 44),
            at(ObjectKind::Media, 2, 44),
        ];
        i.sort_unstable_by_key(|(_, l)| (l.kind as u8, l.pack, l.offset));
        assert_eq!(part_of(&i, ObjectKind::Media, 1).iter().map(|(_, l)| l.offset).collect::<Vec<_>>(), [44, 80]);
        assert_eq!(part_of(&i, ObjectKind::Media, 3).len(), 1);
        assert_eq!(part_of(&i, ObjectKind::Thumbnail, 1).len(), 1);
        assert!(part_of(&i, ObjectKind::Media, 4).is_empty() && part_of(&i, ObjectKind::Thumbnail, 2).is_empty());
    }
}
