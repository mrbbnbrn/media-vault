//! Pack files: many encrypted objects stored back to back in a few large
//! files (about 1 GiB each), so a vault of 100 GB is ~100 files instead of
//! tens of thousands. Backup tools and cloud services with file-count limits
//! handle that much better.
//!
//! ```text
//! pack file:  "MVPK" | version u8 (1) | kind u8 | 10 reserved bytes   (16 bytes)
//!             entry, entry, ...
//! entry:      "MVPE" | object id (16) | object length u64 LE          (28 bytes)
//!             object bytes (exactly the MVOB object format, see stream.rs)
//! ```
//!
//! Every entry carries its object id, so the packs can always be scanned to
//! find any object, even without the index (which lives in the encrypted
//! database). Objects are never modified in place: new ones are appended to
//! the newest pack; deleted ones leave unused space until "reclaim space"
//! copies the live entries into fresh packs.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::crypto::Key;
use crate::drive::DriveFile;
use crate::error::{Error, Result};
use crate::known::KnownPacks;
use crate::stream::{ObjectId, ObjectKind, ObjectReader};

pub const PACK_DIR: &str = "packs";
pub const PACK_MAGIC: &[u8; 4] = b"MVPK";
pub const ENTRY_MAGIC: &[u8; 4] = b"MVPE";
pub const PACK_VERSION: u8 = 1;
pub const PACK_HEADER_LEN: u64 = 16;
pub const ENTRY_HEADER_LEN: u64 = 28;
/// A pack is closed once it reaches this size (a single larger object gets a pack of its own).
pub const DEFAULT_PACK_LIMIT: u64 = 1 << 30;
/// Objects are copied from pack to pack this many bytes at a time (and a copy
/// can be stopped between two of these).
const COPY_BYTES: u64 = 2 << 20;
/// After this much was copied (or this many objects), the copies are read
/// back from the drive; only then do they count.
const CHECK_BYTES: u64 = 64 << 20;
const CHECK_OBJECTS: usize = 1024;
/// More thumbnail data than this written after the library was last saved
/// isn't a crash any more: the library is an older one.
const CRASH_THUMBS: u64 = 256 << 20;

/// What is being written to a pack.
#[derive(Debug, Clone, Copy)]
enum Entry {
    New,
    /// Other bytes for an object the index has.
    Again,
    /// An object the index has, copied as it is. It only takes the other
    /// one's place once it was read back (see [`PackStore::trust_copies`]).
    Copy,
}

/// A copy made while reclaiming space, not in the index yet.
struct Copied {
    id: ObjectId,
    from: Location,
    to: Location,
    /// Checksum of what was written.
    sum: Vec<u8>,
    /// Its seal was checked on the way. (What has none, or was damaged
    /// already, is compared with where it came from instead.)
    sealed: bool,
}

/// What became of copies that were read back.
#[derive(Debug, PartialEq)]
enum Trusted {
    All,
    Stopped,
    /// The drive gave back something else than was written.
    Bad,
}

/// What the drive has of an object that is in a pack and a file of its own.
#[derive(Debug, PartialEq)]
enum Held {
    Good,
    /// The pack doesn't have it: only the file counts.
    Bad,
    /// It can't be told now (the drive is gone, the file can't be read): both stay.
    Unsure,
    Stopped,
}

/// What became of files whose object is in a pack too ([`PackStore::drop_files`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dropped {
    pub removed: usize,
    /// The drive didn't give the packed copy back as it was written: it is
    /// forgotten, the file stays (and can be put into a pack again).
    pub bad: Vec<ObjectId>,
    /// Left for the next time (held by another program, or not readable now).
    pub left: usize,
}

/// The pack read last, as the drive has it: opened once for all the objects in it.
type LastPack = Option<((u8, u32), DriveFile)>;

/// Takes the checksum of what is read through it.
struct Summing<'a, R> {
    from: R,
    sum: &'a mut Sha256,
}

impl<R: Read> Read for Summing<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.from.read(buf)?;
        self.sum.update(&buf[..n]);
        Ok(n)
    }
}

/// Where an object lives inside the packs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Location {
    pub kind: ObjectKind,
    pub pack: u32,
    /// Offset of the object's first byte (just after its entry header).
    pub offset: u64,
    pub len: u64,
}

pub fn kind_prefix(kind: ObjectKind) -> Option<&'static str> {
    match kind {
        ObjectKind::Media => Some("media"),
        ObjectKind::Thumbnail => Some("thumbs"),
        ObjectKind::Database => None,
    }
}

pub fn pack_file_name(kind: ObjectKind, n: u32) -> String {
    format!("{}-{n:06}.pack", kind_prefix(kind).unwrap_or("other"))
}

pub fn parse_pack_name(name: &str) -> Option<(ObjectKind, u32)> {
    let stem = name.strip_suffix(".pack")?;
    let (prefix, num) = stem.rsplit_once('-')?;
    let kind = match prefix {
        "media" => ObjectKind::Media,
        "thumbs" => ObjectKind::Thumbnail,
        _ => return None,
    };
    if num.len() != 6 || !num.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some((kind, num.parse().ok()?))
}

/// Part of a file seen as a whole file: what an object reader reads from.
pub struct Slice {
    file: File,
    base: u64,
    len: u64,
    pos: u64,
}

impl Slice {
    pub fn new(file: File, base: u64, len: u64) -> Self {
        Self {
            file,
            base,
            len,
            pos: 0,
        }
    }

    pub fn whole(file: File) -> io::Result<Self> {
        let len = file.metadata()?.len();
        Ok(Self::new(file, 0, len))
    }

    /// How many bytes it is meant to have.
    pub fn size(&self) -> u64 {
        self.len
    }
}

impl Read for Slice {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.len {
            return Ok(0);
        }
        let want = buf.len().min((self.len - self.pos) as usize);
        self.file.seek(SeekFrom::Start(self.base + self.pos))?;
        let n = self.file.read(&mut buf[..want])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for Slice {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let new = match to {
            SeekFrom::Start(p) => p as i128,
            SeekFrom::End(d) => self.len as i128 + d as i128,
            SeekFrom::Current(d) => self.pos as i128 + d as i128,
        };
        if new < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek before start",
            ));
        }
        self.pos = new as u64;
        Ok(self.pos)
    }
}

/// Writes one object into a pack: positions are relative to the object's start.
pub struct EntryWriter<'a> {
    file: &'a mut File,
    base: u64,
}

impl Write for EntryWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.file.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

impl Seek for EntryWriter<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let abs = match to {
            SeekFrom::Start(p) => self.file.seek(SeekFrom::Start(self.base + p))?,
            other => self.file.seek(other)?,
        };
        Ok(abs.saturating_sub(self.base))
    }
}

struct Writer {
    n: u32,
    file: File,
    end: u64,
}

/// Index changes made since the last database save.
#[derive(Debug, Clone, PartialEq)]
pub enum IndexChange {
    Put(ObjectId, Location),
    Remove(ObjectId),
}

/// What [`PackStore::check_index`] found right after unlocking.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IndexCheck {
    /// Entries pointing to a pack that isn't there, or past its end (also
    /// those that were looked for before and are in none of the packs).
    pub broken: usize,
    /// Packs go further than the library had seen when it was saved.
    pub grown: bool,
    /// The library is an older one than the packs (not just an unfinished save).
    pub older: bool,
    /// [`PackStore::mend`] has to look through the packs before any space is reclaimed.
    pub needs_mending: bool,
}

/// What [`PackStore::mend`] put right.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mended {
    /// Entries that pointed to the wrong place and now point to the right one.
    pub moved: usize,
    /// Entries whose object is in none of the packs.
    pub lost: usize,
    /// Original files in the packs this library had never heard of (kept, and listed from now on).
    pub strangers: usize,
    /// The same for thumbnails and other data the app made.
    pub thumbs: usize,
}

/// Why an object wasn't copied (the pack it was going into is as it was).
enum NotCopied {
    Stopped,
    /// The copy on disk can't be read.
    Unreadable(io::Error),
}

pub struct PackStore {
    dir: PathBuf,
    limit: AtomicU64,
    /// Checks the seals of what is copied from pack to pack (None: not known, or the vault was let go).
    key: Mutex<Option<Key>>,
    /// Turned off for good when the vault is let go ([`PackStore::close`]).
    writable: AtomicBool,
    index: Mutex<HashMap<ObjectId, Location>>,
    media_writer: Mutex<Option<Writer>>,
    thumb_writer: Mutex<Option<Writer>>,
    changes: Mutex<Vec<IndexChange>>,
    /// Objects taken out of the index since the vault was opened (they may go for good).
    removed: Mutex<HashSet<ObjectId>>,
    /// How far the packs go now (None: never looked).
    ends: Mutex<Option<KnownPacks>>,
    /// How far the library had seen the packs: what is there and not in the
    /// index was deleted. None: it can't be told, so nothing unknown is deleted.
    seen: Mutex<Option<KnownPacks>>,
    /// Objects of the index that are in none of the packs (looked for).
    lost: Mutex<HashSet<ObjectId>>,
    /// Packs (kind, number) that can't be looked through to the end, and may
    /// hold files behind the damage that nothing lists: never deleted.
    doubtful: Mutex<BTreeSet<(u8, u32)>>,
    /// The index doesn't fit the packs (yet): see [`PackStore::mend`].
    unchecked: AtomicBool,
    /// The library is older than the packs (see [`IndexCheck::older`]).
    older: AtomicBool,
    /// Things worth a line in the app's log (sizes and numbers only).
    notes: Mutex<Vec<String>>,
    /// Packs written since the last sync (must reach the disk before the
    /// database that points into them is saved).
    unsynced: Mutex<HashSet<PathBuf>>,
    /// Built on demand by scanning every pack, when the index misses.
    scanned: Mutex<Option<Scanned>>,
    /// Someone reads whole packs (a second copy is being made): none is deleted meanwhile.
    pins: AtomicUsize,
    /// A pack would have been deleted while pinned (see [`PackStore::take_held_back`]).
    held_back: AtomicBool,
}

/// Keeps every pack file where it is until dropped (see [`PackStore::pin`]).
pub struct PackPin(Arc<PackStore>);

impl Drop for PackPin {
    fn drop(&mut self) {
        self.0.pins.fetch_sub(1, Ordering::SeqCst);
    }
}

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn read_entry_header(f: &mut File, at: u64) -> io::Result<Option<(ObjectId, u64)>> {
    let mut h = [0u8; ENTRY_HEADER_LEN as usize];
    f.seek(SeekFrom::Start(at))?;
    match f.read_exact(&mut h) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    if &h[..4] != ENTRY_MAGIC {
        return Ok(None);
    }
    let id = ObjectId(h[4..20].try_into().unwrap());
    let len = u64::from_le_bytes(h[20..28].try_into().unwrap());
    Ok(Some((id, len)))
}

/// Read every complete entry of a pack. Returns the entries and where the
/// last complete one ends (anything after that is an interrupted write).
/// What a pack scan found: kind, pack number, complete entries, end of the last complete entry.
pub type PackScan = (ObjectKind, u32, Vec<(ObjectId, Location)>, u64);

pub fn scan_pack(path: &Path) -> Result<PackScan> {
    scan_pack_from(path, PACK_HEADER_LEN)
}

/// Like [`scan_pack`], starting at `from` (the end of an entry, or the first one).
fn scan_pack_from(path: &Path, from: u64) -> Result<PackScan> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let (kind, n) =
        parse_pack_name(name).ok_or_else(|| Error::Corrupt(format!("not a pack file: {name}")))?;
    let mut f = File::open(path)?;
    let size = f.metadata()?.len();
    let mut head = [0u8; PACK_HEADER_LEN as usize];
    if size < PACK_HEADER_LEN {
        return Ok((kind, n, Vec::new(), 0));
    }
    f.read_exact(&mut head)?;
    if &head[..4] != PACK_MAGIC {
        return Err(Error::Corrupt(format!("{name} is not a pack file")));
    }
    if head[4] != PACK_VERSION {
        return Err(Error::UnsupportedVersion(head[4] as u32));
    }
    let mut out = Vec::new();
    let mut pos = from.max(PACK_HEADER_LEN);
    while let Some((id, len)) = read_entry_header(&mut f, pos)? {
        let start = pos + ENTRY_HEADER_LEN;
        if len == 0 || start.checked_add(len).is_none_or(|end| end > size) {
            break; // interrupted write
        }
        out.push((
            id,
            Location {
                kind,
                pack: n,
                offset: start,
                len,
            },
        ));
        pos = start + len;
    }
    Ok((kind, n, out, pos))
}

const KINDS: [ObjectKind; 2] = [ObjectKind::Media, ObjectKind::Thumbnail];

/// What was found in a pack (or in its last part).
#[derive(Default)]
struct Part {
    entries: Vec<(ObjectId, Location)>,
    /// Where the last entry ended, if an unfinished write follows it.
    cut: Option<u64>,
    /// It is damaged from somewhere on: there may be more behind that.
    damaged: bool,
}

/// What every pack holds.
struct Scanned {
    places: HashMap<ObjectId, Location>,
    /// Packs of originals that couldn't be looked through to the end.
    damaged: Vec<u32>,
}

/// The size of every pack on disk, by kind and number.
pub type PackSizes = HashMap<(u8, u32), u64>;

/// The place lies inside a pack that exists.
pub fn fits(sizes: &PackSizes, l: &Location) -> bool {
    sizes
        .get(&(l.kind as u8, l.pack))
        .is_some_and(|size| l.offset.checked_add(l.len).is_some_and(|end| end <= *size))
}

/// What follows the last complete entry looks like a write that never ended
/// (a power cut, a crash), not like damage in the middle of a pack.
fn unfinished(file: &mut File, end: u64, size: u64) -> io::Result<bool> {
    if size.saturating_sub(end) < ENTRY_HEADER_LEN {
        return Ok(true);
    }
    let mut h = [0u8; ENTRY_HEADER_LEN as usize];
    file.seek(SeekFrom::Start(end))?;
    file.read_exact(&mut h)?;
    if h.iter().all(|b| *b == 0) {
        return Ok(true);
    }
    let len = u64::from_le_bytes(h[20..28].try_into().unwrap());
    let whole = (end + ENTRY_HEADER_LEN).checked_add(len).is_some_and(|e| e <= size);
    Ok(&h[..4] == ENTRY_MAGIC && (len == 0 || !whole))
}

/// The first bytes of every pack of this kind.
pub(crate) fn pack_header(kind: ObjectKind) -> [u8; PACK_HEADER_LEN as usize] {
    let mut head = [0u8; PACK_HEADER_LEN as usize];
    head[..4].copy_from_slice(PACK_MAGIC);
    head[4] = PACK_VERSION;
    head[5] = kind as u8;
    head
}

/// What stands in front of every object in a pack.
pub(crate) fn entry_header(id: &ObjectId, len: u64) -> [u8; ENTRY_HEADER_LEN as usize] {
    let mut h = [0u8; ENTRY_HEADER_LEN as usize];
    h[..4].copy_from_slice(ENTRY_MAGIC);
    h[4..20].copy_from_slice(&id.0);
    h[20..28].copy_from_slice(&len.to_le_bytes());
    h
}

fn write_pack_header(file: &mut File, kind: ObjectKind) -> io::Result<()> {
    file.set_len(0)?;
    file.seek(SeekFrom::Start(0))?;
    file.write_all(&pack_header(kind))
}

impl PackStore {
    pub fn new(vault_root: &Path, writable: bool) -> Self {
        Self {
            dir: vault_root.join(PACK_DIR),
            limit: AtomicU64::new(DEFAULT_PACK_LIMIT),
            key: Mutex::new(None),
            writable: AtomicBool::new(writable),
            index: Mutex::new(HashMap::new()),
            media_writer: Mutex::new(None),
            thumb_writer: Mutex::new(None),
            changes: Mutex::new(Vec::new()),
            removed: Mutex::new(HashSet::new()),
            ends: Mutex::new(None),
            seen: Mutex::new(None),
            lost: Mutex::new(HashSet::new()),
            doubtful: Mutex::new(BTreeSet::new()),
            unchecked: AtomicBool::new(false),
            older: AtomicBool::new(false),
            notes: Mutex::new(Vec::new()),
            unsynced: Mutex::new(HashSet::new()),
            scanned: Mutex::new(None),
            pins: AtomicUsize::new(0),
            held_back: AtomicBool::new(false),
        }
    }

    /// Until the pin is dropped no pack file is deleted: what a library saved
    /// meanwhile (or before) points to can be read from its packs. Adding and
    /// deleting objects goes on as usual.
    pub fn pin(self: &Arc<Self>) -> PackPin {
        self.pins.fetch_add(1, Ordering::SeqCst);
        PackPin(self.clone())
    }

    pub fn is_pinned(&self) -> bool {
        self.pins.load(Ordering::SeqCst) > 0
    }

    /// Packs stayed only because of a pin since this was last asked: reclaiming space is worth another look.
    pub fn take_held_back(&self) -> bool {
        self.held_back.swap(false, Ordering::SeqCst)
    }

    pub fn set_limit(&self, bytes: u64) {
        self.limit.store(bytes.max(PACK_HEADER_LEN + 1), Ordering::SeqCst);
    }

    /// The vault's key, so the seals of objects can be checked while they are copied.
    pub(crate) fn set_key(&self, key: &Key) {
        *locked(&self.key) = Some(key.clone());
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn path(&self, kind: ObjectKind, n: u32) -> PathBuf {
        self.dir.join(pack_file_name(kind, n))
    }

    /// The vault is let go: nothing is written from now on. Waits for a write
    /// under way to end (whoever is writing is told to stop separately).
    pub fn close(&self) {
        self.writable.store(false, Ordering::SeqCst);
        *locked(&self.media_writer) = None;
        *locked(&self.thumb_writer) = None;
        *locked(&self.key) = None;
    }

    fn note(&self, text: String) {
        let mut n = locked(&self.notes);
        if n.len() < 50 {
            n.push(text);
        }
    }

    /// Lines for the app's log since the last call (pack names, numbers and sizes only).
    pub fn take_notes(&self) -> Vec<String> {
        std::mem::take(&mut *locked(&self.notes))
    }

    /// Replace the index (loaded from the database after unlocking). How the
    /// library and the packs fit together is told by [`PackStore::check_index`];
    /// without it, a pack is only deleted after looking at what it really holds.
    pub fn load_index(&self, entries: impl IntoIterator<Item = (ObjectId, Location)>) {
        let mut idx = locked(&self.index);
        idx.clear();
        idx.extend(entries);
        drop(idx);
        *locked(&self.seen) = None;
    }

    pub fn index_len(&self) -> usize {
        locked(&self.index).len()
    }

    pub fn location(&self, id: &ObjectId) -> Option<Location> {
        locked(&self.index).get(id).copied()
    }

    pub fn contains(&self, id: &ObjectId) -> bool {
        locked(&self.index).contains_key(id)
    }

    /// Deleted for good since the vault was opened.
    pub(crate) fn was_removed(&self, id: &ObjectId) -> bool {
        locked(&self.removed).contains(id)
    }

    /// Take the index changes so the caller can write them into the database.
    pub fn drain_changes(&self) -> Vec<IndexChange> {
        std::mem::take(&mut *locked(&self.changes))
    }

    /// Index changes that aren't in the database yet.
    pub fn has_changes(&self) -> bool {
        !locked(&self.changes).is_empty()
    }

    /// Put changes back if saving the database failed.
    pub fn restore_changes(&self, mut c: Vec<IndexChange>) {
        let mut ch = locked(&self.changes);
        c.append(&mut ch);
        *ch = c;
    }

    fn record(&self, c: IndexChange) {
        let mut idx = locked(&self.index);
        match &c {
            IndexChange::Put(id, loc) => {
                idx.insert(*id, *loc);
                locked(&self.removed).remove(id);
                locked(&self.lost).remove(id);
            }
            IndexChange::Remove(id) => {
                idx.remove(id);
                locked(&self.removed).insert(*id);
                locked(&self.lost).remove(id);
            }
        }
        // Still holding the index: changes are listed in the order they were made.
        locked(&self.changes).push(c);
    }

    /// An object the index has was written to a new place. One deleted
    /// meanwhile stays deleted. `from`: it is a copy of what was there; when
    /// the object was stored again meanwhile, those newer bytes stay.
    fn record_again(&self, id: ObjectId, loc: Location, from: Option<Location>) {
        let mut idx = locked(&self.index);
        if let Some(l) = idx.get_mut(&id)
            && from.is_none_or(|f| f == *l)
        {
            *l = loc;
            locked(&self.changes).push(IndexChange::Put(id, loc));
        }
    }

    /// The library was saved without these objects: they leave the index too,
    /// and nothing about them is left to save.
    pub fn forget_saved(&self, gone: &HashSet<ObjectId>) {
        let mut idx = locked(&self.index);
        for id in gone {
            if idx.remove(id).is_some() {
                locked(&self.removed).insert(*id);
            }
            locked(&self.lost).remove(id);
        }
        // (One that was copied to another pack meanwhile would be listed again.)
        locked(&self.changes).retain(|c| match c {
            IndexChange::Put(id, _) | IndexChange::Remove(id) => !gone.contains(id),
        });
    }

    // ---- a library is put back ------------------------------------------------------

    /// Where these objects are in the packs, for a library that lists them and
    /// is put back: what was deleted since may still be there. First where the
    /// index has them, then at `hints` (where that library says they are),
    /// and originals anywhere in the packs. Only entry headers are read, and
    /// the index isn't changed.
    pub fn look_for(&self, wanted: &[(ObjectKind, ObjectId)], hints: &HashMap<ObjectId, Location>, stop: &dyn Fn() -> bool) -> Result<HashMap<ObjectId, Location>> {
        let sizes = self.sizes()?;
        let mut found = HashMap::new();
        let mut missing: HashSet<ObjectId> = HashSet::new();
        for (kind, id) in wanted {
            if let Some(l) = self.location(id)
                && fits(&sizes, &l)
            {
                found.insert(*id, l);
            } else if let Some(l) = hints.get(id)
                && l.kind == *kind
                && fits(&sizes, l)
                && self.open_at(id, l)?.is_some()
            {
                found.insert(*id, *l);
            } else if *kind == ObjectKind::Media {
                missing.insert(*id); // (the app makes the rest again)
            }
        }
        let mut damaged = Vec::new();
        for n in self.packs_on_disk(ObjectKind::Media)?.into_iter().rev() {
            if missing.is_empty() {
                break;
            }
            if stop() {
                return Err(Error::Invalid("stopped".into()));
            }
            let part = self.scan_part(ObjectKind::Media, n, 0)?;
            found.extend(part.entries.into_iter().filter(|(id, _)| missing.contains(id)));
            missing.retain(|id| !found.contains_key(id));
            if part.damaged {
                damaged.push(n);
            }
        }
        // Only the entry header in front of it is damaged?
        for id in missing.iter().copied().collect::<Vec<_>>() {
            if let Some(l) = hints.get(&id)
                && l.kind == ObjectKind::Media
                && self.open_past_header(l)?.is_some()
            {
                found.insert(id, *l);
                missing.remove(&id);
            }
        }
        if !missing.is_empty() {
            damaged.into_iter().for_each(|n| self.doubt(ObjectKind::Media, n));
        }
        Ok(found)
    }

    /// The library that lists `wanted` was put back: none of them counts as
    /// deleted any more, and those that were found are in the index again.
    pub fn take_back(&self, wanted: &[(ObjectKind, ObjectId)], found: &HashMap<ObjectId, Location>) {
        {
            let mut removed = locked(&self.removed);
            for (_, id) in wanted {
                removed.remove(id);
            }
        }
        let sizes = self.sizes().unwrap_or_default();
        for (_, id) in wanted {
            if let Some(l) = found.get(id)
                && !self.in_place(id, &sizes)
            {
                self.record(IndexChange::Put(*id, *l));
            }
        }
        *locked(&self.scanned) = None;
    }

    // ---- how the library and the packs fit together -------------------------------

    /// The size of every pack on disk.
    pub fn sizes(&self) -> Result<PackSizes> {
        let mut out = HashMap::new();
        for kind in KINDS {
            for n in self.packs_on_disk(kind)? {
                match fs::metadata(self.path(kind, n)) {
                    Ok(m) => {
                        out.insert((kind as u8, n), m.len());
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
            }
        }
        Ok(out)
    }

    /// Whether the index knows this object at a place that exists (cheap:
    /// nothing is read; `sizes` from [`PackStore::sizes`]).
    pub fn in_place(&self, id: &ObjectId, sizes: &PackSizes) -> bool {
        self.location(id).is_some_and(|l| fits(sizes, &l))
    }

    /// Right after unlocking (and loading the index): does the library fit
    /// the packs? `seen` is what the library noted when it was saved;
    /// `doubtful`: it is known not to be the newest one (a backup was used).
    /// Cheap: only the packs' sizes are looked at.
    pub fn check_index(&self, seen: Option<KnownPacks>, doubtful: bool) -> Result<IndexCheck> {
        let sizes = self.sizes()?;
        let mut ends = KnownPacks::default();
        for kind in KINDS {
            let last = sizes.iter().filter(|(k, _)| k.0 == kind as u8).map(|(k, size)| (k.1, *size)).max();
            if let Some(last) = last {
                ends.set(kind, last);
            }
        }
        let broken = self.out_of_place(&sizes);
        let grown = seen.as_ref().is_some_and(|s| KINDS.into_iter().any(|k| ends.beyond(s, k)));
        let older = doubtful || broken.len() > seen.as_ref().map_or(0, |s| s.lost);
        let needs_mending = older || grown;
        *locked(&self.doubtful) = seen.iter().flat_map(|s| s.doubtful.iter().copied()).filter(|(k, _)| *k == ObjectKind::Media as u8).collect();
        // A library from a build that noted nothing is trusted when all it
        // lists is there. A write that never ended is no place it knows: the
        // next file goes over it.
        if seen.is_none() && !needs_mending {
            for kind in KINDS {
                let (n, size) = ends.of(kind);
                let from = self.last_listed_end(kind, n);
                if from < size
                    && let Ok(Part { cut: Some(end), .. }) = self.scan_part(kind, n, from)
                {
                    ends.set(kind, (n, end));
                }
            }
        }
        *locked(&self.ends) = Some(ends.clone());
        *locked(&self.seen) = if needs_mending { seen } else { Some(ends) };
        self.older.store(older, Ordering::SeqCst);
        self.unchecked.store(needs_mending, Ordering::SeqCst);
        let check = IndexCheck { broken: broken.len(), grown, older, needs_mending };
        *locked(&self.lost) = broken;
        Ok(check)
    }

    /// Objects the index places in a pack that isn't there, or past its end.
    fn out_of_place(&self, sizes: &PackSizes) -> HashSet<ObjectId> {
        locked(&self.index).iter().filter(|(_, l)| !fits(sizes, l)).map(|(id, _)| *id).collect()
    }

    /// The end of the last object the index has in this pack (0: none).
    fn last_listed_end(&self, kind: ObjectKind, n: u32) -> u64 {
        locked(&self.index).values().filter(|l| l.kind == kind && l.pack == n).map(|l| l.offset.saturating_add(l.len)).max().unwrap_or(0)
    }

    /// This pack is never deleted from now on (see `doubtful`). Originals
    /// only: what is in a pack of thumbnails is made again.
    fn doubt(&self, kind: ObjectKind, n: u32) {
        if kind == ObjectKind::Media && locked(&self.doubtful).insert((kind as u8, n)) {
            self.note(format!("{} is damaged part way, and there may be files behind that: it is never deleted", pack_file_name(kind, n)));
        }
    }

    fn is_doubtful(&self, kind: ObjectKind, n: u32) -> bool {
        locked(&self.doubtful).contains(&(kind as u8, n))
    }

    /// The library is older than the packs: reclaiming space is left to the user.
    pub fn is_older(&self) -> bool {
        self.older.load(Ordering::SeqCst)
    }

    /// [`PackStore::mend`] still has to run.
    pub fn needs_mending(&self) -> bool {
        self.unchecked.load(Ordering::SeqCst)
    }

    /// How far the packs go, to note in the library when it is saved. Taken
    /// BEFORE the index changes are drained (an object written in between is
    /// then in the changes, at worst beyond this place). None: not known yet
    /// (what the library noted before has to stay).
    pub fn known_packs(&self) -> Option<KnownPacks> {
        if self.needs_mending() {
            return None;
        }
        let ends = locked(&self.ends).clone();
        let lost = locked(&self.lost).len();
        let doubtful = locked(&self.doubtful).iter().copied().collect();
        ends.map(|e| KnownPacks { lost, doubtful, ..e })
    }

    fn note_end(&self, kind: ObjectKind, n: u32, end: u64) {
        if let Some(e) = locked(&self.ends).as_mut()
            && n >= e.of(kind).0
        {
            e.set(kind, (n, end));
        }
    }

    /// What is in a pack from `from` on. A pack that isn't one is noted and passed over.
    fn scan_part(&self, kind: ObjectKind, n: u32, mut from: u64) -> Result<Part> {
        let path = self.path(kind, n);
        let mut out = Part::default();
        let mut stuck = None;
        loop {
            let entries = match scan_pack_from(&path, from) {
                Ok((_, _, entries, end)) => {
                    from = end;
                    entries
                }
                Err(Error::Io(e)) if e.kind() == io::ErrorKind::NotFound => return Ok(Part::default()),
                Err(Error::Io(e)) => return Err(Error::Io(e)),
                Err(_) => {
                    self.note(format!("{} can't be looked through (its first bytes are damaged)", pack_file_name(kind, n)));
                    out.damaged = true;
                    return Ok(out);
                }
            };
            out.entries.extend(entries);
            let mut f = File::open(&path)?;
            let size = f.metadata()?.len();
            if from >= size {
                return Ok(out);
            }
            if unfinished(&mut f, from, size)? {
                out.cut = Some(from);
                return Ok(out);
            }
            // Damaged, or just written by someone else: looked at once more.
            if stuck == Some(from) {
                out.damaged = true;
                return Ok(out);
            }
            stuck = Some(from);
        }
    }

    /// Make the index fit the packs after [`PackStore::check_index`] found it
    /// doesn't: entries pointing to the wrong place get the right one, and
    /// files in the packs this library has never heard of are listed (so
    /// nothing throws them away). Only entry headers are read. Until this has
    /// run, no space can be reclaimed. None: there was nothing to do.
    pub fn mend(&self, stop: &dyn Fn() -> bool) -> Result<Option<Mended>> {
        if !self.needs_mending() {
            return Ok(None);
        }
        let stopped = || Error::Invalid("stopped".into());
        let seen = locked(&self.seen).clone();
        let sizes = self.sizes()?;
        let mut ends = KnownPacks::default();
        let mut found: HashMap<ObjectId, Location> = HashMap::new();
        // Packs (or their first part) this library had seen: only looked at for what is missing.
        let mut rest: Vec<(ObjectKind, u32)> = Vec::new();
        let mut thumb_bytes = 0u64;
        for kind in KINDS {
            let (last, end) = seen.as_ref().map_or((0, 0), |s| s.of(kind));
            for n in self.packs_on_disk(kind)? {
                if stop() {
                    return Err(stopped());
                }
                let size = sizes.get(&(kind as u8, n)).copied().unwrap_or(0);
                ends.set(kind, (n, size));
                if n <= last {
                    rest.push((kind, n));
                }
                if n < last || (n == last && size <= end) {
                    continue;
                }
                let from = if n == last { end } else { 0 };
                if kind == ObjectKind::Thumbnail {
                    thumb_bytes += size.saturating_sub(from);
                }
                let part = self.scan_part(kind, n, from)?;
                found.extend(part.entries);
                if part.damaged {
                    self.doubt(kind, n); // what is behind that, this library will never know
                }
                if let Some(end) = part.cut {
                    // The next write goes over the unfinished one: its place isn't a known one.
                    ends.set(kind, (n, end));
                    if let Some(e) = locked(&self.ends).as_mut()
                        && e.of(kind) == (n, size)
                    {
                        e.set(kind, (n, end));
                    }
                }
            }
        }
        let broken = self.out_of_place(&sizes);
        if broken.iter().any(|id| !found.contains_key(id)) {
            let mut damaged = Vec::new();
            for (kind, n) in rest {
                if stop() {
                    return Err(stopped());
                }
                let part = self.scan_part(kind, n, 0)?;
                for (id, loc) in part.entries {
                    if broken.contains(&id) {
                        found.entry(id).or_insert(loc);
                    }
                }
                if part.damaged {
                    damaged.push((kind, n));
                }
            }
            if broken.iter().any(|id| !found.contains_key(id)) {
                damaged.into_iter().for_each(|(kind, n)| self.doubt(kind, n)); // they may be behind that
            }
        }
        if thumb_bytes > CRASH_THUMBS {
            self.older.store(true, Ordering::SeqCst);
        }
        let keep_thumbs = self.is_older();
        let mut out = Mended::default();
        let mut lost = HashSet::new();
        for id in broken {
            if !self.contains(&id) {
                continue; // taken out of the library meanwhile: it stays out
            }
            if let Some(loc) = found.get(&id) {
                self.record(IndexChange::Put(id, *loc));
                out.moved += 1;
            } else {
                lost.insert(id);
                out.lost += 1;
            }
        }
        *locked(&self.lost) = lost;
        for (id, loc) in found {
            if self.contains(&id) || self.was_removed(&id) {
                continue;
            }
            if loc.kind == ObjectKind::Media {
                out.strangers += 1;
            } else if keep_thumbs {
                out.thumbs += 1;
            } else {
                continue; // after a crash: thumbnails no item points to, made again
            }
            self.record(IndexChange::Put(id, loc));
        }
        *locked(&self.seen) = Some(ends);
        *locked(&self.scanned) = None;
        self.unchecked.store(false, Ordering::SeqCst);
        Ok(Some(out))
    }

    /// The last look before a pack is deleted: does it hold anything the
    /// library has never heard of (or lists at a place that isn't there)?
    /// Those are put into the index, and the pack stays. A pack the library
    /// had seen whole needs no look: what isn't listed was deleted.
    fn still_needed(&self, kind: ObjectKind, n: u32) -> Result<bool> {
        if self.is_doubtful(kind, n) {
            return Ok(true);
        }
        let seen = locked(&self.seen).clone();
        let path = self.path(kind, n);
        let size = match fs::metadata(&path) {
            Ok(m) => m.len(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.into()),
        };
        if seen.as_ref().is_some_and(|s| (n, size) <= s.of(kind)) {
            return Ok(false);
        }
        let Ok((_, _, entries, end)) = scan_pack(&path) else { return Ok(true) };
        if kind == ObjectKind::Media && end < size && !unfinished(&mut File::open(&path)?, end, size)? {
            self.doubt(kind, n); // what comes after can't be told
            return Ok(true);
        }
        let mut unknown = 0;
        for (id, loc) in entries {
            if seen.as_ref().is_some_and(|s| s.covers(&loc)) {
                continue;
            }
            match self.location(&id) {
                // It really is somewhere else (a copy made while reclaiming).
                Some(l) if l != loc && self.open_at(&id, &l)?.is_some() => continue,
                None if self.was_removed(&id) => continue,
                _ => {}
            }
            self.record(IndexChange::Put(id, loc));
            unknown += 1;
        }
        if unknown > 0 {
            self.note(format!("kept {}: {unknown} files in it weren't in the library's list", pack_file_name(kind, n)));
        }
        Ok(unknown > 0)
    }

    // ---- writing ------------------------------------------------------------------

    /// Pack numbers that exist on disk for a kind, sorted.
    pub fn packs_on_disk(&self, kind: ObjectKind) -> Result<Vec<u32>> {
        let mut v = Vec::new();
        let rd = match fs::read_dir(&self.dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(v),
            Err(e) => return Err(e.into()),
        };
        for e in rd {
            if let Some((k, n)) = e?.file_name().to_str().and_then(parse_pack_name)
                && k == kind
            {
                v.push(n);
            }
        }
        v.sort();
        Ok(v)
    }

    fn writer_slot(&self, kind: ObjectKind) -> Result<&Mutex<Option<Writer>>> {
        match kind {
            ObjectKind::Media => Ok(&self.media_writer),
            ObjectKind::Thumbnail => Ok(&self.thumb_writer),
            ObjectKind::Database => {
                Err(Error::Invalid("the database is not stored in packs".into()))
            }
        }
    }

    /// Open pack `n` to go on writing at its end. None: it had better be left
    /// alone (a new pack is started instead), because it is damaged before its
    /// end, or a library that isn't the newest one doesn't know all it holds.
    fn continue_pack(&self, kind: ObjectKind, n: u32) -> Result<Option<Writer>> {
        let path = self.path(kind, n);
        let mut file = OpenOptions::new().read(true).write(true).open(&path)?;
        let size = file.metadata()?.len();
        // The end of the last object the library knows in this pack.
        let known = self.last_listed_end(kind, n);
        if size < PACK_HEADER_LEN {
            if known > 0 {
                return Ok(None);
            }
            // Never got further than being made.
            write_pack_header(&mut file, kind)?;
            return Ok(Some(Writer { n, file, end: PACK_HEADER_LEN }));
        }
        let end = match scan_pack(&path) {
            Ok((_, _, _, end)) => end,
            Err(Error::Io(e)) => return Err(Error::Io(e)),
            Err(_) => return Ok(None),
        };
        if end < size {
            // Cut off what an interrupted write (a power cut) left, and only that.
            // (An older library doesn't know all that is in here until it was compared.)
            let unsure = self.needs_mending() && self.is_older();
            if end < known || unsure || !unfinished(&mut file, end, size)? {
                return Ok(None);
            }
            file.set_len(end)?;
        }
        Ok(Some(Writer { n, file, end }))
    }

    /// Start a new pack: number `n`, or the next one that isn't taken.
    fn new_pack(&self, kind: ObjectKind, mut n: u32) -> Result<Writer> {
        loop {
            // Never an existing file: a pack can't be emptied by mistake.
            match OpenOptions::new().read(true).write(true).create_new(true).open(self.path(kind, n)) {
                Ok(mut file) => {
                    write_pack_header(&mut file, kind)?;
                    return Ok(Writer { n, file, end: PACK_HEADER_LEN });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => n += 1,
                Err(e) => return Err(e.into()),
            }
        }
    }

    fn open_writer(&self, kind: ObjectKind, n: u32, fresh: bool) -> Result<Writer> {
        // Only the packs folder itself: the vault's own folder has to be there.
        if let Err(e) = fs::create_dir(&self.dir)
            && e.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(e.into());
        }
        let existing = if fresh { None } else { self.continue_pack(kind, n)? };
        let w = match existing {
            Some(w) => w,
            None if fresh => self.new_pack(kind, n)?,
            None => {
                self.note(format!("{} is left as it is (damaged, or not all of it known): a new pack is started", pack_file_name(kind, n)));
                self.new_pack(kind, n + 1)?
            }
        };
        self.note_end(kind, w.n, w.end);
        locked(&self.unsynced).insert(self.path(kind, w.n));
        Ok(w)
    }

    /// Append one object. `write` writes the object's bytes (it may seek back
    /// within the object, e.g. to fill in its header at the end).
    pub fn append<T>(
        &self,
        kind: ObjectKind,
        id: ObjectId,
        write: impl FnOnce(&mut EntryWriter) -> Result<T>,
    ) -> Result<(T, Location)> {
        self.append_as(kind, id, Entry::New, write)
    }

    /// Like [`PackStore::append`], for new bytes of an object the index
    /// already has. One deleted meanwhile stays deleted.
    pub fn append_again<T>(
        &self,
        kind: ObjectKind,
        id: ObjectId,
        write: impl FnOnce(&mut EntryWriter) -> Result<T>,
    ) -> Result<(T, Location)> {
        self.append_as(kind, id, Entry::Again, write)
    }

    fn append_as<T>(
        &self,
        kind: ObjectKind,
        id: ObjectId,
        entry: Entry,
        write: impl FnOnce(&mut EntryWriter) -> Result<T>,
    ) -> Result<(T, Location)> {
        self.may_write()?;
        let guard = locked(self.writer_slot(kind)?);
        self.append_held(guard, kind, id, entry, write)
    }

    fn may_write(&self) -> Result<()> {
        if self.writable.load(Ordering::SeqCst) { Ok(()) } else { Err(Error::Invalid("vault was opened read-only".into())) }
    }

    /// Append one object to the pack whose turn is `guard`.
    fn append_held<T>(
        &self,
        mut guard: MutexGuard<'_, Option<Writer>>,
        kind: ObjectKind,
        id: ObjectId,
        entry: Entry,
        write: impl FnOnce(&mut EntryWriter) -> Result<T>,
    ) -> Result<(T, Location)> {
        // The vault may have been let go while this waited for its turn.
        self.may_write()?;
        // After a drive was unplugged and came back, the old handle is no use any more.
        if guard.as_ref().is_some_and(|w| w.file.metadata().is_err()) {
            *guard = None;
        }
        let limit = self.limit.load(Ordering::SeqCst);
        if guard.as_ref().is_none_or(|w| w.end >= limit) {
            let next = match guard.as_ref() {
                Some(w) => (w.n + 1, true),
                None => match self.packs_on_disk(kind)?.last() {
                    Some(&last) => (last, false),
                    None => (1, true),
                },
            };
            let mut w = self.open_writer(kind, next.0, next.1)?;
            if w.end >= limit {
                w = self.open_writer(kind, w.n + 1, true)?;
            }
            *guard = Some(w);
        }
        let w = guard.as_mut().unwrap();
        let start = w.end;
        let result = (|| -> Result<(T, u64)> {
            w.file.seek(SeekFrom::Start(start))?;
            let mut h = [0u8; ENTRY_HEADER_LEN as usize];
            h[..4].copy_from_slice(ENTRY_MAGIC);
            h[4..20].copy_from_slice(&id.0);
            w.file.write_all(&h)?;
            let base = start + ENTRY_HEADER_LEN;
            let out = write(&mut EntryWriter {
                file: &mut w.file,
                base,
            })?;
            let len = w.file.metadata()?.len().saturating_sub(base);
            if len == 0 {
                return Err(Error::Invalid("empty object".into()));
            }
            w.file.seek(SeekFrom::Start(start + 20))?;
            w.file.write_all(&len.to_le_bytes())?;
            Ok((out, len))
        })();
        match result {
            Ok((out, len)) => {
                let loc = Location {
                    kind,
                    pack: w.n,
                    offset: start + ENTRY_HEADER_LEN,
                    len,
                };
                w.end = loc.offset + len;
                locked(&self.unsynced).insert(self.path(kind, loc.pack));
                // Listed before the place counts as known (see `known_packs`),
                // and before anyone else can write.
                match entry {
                    Entry::New => self.record(IndexChange::Put(id, loc)),
                    Entry::Again => self.record_again(id, loc, None),
                    Entry::Copy => {}
                }
                self.note_end(kind, loc.pack, loc.offset + len);
                drop(guard);
                Ok((out, loc))
            }
            Err(e) => {
                // Leave the pack exactly as it was. If even that fails (the
                // drive is gone), the next write opens it again and puts it right.
                if w.file.set_len(start).is_err() {
                    *guard = None;
                }
                Err(e)
            }
        }
    }

    /// Copy an already-encrypted object (from a loose file or another pack) unchanged.
    pub fn append_raw(
        &self,
        kind: ObjectKind,
        id: ObjectId,
        src: impl Read,
    ) -> Result<Location> {
        match self.copy_in(kind, id, Entry::New, COPY_BYTES, src, &|| false)? {
            Ok(loc) => Ok(loc),
            Err(NotCopied::Unreadable(e)) => Err(e.into()),
            Err(NotCopied::Stopped) => Err(Error::Invalid("stopped".into())),
        }
    }

    /// Like [`PackStore::append_raw`], but waits at most `patience` for its
    /// turn (an import can be putting a very big file into the pack). None:
    /// the pack is still busy, nothing was read or written.
    pub fn append_raw_within(&self, kind: ObjectKind, id: ObjectId, mut src: impl Read, patience: Duration) -> Result<Option<Location>> {
        self.may_write()?;
        let slot = self.writer_slot(kind)?;
        let until = Instant::now() + patience;
        let guard = loop {
            match slot.try_lock() {
                Ok(g) => break g,
                Err(TryLockError::Poisoned(p)) => break p.into_inner(),
                Err(TryLockError::WouldBlock) if Instant::now() < until => std::thread::sleep(Duration::from_millis(5)),
                Err(TryLockError::WouldBlock) => return Ok(None),
            }
        };
        let ((), loc) = self.append_held(guard, kind, id, Entry::New, |w| {
            let mut buf = vec![0u8; 1 << 20];
            loop {
                match src.read(&mut buf) {
                    Ok(0) => return Ok(()),
                    Ok(n) => w.write_all(&buf[..n])?,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(e.into()),
                }
            }
        })?;
        Ok(Some(loc))
    }

    /// Flush the pack this object is in, now. (The next save flushes it again:
    /// it mustn't rely on a flush that may still be running here.)
    pub fn flush(&self, id: &ObjectId) -> Result<()> {
        let Some(l) = self.location(id) else { return Ok(()) };
        match OpenOptions::new().write(true).open(self.path(l.kind, l.pack)) {
            Ok(f) => Ok(f.sync_all()?),
            // Reclaiming space moved it just now, and flushed what it wrote.
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    /// Store an already-encrypted object read from elsewhere (a second copy of
    /// the vault), only if every part of it authenticates. False: stopped; the
    /// pack is as it was, as it is after an error.
    pub fn append_sealed(&self, kind: ObjectKind, id: ObjectId, src: &mut ObjectReader<Slice>, stop: &dyn Fn() -> bool) -> Result<bool> {
        let mut stopped = false;
        let r = self.append(kind, id, |w| {
            if src.copy_sealed(stop, &mut |part| w.write_all(part).map_err(Error::from))? {
                return Ok(());
            }
            stopped = true;
            Err(Error::Invalid("stopped".into()))
        });
        match r {
            Ok(_) => Ok(true),
            Err(_) if stopped => Ok(false),
            Err(e) => Err(e),
        }
    }

    // ---- objects that are files of their own ------------------------------------------

    /// Copy an object that is a file of its own in, unchanged, checking its
    /// seal on the way. One that is damaged (read twice) is carried in byte for
    /// byte all the same (true), as it is when space is reclaimed. None:
    /// stopped, and the pack is as it was. The file stays until
    /// [`PackStore::drop_files`].
    pub fn take_in(&self, kind: ObjectKind, id: ObjectId, file: &Path, stop: &dyn Fn() -> bool) -> Result<Option<bool>> {
        let taken = self.take_in_as_it_is(kind, id, file, stop)?;
        if taken.is_some() && !file.is_file() {
            self.remove(&id); // deleted for good while it was being copied
        }
        Ok(taken)
    }

    fn take_in_as_it_is(&self, kind: ObjectKind, id: ObjectId, file: &Path, stop: &dyn Fn() -> bool) -> Result<Option<bool>> {
        let key = locked(&self.key).clone();
        let mut damaged = false;
        // (Twice before it is called damaged: one bad read isn't damage.)
        for key in key.iter().chain(key.iter()) {
            match ObjectReader::open_with(Slice::whole(File::open(file)?)?, key, id, Some(kind), true) {
                Ok(r) if r.is_plain() => {
                    damaged = false;
                    break; // no seal to check
                }
                Ok(mut r) => match self.append_sealed(kind, id, &mut r, stop) {
                    Ok(true) => return Ok(Some(false)),
                    Ok(false) => return Ok(None),
                    Err(Error::Corrupt(_)) => damaged = true,
                    Err(e) => return Err(e),
                },
                Err(Error::Io(e)) => return Err(e.into()),
                Err(_) => damaged = true,
            }
        }
        let src = File::open(file)?;
        let len = src.metadata()?.len();
        match self.copy_in(kind, id, Entry::New, len, src, stop)? {
            Ok(_) => Ok(Some(damaged)),
            Err(NotCopied::Stopped) => Ok(None),
            Err(NotCopied::Unreadable(e)) => Err(e.into()),
        }
    }

    /// Delete those of these files whose object is in a pack too, after the
    /// library saying so was saved (one whose place isn't saved yet stays).
    /// Each copy is read back from the drive itself first: after a power cut a
    /// pack can have an entry of the right length without what belongs in it.
    /// One that isn't good is forgotten, and its file stays.
    pub fn drop_files(&self, files: &[(ObjectKind, ObjectId, PathBuf)], stop: &dyn Fn() -> bool) -> Dropped {
        let mut out = Dropped::default();
        // In the order they are stored, so each pack is read once from its beginning to its end.
        let mut files: Vec<_> = files.iter().collect();
        files.sort_by_cached_key(|(_, id, _)| self.location(id).map(|l| (l.kind as u8, l.pack, l.offset)));
        let mut open = None;
        'files: for (kind, id, file) in files {
            let (at, held) = loop {
                let Some(at) = self.location(id).filter(|l| l.kind == *kind) else { continue 'files };
                if self.is_unsaved(id) {
                    continue 'files;
                }
                let held = self.held(&mut open, id, &at, file, stop);
                // (Reclaiming space may have moved it meanwhile: then the other place counts.)
                if held == Held::Stopped || self.location(id) == Some(at) {
                    break (at, held);
                }
            };
            match held {
                Held::Good => match fs::remove_file(file) {
                    Ok(()) => out.removed += 1,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(_) => out.left += 1,
                },
                Held::Bad => {
                    self.forget_copy(id, &at);
                    out.bad.push(*id);
                }
                Held::Unsure => out.left += 1,
                Held::Stopped => return out,
            }
        }
        if !out.bad.is_empty() {
            self.note(format!("{} files put into a pack weren't on the drive as they were written: their own files stay", out.bad.len()));
        }
        out
    }

    /// Whether the drive has this object at `at`: its seal is good, or (one
    /// without a seal, or damaged before it was put there) every byte is as in `file`.
    fn held(&self, open: &mut LastPack, id: &ObjectId, at: &Location, file: &Path, stop: &dyn Fn() -> bool) -> Held {
        let Some(key) = locked(&self.key).clone() else { return Held::Stopped }; // the vault was let go
        // (Twice: a read can go wrong as well.)
        for _ in 0..2 {
            let sealed = self.entry_on_drive(open, id, at).map_err(Error::from).and_then(|entry| {
                let mut r = ObjectReader::open_with(entry, &key, *id, Some(at.kind), true)?;
                if r.is_plain() { Ok(None) } else { r.verify_until(stop).map(Some) }
            });
            match sealed {
                Ok(Some(true)) => return Held::Good,
                Ok(Some(false)) => return Held::Stopped,
                Ok(None) => break,
                Err(_) => *open = None, // read anew
            }
        }
        let theirs = match DriveFile::open(file).and_then(|mut f| f.checksum(stop)) {
            Ok(Some(sum)) => sum,
            Ok(None) => return Held::Stopped,
            Err(_) => return Held::Unsure,
        };
        match self.entry_on_drive(open, id, at).and_then(|entry| entry.checksum(stop)) {
            Ok(Some(sum)) if sum == theirs => Held::Good,
            Ok(None) => Held::Stopped,
            // (The file could be read just now, so the drive is there.)
            _ => Held::Bad,
        }
    }

    /// An object in a pack as the drive has it, with the right entry header in front.
    fn entry_on_drive<'a>(&self, open: &'a mut LastPack, id: &ObjectId, at: &Location) -> io::Result<&'a mut DriveFile> {
        let from = at.offset.checked_sub(ENTRY_HEADER_LEN).ok_or(io::ErrorKind::InvalidData)?;
        let f = self.pack_on_drive(open, at)?;
        f.part(from, ENTRY_HEADER_LEN);
        let mut h = [0u8; ENTRY_HEADER_LEN as usize];
        f.read_exact(&mut h)?;
        if h != entry_header(id, at.len) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        f.part(at.offset, at.len);
        Ok(f)
    }

    /// The pack this place is in, read from the drive itself.
    fn pack_on_drive<'a>(&self, open: &'a mut LastPack, at: &Location) -> io::Result<&'a mut DriveFile> {
        let which = (at.kind as u8, at.pack);
        if open.as_ref().is_none_or(|(w, _)| *w != which) {
            *open = Some((which, DriveFile::open(&self.path(at.kind, at.pack))?));
        }
        open.as_mut().map(|(_, f)| f).ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    /// The copy at this place doesn't count (only what is somewhere else does).
    fn forget_copy(&self, id: &ObjectId, at: &Location) {
        let mut idx = locked(&self.index);
        if idx.get(id) == Some(at) {
            idx.remove(id);
            locked(&self.removed).insert(*id); // (what is there isn't found again)
            locked(&self.changes).push(IndexChange::Remove(*id));
        }
    }

    /// The place of this object isn't in the library yet.
    fn is_unsaved(&self, id: &ObjectId) -> bool {
        locked(&self.changes).iter().any(|c| matches!(c, IndexChange::Put(i, _) if i == id))
    }

    /// Copy `src` (about `len` bytes) in as object `id`, a few megabytes at a
    /// time, asking `stop` in between.
    fn copy_in(
        &self,
        kind: ObjectKind,
        id: ObjectId,
        entry: Entry,
        len: u64,
        mut src: impl Read,
        stop: &dyn Fn() -> bool,
    ) -> Result<std::result::Result<Location, NotCopied>> {
        let mut why: Option<NotCopied> = None;
        let r = self.append_as(kind, id, entry, |w| {
            let mut buf = vec![0u8; len.clamp(4096, COPY_BYTES) as usize];
            loop {
                if stop() {
                    why = Some(NotCopied::Stopped);
                    return Err(Error::Invalid("stopped".into()));
                }
                let n = match src.read(&mut buf) {
                    Ok(0) => return Ok(()),
                    Ok(n) => n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => {
                        why = Some(NotCopied::Unreadable(e));
                        return Err(Error::Invalid("unreadable".into()));
                    }
                };
                w.write_all(&buf[..n])?;
            }
        });
        match (r, why) {
            (Ok(((), loc)), _) => Ok(Ok(loc)),
            (Err(_), Some(why)) => Ok(Err(why)),
            (Err(e), None) => Err(e),
        }
    }

    /// Copy an object the index has to the newest pack, exactly as it is
    /// stored, checking its seal on the way. One that is damaged already is
    /// carried over byte for byte all the same (true), never left out.
    fn copy_object(&self, id: ObjectId, from: Location, stop: &dyn Fn() -> bool) -> Result<std::result::Result<(Copied, bool), NotCopied>> {
        let kind = from.kind;
        let source = || -> Result<Option<Slice>> {
            match self.open_at(&id, &from)? {
                Some(s) => Ok(Some(s)),
                None => self.open_past_header(&from),
            }
        };
        let nowhere = || Ok(Err(NotCopied::Unreadable(io::Error::other("it isn't where it should be"))));
        let key = locked(&self.key).clone();
        let mut damaged = false;
        // (Twice before it is called damaged: one bad read isn't damage.)
        for key in key.iter().chain(key.iter()) {
            let Some(src) = source()? else { return nowhere() };
            let mut src = match ObjectReader::open_with(src, key, id, Some(kind), true) {
                Ok(r) if r.is_plain() => {
                    damaged = false;
                    break; // no seal to check
                }
                Ok(r) => r,
                Err(Error::Io(e)) => return Ok(Err(NotCopied::Unreadable(e))),
                Err(_) => {
                    damaged = true;
                    continue;
                }
            };
            let mut sum = Sha256::new();
            let write_failed = AtomicBool::new(false);
            let (mut why, mut bad) = (None, false);
            let r = self.append_as(kind, id, Entry::Copy, |w| {
                let done = src.copy_sealed(stop, &mut |part| {
                    sum.update(part);
                    w.write_all(part).map_err(|e| {
                        write_failed.store(true, Ordering::SeqCst);
                        Error::Io(e)
                    })
                });
                match done {
                    Ok(true) => return Ok(()),
                    Ok(false) => why = Some(NotCopied::Stopped),
                    Err(e) if write_failed.load(Ordering::SeqCst) => return Err(e),
                    Err(Error::Io(e)) => why = Some(NotCopied::Unreadable(e)),
                    Err(_) => bad = true,
                }
                Err(Error::Invalid("not copied".into()))
            });
            match (r, why) {
                (Ok(((), to)), _) => return Ok(Ok((Copied { id, from, to, sum: sum.finalize().to_vec(), sealed: true }, false))),
                (Err(_), Some(why)) => return Ok(Err(why)),
                (Err(_), None) if bad => damaged = true,
                (Err(e), None) => return Err(e),
            }
        }
        let Some(src) = source()? else { return nowhere() };
        let mut sum = Sha256::new();
        let to = match self.copy_in(kind, id, Entry::Copy, from.len, Summing { from: src, sum: &mut sum }, stop)? {
            Ok(to) => to,
            Err(why) => return Ok(Err(why)),
        };
        Ok(Ok((Copied { id, from, to, sum: sum.finalize().to_vec(), sealed: false }, damaged)))
    }

    /// The checksum of what is at this place, read from the drive itself. None: stopped.
    fn sum_on_drive(&self, open: &mut LastPack, at: &Location, stop: &dyn Fn() -> bool) -> io::Result<Option<Vec<u8>>> {
        let f = self.pack_on_drive(open, at)?;
        f.part(at.offset, at.len);
        f.checksum(stop)
    }

    /// Copies made while reclaiming space are written out to the drive and
    /// read back from it. Only those that come back as they were written take
    /// the place of what they were copied from (counted in `plan`); until
    /// then the index names the old place, so the old pack can't go.
    fn trust_copies(&self, copies: &[Copied], plan: &mut CompactPlan, stop: &dyn Fn() -> bool, between: &dyn Fn()) -> Result<Trusted> {
        // (`unsynced` is the next save's: it flushes them once more.)
        for (kind, n) in copies.iter().map(|c| (c.to.kind as u8, c.to.pack)).collect::<BTreeSet<_>>() {
            let kind = if kind == ObjectKind::Media as u8 { ObjectKind::Media } else { ObjectKind::Thumbnail };
            OpenOptions::new().write(true).open(self.path(kind, n))?.sync_all()?;
        }
        let (mut new, mut old) = (None, None);
        let mut since = 0u64;
        for c in copies {
            if since >= 4 * COPY_BYTES {
                since = 0;
                between();
            }
            since += c.to.len;
            let mut good = false;
            // (Twice: a read can go wrong as well.)
            for _ in 0..2 {
                if stop() {
                    return Ok(Trusted::Stopped);
                }
                let sums = match self.sum_on_drive(&mut new, &c.to, stop) {
                    Ok(Some(s)) if c.sealed || s != c.sum => Ok(Some(s)),
                    Ok(Some(_)) => self.sum_on_drive(&mut old, &c.from, stop),
                    other => other,
                };
                match sums {
                    Ok(None) => return Ok(Trusted::Stopped),
                    Ok(Some(s)) if s == c.sum => {
                        good = true;
                        break;
                    }
                    _ => (new, old) = (None, None),
                }
            }
            if !good {
                return Ok(Trusted::Bad);
            }
            self.record_again(c.id, c.to, Some(c.from));
            plan.moved += 1;
            plan.moved_bytes += c.to.len;
        }
        Ok(Trusted::All)
    }

    /// Flush every pack written to since the last call. Called before the
    /// database (which points into the packs) is saved. Every pack is
    /// flushed even when one fails; those that failed stay on the list (for
    /// the next try) and the first failure is returned.
    pub fn sync(&self) -> Result<()> {
        let paths: Vec<PathBuf> = locked(&self.unsynced).drain().collect();
        let mut first: Option<io::Error> = None;
        let mut failed = Vec::new();
        for p in paths {
            let r = match OpenOptions::new().write(true).open(&p) {
                Ok(f) => f.sync_all(),
                // A pack that is gone (emptied and removed) has nothing to flush.
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e),
            };
            if let Err(e) = r {
                first.get_or_insert(e);
                failed.push(p);
            }
        }
        if failed.is_empty() {
            return Ok(());
        }
        locked(&self.unsynced).extend(failed);
        Err(first.expect("a failure was noted").into())
    }

    // ---- reading ------------------------------------------------------------------

    fn open_at(&self, id: &ObjectId, loc: &Location) -> Result<Option<Slice>> {
        let Some(entry) = loc.offset.checked_sub(ENTRY_HEADER_LEN) else { return Ok(None) };
        let mut f = match File::open(self.path(loc.kind, loc.pack)) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        match read_entry_header(&mut f, entry)? {
            Some((eid, len)) if eid == *id && len == loc.len => {
                Ok(Some(Slice::new(f, loc.offset, loc.len)))
            }
            _ => Ok(None),
        }
    }

    /// The entry header in front of an object is damaged, but the object may
    /// be fine: what is at the place the index names, if it is an encrypted
    /// object (its id is part of its seal, so another one never opens as this one).
    fn open_past_header(&self, loc: &Location) -> Result<Option<Slice>> {
        let mut f = match File::open(self.path(loc.kind, loc.pack)) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let size = f.metadata()?.len();
        if loc.len < 5 || loc.offset.checked_add(loc.len).is_none_or(|end| end > size) {
            return Ok(None);
        }
        let mut h = [0u8; 5];
        f.seek(SeekFrom::Start(loc.offset))?;
        f.read_exact(&mut h)?;
        let sealed = &h[..4] == crate::stream::MAGIC && h[4] == crate::stream::OBJECT_VERSION;
        Ok(sealed.then(|| Slice::new(f, loc.offset, loc.len)))
    }

    /// Find an object: the index first, then (once) a full scan of the packs.
    pub fn open(&self, kind: ObjectKind, id: &ObjectId) -> Result<Option<Slice>> {
        let loc = self.location(id).filter(|l| l.kind == kind);
        if let Some(loc) = loc
            && let Some(s) = self.open_at(id, &loc)?
        {
            return Ok(Some(s));
        }
        // Deleted since the vault was opened: its bytes may still be there, it isn't.
        if self.was_removed(id) {
            return Ok(None);
        }
        // The whole folder is out of reach (a drive unplugged): nothing can be told about one object.
        if self.index_len() > 0 && !self.dir.is_dir() {
            return Err(Error::Io(io::Error::new(io::ErrorKind::NotConnected, "the vault's folder can't be reached")));
        }
        // Index missing or stale (e.g. an older database backup): look in every pack.
        let mut scanned = locked(&self.scanned);
        if scanned.is_none() {
            *scanned = Some(self.scan_packs()?);
        }
        let found = scanned.as_ref().and_then(|m| m.places.get(id).copied());
        if found.is_none() && loc.is_none() && kind == ObjectKind::Media {
            // Listed nowhere: it may be behind the damage in one of these.
            scanned.iter().flat_map(|m| &m.damaged).for_each(|n| self.doubt(kind, *n));
        }
        drop(scanned);
        if let Some(loc) = found
            && loc.kind == kind
            && let Some(s) = self.open_at(id, &loc)?
        {
            if self.writable.load(Ordering::SeqCst) {
                self.record(IndexChange::Put(*id, loc));
            } else {
                locked(&self.index).insert(*id, loc);
            }
            return Ok(Some(s));
        }
        match loc {
            Some(loc) => self.open_past_header(&loc),
            None => Ok(None),
        }
    }

    /// Every object in every pack (later copies win).
    pub fn scan_all(&self) -> Result<HashMap<ObjectId, Location>> {
        self.scan_packs().map(|s| s.places)
    }

    fn scan_packs(&self) -> Result<Scanned> {
        let mut out = Scanned { places: HashMap::new(), damaged: Vec::new() };
        for kind in KINDS {
            for n in self.packs_on_disk(kind)? {
                // (One that can't be read right now is an error: nothing may count as gone for that.)
                let part = self.scan_part(kind, n, 0)?;
                out.places.extend(part.entries);
                if part.damaged && kind == ObjectKind::Media {
                    out.damaged.push(n);
                }
            }
        }
        Ok(out)
    }

    pub fn remove(&self, id: &ObjectId) {
        if self.contains(id) {
            self.record(IndexChange::Remove(*id));
        }
    }

    pub fn ids(&self, kind: ObjectKind) -> Vec<ObjectId> {
        locked(&self.index)
            .iter()
            .filter(|(_, l)| l.kind == kind)
            .map(|(id, _)| *id)
            .collect()
    }

    // ---- reclaiming space -----------------------------------------------------------

    /// Size on disk and live (still used) bytes per pack.
    pub fn usage(&self) -> Result<Vec<PackUsage>> {
        let idx = locked(&self.index);
        let mut live: HashMap<(u8, u32), (u64, usize)> = HashMap::new();
        for l in idx.values() {
            let e = live.entry((l.kind as u8, l.pack)).or_default();
            e.0 += l.len + ENTRY_HEADER_LEN;
            e.1 += 1;
        }
        drop(idx);
        let mut out = Vec::new();
        for kind in KINDS {
            for n in self.packs_on_disk(kind)? {
                let size = fs::metadata(self.path(kind, n))
                    .map(|m| m.len())
                    .unwrap_or(0);
                let (live_bytes, objects) = live.get(&(kind as u8, n)).copied().unwrap_or((0, 0));
                out.push(PackUsage {
                    kind,
                    pack: n,
                    size,
                    live_bytes: live_bytes + PACK_HEADER_LEN.min(size),
                    objects,
                });
            }
        }
        Ok(out)
    }

    /// Copy the live objects out of packs that are mostly unused space into
    /// new packs. The old packs are NOT deleted here: the caller must first
    /// save the database (with the new locations) and then call
    /// [`PackStore::delete_retired`].
    pub fn compact(&self, min_waste: f64) -> Result<CompactPlan> {
        self.compact_until(min_waste, &|| false)
    }

    /// Like [`PackStore::compact`], stopping early when `stop` says so (asked
    /// every few megabytes): only packs copied completely are in the plan, the
    /// rest keep their objects (copies already made are simply used instead).
    pub fn compact_until(&self, min_waste: f64, stop: &dyn Fn() -> bool) -> Result<CompactPlan> {
        self.compact_batch(min_waste, u64::MAX, stop)
    }

    /// See [`PackStore::compact_paced`].
    pub fn compact_batch(&self, min_waste: f64, room: u64, stop: &dyn Fn() -> bool) -> Result<CompactPlan> {
        self.compact_paced(min_waste, room, stop, &|| {})
    }

    /// Like [`PackStore::compact_until`], copying at most `room` bytes: the
    /// packs that free the most per byte copied go first (packs nothing uses
    /// any more need no copying at all), and a pack whose live objects don't
    /// fit in what is left of `room` is skipped (counted in `skipped`). The
    /// caller saves, deletes the retired packs, and calls again for the rest,
    /// so the extra disk space needed at any time stays about `room`.
    ///
    /// `between` is called every few megabytes while nothing is held, so the
    /// caller can wait there for someone more important.
    ///
    /// A pack with an object that can't be read is left as it is (the other
    /// packs are still done). A copy only counts, and a pack is only in the
    /// plan, after the copies were read back from the drive; when one doesn't
    /// come back as it was written, that pack stays and nothing more is done
    /// (`bad_copies`).
    pub fn compact_paced(&self, min_waste: f64, room: u64, stop: &dyn Fn() -> bool, between: &dyn Fn()) -> Result<CompactPlan> {
        self.compact_settled(min_waste, Duration::ZERO, room, stop, between)
    }

    /// Nothing was written to this pack for that long. (A date in the future
    /// says nothing: not settled.)
    pub fn is_settled(&self, kind: ObjectKind, n: u32, since: Duration) -> bool {
        since.is_zero() || fs::metadata(self.path(kind, n)).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e >= since))
    }

    /// Like [`PackStore::compact_paced`], leaving packs alone that were
    /// written to within `settled`: what was just copied out of one pack
    /// isn't copied again when a little of it is deleted the next day.
    pub fn compact_settled(&self, min_waste: f64, settled: Duration, room: u64, stop: &dyn Fn() -> bool, between: &dyn Fn()) -> Result<CompactPlan> {
        if self.needs_mending() {
            return Err(Error::Invalid("the pack files haven't been compared with the library yet".into()));
        }
        let mut plan = CompactPlan::default();
        // Packs copied completely, with the space each one wastes.
        let mut retired: Vec<(PathBuf, u64)> = Vec::new();
        for kind in KINDS {
            if stop() {
                break;
            }
            // If the pack being written to is itself mostly waste, start a
            // fresh one so it can be reclaimed too. Right after unlocking no
            // writer is open yet: the next write would go to the last pack on
            // disk, so that one counts as the pack being written to.
            {
                let usage = self.usage()?;
                let mut guard = locked(self.writer_slot(kind)?);
                let target = match guard.as_ref() {
                    Some(w) => Some(w.n),
                    None => self.packs_on_disk(kind)?.last().copied(),
                };
                if let Some(n) = target
                    && let Some(u) = usage.iter().find(|u| u.kind == kind && u.pack == n)
                    && u.size > 0
                    && (u.size.saturating_sub(u.live_bytes)) as f64 / u.size as f64 >= min_waste
                    && self.is_settled(kind, n, settled)
                    && self.writable.load(Ordering::SeqCst)
                {
                    *guard = Some(self.open_writer(kind, n + 1, true)?);
                }
            }
            // Packs being compacted must not be appended to meanwhile.
            let current = locked(self.writer_slot(kind)?).as_ref().map(|w| w.n);
            let ratio_of = |u: &PackUsage| {
                if u.size > 0 {
                    u.size.saturating_sub(u.live_bytes) as f64 / u.size as f64
                } else {
                    0.0
                }
            };
            let (mut todo, doubtful): (Vec<PackUsage>, Vec<PackUsage>) = self
                .usage()?
                .into_iter()
                .filter(|u| {
                    u.kind == kind
                        && Some(u.pack) != current
                        && u.size.saturating_sub(u.live_bytes) > 0
                        && ratio_of(u) >= min_waste
                        && self.is_settled(kind, u.pack, settled)
                })
                .partition(|u| !self.is_doubtful(kind, u.pack));
            plan.unreadable += doubtful.len();
            // Most waste first: a pack nothing uses is just deleted.
            todo.sort_by(|a, b| ratio_of(b).total_cmp(&ratio_of(a)).then(a.pack.cmp(&b.pack)));
            let mut stopped = false;
            'packs: for u in todo {
                let waste = u.size.saturating_sub(u.live_bytes);
                let copy = if u.objects == 0 { 0 } else { u.live_bytes };
                if copy > room.saturating_sub(plan.moved_bytes) {
                    plan.skipped += 1;
                    continue;
                }
                let entries: Vec<(ObjectId, Location)> = {
                    let idx = locked(&self.index);
                    let mut v: Vec<_> = idx
                        .iter()
                        .filter(|(_, l)| l.kind == kind && l.pack == u.pack)
                        .map(|(i, l)| (*i, *l))
                        .collect();
                    v.sort_by_key(|(_, l)| l.offset);
                    v
                };
                let (mut since_bytes, mut since_objects) = (0u64, 0u32);
                let (mut copies, mut copied_bytes, mut damaged) = (Vec::new(), 0u64, 0);
                let mut unreadable = None;
                let mut trusted = Trusted::All;
                for (id, loc) in entries {
                    if since_bytes >= 4 * COPY_BYTES || since_objects >= 64 {
                        (since_bytes, since_objects) = (0, 0);
                        between();
                    }
                    if stop() {
                        stopped = true;
                        break 'packs;
                    }
                    if self.location(&id) != Some(loc) {
                        continue; // deleted (or moved) meanwhile
                    }
                    match self.copy_object(id, loc, stop)? {
                        Ok((copy, was_damaged)) => {
                            copied_bytes += loc.len;
                            damaged += usize::from(was_damaged);
                            copies.push(copy);
                        }
                        Err(NotCopied::Stopped) => {
                            stopped = true;
                            break 'packs;
                        }
                        Err(NotCopied::Unreadable(e)) => {
                            unreadable = Some(e);
                            break;
                        }
                    }
                    if copied_bytes >= CHECK_BYTES || copies.len() >= CHECK_OBJECTS {
                        trusted = self.trust_copies(&copies, &mut plan, stop, between)?;
                        copies.clear();
                        copied_bytes = 0;
                        if trusted != Trusted::All {
                            break;
                        }
                    }
                    since_bytes += loc.len;
                    since_objects += 1;
                }
                if trusted == Trusted::All && !copies.is_empty() {
                    trusted = self.trust_copies(&copies, &mut plan, stop, between)?;
                }
                if damaged > 0 {
                    plan.damaged += damaged;
                    self.note(format!("{}: {damaged} files in it were damaged already, copied as they are", pack_file_name(kind, u.pack)));
                }
                match trusted {
                    Trusted::All => {}
                    Trusted::Stopped => {
                        stopped = true;
                        break 'packs;
                    }
                    Trusted::Bad => {
                        self.note(format!("{} stays: the drive gave back something else than was written when its files were copied", pack_file_name(kind, u.pack)));
                        plan.bad_copies += 1;
                        stopped = true;
                        break 'packs;
                    }
                }
                if let Some(e) = unreadable {
                    self.note(format!("{} is left as it is: a file in it can't be read ({e})", pack_file_name(kind, u.pack)));
                    plan.unreadable += 1;
                    continue;
                }
                retired.push((self.path(kind, u.pack), waste));
            }
            if stopped {
                break;
            }
        }
        // A pack that ended up being the target of the copies must not be
        // retired, and its space is not freed.
        retired.retain(|(p, _)| {
            let n = p.file_name().and_then(|n| n.to_str()).and_then(parse_pack_name);
            !matches!(n, Some((k, num)) if self.writer_slot(k).ok().and_then(|s| locked(s).as_ref().map(|w| w.n)) == Some(num))
        });
        plan.reclaimed_bytes = retired.iter().map(|(_, w)| *w).sum();
        plan.retired = retired.into_iter().map(|(p, _)| p).collect();
        Ok(plan)
    }

    /// Delete packs that no index entry uses any more. Only call after the
    /// database with the current index has been saved. A pack that can't be
    /// deleted (another program, e.g. a sync app, holding it open) is tried a
    /// few times, then left: it is returned, and since nothing uses it any
    /// more the next reclaim deletes it without copying anything. A pack that
    /// turns out to hold files the library had never heard of is kept (and
    /// returned) too: they are in the index from now on. While the packs are
    /// pinned ([`PackStore::pin`]) all of them stay, and are returned.
    pub fn delete_retired(&self, plan: &CompactPlan) -> Result<Vec<PathBuf>> {
        let used: HashSet<PathBuf> = locked(&self.index)
            .values()
            .map(|l| self.path(l.kind, l.pack))
            .collect();
        if self.is_pinned() {
            let left: Vec<PathBuf> = plan.retired.iter().filter(|p| !used.contains(*p)).cloned().collect();
            if !left.is_empty() {
                self.held_back.store(true, Ordering::SeqCst);
            }
            return Ok(left);
        }
        let mut left = Vec::new();
        for p in &plan.retired {
            if used.contains(p) {
                continue;
            }
            let Some((kind, n)) = p.file_name().and_then(|n| n.to_str()).and_then(parse_pack_name) else { continue };
            // Not sure (it can't be read right now): kept.
            if self.still_needed(kind, n).unwrap_or(true) {
                left.push(p.clone());
                continue;
            }
            let mut tries = 0;
            loop {
                match fs::remove_file(p) {
                    Ok(()) => break,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => break,
                    Err(_) if tries < 4 => {
                        tries += 1;
                        std::thread::sleep(std::time::Duration::from_millis(250 * tries));
                    }
                    Err(_) => {
                        left.push(p.clone());
                        break;
                    }
                }
            }
        }
        *locked(&self.scanned) = None;
        Ok(left)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PackUsage {
    pub kind: ObjectKind,
    pub pack: u32,
    pub size: u64,
    pub live_bytes: u64,
    pub objects: usize,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CompactPlan {
    pub moved: usize,
    pub moved_bytes: u64,
    pub reclaimed_bytes: u64,
    pub retired: Vec<PathBuf>,
    /// Packs worth rewriting that were left because they didn't fit in `room`.
    pub skipped: usize,
    /// Packs left as they are because a file in them can't be read.
    pub unreadable: usize,
    /// Objects that were damaged already, copied as they are.
    pub damaged: usize,
    /// Copies the drive didn't give back as they were written: the packs they came from stay.
    pub bad_copies: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_packs_of_originals_are_kept_for_ever() {
        let t = tempfile::tempdir().unwrap();
        let set = PackStore::new(t.path(), true);
        set.doubt(ObjectKind::Thumbnail, 1);
        set.doubt(ObjectKind::Media, 1);
        assert!(!set.is_doubtful(ObjectKind::Thumbnail, 1));
        assert!(set.is_doubtful(ObjectKind::Media, 1));
    }

    #[test]
    fn sync_flushes_every_pack_and_keeps_the_ones_that_failed() {
        let t = tempfile::tempdir().unwrap();
        let set = PackStore::new(t.path(), true);
        let good = t.path().join("good.pack");
        std::fs::write(&good, b"x").unwrap();
        // A folder can't be opened for writing: that one fails.
        let bad = t.path().join("bad.pack");
        std::fs::create_dir(&bad).unwrap();
        let gone = t.path().join("gone.pack");
        set.unsynced.lock().unwrap().extend([bad.clone(), good.clone(), gone.clone()]);
        assert!(set.sync().is_err());
        let left: Vec<PathBuf> = set.unsynced.lock().unwrap().iter().cloned().collect();
        assert_eq!(left, vec![bad.clone()], "only the failed one is tried again");
        std::fs::remove_dir(&bad).unwrap();
        assert!(set.sync().is_ok());
        assert!(set.unsynced.lock().unwrap().is_empty());
    }

    /// 300 small files in one pack: it is read through once, not a megabyte for each of them.
    #[test]
    fn many_small_copies_are_read_back_in_one_go() {
        use crate::crypto::KdfParams;
        use crate::stream::ObjectWriter;
        let t = tempfile::tempdir().unwrap();
        let (v, _) = crate::Vault::create(&t.path().join("v"), "long enough pw", KdfParams::TEST_ONLY).unwrap();
        let kind = ObjectKind::Thumbnail;
        for n in 0..300u32 {
            let id = ObjectId::random();
            let path = v.object_path(kind, &id);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let mut w = ObjectWriter::new(File::create(&path).unwrap(), id, kind, 20).unwrap();
            w.write_all(&vec![n as u8; 5000]).unwrap();
            w.finish(v.test_master()).unwrap();
        }
        assert_eq!(v.pack_loose_objects(|_, _| {}).unwrap(), 300);
        v.packs().sync().unwrap();
        v.drain_index_changes();
        crate::drive::READS.set(0);
        assert_eq!(v.drop_packed_loose().unwrap(), 300);
        assert!(crate::drive::READS.get() <= 4, "{} megabytes read", crate::drive::READS.get());
    }

    #[test]
    fn a_copy_of_the_old_bytes_never_takes_the_place_of_newer_ones() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join(PACK_DIR)).unwrap();
        let set = PackStore::new(t.path(), true);
        let (kind, id) = (ObjectKind::Thumbnail, ObjectId([7; 16]));
        let put = |w: &mut EntryWriter, b: &[u8]| w.write_all(b).map_err(Error::from);
        let (_, old) = set.append(kind, id, |w| put(w, b"the old bytes")).unwrap();
        // Reclaiming space has copied it, and it is stored again before the copy counts.
        let copy = |from: Location| set.copy_object(id, from, &|| false).unwrap().ok().unwrap().0;
        let trust = |c: Copied| set.trust_copies(&[c], &mut CompactPlan::default(), &|| false, &|| {}).unwrap();
        let first = copy(old);
        let (_, newer) = set.append_again(kind, id, |w| put(w, b"new")).unwrap();
        assert_eq!(trust(first), Trusted::All);
        assert_eq!(set.location(&id), Some(newer));
        // A copy of what is there now counts.
        let second = copy(newer);
        let to = second.to;
        assert_eq!(set.location(&id), Some(newer), "not before it was read back");
        assert_eq!(trust(second), Trusted::All);
        assert_eq!(set.location(&id), Some(to));
    }

    /// The copy is fine, but what it was made from reads differently now: it
    /// can't be told which one is right, so nothing changes.
    #[test]
    fn a_copy_without_a_seal_is_compared_with_where_it_came_from() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join(PACK_DIR)).unwrap();
        let set = PackStore::new(t.path(), true);
        let (kind, id) = (ObjectKind::Thumbnail, ObjectId([7; 16]));
        let (_, old) = set.append(kind, id, |w| w.write_all(b"plain bytes").map_err(Error::from)).unwrap();
        let (copy, damaged) = set.copy_object(id, old, &|| false).unwrap().ok().unwrap();
        assert!(!damaged && !copy.sealed);
        let mut f = OpenOptions::new().write(true).open(set.path(kind, old.pack)).unwrap();
        f.seek(SeekFrom::Start(old.offset)).unwrap();
        f.write_all(b"P").unwrap();
        drop(f);
        let mut plan = CompactPlan::default();
        assert_eq!(set.trust_copies(&[copy], &mut plan, &|| false, &|| {}).unwrap(), Trusted::Bad);
        assert_eq!((set.location(&id), plan.moved), (Some(old), 0));
    }
}
