//! A vault on disk: header, keys, encrypted objects and the encrypted database.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::crypto::{self, KEY_LEN, KdfParams, Key, NONCE_LEN};
use crate::drive::{self, DriveFile};
use crate::error::{Error, Result};
use crate::keylock::LockedKey;
use crate::known::{self, KnownPacks};
use crate::pack::{self, CompactPlan, IndexChange, IndexCheck, Location, PackStore, PackUsage, Slice};
use crate::stream::{
    DEFAULT_CHUNK_LOG2, ObjectId, ObjectKind, ObjectReader, ObjectWriter, WrittenObject, damaged_or_unreadable, sha256_of,
};

// Big files that arrive slowly (a part of this module: it seals them with the vault's key).
#[path = "incoming.rs"]
mod incoming;
pub use incoming::{INCOMING_DIR, Incoming};
// Notes about files that came from the phone since the last save.
#[path = "received.rs"]
mod received;
pub use received::NoteTurn;

pub const FORMAT_NAME: &str = "media-vault";
/// The newest format this program reads.
/// 1 = one file per object (media/, thumbs/); 2 = pack files (packs/);
/// 3 = like 2, but the vault may have no password (an `open_slot`).
/// Version 3 programs read all three. A vault only says 3 while it has no
/// password, so older programs refuse it with "made by a newer version"
/// instead of misreading it.
/// 4 = a vault without encryption (or one being changed to or from that):
/// media are ordinary files under `Files/`, everything else is stored as
/// unencrypted objects (version 2) in the packs and the database file.
pub const FORMAT_VERSION: u32 = 4;
/// What a vault without encryption is marked as.
pub const PLAIN_VERSION: u32 = 4;
/// Where the media of a vault without encryption are, as ordinary files.
pub const FILES_DIR: &str = "Files";
/// New media files land here (named by object id) until the app puts them in their folder.
pub const NEW_FILES_DIR: &str = ".new";
/// What new vaults with a password are marked as.
pub const PACKED_VERSION: u32 = 2;
/// What a vault without a password is marked as.
pub const NO_PASSWORD_VERSION: u32 = 3;
/// Text stored next to the unprotected master key in vault.json.
pub const OPEN_SLOT_WARNING: &str = "This vault has no password. This is its master key, NOT encrypted: anyone who has this folder can open the vault.";
pub const HEADER_FILE: &str = "vault.json";
pub const HEADER_BACKUP_FILE: &str = "vault.json.bak";
pub const DB_FILE: &str = "meta.db.enc";
pub const BACKUP_DIR: &str = "meta-backups";
pub const MEDIA_DIR: &str = "media";
pub const THUMB_DIR: &str = "thumbs";
pub const FORMAT_DOC_FILE: &str = "FORMAT.md";
/// Locked while the vault is open for writing (one writer at a time). Empty.
pub const LOCK_FILE: &str = "vault.lock";
/// The lock file of older builds (up to build-115). OneDrive refuses this name,
/// so it was renamed; it is still honoured: a vault an older build has open
/// isn't opened (or saved) here, and a free one is removed.
pub const OLD_LOCK_FILE: &str = ".lock";
/// Added to the name of a library file (or header) that can't be read any
/// more, when a good one takes its place: kept, never used again.
pub const DAMAGED_SUFFIX: &str = ".damaged";

/// Which library backups stay (see [`backups_to_drop`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackupKeep {
    /// The newest ones.
    pub newest: usize,
    /// The first one of each of the last days…
    pub days: u64,
    /// …and of each of the last weeks.
    pub weeks: u64,
}

impl BackupKeep {
    pub const USUAL: BackupKeep = BackupKeep { newest: 3, days: 7, weeks: 4 };
    /// Less than about 20 GB free on the drive.
    pub const FEWER: BackupKeep = BackupKeep { newest: 3, days: 3, weeks: 2 };
    /// The drive is nearly full.
    pub const FEWEST: BackupKeep = BackupKeep { newest: 2, days: 2, weeks: 1 };
}

const DAY_MS: u64 = 86_400_000;

/// A time further ahead than this comes from a clock that was wrong then (or is now).
const AHEAD_MS: u64 = 120_000;

fn is_ahead(ms: u64, now: u64) -> bool {
    ms > now.saturating_add(AHEAD_MS)
}

/// Which of these backups (when they were made, in milliseconds, oldest
/// first) go: kept are the newest few, the first one of each of the last
/// days and the first one of each of the last weeks. The first copy of a day
/// is how the library was before that day's changes, and it never changes
/// any more, so what is kept today is still kept tomorrow.
pub fn backups_to_drop(made: &[u64], now: u64, keep: BackupKeep) -> Vec<usize> {
    let mut stay: HashSet<usize> = (made.len().saturating_sub(keep.newest)..made.len()).collect();
    for (span, count) in [(DAY_MS, keep.days), (7 * DAY_MS, keep.weeks)] {
        let this = now / span;
        let mut last = None;
        for (i, ms) in made.iter().enumerate() {
            let bucket = ms / span;
            if last != Some(bucket) {
                last = Some(bucket);
                if this.saturating_sub(bucket) < count {
                    stay.insert(i);
                }
            }
        }
    }
    (0..made.len()).filter(|i| !stay.contains(i)).collect()
}

/// Whether a backup copy of the library was made with a save.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackupMade {
    Made,
    /// The newest one is recent enough (or there is nothing to copy yet).
    NotDue,
    /// It couldn't be made; the library itself was saved.
    Failed(String),
}

/// What the check given to [`Vault::load_db_with`] says about a library copy.
pub enum Refused {
    /// Damaged: the next older copy is tried.
    Damaged(Error),
    /// Fine, but it can't be used (made by a newer version…): nothing else is tried.
    Stop(Error),
}

/// A library that passed its check (see [`Vault::load_db_with`]).
pub struct LoadedDb<T> {
    pub value: T,
    /// The backup it came from (None: the library file itself).
    pub backup: Option<PathBuf>,
    /// What was wrong with the library file then.
    pub why: Option<String>,
}

/// What opens a vault when its header is put back (see [`Vault::restore_header`]).
pub enum HeaderKey<'a> {
    Password(&'a str),
    Words(&'a str),
}

/// Whether a new header is on the drive (see [`Vault::land_header`]).
enum Landed {
    Yes,
    /// The drive stopped answering half way: it can't be told.
    Unsure(std::io::Error),
}

/// How many backups can be held at a time (see [`Vault::hold_backups`]).
const HELD_AT_MOST: usize = 5;

/// The database always uses this fixed object id.
pub const DB_OBJECT_ID: ObjectId = ObjectId(*b"media-vault-db\0\0");

pub const FORMAT_DOC: &str = include_str!("../FORMAT.md");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeySlot {
    /// Salt for Argon2id (password) or HKDF (recovery), hex.
    pub salt: String,
    /// AES-GCM nonce used to wrap the master key, hex.
    pub nonce: String,
    /// Master key encrypted with the slot key, 48 bytes, hex.
    pub wrapped_key: String,
}

impl KeySlot {
    /// The stand-in written for "no password": all three fields empty.
    fn empty() -> KeySlot {
        KeySlot { salt: String::new(), nonce: String::new(), wrapped_key: String::new() }
    }
    fn is_empty(&self) -> bool {
        self.salt.is_empty() && self.nonce.is_empty() && self.wrapped_key.is_empty()
    }
}

/// A vault without a password: the master key itself, unencrypted, so the
/// vault opens without asking. Anyone with the folder can open such a vault.
#[derive(Clone, Serialize, Deserialize)]
pub struct OpenSlot {
    /// Always [`OPEN_SLOT_WARNING`]; only there for people reading the file.
    #[serde(default)]
    pub warning: String,
    /// The 32-byte master key, hex.
    pub master_key: String,
}

impl std::fmt::Debug for OpenSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OpenSlot { master_key: <hidden> }")
    }
}

impl Drop for OpenSlot {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.master_key.zeroize();
    }
}

/// `password_slot` is always written, as an empty slot when the vault has
/// no password, so programs from before format 3 can still read the header
/// far enough to see the version number and refuse the vault clearly.
mod password_slot_field {
    use super::KeySlot;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(v: &Option<KeySlot>, s: S) -> Result<S::Ok, S::Error> {
        match v {
            Some(slot) => slot.serialize(s),
            None => KeySlot::empty().serialize(s),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<KeySlot>, D::Error> {
        let slot: Option<KeySlot> = Option::deserialize(d)?;
        Ok(slot.filter(|s| !s.is_empty()))
    }
}

/// Contents of vault.json. Contains nothing secret, unless the vault has no
/// password (then `open_slot` holds the master key).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VaultHeader {
    pub format: String,
    pub version: u32,
    pub vault_id: String,
    pub created_at: u64,
    pub kdf: KdfParams,
    /// None = the vault has no password (written as an empty slot).
    #[serde(default, with = "password_slot_field")]
    pub password_slot: Option<KeySlot>,
    pub recovery_slot: KeySlot,
    /// Only in a vault without a password.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_slot: Option<OpenSlot>,
    /// A vault without encryption (no key slots are used then).
    #[serde(default, skip_serializing_if = "is_false")]
    pub plain: bool,
    /// Being changed: "plain" (encryption being removed) or "encrypted" (being added).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub converting: Option<String>,
    /// This folder is the second copy of a vault (the copy's own id): it is
    /// only written by the vault it belongs to (see second.rs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second_copy: Option<String>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl VaultHeader {
    /// True if the vault asks for a password to open.
    pub fn has_password(&self) -> bool {
        self.password_slot.is_some()
    }
    /// True if the vault opens without a password.
    pub fn is_passwordless(&self) -> bool {
        self.open_slot.is_some() || (self.plain && self.password_slot.is_none())
    }
    /// True for a vault without encryption (not while it is being encrypted).
    pub fn is_plain(&self) -> bool {
        self.plain && self.converting.is_none()
    }
}

/// Where an ordinary media file of a vault without encryption is, relative to
/// `Files/` ('/'-separated). `prev`: where it was before a move that may not
/// have happened yet (looked at too).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlainFile {
    pub path: String,
    pub prev: Option<String>,
}

/// What [`Vault::convert_one`] did: a file to remove once the database is saved.
#[derive(Debug, Default)]
pub struct Converted {
    pub remove_after_save: Option<PathBuf>,
    /// That file was encrypted, and this is its checksum: see [`Vault::check_converted`].
    pub sha256: Option<String>,
}

/// The 24 recovery words. Wiped from memory when dropped.
pub struct RecoveryPhrase(pub Zeroizing<String>);

impl RecoveryPhrase {
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn words(&self) -> Vec<&str> {
        self.0.split(' ').collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Normal use. Only one program may have a vault open for writing.
    ReadWrite,
    /// Export tool / inspection. Never writes anything.
    ReadOnly,
    /// Like `ReadWrite`, also for a folder that is a vault's second copy
    /// (which `ReadWrite` refuses): it is to be a vault of its own from now
    /// on. Then call [`Vault::end_second_copy`].
    TakeOver,
}

/// An object encrypted in memory by [`Vault::encrypt_to_memory`], not stored
/// yet. Holds only encrypted bytes.
pub struct Encrypted {
    id: ObjectId,
    kind: ObjectKind,
    bytes: Vec<u8>,
    written: WrittenObject,
    /// The plain bytes of a media file of a vault without encryption (stored as an ordinary file).
    raw: bool,
}

impl Encrypted {
    pub fn id(&self) -> ObjectId {
        self.id
    }
    /// Plaintext length and SHA-256.
    pub fn written(&self) -> &WrittenObject {
        &self.written
    }
    /// Size of the encrypted object.
    pub fn len(&self) -> usize {
        self.bytes.len()
    }
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }
}

/// An unlocked vault. The master key is wiped from memory when this is dropped.
pub struct Vault {
    root: PathBuf,
    header: VaultHeader,
    master: LockedKey,
    access: Access,
    /// Shared, so a long job (reclaiming space) can go on without holding
    /// the whole vault.
    packs: Arc<PackStore>,
    _lock: Option<File>,
    /// The library file was damaged when the vault was opened: it is put
    /// aside at the next save, not kept as a backup.
    db_damaged: AtomicBool,
    /// Which backups stay when a new one is made.
    keep: Mutex<BackupKeep>,
    /// The library was upgraded, and the one it was made from (this file)
    /// isn't kept yet: nothing is saved (see [`Vault::keep_before_upgrade`]).
    unkept: Mutex<Option<PathBuf>>,
    /// Tells how much room a drive has (None: nobody can say).
    free: fn(&Path) -> Option<u64>,
    /// Tests: as on a drive that can't give a file two names.
    no_links: bool,
    /// Backups that stay until a time, whatever their age (see `known::held_backups`).
    held: Mutex<Vec<(u64, u64)>>,
    /// vault.json or its copy isn't what `header` says: written again with the next save.
    header_behind: AtomicBool,
    /// Objects stored since the vault was opened (a row for them may still be on its way).
    stored_now: Mutex<HashSet<ObjectId>>,
    /// New objects are written without encryption (media as ordinary files).
    write_plain: AtomicBool,
    /// The ordinary media files (vault without encryption), from the database.
    files: std::sync::RwLock<std::collections::HashMap<ObjectId, PlainFile>>,
    /// What came from the phone since the last save (received.rs).
    notes: Arc<Mutex<received::Notes>>,
    /// Some objects may be files of their own (a vault from the first version,
    /// or from the phone while the pack was busy), also ones the index has.
    apart: AtomicBool,
    /// Being changed between encrypted and not (see [`Vault::converting_flag`]).
    converting: Arc<AtomicBool>,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub(crate) fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn slot_aad(kind: &str, vault_id: &str) -> Vec<u8> {
    format!("media-vault/v1/slot/{kind}/{vault_id}").into_bytes()
}

fn decode_fixed<const N: usize>(s: &str, what: &str) -> Result<[u8; N]> {
    let v = hex::decode(s).map_err(|_| Error::Corrupt(format!("vault.json: {what} is not hex")))?;
    v.try_into()
        .map_err(|_| Error::Corrupt(format!("vault.json: {what} has the wrong length")))
}

/// Write a file so that it is either fully replaced or untouched, even if
/// the power goes out halfway.
pub(crate) fn atomic_write(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = tmp_path(path);
    {
        let mut f = File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

/// Put a file in another one's place. Another program (a virus scanner, a
/// sync app) may hold the old one for a moment.
fn rename_patiently(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    while let Err(e) = fs::rename(from, to) {
        if tries >= 10 || !held_elsewhere(&e) {
            return Err(e);
        }
        tries += 1;
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// How long a file that has to go is waited for while another program has it open.
const PATIENCE: Duration = Duration::from_secs(1);

/// Delete a file (fine when it isn't there), trying until `until` while another program has it open.
fn remove_patiently(path: &Path, until: Instant) -> std::io::Result<()> {
    loop {
        match fs::remove_file(path) {
            Err(e) if held_elsewhere(&e) && Instant::now() < until => std::thread::sleep(Duration::from_millis(50)),
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => return Ok(()),
        }
    }
}

/// The file of an object that isn't in a pack.
pub(crate) fn own_file(root: &Path, kind: ObjectKind, id: &ObjectId) -> PathBuf {
    let hex = id.to_hex();
    let dir = match kind {
        ObjectKind::Media => MEDIA_DIR,
        ObjectKind::Thumbnail => THUMB_DIR,
        ObjectKind::Database => return root.join(DB_FILE),
    };
    root.join(dir).join(&hex[..2]).join(format!("{hex}.bin"))
}

fn has_own_folders(root: &Path) -> bool {
    [MEDIA_DIR, THUMB_DIR].iter().any(|d| root.join(d).is_dir())
}

fn tmp_path(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".tmp");
    PathBuf::from(s)
}

fn make_slot(kek: &Key, master: &Key, salt: &[u8], aad: &[u8]) -> KeySlot {
    let (nonce, wrapped) = crypto::wrap_key(kek, master, aad);
    KeySlot {
        salt: hex::encode(salt),
        nonce: hex::encode(nonce),
        wrapped_key: hex::encode(wrapped),
    }
}

fn open_slot(kek: &Key, slot: &KeySlot, aad: &[u8]) -> Result<Option<Key>> {
    let nonce: [u8; NONCE_LEN] = decode_fixed(&slot.nonce, "nonce")?;
    let wrapped: [u8; KEY_LEN + 16] = decode_fixed(&slot.wrapped_key, "wrapped_key")?;
    Ok(crypto::unwrap_key(kek, &nonce, &wrapped, aad))
}

fn new_recovery_slot(master: &Key, vault_id: &str) -> (KeySlot, RecoveryPhrase) {
    let entropy = Zeroizing::new(crypto::random_bytes::<KEY_LEN>());
    let salt = crypto::random_bytes::<16>();
    let kek = crypto::derive_recovery_key(&entropy, &salt);
    let slot = make_slot(&kek, master, &salt, &slot_aad("recovery", vault_id));
    let words = RecoveryPhrase(Zeroizing::new(crypto::entropy_to_words(&entropy)));
    (slot, words)
}

fn new_open_slot(master: &Key) -> OpenSlot {
    OpenSlot {
        warning: OPEN_SLOT_WARNING.into(),
        master_key: hex::encode(master.as_ref()),
    }
}

fn read_open_slot(slot: &OpenSlot) -> Result<Key> {
    let raw = Zeroizing::new(
        hex::decode(&slot.master_key)
            .map_err(|_| Error::Corrupt("vault.json: open_slot.master_key is not hex".into()))?,
    );
    let arr: [u8; KEY_LEN] = raw
        .as_slice()
        .try_into()
        .map_err(|_| Error::Corrupt("vault.json: open_slot.master_key has the wrong length".into()))?;
    Ok(Zeroizing::new(arr))
}

fn new_password_slot(
    master: &Key,
    password: &str,
    kdf: &KdfParams,
    vault_id: &str,
) -> Result<KeySlot> {
    if password.is_empty() {
        return Err(Error::Invalid("password must not be empty".into()));
    }
    let salt = crypto::random_bytes::<16>();
    let kek = crypto::derive_password_key(password, &salt, kdf)?;
    Ok(make_slot(
        &kek,
        master,
        &salt,
        &slot_aad("password", vault_id),
    ))
}

/// Read vault.json, falling back to vault.json.bak if the main copy is damaged.
pub fn read_header(root: &Path) -> Result<VaultHeader> {
    let main = root.join(HEADER_FILE);
    let bak = root.join(HEADER_BACKUP_FILE);
    if !main.exists() && !bak.exists() {
        return Err(Error::NotAVault(root.to_path_buf()));
    }
    let parse = |p: &Path| -> Result<VaultHeader> {
        let h: VaultHeader = serde_json::from_slice(&fs::read(p)?)?;
        if h.format != FORMAT_NAME {
            return Err(Error::NotAVault(root.to_path_buf()));
        }
        if h.version > FORMAT_VERSION {
            return Err(Error::UnsupportedVersion(h.version));
        }
        Ok(h)
    };
    match parse(&main) {
        Ok(h) => Ok(h),
        Err(e @ Error::UnsupportedVersion(_)) => Err(e),
        Err(e) => parse(&bak).map_err(|_| e),
    }
}

/// True if `path` looks like a vault folder.
pub fn is_vault(path: &Path) -> bool {
    path.join(HEADER_FILE).is_file() || path.join(HEADER_BACKUP_FILE).is_file()
}

/// The header of a vault about to be opened. A second copy is never opened
/// for writing by accident (two vaults would go on from the same point).
fn header_to_open(root: &Path, access: Access) -> Result<VaultHeader> {
    let h = read_header(root)?;
    if access == Access::ReadWrite && h.second_copy.is_some() {
        return Err(Error::SecondCopy(root.to_path_buf()));
    }
    Ok(h)
}

/// Lock a vault's folder: one program at a time writes there. Held until the
/// returned file is dropped.
pub(crate) fn lock_folder(root: &Path) -> Result<File> {
    let f = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join(LOCK_FILE))?;
    match f.try_lock() {
        Ok(()) => {}
        Err(fs::TryLockError::WouldBlock) => {
            return Err(Error::Invalid("this vault is already open in another window".into()));
        }
        Err(fs::TryLockError::Error(e)) => return Err(Error::Io(e)),
    }
    // Held while the old lock is checked, so no newer build can slip in.
    check_old_lock(root)?;
    Ok(f)
}

/// An older build (up to build-115) locks [`OLD_LOCK_FILE`] instead of
/// [`LOCK_FILE`]. Refuses when one holds it; removes it when it's free
/// (it is empty: only a lock, no data).
fn check_old_lock(root: &Path) -> Result<()> {
    let path = root.join(OLD_LOCK_FILE);
    let f = match OpenOptions::new().write(true).open(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(Error::Io(e)),
    };
    match f.try_lock() {
        Ok(()) => {
            // Removed while still locked, so an older build can't take it in between.
            let _ = fs::remove_file(&path);
            Ok(())
        }
        Err(fs::TryLockError::WouldBlock) => Err(Error::Invalid(
            "this vault is open in an older Media Vault: close it there first".into(),
        )),
        Err(fs::TryLockError::Error(e)) => Err(Error::Io(e)),
    }
}

/// A vault folder whose vault.json and its copy are both gone (or neither can
/// be read): the files are there, but nothing opens them without that header.
pub fn misses_header(path: &Path) -> bool {
    let gone = match read_header(path) {
        Ok(_) | Err(Error::UnsupportedVersion(_)) => false,
        Err(Error::Io(e)) => e.kind() == std::io::ErrorKind::NotFound,
        Err(_) => true,
    };
    gone && path.join(DB_FILE).is_file() && path.join(pack::PACK_DIR).is_dir()
}

/// When a file was last written, in milliseconds since 1970.
fn written_ms(path: &Path) -> Option<u64> {
    let t = fs::metadata(path).ok()?.modified().ok()?;
    Some(t.duration_since(UNIX_EPOCH).ok()?.as_millis() as u64)
}

/// In the name of the copy made right before an older library was upgraded.
const BEFORE_UPGRADE: &str = "-before-upgrade";
/// Besides the library itself, this much stays free when that copy is made.
const ROOM_TO_SAVE: u64 = 64 << 20;

/// When a backup was made, from its name (`meta-<ms>.db.enc` or `meta-<ms>-before-upgrade.db.enc`).
pub fn backup_ms(path: &Path) -> Option<u64> {
    let name = path.file_name()?.to_str()?.strip_prefix("meta-")?.strip_suffix(".db.enc")?;
    name.strip_suffix(BEFORE_UPGRADE).unwrap_or(name).parse().ok()
}

/// A backup is the copy made right before an upgrade.
pub fn is_before_upgrade(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(".db.enc") && n.contains(BEFORE_UPGRADE))
}

/// The file is fine as far as we know, another program just has it open (or
/// the drive isn't ready): not a reason to use an older copy.
pub(crate) fn held_elsewhere(e: &std::io::Error) -> bool {
    if cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 21 | 32 | 33)) {
        return true;
    }
    e.kind() == std::io::ErrorKind::PermissionDenied
}

/// Put a file that can't be read any more aside, under another name.
fn put_aside(path: &Path) -> std::io::Result<()> {
    for n in 1..100 {
        let mut name = path.as_os_str().to_owned();
        name.push(DAMAGED_SUFFIX);
        if n > 1 {
            name.push(format!("-{n}"));
        }
        let to = PathBuf::from(name);
        if !to.exists() {
            return fs::rename(path, to);
        }
    }
    Err(std::io::Error::other("too many damaged copies"))
}

impl Vault {
    /// Create a new, empty vault in `root` (must not exist, or be an empty folder).
    /// Returns the vault and the recovery phrase, which must be shown to the user once.
    pub fn create(root: &Path, password: &str, kdf: KdfParams) -> Result<(Vault, RecoveryPhrase)> {
        Self::create_inner(root, Some(password), kdf, false)
    }

    /// Create a new, empty vault that has no password: it opens with
    /// [`Vault::open_without_password`], and anyone who has the folder can
    /// open it. The recovery key works as usual. `kdf` is kept for when a
    /// password is set later.
    pub fn create_without_password(root: &Path, kdf: KdfParams) -> Result<(Vault, RecoveryPhrase)> {
        Self::create_inner(root, None, kdf, false)
    }

    /// Create a new, empty vault **without encryption**: media are stored as
    /// ordinary files under `Files/`, everything else unencrypted in the packs.
    /// It has no password and no recovery key. `kdf` is kept for when it is
    /// encrypted later.
    pub fn create_plain(root: &Path, kdf: KdfParams) -> Result<Vault> {
        Self::create_inner(root, None, kdf, true).map(|(v, _)| v)
    }

    fn create_inner(
        root: &Path,
        password: Option<&str>,
        kdf: KdfParams,
        plain: bool,
    ) -> Result<(Vault, RecoveryPhrase)> {
        if let Some(pw) = password
            && pw.is_empty()
        {
            return Err(Error::Invalid("password must not be empty".into()));
        }
        if root.exists() {
            if is_vault(root) {
                return Err(Error::AlreadyExists(root.to_path_buf()));
            }
            if fs::read_dir(root)?.next().is_some() {
                return Err(Error::Invalid(format!(
                    "folder is not empty: {}",
                    root.display()
                )));
            }
        }
        fs::create_dir_all(root.join(pack::PACK_DIR))?;
        fs::create_dir_all(root.join(BACKUP_DIR))?;

        let master = crypto::random_key();
        let vault_id = hex::encode(crypto::random_bytes::<16>());
        let (password_slot, open_slot) = match password {
            Some(pw) => (Some(new_password_slot(&master, pw, &kdf, &vault_id)?), None),
            None if plain => (None, None),
            None => (None, Some(new_open_slot(&master))),
        };
        let (mut recovery_slot, phrase) = new_recovery_slot(&master, &vault_id);
        if plain {
            recovery_slot = KeySlot::empty();
            fs::create_dir_all(root.join(FILES_DIR))?;
        }
        let header = VaultHeader {
            format: FORMAT_NAME.into(),
            version: if plain { PLAIN_VERSION } else if open_slot.is_some() { NO_PASSWORD_VERSION } else { PACKED_VERSION },
            vault_id,
            created_at: now_secs(),
            kdf,
            password_slot,
            recovery_slot,
            open_slot,
            plain,
            converting: None,
            second_copy: None,
        };
        atomic_write(&root.join(FORMAT_DOC_FILE), FORMAT_DOC.as_bytes())?;
        let packs = PackStore::new(root, true);
        packs.set_key(&master);
        let mut vault = Vault {
            root: root.to_path_buf(),
            header,
            master: LockedKey::new(master),
            access: Access::ReadWrite,
            packs: Arc::new(packs),
            _lock: None,
            db_damaged: AtomicBool::new(false),
            keep: Mutex::new(BackupKeep::USUAL),
            unkept: Mutex::new(None),
            free: |_| None,
            no_links: false,
            held: Default::default(),
            header_behind: AtomicBool::new(false),
            stored_now: Default::default(),
            write_plain: AtomicBool::new(plain),
            files: Default::default(),
            notes: Default::default(),
            apart: AtomicBool::new(false),
            converting: Default::default(),
        };
        vault.write_header()?;
        vault.acquire_lock()?;
        vault.packs.check_index(None, false)?;
        let empty = crate::db::create_empty()?;
        // It has seen all there is: nothing. (So a crash during the very first import is noticed.)
        known::store(&empty, &KnownPacks::default())?;
        let empty_db = crate::db::serialize(&empty)?;
        vault.save_db(&empty_db)?;
        Ok((vault, phrase))
    }

    pub fn unlock(root: &Path, password: &str, access: Access) -> Result<Vault> {
        let header = header_to_open(root, access)?;
        let Some(slot) = header.password_slot.as_ref() else {
            return Err(Error::NoPassword);
        };
        let salt = hex::decode(&slot.salt)
            .map_err(|_| Error::Corrupt("vault.json: salt".into()))?;
        let kek = crypto::derive_password_key(password, &salt, &header.kdf)?;
        let master = open_slot(&kek, slot, &slot_aad("password", &header.vault_id))?
            .ok_or(Error::WrongKey)?;
        Self::finish_unlock(root, header, master, access)
    }

    /// Whether this password belongs to the vault with this header (from
    /// [`read_header`]). As slow as unlocking on purpose, and nothing of the
    /// vault is opened, read or changed.
    pub fn password_fits(header: &VaultHeader, password: &str) -> Result<bool> {
        let Some(slot) = header.password_slot.as_ref() else { return Ok(false) };
        let salt = hex::decode(&slot.salt).map_err(|_| Error::Corrupt("vault.json: salt".into()))?;
        let kek = crypto::derive_password_key(password, &salt, &header.kdf)?;
        Ok(open_slot(&kek, slot, &slot_aad("password", &header.vault_id))?.is_some())
    }

    /// Whether these are the recovery words of this (open) vault. Nothing changes.
    pub fn recovery_fits(&self, phrase: &str) -> bool {
        let slot = &self.header.recovery_slot;
        let (Ok(entropy), Ok(salt)) = (crypto::words_to_entropy(phrase), hex::decode(&slot.salt)) else { return false };
        let kek = crypto::derive_recovery_key(&entropy, &salt);
        matches!(open_slot(&kek, slot, &slot_aad("recovery", &self.header.vault_id)), Ok(Some(k)) if *k == **self.master)
    }

    /// Open a vault that has no password (see [`Vault::create_without_password`]).
    pub fn open_without_password(root: &Path, access: Access) -> Result<Vault> {
        let header = header_to_open(root, access)?;
        let master = match header.open_slot.as_ref() {
            Some(slot) => read_open_slot(slot)?,
            // Without encryption: there is no key (a fresh one is only used if it gets encrypted).
            None if header.plain && header.password_slot.is_none() => crypto::random_key(),
            None => return Err(Error::Invalid("this vault has a password".into())),
        };
        Self::finish_unlock(root, header, master, access)
    }

    pub fn unlock_with_recovery(root: &Path, phrase: &str, access: Access) -> Result<Vault> {
        let header = header_to_open(root, access)?;
        let entropy = crypto::words_to_entropy(phrase)?;
        let salt = hex::decode(&header.recovery_slot.salt)
            .map_err(|_| Error::Corrupt("vault.json: salt".into()))?;
        let kek = crypto::derive_recovery_key(&entropy, &salt);
        let master = open_slot(
            &kek,
            &header.recovery_slot,
            &slot_aad("recovery", &header.vault_id),
        )?
        .ok_or(Error::WrongKey)?;
        Self::finish_unlock(root, header, master, access)
    }

    fn finish_unlock(
        root: &Path,
        header: VaultHeader,
        master: Key,
        access: Access,
    ) -> Result<Vault> {
        let take_over = access == Access::TakeOver;
        let access = if take_over { Access::ReadWrite } else { access };
        // New objects are plain while the vault is (or is becoming) one without encryption.
        let plain = match header.converting.as_deref() {
            Some("plain") => true,
            Some(_) => false,
            None => header.plain,
        };
        let packs = PackStore::new(root, access == Access::ReadWrite);
        packs.set_key(&master);
        let converting = Arc::new(AtomicBool::new(header.converting.is_some()));
        let mut v = Vault {
            root: root.to_path_buf(),
            header,
            master: LockedKey::new(master),
            access,
            packs: Arc::new(packs),
            _lock: None,
            db_damaged: AtomicBool::new(false),
            keep: Mutex::new(BackupKeep::USUAL),
            unkept: Mutex::new(None),
            free: |_| None,
            no_links: false,
            held: Default::default(),
            header_behind: AtomicBool::new(false),
            stored_now: Default::default(),
            write_plain: AtomicBool::new(plain),
            files: Default::default(),
            notes: Default::default(),
            apart: AtomicBool::new(has_own_folders(root)),
            converting,
        };
        if access == Access::ReadWrite {
            v.acquire_lock()?;
            if take_over && v.header.second_copy.is_some() {
                // What an update left half done: as the last whole state of the copy needs it.
                crate::second::settle(root, &v.master)?;
            }
            incoming::clear_leftovers(root);
            v.look_for_notes();
            v.tidy();
        }
        Ok(v)
    }

    /// Small things put right when a vault is opened for writing (nothing
    /// here may stop it from opening): the description of the format inside
    /// the vault is the one this build knows, and backup copies a crash left
    /// half made go (each is as big as the library).
    fn tidy(&self) {
        let _ = self.refresh_format_doc();
        if let Ok(rd) = fs::read_dir(self.root.join(BACKUP_DIR)) {
            for e in rd.flatten() {
                if e.file_name().to_str().is_some_and(|n| n.starts_with("meta-") && n.ends_with(".db.enc.part")) {
                    let _ = fs::remove_file(e.path());
                }
            }
        }
    }

    fn refresh_format_doc(&self) -> Result<()> {
        let doc = self.root.join(FORMAT_DOC_FILE);
        if fs::read(&doc).ok().as_deref() != Some(FORMAT_DOC.as_bytes()) {
            atomic_write(&doc, FORMAT_DOC.as_bytes())?;
        }
        Ok(())
    }

    /// Put a vault's header back from a copy kept elsewhere, after vault.json
    /// and its backup were lost. The password (or the 24 words) has to open
    /// the copy, and its key has to open this vault's library, so a copy that
    /// belongs to another vault is never written here. False: it doesn't fit
    /// this vault (nothing was changed).
    pub fn restore_header(root: &Path, header: &VaultHeader, key: &HeaderKey) -> Result<bool> {
        if !misses_header(root) {
            return Err(Error::AlreadyExists(root.to_path_buf()));
        }
        let (slot, kek, aad) = match key {
            HeaderKey::Password(pw) => {
                let Some(slot) = header.password_slot.as_ref() else { return Ok(false) };
                let salt = hex::decode(&slot.salt).map_err(|_| Error::Corrupt("vault.json: salt".into()))?;
                (slot, crypto::derive_password_key(pw, &salt, &header.kdf)?, slot_aad("password", &header.vault_id))
            }
            HeaderKey::Words(words) => {
                let slot = &header.recovery_slot;
                let salt = hex::decode(&slot.salt).map_err(|_| Error::Corrupt("vault.json: salt".into()))?;
                let entropy = crypto::words_to_entropy(words)?;
                (slot, crypto::derive_recovery_key(&entropy, &salt), slot_aad("recovery", &header.vault_id))
            }
        };
        let Some(master) = open_slot(&kek, slot, &aad)? else { return Ok(false) };
        // Opening the library's own header proves that this key belongs here.
        let mut files = vec![root.join(DB_FILE)];
        files.extend(list_backups(root)?.into_iter().rev());
        let fits = files.iter().any(|p| {
            File::open(p)
                .and_then(Slice::whole)
                .is_ok_and(|f| ObjectReader::open(f, &master, DB_OBJECT_ID, Some(ObjectKind::Database)).is_ok())
        });
        if !fits {
            return Ok(false);
        }
        let json = serde_json::to_vec_pretty(header)?;
        for name in [HEADER_FILE, HEADER_BACKUP_FILE] {
            let p = root.join(name);
            if p.is_file() {
                put_aside(&p)?;
            }
            atomic_write(&p, &json)?;
        }
        Ok(true)
    }

    fn acquire_lock(&mut self) -> Result<()> {
        self._lock = Some(lock_folder(&self.root)?);
        Ok(())
    }

    /// The vault is closed: let go of the lock file at once (so it can be
    /// opened again straight away, even while background work still holds a
    /// reference to this one) and refuse any further writes.
    pub fn release(&mut self) {
        self.access = Access::ReadOnly;
        // Before the lock: whoever opens the vault next finds no write under way.
        self.packs.close();
        self.close_notes();
        self._lock = None;
    }

    fn require_encrypted(&self) -> Result<()> {
        if self.header.plain || self.header.converting.is_some() {
            return Err(Error::Invalid("this vault isn't encrypted (or is being changed); it has no password".into()));
        }
        Ok(())
    }

    fn require_write(&self) -> Result<()> {
        match self.access {
            Access::ReadWrite | Access::TakeOver => Ok(()),
            Access::ReadOnly => Err(Error::Invalid("vault was opened read-only".into())),
        }
    }

    fn write_header(&self) -> Result<()> {
        let json = serde_json::to_vec_pretty(&self.header)?;
        atomic_write(&self.root.join(HEADER_FILE), &json)?;
        atomic_write(&self.root.join(HEADER_BACKUP_FILE), &json)?;
        Ok(())
    }

    /// Put a new header on the drive. Nothing here goes by it yet: the caller
    /// keeps it once it is there, so a change that failed never comes into
    /// effect later. It is written under another name and read back first. An
    /// error: the header on the drive is still the one from before.
    fn land_header(&self, new: &VaultHeader) -> Result<Landed> {
        let json = serde_json::to_vec_pretty(new)?;
        let path = self.root.join(HEADER_FILE);
        let tmp = tmp_path(&path);
        let ready = (|| -> Result<()> {
            let mut f = File::create(&tmp)?;
            f.write_all(&json)?;
            f.sync_all()?;
            drop(f);
            if fs::read(&tmp)? != json {
                return Err(Error::Corrupt("vault.json can't be written: something else comes back".into()));
            }
            Ok(())
        })();
        if let Err(e) = ready {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        if let Err(e) = rename_patiently(&tmp, &path) {
            // What is there now counts, whatever was answered.
            match fs::read(&path) {
                Ok(b) if b == json => {}
                Err(x) if x.kind() != std::io::ErrorKind::NotFound || !self.root.is_dir() => {
                    self.header_behind.store(true, Ordering::SeqCst);
                    return Ok(Landed::Unsure(e));
                }
                _ => {
                    let _ = fs::remove_file(&tmp);
                    return Err(e.into());
                }
            }
        }
        // Only the copy is missing: the change counts, and the copy follows with the next save.
        let copied = atomic_write(&self.root.join(HEADER_BACKUP_FILE), &json).is_ok();
        self.header_behind.store(!copied, Ordering::SeqCst);
        Ok(Landed::Yes)
    }

    /// Change the header: on the drive first, then here.
    fn change_header(&mut self, new: VaultHeader) -> Result<()> {
        match self.land_header(&new)? {
            Landed::Yes => {
                self.converting.store(new.converting.is_some(), Ordering::SeqCst);
                self.header = new;
                Ok(())
            }
            // (The next save writes the one from before again, should this one have arrived.)
            Landed::Unsure(e) => Err(Error::HeaderUnsure(e)),
        }
    }

    /// Remove what was put aside of this file (see [`put_aside`]).
    fn remove_damaged(&self, name: &str) -> Result<()> {
        for e in fs::read_dir(&self.root)? {
            let e = e?;
            if e.file_name().to_str().is_some_and(|n| n.strip_prefix(name).is_some_and(|rest| rest.starts_with(DAMAGED_SUFFIX))) {
                fs::remove_file(e.path())?;
            }
        }
        Ok(())
    }

    /// Before a save: this vault's folder is really the one here. A drive
    /// that was unplugged (or another one that got its letter) must not get a
    /// new folder with half a vault in it. A header lost while the vault is
    /// open is written again: this is the last moment anyone knows it.
    fn check_home(&self) -> Result<()> {
        match read_header(&self.root) {
            // (Its second copy has the same id, and may have got its drive letter.)
            Ok(h) if h.vault_id == self.header.vault_id && h.second_copy == self.header.second_copy => Ok(()),
            Ok(_) => Err(Error::Invalid("another vault is in this one's folder now".into())),
            Err(Error::Io(e)) if held_elsewhere(&e) => Ok(()), // by another program, for a moment
            Err(e @ Error::UnsupportedVersion(_)) => Err(e),
            Err(_) if self.root.join(DB_FILE).is_file() || self.packs.dir().is_dir() => self.write_header(),
            Err(_) => Err(Error::Io(std::io::Error::new(std::io::ErrorKind::NotFound, "the vault's folder isn't there any more"))),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn header(&self) -> &VaultHeader {
        &self.header
    }

    /// Re-wrap the master key under a new password. Instant: no media is
    /// re-encrypted. On a vault without a password this sets one (and the
    /// unprotected copy of the key is removed).
    pub fn change_password(&mut self, new_password: &str) -> Result<()> {
        self.require_write()?;
        self.require_encrypted()?;
        let mut h = self.header.clone();
        h.password_slot = Some(new_password_slot(&self.master, new_password, &h.kdf, &h.vault_id)?);
        let was_open = h.open_slot.take().is_some();
        if was_open && h.version >= NO_PASSWORD_VERSION {
            // Readable by older programs again.
            h.version = if self.is_first_version()? { 1 } else { PACKED_VERSION };
        }
        self.change_header(h)?;
        if was_open {
            // A damaged header that was put aside may hold the unprotected key too.
            let _ = self.remove_damaged(HEADER_FILE);
            let _ = self.remove_damaged(HEADER_BACKUP_FILE);
        }
        Ok(())
    }

    /// Remove the password: the master key is stored unencrypted in
    /// vault.json, so the vault opens without asking, for anyone who has the
    /// folder. Instant: only vault.json changes, no media is touched. The
    /// recovery key keeps working.
    pub fn turn_password_off(&mut self) -> Result<()> {
        self.require_write()?;
        self.require_encrypted()?;
        let mut h = self.header.clone();
        h.open_slot = Some(new_open_slot(&self.master));
        h.password_slot = None;
        h.version = h.version.max(NO_PASSWORD_VERSION);
        self.change_header(h)?;
        // The format description inside the vault explains the open slot (written at the next unlock too).
        let _ = self.refresh_format_doc();
        Ok(())
    }

    /// Replace the recovery key. The old 24 words stop working. The words are
    /// returned whenever the header they open may have reached the drive; in
    /// doubt ([`Vault::header_is_behind`]), the old ones are worth keeping too.
    pub fn reset_recovery(&mut self) -> Result<RecoveryPhrase> {
        self.require_write()?;
        self.require_encrypted()?;
        let (slot, phrase) = new_recovery_slot(&self.master, &self.header.vault_id);
        let mut h = self.header.clone();
        h.recovery_slot = slot;
        // (Not sure: kept here all the same, so the next save puts it there for certain.)
        self.land_header(&h)?;
        self.header = h;
        Ok(phrase)
    }

    /// What a second copy of this vault is made from, checked against and
    /// repaired from (second.rs). A long job keeps this instead of the vault
    /// itself, so nothing waits for it. Only what is in packs is copied: files
    /// that came from the phone just now go into one first
    /// ([`PackStore::take_in`]); one that can't doesn't keep the rest from
    /// being copied.
    pub fn second_source(&self) -> Result<crate::second::Source> {
        if self.header.plain || self.header.converting.is_some() {
            return Err(Error::Invalid("this vault isn't encrypted (or is being changed)".into()));
        }
        if self.is_first_version()? && self.has_loose_objects()? {
            return Err(Error::Invalid("some items are still stored one file each".into()));
        }
        Ok(crate::second::Source::new(&self.root, &self.header, &self.master, self.packs.clone()))
    }

    /// A second copy that was opened with [`Access::TakeOver`] is an ordinary
    /// vault from now on: its marks go, and the vault it was made from
    /// doesn't write to it any more.
    pub fn end_second_copy(&mut self) -> Result<()> {
        self.require_write()?;
        if self.header.second_copy.is_none() {
            return Ok(());
        }
        let mut h = self.header.clone();
        h.second_copy = None;
        self.change_header(h)?;
        crate::second::forget_marks(&self.root);
        Ok(())
    }

    /// vault.json (or its copy) couldn't be written the last time: the next
    /// save tries again, and until then it can't be told which one is there.
    pub fn header_is_behind(&self) -> bool {
        self.header_behind.load(Ordering::SeqCst)
    }

    // ---- objects ---------------------------------------------------------

    /// Where an object lived in format 1 (one file per object). Still read.
    pub fn object_path(&self, kind: ObjectKind, id: &ObjectId) -> PathBuf {
        own_file(&self.root, kind, id)
    }

    /// Encrypt everything read from `source` into a new object (appended to
    /// the newest pack). Returns its id, plaintext length and SHA-256.
    pub fn add_object(
        &self,
        kind: ObjectKind,
        mut source: impl Read,
    ) -> Result<(ObjectId, WrittenObject)> {
        self.require_write()?;
        let id = self.new_id();
        let plain = self.writes_plain();
        if plain && kind == ObjectKind::Media {
            return Ok((id, self.write_new_file(id, source)?));
        }
        let (written, _) = self.packs.append(kind, id, |w| {
            let mut ow = ObjectWriter::new(w, id, kind, DEFAULT_CHUNK_LOG2)?;
            ow.set_plain(plain);
            std::io::copy(&mut source, &mut ow)?;
            let (_, written) = ow.finish(&self.master)?;
            Ok(written)
        })?;
        Ok((id, written))
    }

    /// Store other bytes for an object the app made itself (a thumbnail or
    /// other derived data), under the id it has: the same thing in a smaller
    /// form. What was there before stays in its pack until space is reclaimed,
    /// and that only ever happens after the library saying where the new bytes
    /// are was saved. So until then, and after a crash, the old bytes are
    /// found; either copy is right, also for an older library that is put back.
    pub fn replace_object(&self, kind: ObjectKind, id: &ObjectId, bytes: &[u8]) -> Result<()> {
        self.require_write()?;
        if kind != ObjectKind::Thumbnail || !self.packs.contains(id) {
            return Err(Error::Invalid("only data the app made itself, in a pack, can be stored again".into()));
        }
        let plain = self.writes_plain();
        self.packs.append_again(kind, *id, |w| {
            let mut ow = ObjectWriter::new(w, *id, kind, DEFAULT_CHUNK_LOG2)?;
            ow.set_plain(plain);
            ow.skip_hash();
            ow.write_all(bytes)?;
            ow.finish(&self.master)?;
            Ok(())
        })?;
        Ok(())
    }

    /// An id for a new object, remembered as stored in this session.
    fn new_id(&self) -> ObjectId {
        let id = ObjectId::random();
        self.stored_now.lock().unwrap_or_else(|e| e.into_inner()).insert(id);
        id
    }

    /// Stored since the vault was opened: its row in the library may not be there yet.
    pub fn is_stored_now(&self, id: &ObjectId) -> bool {
        self.stored_now.lock().unwrap_or_else(|e| e.into_inner()).contains(id)
    }

    /// These have had their row: without one, they are files without an item like any other.
    pub fn not_on_their_way(&self, ids: impl IntoIterator<Item = ObjectId>) {
        let mut on_the_way = self.stored_now.lock().unwrap_or_else(|e| e.into_inner());
        for id in ids {
            on_the_way.remove(&id);
        }
    }

    /// Whether the original is where the library says it is (cheap: nothing
    /// is read; `sizes` from [`PackStore::sizes`]).
    pub fn has_original(&self, id: &ObjectId, sizes: &pack::PackSizes) -> bool {
        self.packs.in_place(id, sizes) || self.media_file(id).is_some() || self.object_path(ObjectKind::Media, id).is_file()
    }

    // ---- without encryption ------------------------------------------------

    /// New objects are written without encryption (media as ordinary files).
    pub fn writes_plain(&self) -> bool {
        self.write_plain.load(Ordering::SeqCst)
    }

    /// Ordinary media files may exist (a vault without encryption, or one being changed).
    fn any_plain(&self) -> bool {
        self.header.plain || self.header.converting.is_some()
    }

    /// `Files/` of this vault.
    pub fn files_dir(&self) -> PathBuf {
        self.root.join(FILES_DIR)
    }

    /// Where a new media file waits (named by its id) until the app puts it in its folder.
    pub fn new_file_path(&self, id: &ObjectId) -> PathBuf {
        self.files_dir().join(NEW_FILES_DIR).join(id.to_hex())
    }

    fn rel_path(&self, rel: &str) -> PathBuf {
        let mut p = self.files_dir();
        for part in rel.split('/').filter(|x| !x.is_empty() && *x != "." && *x != "..") {
            p.push(part);
        }
        p
    }

    /// The ordinary file holding this media object, if there is one.
    pub fn media_file(&self, id: &ObjectId) -> Option<PathBuf> {
        if !self.any_plain() {
            return None;
        }
        let known = self.files.read().unwrap_or_else(|e| e.into_inner()).get(id).cloned();
        if let Some(f) = known {
            // Where it was first: while a move is pending, the new place may hold something else.
            for rel in f.prev.into_iter().chain(std::iter::once(f.path)) {
                let p = self.rel_path(&rel);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
        let p = self.new_file_path(id);
        p.is_file().then_some(p)
    }

    /// Where the database says the ordinary media files are (after unlocking, and after changes).
    pub fn set_media_files(&self, entries: impl IntoIterator<Item = (ObjectId, PlainFile)>) {
        let mut m = self.files.write().unwrap_or_else(|e| e.into_inner());
        m.clear();
        m.extend(entries);
    }

    /// Record one media file's place (`None`: forget it).
    pub fn set_media_file(&self, id: ObjectId, f: Option<PlainFile>) {
        let mut m = self.files.write().unwrap_or_else(|e| e.into_inner());
        match f {
            Some(f) => {
                m.insert(id, f);
            }
            None => {
                m.remove(&id);
            }
        }
    }

    /// Move a media file to `Files/<rel>` (folders made as needed). Nothing
    /// happens if it's already there. The file must exist.
    pub fn move_media_file(&self, id: &ObjectId, rel: &str) -> Result<()> {
        self.require_write()?;
        let to = self.rel_path(rel);
        let from = self.media_file(id).ok_or_else(|| Error::NotFound(format!("file of {id}")))?;
        if from == to {
            return Ok(());
        }
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        let same_but_case = from.to_string_lossy().to_lowercase() == to.to_string_lossy().to_lowercase();
        if same_but_case {
            // Only the case changes (Windows sees the same name): via a temporary name.
            let tmp = from.with_extension(format!("{}.mvtmp", id.to_hex()));
            fs::rename(&from, &tmp)?;
            fs::rename(&tmp, &to)?;
            return Ok(());
        }
        if to.exists() {
            return Err(Error::AlreadyExists(to));
        }
        fs::rename(&from, &to)?;
        // Folders left empty by the move go (never Files/ itself).
        let base = self.files_dir();
        let mut dir = from.parent().map(Path::to_path_buf);
        while let Some(d) = dir {
            if d == base || !d.starts_with(&base) || fs::remove_dir(&d).is_err() {
                break;
            }
            dir = d.parent().map(Path::to_path_buf);
        }
        Ok(())
    }

    /// Media objects kept as ordinary files (known to the database or waiting in `.new`).
    pub fn media_file_ids(&self) -> Vec<ObjectId> {
        if !self.any_plain() {
            return Vec::new();
        }
        let mut out: Vec<ObjectId> = self.files.read().unwrap_or_else(|e| e.into_inner()).keys().copied().collect();
        if let Ok(rd) = fs::read_dir(self.files_dir().join(NEW_FILES_DIR)) {
            for e in rd.flatten() {
                if let Some(id) = e.file_name().to_str().and_then(|n| ObjectId::from_hex(n).ok()) {
                    out.push(id);
                }
            }
        }
        out.sort();
        out.dedup();
        out.retain(|id| self.media_file(id).is_some());
        out
    }

    /// Write an ordinary media file (`Files/.new/<id>`), safely (complete or not there at all).
    fn write_new_file(&self, id: ObjectId, mut source: impl Read) -> Result<WrittenObject> {
        use sha2::Digest;
        let path = self.new_file_path(&id);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = tmp_path(&path);
        let result = (|| -> Result<WrittenObject> {
            let mut f = File::create(&tmp)?;
            let mut h = sha2::Sha256::new();
            let mut buf = vec![0u8; 1 << 20];
            let mut total = 0u64;
            loop {
                let n = source.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                h.update(&buf[..n]);
                f.write_all(&buf[..n])?;
                total += n as u64;
            }
            f.sync_all()?;
            Ok(WrittenObject { plaintext_len: total, sha256_hex: hex::encode(h.finalize()) })
        })();
        match result {
            Ok(w) => {
                fs::rename(&tmp, &path)?;
                Ok(w)
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                Err(e)
            }
        }
    }

    // ---- changing between encrypted and not encrypted ----------------------

    /// "plain" or "encrypted" while the vault is being changed to that.
    pub fn conversion(&self) -> Option<&str> {
        self.header.converting.as_deref()
    }

    /// Whether [`Vault::conversion`] says anything, for those who can't ask
    /// the vault itself: work that is writing to a pack mustn't wait for the
    /// vault, because whoever has the vault may be waiting for that pack.
    pub fn converting_flag(&self) -> Arc<AtomicBool> {
        self.converting.clone()
    }

    /// Start removing the encryption: from now on everything new is written
    /// plain. Then [`Vault::conversion_todo`] / [`Vault::convert_one`] for
    /// everything (saving the database in between), then [`Vault::finish_conversion`].
    /// The password and recovery key keep working until it's finished.
    pub fn begin_plain(&mut self) -> Result<()> {
        self.require_write()?;
        if self.header.is_plain() {
            return Err(Error::Invalid("this vault isn't encrypted".into()));
        }
        fs::create_dir_all(self.files_dir())?;
        // Written first: only once it's on disk do new objects change format.
        let mut h = self.header.clone();
        h.converting = Some("plain".into());
        h.version = PLAIN_VERSION;
        self.change_header(h)?;
        self.write_plain.store(true, Ordering::SeqCst);
        Ok(())
    }

    /// Start encrypting a vault without encryption: with a password, or none
    /// (then it opens without asking, like a vault without a password). The
    /// returned recovery key must be shown once. Then the same steps as
    /// [`Vault::begin_plain`].
    pub fn begin_encrypted(&mut self, password: Option<&str>) -> Result<RecoveryPhrase> {
        self.require_write()?;
        if !self.header.plain {
            return Err(Error::Invalid("this vault is already encrypted".into()));
        }
        let (password_slot, open_slot) = match password {
            Some(pw) => (Some(new_password_slot(&self.master, pw, &self.header.kdf, &self.header.vault_id)?), None),
            None => (None, Some(new_open_slot(&self.master))),
        };
        let (recovery_slot, phrase) = new_recovery_slot(&self.master, &self.header.vault_id);
        // Written first (with the key slots): only once it's on disk is anything encrypted with this key.
        let mut h = self.header.clone();
        h.password_slot = password_slot;
        h.open_slot = open_slot;
        h.recovery_slot = recovery_slot;
        h.converting = Some("encrypted".into());
        h.version = PLAIN_VERSION;
        self.change_header(h)?;
        self.write_plain.store(false, Ordering::SeqCst);
        Ok(phrase)
    }

    /// Removing the encryption is given up: everything is encrypted again,
    /// and the password and recovery key stay as they are. Then the same steps
    /// as [`Vault::begin_plain`].
    pub fn back_to_encrypted(&mut self) -> Result<()> {
        self.require_write()?;
        if self.header.plain || self.conversion() != Some("plain") {
            return Err(Error::Invalid("this vault's encryption isn't being removed".into()));
        }
        let mut h = self.header.clone();
        h.converting = Some("encrypted".into());
        self.change_header(h)?;
        self.write_plain.store(false, Ordering::SeqCst);
        Ok(())
    }

    /// What still has to be changed (encrypted or not) for the conversion
    /// under way: media and thumbnail objects, in no particular order.
    pub fn conversion_todo(&self) -> Result<Vec<(ObjectKind, ObjectId)>> {
        let Some(to) = self.header.converting.clone() else { return Ok(Vec::new()) };
        let to_plain = to == "plain";
        let mut out = Vec::new();
        let files: std::collections::HashSet<ObjectId> = self.media_file_ids().into_iter().collect();
        if to_plain {
            for id in self.stored_ids(ObjectKind::Media)? {
                if !files.contains(&id) {
                    out.push((ObjectKind::Media, id));
                }
            }
        } else {
            out.extend(files.iter().map(|id| (ObjectKind::Media, *id)));
        }
        for id in self.stored_ids(ObjectKind::Thumbnail)? {
            // (One that can't be opened is on the list too: whoever converts finds out why.)
            if self.open_stored(ObjectKind::Thumbnail, &id).map_or(true, |r| r.is_plain() != to_plain) {
                out.push((ObjectKind::Thumbnail, id));
            }
        }
        // In the order they are stored, so the packs empty one after another
        // (each can then go at once instead of the whole vault's space being needed twice).
        out.sort_by_key(|(k, id)| self.packs.location(id).map(|l| (0, l.kind as u8, l.pack, l.offset)).unwrap_or((1, *k as u8, 0, 0)));
        Ok(out)
    }

    /// Change one object to the conversion's target (same id). A file to
    /// remove once the database (with the new pack index) is saved is returned.
    pub fn convert_one(&self, kind: ObjectKind, id: &ObjectId) -> Result<Converted> {
        self.require_write()?;
        let Some(to) = self.header.converting.clone() else { return Ok(Converted::default()) };
        let to_plain = to == "plain";
        let loose = self.object_path(kind, id);
        let loose = loose.is_file().then_some(loose);
        if kind == ObjectKind::Media && to_plain {
            if self.media_file(id).is_some() {
                return Ok(Converted::default());
            }
            let r = self.open_stored(kind, id)?;
            let written = self.write_new_file(*id, r)?;
            // The encrypted one goes: the drive has to have this one as it was written.
            let path = self.new_file_path(id);
            if !DriveFile::open(&path).and_then(sha256_of).is_ok_and(|(sum, _)| sum == written.sha256_hex) {
                let _ = fs::remove_file(&path);
                return Err(drive::not_as_written().into());
            }
            self.packs.remove(id);
            return Ok(Converted { remove_after_save: loose, sha256: None });
        }
        if kind == ObjectKind::Media {
            let Some(file) = self.media_file(id) else { return Ok(Converted::default()) };
            let src = File::open(&file)?;
            let (written, _) = self.packs.append(kind, *id, |w| {
                let mut ow = ObjectWriter::new(w, *id, kind, DEFAULT_CHUNK_LOG2)?;
                std::io::copy(&mut std::io::BufReader::with_capacity(1 << 20, src), &mut ow)?;
                Ok(ow.finish(&self.master)?.1)
            })?;
            return Ok(Converted { remove_after_save: Some(file), sha256: Some(written.sha256_hex) });
        }
        // Thumbnails, maps…: read and stored again in the packs, the other way.
        let data = {
            let mut r = self.open_stored(kind, id)?;
            if r.is_plain() == to_plain && loose.is_none() {
                return Ok(Converted::default());
            }
            let mut b = Zeroizing::new(Vec::with_capacity(r.len() as usize));
            r.read_to_end(&mut b)?;
            b
        };
        self.packs.append(kind, *id, |w| {
            let mut ow = ObjectWriter::new(w, *id, kind, DEFAULT_CHUNK_LOG2)?;
            ow.set_plain(to_plain);
            ow.write_all(&data)?;
            ow.finish(&self.master)?;
            Ok(())
        })?;
        Ok(Converted { remove_after_save: loose, sha256: None })
    }

    /// Before the ordinary `file` of a media object that was just encrypted is
    /// removed (after the save, so it was written out): what was stored is
    /// read back from the drive, and has to be that file (`sha256`, from
    /// [`Converted`]). `known`: the checksum the library has for it. When that
    /// is another one, the file is read once more, to be sure it was read right.
    pub fn check_converted(&self, id: &ObjectId, file: &Path, sha256: &str, known: Option<&str>) -> Result<()> {
        let at = self.packs.location(id).ok_or_else(|| Error::NotFound(format!("{id}")))?;
        let mut stored = DriveFile::open(&self.packs.path(at.kind, at.pack))?;
        stored.part(at.offset, at.len);
        let back = ObjectReader::open(stored, &self.master, *id, Some(ObjectKind::Media))
            .and_then(|r| sha256_of(r).map_err(damaged_or_unreadable));
        let good = match back {
            Ok((sum, _)) => sum == sha256,
            Err(Error::Io(e)) => return Err(e.into()),
            Err(_) => false,
        };
        if good && (known == Some(sha256) || DriveFile::open(file).and_then(sha256_of)?.0 == sha256) {
            return Ok(());
        }
        Err(drive::not_as_written().into())
    }

    /// Remove a file left by [`Vault::convert_one`] (only after the database was saved).
    pub fn remove_converted(&self, path: &Path) -> Result<()> {
        self.require_write()?;
        self.remove_media_file(path, Instant::now() + PATIENCE)
    }

    fn remove_media_file(&self, path: &Path, until: Instant) -> Result<()> {
        remove_patiently(path, until)?;
        let base = self.files_dir();
        let mut dir = path.parent().map(Path::to_path_buf);
        while let Some(d) = dir {
            if d == base || !d.starts_with(&base) || fs::remove_dir(&d).is_err() {
                break;
            }
            dir = d.parent().map(Path::to_path_buf);
        }
        Ok(())
    }

    /// Everything is converted (and the database saved, and the old copies'
    /// space reclaimed): the vault is now plain or encrypted for good. Old
    /// database backups (made the other way) are removed.
    pub fn finish_conversion(&mut self) -> Result<Vec<PathBuf>> {
        self.require_write()?;
        let Some(to) = self.header.converting.clone() else { return Ok(Vec::new()) };
        // Old database copies (made the other way) go first.
        for b in self.db_backups()? {
            fs::remove_file(&b)?;
        }
        let mut left = Vec::new();
        if to == "encrypted" {
            // …and a damaged one that was put aside: in a vault without encryption it can be read by anyone.
            self.remove_damaged(DB_FILE)?;
            // Nothing of ours may stay unencrypted: half-written files and files waiting in .new go;
            // anything else in Files/ isn't the vault's (it's left, and reported).
            fn walk(d: &Path, out: &mut Vec<PathBuf>) {
                if let Ok(rd) = fs::read_dir(d) {
                    for e in rd.flatten() {
                        let p = e.path();
                        if p.is_dir() {
                            walk(&p, out);
                            let _ = fs::remove_dir(&p);
                        } else {
                            out.push(p);
                        }
                    }
                }
            }
            let mut all = Vec::new();
            walk(&self.files_dir(), &mut all);
            for p in all {
                let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if name.ends_with(".tmp") || name.ends_with(".mvtmp") {
                    fs::remove_file(&p)?; // half-written: never a whole file
                } else if p.starts_with(self.files_dir().join(NEW_FILES_DIR)) && ObjectId::from_hex(name).is_ok() {
                    // A media file not encrypted yet: never thrown away.
                    return Err(Error::Invalid("a file still has to be encrypted".into()));
                } else {
                    left.push(p);
                }
            }
        }
        let mut h = self.header.clone();
        h.converting = None;
        if to == "plain" {
            h.plain = true;
            h.password_slot = None;
            h.open_slot = None;
            h.recovery_slot = KeySlot::empty();
            h.version = PLAIN_VERSION;
        } else {
            h.plain = false;
            h.version = if h.open_slot.is_some() { NO_PASSWORD_VERSION } else { PACKED_VERSION };
        }
        self.change_header(h)?;
        if to != "plain" {
            self.files.write().unwrap_or_else(|e| e.into_inner()).clear();
            let _ = fs::remove_dir(self.files_dir().join(NEW_FILES_DIR));
            let _ = fs::remove_dir(self.files_dir());
        }
        let _ = self.refresh_format_doc();
        Ok(left)
    }

    /// Ids stored as objects (packed or loose), not ordinary files.
    fn stored_ids(&self, kind: ObjectKind) -> Result<Vec<ObjectId>> {
        let mut out = self.packs.ids(kind);
        out.extend(self.loose_objects(kind)?);
        out.sort();
        out.dedup();
        Ok(out)
    }

    /// An object as stored in the packs (or a loose file), never an ordinary media file.
    fn open_stored(&self, kind: ObjectKind, id: &ObjectId) -> Result<ObjectReader<Slice>> {
        let s = self.open_raw(kind, id)?;
        ObjectReader::open_with(s, &self.master, *id, Some(kind), self.any_plain())
    }

    /// Encrypt everything read from `source` into memory, on one core
    /// (for importing several files at once: each is encrypted on its own
    /// thread, then stored in order with [`Vault::add_encrypted`]). Reads
    /// the source once; the SHA-256 is computed on the way.
    /// `size_hint`: the expected plaintext length (room is made for it once).
    pub fn encrypt_to_memory(&self, kind: ObjectKind, mut source: impl Read, size_hint: u64) -> Result<Encrypted> {
        self.require_write()?;
        if kind == ObjectKind::Database {
            return Err(Error::Invalid("the database is not stored in packs".into()));
        }
        let id = self.new_id();
        let plain = self.writes_plain();
        if plain && kind == ObjectKind::Media {
            use sha2::Digest;
            let mut bytes = Vec::with_capacity(size_hint.min(1 << 30) as usize);
            source.read_to_end(&mut bytes)?;
            let written = WrittenObject { plaintext_len: bytes.len() as u64, sha256_hex: hex::encode(sha2::Sha256::digest(&bytes)) };
            return Ok(Encrypted { id, kind, bytes, written, raw: true });
        }
        let chunks = size_hint.div_ceil(1 << DEFAULT_CHUNK_LOG2).max(1);
        let room = size_hint.saturating_add(crate::stream::HEADER_LEN + chunks.saturating_mul(crate::crypto::TAG_LEN as u64)).min(1 << 30) as usize;
        let mut ow = ObjectWriter::new(std::io::Cursor::new(Vec::with_capacity(room)), id, kind, DEFAULT_CHUNK_LOG2)?;
        ow.set_threads(1);
        ow.set_plain(plain);
        std::io::copy(&mut source, &mut ow)?;
        let (cur, written) = ow.finish(&self.master)?;
        Ok(Encrypted { id, kind, bytes: cur.into_inner(), written, raw: false })
    }

    /// Store an object made by [`Vault::encrypt_to_memory`] (appended to the newest pack).
    pub fn add_encrypted(&self, e: &Encrypted) -> Result<()> {
        self.require_write()?;
        if e.raw {
            self.write_new_file(e.id, &e.bytes[..])?;
            return Ok(());
        }
        self.packs.append(e.kind, e.id, |w| {
            w.write_all(&e.bytes)?;
            Ok(())
        })?;
        Ok(())
    }

    /// Write the library file: complete under another name first, then in place of the old one.
    fn write_db_file(&self, sqlite_bytes: &[u8]) -> Result<()> {
        let path = self.root.join(DB_FILE);
        let tmp = tmp_path(&path);
        let result = (|| -> Result<()> {
            let file = File::create(&tmp)?;
            let mut w = ObjectWriter::new(file, DB_OBJECT_ID, ObjectKind::Database, DEFAULT_CHUNK_LOG2)?;
            w.set_plain(self.writes_plain());
            w.skip_hash();
            w.write_all(sqlite_bytes)?;
            let (file, _) = w.finish(&self.master)?;
            file.sync_all()?;
            drop(file);
            rename_patiently(&tmp, &path)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }

    /// Whether a file of its own is looked for first: the index has no other
    /// place (a look through every pack is the last resort), or it may be in
    /// both, and then only the file is known to have reached the drive.
    fn own_file_first(&self, id: &ObjectId) -> bool {
        self.apart.load(Ordering::SeqCst) || !self.packs.contains(id)
    }

    fn open_raw(&self, kind: ObjectKind, id: &ObjectId) -> Result<Slice> {
        if self.own_file_first(id) {
            match File::open(self.object_path(kind, id)) {
                Ok(f) => return Ok(Slice::whole(f)?),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound || self.packs.contains(id) => {}
                Err(e) => return Err(e.into()),
            }
        }
        self.packs.open(kind, id)?.ok_or_else(|| Error::NotFound(format!("{kind:?} {id}")))
    }

    /// Open an object for random-access reading.
    pub fn open_object(&self, kind: ObjectKind, id: &ObjectId) -> Result<ObjectReader<Slice>> {
        if kind == ObjectKind::Media
            && let Some(p) = self.media_file(id)
        {
            let f = File::open(&p)?;
            let len = f.metadata()?.len();
            return Ok(ObjectReader::raw(Slice::whole(f)?, len, kind));
        }
        self.open_stored(kind, id)
    }

    /// Decrypt a whole object into memory (fine for thumbnails and images).
    pub fn read_object(&self, kind: ObjectKind, id: &ObjectId) -> Result<Zeroizing<Vec<u8>>> {
        let mut r = self.open_object(kind, id)?;
        let mut out = Zeroizing::new(Vec::with_capacity(r.len() as usize));
        r.read_to_end(&mut out)?;
        Ok(out)
    }

    /// Forget an object. Its space inside a pack is freed by [`Vault::compact`].
    pub fn delete_object(&self, kind: ObjectKind, id: &ObjectId) -> Result<()> {
        self.require_write()?;
        let own = self.remove_own_file(kind, id, Instant::now() + PATIENCE);
        self.packs.remove(id);
        own
    }

    /// After a save of a library that lists neither these objects nor their
    /// place any more (see `known_packs` for the order): the vault forgets
    /// them as well. Nothing about it is left to save. Returned are those with
    /// a file of their own that couldn't be deleted (another program has it
    /// open): ask again for them, or they turn up as files without an item.
    #[must_use]
    pub fn forget_saved(&self, gone: &[(ObjectKind, ObjectId)]) -> Vec<(ObjectKind, ObjectId)> {
        if self.require_write().is_err() {
            return Vec::new();
        }
        let until = Instant::now() + PATIENCE;
        let left = gone.iter().filter(|(kind, id)| self.remove_own_file(*kind, id, until).is_err()).copied().collect();
        self.packs.forget_saved(&gone.iter().map(|(_, id)| *id).collect());
        left
    }

    /// The file of an object that has one of its own (a vault without
    /// encryption, or one from before the packs).
    fn remove_own_file(&self, kind: ObjectKind, id: &ObjectId, until: Instant) -> Result<()> {
        if kind == ObjectKind::Media
            && let Some(p) = self.media_file(id)
        {
            self.remove_media_file(&p, until)?;
            self.set_media_file(*id, None);
        }
        Ok(remove_patiently(&self.object_path(kind, id), until)?)
    }

    /// Check every byte of an object decrypts and authenticates.
    pub fn verify_object(&self, kind: ObjectKind, id: &ObjectId) -> Result<()> {
        self.open_object(kind, id)?.verify_all()
    }

    /// Object ids stored as separate files (format 1).
    pub fn loose_objects(&self, kind: ObjectKind) -> Result<Vec<ObjectId>> {
        let dir = match kind {
            ObjectKind::Media => MEDIA_DIR,
            ObjectKind::Thumbnail => THUMB_DIR,
            ObjectKind::Database => return Ok(vec![]),
        };
        let mut out = Vec::new();
        let base = self.root.join(dir);
        if !base.exists() {
            return Ok(out);
        }
        for sub in fs::read_dir(base)? {
            let sub = sub?;
            if !sub.file_type()?.is_dir() {
                continue;
            }
            for f in fs::read_dir(sub.path())? {
                let name = f?.file_name();
                let name = name.to_string_lossy();
                if let Some(stem) = name.strip_suffix(".bin")
                    && let Ok(id) = ObjectId::from_hex(stem)
                {
                    out.push(id);
                }
            }
        }
        out.sort();
        Ok(out)
    }

    /// All object ids of a kind (packed and loose).
    pub fn list_objects(&self, kind: ObjectKind) -> Result<Vec<ObjectId>> {
        if kind == ObjectKind::Database {
            return Ok(vec![DB_OBJECT_ID]);
        }
        let mut out = self.packs.ids(kind);
        out.extend(self.loose_objects(kind)?);
        if kind == ObjectKind::Media {
            out.extend(self.media_file_ids());
        }
        out.sort();
        out.dedup();
        Ok(out)
    }

    // ---- packs -------------------------------------------------------------

    /// The pack files. A long job keeps this instead of the vault itself, so
    /// nothing waits for it (it can't write any more once the vault is let go).
    pub fn packs(&self) -> Arc<PackStore> {
        self.packs.clone()
    }

    /// After unlocking: where everything is, read from the library, and a
    /// quick check that library and pack files fit together. When they don't
    /// (`needs_mending`), [`PackStore::mend`] puts it right. `older`: this
    /// library is known not to be the newest one (a backup is put back).
    pub fn adopt_library(&self, conn: &crate::db::Connection, older: bool) -> Result<IndexCheck> {
        self.packs.load_index(crate::db::load_index(conn)?);
        self.set_media_files(crate::db::load_plain_files(conn)?);
        self.hold_backups(known::held_backups(conn));
        let seen = known::load(conn);
        let noted = seen.is_some();
        let check = self.packs.check_index(seen, older || self.fell_back() || self.behind_backups())?;
        if check.needs_mending && !noted {
            // Should the app close before that is done, the next one still has to do it.
            known::store(conn, &KnownPacks::default())?;
        }
        Ok(check)
    }

    /// A backup was used when the library was loaded.
    pub fn fell_back(&self) -> bool {
        self.db_damaged.load(Ordering::SeqCst)
    }

    /// The library file is older than one of its own backups: someone put an
    /// old copy of it back. (A backup keeps the time its content was saved.
    /// One from the future was made while the clock was wrong: it says nothing.)
    fn behind_backups(&self) -> bool {
        let Some(own) = written_ms(&self.root.join(DB_FILE)) else { return false };
        let now = now_millis() as u64;
        let newest = self.db_backups().ok().and_then(|l| l.iter().filter_map(|p| written_ms(p)).filter(|ms| !is_ahead(*ms, now)).max());
        newest.is_some_and(|b| b > own.saturating_add(120_000))
    }

    /// How far the packs go, to note in the library with each save
    /// (`known::store`). Ask before [`Vault::drain_index_changes`].
    pub fn known_packs(&self) -> Option<KnownPacks> {
        self.packs.known_packs()
    }

    /// Set the pack index, read from the database after unlocking.
    pub fn load_index(&self, entries: impl IntoIterator<Item = (ObjectId, Location)>) {
        self.packs.load_index(entries)
    }

    /// Index changes to write into the database before it is saved.
    pub fn drain_index_changes(&self) -> Vec<IndexChange> {
        self.packs.drain_changes()
    }

    /// Put index changes back after a failed save.
    pub fn restore_index_changes(&self, c: Vec<IndexChange>) {
        self.packs.restore_changes(c)
    }

    /// The file and byte range holding an object (for tools and tests).
    pub fn object_location(&self, kind: ObjectKind, id: &ObjectId) -> Option<(PathBuf, u64, u64)> {
        if kind == ObjectKind::Media
            && let Some(p) = self.media_file(id)
        {
            let len = fs::metadata(&p).ok()?.len();
            return Some((p, 0, len));
        }
        if self.own_file_first(id) {
            let p = self.object_path(kind, id);
            if let Ok(m) = fs::metadata(&p) {
                return Some((p, 0, m.len()));
            }
        }
        self.packs.open(kind, id).ok().flatten()?;
        let l = self.packs.location(id)?;
        Some((self.packs.path(l.kind, l.pack), l.offset, l.len))
    }

    pub fn is_packed(&self, id: &ObjectId) -> bool {
        self.packs.contains(id)
    }

    /// This vault was made by the first version of the app and still keeps
    /// every object in a file of its own (it says version 3 when its password
    /// was turned off, but then its thumbnails are files too). In any other,
    /// such a file came from the phone just now and is about to go into a pack.
    pub fn is_first_version(&self) -> Result<bool> {
        Ok(self.header.version < 2 || !self.loose_objects(ObjectKind::Thumbnail)?.is_empty())
    }

    /// Objects that are a file of their own, and that file. `packed`: those
    /// that are in a pack as well, or else those that aren't.
    pub fn own_files(&self, packed: bool) -> Result<Vec<(ObjectKind, ObjectId, PathBuf)>> {
        let mut out = Vec::new();
        for kind in [ObjectKind::Media, ObjectKind::Thumbnail] {
            let ids = self.loose_objects(kind)?.into_iter().filter(|id| self.packs.contains(id) == packed);
            out.extend(ids.map(|id| (kind, id, self.object_path(kind, &id))));
        }
        Ok(out)
    }

    /// True if objects are still stored one file each (format 1).
    pub fn has_loose_objects(&self) -> Result<bool> {
        Ok(!self.loose_objects(ObjectKind::Media)?.is_empty()
            || !self.loose_objects(ObjectKind::Thumbnail)?.is_empty())
    }

    /// Step 1 of converting a format-1 vault: copy every loose object into
    /// packs (unchanged, still encrypted). `progress(done, total)`.
    /// Then save the database, then call [`Vault::remove_packed_loose_files`].
    pub fn pack_loose_objects(&self, mut progress: impl FnMut(usize, usize)) -> Result<usize> {
        let todo = self.own_files(false)?;
        for (i, (kind, id, _)) in todo.iter().enumerate() {
            self.pack_loose_object(*kind, id, &|| false)?;
            progress(i + 1, todo.len());
        }
        Ok(todo.len())
    }

    /// Copy one object that is a file of its own into a pack (see
    /// [`PackStore::take_in`]). The file stays until
    /// [`Vault::drop_packed_loose`]. False: stopped; only the file counts then.
    pub fn pack_loose_object(&self, kind: ObjectKind, id: &ObjectId, stop: &dyn Fn() -> bool) -> Result<bool> {
        Ok(self.packs.take_in(kind, *id, &self.object_path(kind, id), stop)?.is_some())
    }

    /// Whether this original is a file of its own at the moment (it came from
    /// the phone while the pack was busy, see [`Vault::add_received`]).
    pub fn is_apart(&self, id: &ObjectId) -> bool {
        self.object_path(ObjectKind::Media, id).is_file()
    }

    /// Step 2: delete loose files whose packed copy exists (after the database
    /// recording the packed locations has been saved). Marks the vault as format 2.
    pub fn remove_packed_loose_files(&mut self) -> Result<usize> {
        let removed = self.drop_packed_loose()?;
        self.mark_packed()?;
        Ok(removed)
    }

    /// Nothing of a vault from the first version is a file of its own any more: it is format 2.
    pub fn mark_packed(&mut self) -> Result<()> {
        if self.header.version < 2 && !self.has_loose_objects()? {
            let mut h = self.header.clone();
            h.version = 2;
            self.change_header(h)?;
        }
        Ok(())
    }

    /// Delete the files whose copy in a pack the saved library knows, and the
    /// drive gives back whole (see [`PackStore::drop_files`]).
    pub fn drop_packed_loose(&self) -> Result<usize> {
        self.require_write()?;
        let out = self.packs.drop_files(&self.own_files(true)?, &|| false);
        self.clear_own_folders();
        Ok(out.removed)
    }

    /// The folders of objects with a file of their own go when they are empty.
    pub fn clear_own_folders(&self) {
        // (First: one that is stored right now says it again.)
        self.apart.store(false, Ordering::SeqCst);
        for name in [MEDIA_DIR, THUMB_DIR] {
            let dir = self.root.join(name);
            if let Ok(rd) = fs::read_dir(&dir) {
                for sub in rd.flatten() {
                    let _ = fs::remove_dir(sub.path()); // only removes empty folders
                }
            }
            let _ = fs::remove_dir(&dir);
        }
        if has_own_folders(&self.root) {
            self.apart.store(true, Ordering::SeqCst);
        }
    }

    /// The master key, for tests that build old-format files.
    #[doc(hidden)]
    pub fn test_master(&self) -> &Key {
        &self.master
    }

    /// Smaller packs, for tests.
    #[doc(hidden)]
    pub fn set_pack_limit(&mut self, bytes: u64) {
        self.packs.set_limit(bytes)
    }

    pub fn pack_usage(&self) -> Result<Vec<PackUsage>> {
        self.packs.usage()
    }

    /// Step 1 of reclaiming space: copy live objects out of packs where at
    /// least `min_waste` (0..1) is unused. Save the database, then call
    /// [`Vault::finish_compact`].
    pub fn compact(&self, min_waste: f64) -> Result<CompactPlan> {
        self.compact_until(min_waste, &|| false)
    }

    /// Like [`Vault::compact`], stopping early when `stop` says so (only
    /// packs copied completely are retired).
    pub fn compact_until(&self, min_waste: f64, stop: &dyn Fn() -> bool) -> Result<CompactPlan> {
        self.require_write()?;
        self.packs.compact_until(min_waste, stop)
    }

    /// Returns the retired packs that couldn't be deleted (left for next time).
    pub fn finish_compact(&self, plan: &CompactPlan) -> Result<Vec<std::path::PathBuf>> {
        self.require_write()?;
        self.packs.delete_retired(plan)
    }

    /// Like [`Vault::compact_until`], copying at most `room` bytes (see
    /// `PackStore::compact_batch`).
    pub fn compact_batch(&self, min_waste: f64, room: u64, stop: &dyn Fn() -> bool) -> Result<CompactPlan> {
        self.require_write()?;
        self.packs.compact_batch(min_waste, room, stop)
    }

    /// Find every object by reading the packs (when the index can't be trusted).
    pub fn rescan_packs(&self) -> Result<usize> {
        let map = self.packs.scan_all()?;
        let n = map.len();
        self.packs.load_index(map);
        Ok(n)
    }

    // ---- database ----------------------------------------------------------

    /// Save the (serialized SQLite) database. The previous version is kept in
    /// meta-backups/ (see [`backups_to_drop`] for how long).
    pub fn save_db(&self, sqlite_bytes: &[u8]) -> Result<()> {
        self.save_db_spaced(sqlite_bytes, Duration::ZERO)
    }

    /// Like [`Vault::save_db`], but a backup copy is only made when the newest
    /// one is older than `min_gap` (the app saves after every change, and ten
    /// backups a few seconds apart would be little use).
    pub fn save_db_spaced(&self, sqlite_bytes: &[u8], min_gap: Duration) -> Result<()> {
        self.save_db_with(sqlite_bytes, Some(min_gap)).map(|_| ())
    }

    /// What comes before every save: the folder is this vault's, what is left
    /// to write of vault.json is written, and the library from before an
    /// upgrade is kept. `next`: the size of what is to be saved.
    pub fn ready_to_save(&self, next: u64) -> Result<()> {
        self.require_write()?;
        // An older build that opened this vault after us only knows the old
        // lock file: never save over its changes.
        if self._lock.is_some() {
            check_old_lock(&self.root)?;
        }
        self.check_home()?;
        if self.header_is_behind() && self.write_header().is_ok() {
            self.header_behind.store(false, Ordering::SeqCst);
        }
        // Nothing takes the place of a library from before an upgrade until a copy of it is there.
        if let BackupMade::Failed(why) = self.try_way_back(next) {
            return Err(Error::NoWayBack(why));
        }
        Ok(())
    }

    /// Like [`Vault::save_db_spaced`]; `None` makes no backup copy this time
    /// (the app does that when the drive is nearly full). A backup copy that
    /// can't be made is never left half-written, and doesn't stop the save:
    /// what became of it is returned.
    pub fn save_db_with(&self, sqlite_bytes: &[u8], min_gap: Option<Duration>) -> Result<BackupMade> {
        self.ready_to_save(sqlite_bytes.len() as u64)?;
        // The database points into the packs, so they must be on disk first.
        self.packs.sync()?;
        let current = self.root.join(DB_FILE);
        if self.fell_back() && current.is_file() {
            // Damaged when the vault was opened: put aside, never among the backups.
            put_aside(&current)?;
        }
        self.db_damaged.store(false, Ordering::SeqCst);
        let backup = match min_gap {
            Some(gap) => self.back_up_db(gap),
            None => BackupMade::NotDue,
        };
        self.write_db_file(sqlite_bytes)?;
        Ok(backup)
    }

    /// Copy the library file as it is on disk to meta-backups/, when the
    /// newest copy is older than `min_gap`.
    fn back_up_db(&self, min_gap: Duration) -> BackupMade {
        self.back_up(&self.root.join(DB_FILE), min_gap, "", None)
    }

    /// Copy a library file to meta-backups/. `what` goes into the copy's name;
    /// `leave`: not when less room than this would be left on the drive.
    fn back_up(&self, current: &Path, min_gap: Duration, what: &str, leave: Option<u64>) -> BackupMade {
        let room = |more: u64| match leave.map(|l| l + more).zip((self.free)(&self.root)) {
            Some((need, free)) if free < need => Err(Error::NoSpace { need, free }),
            _ => Ok(()),
        };
        let made = (|| -> Result<bool> {
            let size = match fs::metadata(current) {
                Ok(m) if m.is_file() => m.len(),
                Ok(_) => return Ok(false),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
                Err(e) => return Err(e.into()),
            };
            room(0)?;
            let backups = self.root.join(BACKUP_DIR);
            if let Err(e) = fs::create_dir(&backups)
                && e.kind() != std::io::ErrorKind::AlreadyExists
            {
                return Err(e.into());
            }
            let now = now_millis() as u64;
            // (One from the future doesn't count: the clock was wrong then.)
            let newest = self.db_backups()?.last().and_then(|p| backup_ms(p)).filter(|ms| !is_ahead(*ms, now));
            if newest.is_some_and(|ms| now.saturating_sub(ms) < min_gap.as_millis() as u64) {
                return Ok(false);
            }
            // Never an existing name (two saves within a millisecond).
            let name = backups.join(format!("meta-{:015}{what}.db.enc", now.max(newest.map_or(0, |n| n + 1))));
            // The library file is never changed in place (a save writes a new
            // one and renames it), so a second name for it is a copy that takes
            // no time. Where the drive can't do that (exFAT), it is copied,
            // under another name first, so a failed copy never looks like a backup.
            if self.no_links || fs::hard_link(current, &name).is_err() {
                room(size)?;
                let tmp = tmp_part(&name);
                let copied = fs::copy(current, &tmp).and_then(|_| {
                    // Keeps when its content was saved (see `behind_backups`).
                    if let Ok(t) = fs::metadata(current).and_then(|m| m.modified())
                        && let Ok(f) = OpenOptions::new().write(true).open(&tmp)
                    {
                        let _ = f.set_modified(t);
                    }
                    fs::rename(&tmp, &name)
                });
                if let Err(e) = copied {
                    let _ = fs::remove_file(&tmp);
                    return Err(e.into());
                }
            }
            Ok(true)
        })();
        match made {
            Ok(true) => {
                self.prune_db_backups();
                BackupMade::Made
            }
            Ok(false) => BackupMade::NotDue,
            Err(Error::NoSpace { need, free }) => {
                let mb = |n: u64| n.div_ceil(1_000_000);
                BackupMade::Failed(format!("The drive is nearly full: about {} MB more have to be free.", mb(need.saturating_sub(free))))
            }
            Err(e) => BackupMade::Failed(e.to_string()),
        }
    }

    /// Keep the library file as it is now as a backup, whatever the age of the
    /// newest one. Returns when it was made (its name).
    pub fn back_up_now(&self) -> Result<u64> {
        self.require_write()?;
        match self.back_up_db(Duration::ZERO) {
            BackupMade::Made => self.db_backups()?.last().and_then(|p| backup_ms(p)).ok_or_else(|| Error::NotFound("the library backup".into())),
            BackupMade::NotDue => Err(Error::NotFound("the library file".into())),
            BackupMade::Failed(why) => Err(Error::Invalid(format!("no backup can be made: {why}"))),
        }
    }

    /// These backups (when they were made, until when; milliseconds) stay
    /// whatever their age: the library from just before another one was put
    /// back. The newest few of them; only one when the drive is nearly full.
    pub fn hold_backups(&self, held: Vec<(u64, u64)>) {
        *self.held.lock().unwrap_or_else(|e| e.into_inner()) = held;
    }

    /// Right after the library passed its check, before anything is saved:
    /// keep the file as it is as a backup, known to be good. Not again within
    /// ten minutes.
    pub fn back_up_checked(&self) -> BackupMade {
        if self.require_write().is_err() || self.fell_back() {
            return BackupMade::NotDue;
        }
        self.back_up_db(Duration::from_secs(600))
    }

    /// An older library was upgraded (in memory; it takes `next` bytes now):
    /// keep the one it was made from, the only one builds from before can
    /// open. `from`: the backup that was used because the library file is
    /// damaged. That copy stays for some weeks whatever comes after it. Until
    /// it is there nothing is saved: each save tries again, and fails with
    /// [`Error::NoWayBack`], unless [`Vault::go_on_without_way_back`] was called.
    pub fn keep_before_upgrade(&self, from: Option<&Path>, next: u64) -> BackupMade {
        if self.require_write().is_err() {
            return BackupMade::NotDue;
        }
        let from = from.map_or_else(|| self.root.join(DB_FILE), Path::to_path_buf);
        *self.unkept.lock().unwrap_or_else(|e| e.into_inner()) = Some(from);
        self.try_way_back(next)
    }

    /// Make the copy from before the upgrade if it is still missing (NotDue:
    /// it isn't). Only with room for saving the library (`next` bytes)
    /// afterwards: a save writes the new one next to the old one.
    pub fn try_way_back(&self, next: u64) -> BackupMade {
        let mut unkept = self.unkept.lock().unwrap_or_else(|e| e.into_inner());
        let Some(from) = unkept.as_ref() else { return BackupMade::NotDue };
        if !self.root.is_dir() {
            return BackupMade::Failed("the vault's folder can't be reached".into());
        }
        let made = self.back_up(from, Duration::ZERO, BEFORE_UPGRADE, Some(next * 2 + ROOM_TO_SAVE));
        if !matches!(made, BackupMade::Failed(_)) {
            *unkept = None; // (NotDue: there is no file any more that could be kept)
        }
        made
    }

    /// The copy from before the upgrade is still missing, so nothing is saved.
    pub fn misses_way_back(&self) -> bool {
        self.unkept.lock().unwrap_or_else(|e| e.into_inner()).is_some()
    }

    /// Save from now on although there is no copy from before the upgrade
    /// (the person was asked: older builds can't open the vault after that).
    pub fn go_on_without_way_back(&self) {
        *self.unkept.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Who to ask how much room a drive has.
    pub fn set_free_space(&mut self, ask: fn(&Path) -> Option<u64>) {
        self.free = ask;
    }

    /// As on a drive that can't give a file two names (exFAT), for tests.
    #[doc(hidden)]
    pub fn set_no_links(&mut self) {
        self.no_links = true;
    }

    /// How many backups stay from now on (fewer when the drive is short of space).
    pub fn set_backup_keep(&self, keep: BackupKeep) {
        *self.keep.lock().unwrap_or_else(|e| e.into_inner()) = keep;
    }

    fn prune_db_backups(&self) {
        let keep = *self.keep.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(list) = self.db_backups() else { return };
        let made: Vec<u64> = list.iter().map(|p| backup_ms(p).unwrap_or(0)).collect();
        let now = now_millis() as u64;
        let mut held: Vec<u64> = self.held.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|(_, until)| now < *until).map(|(ms, _)| *ms).collect();
        held.sort();
        let most = if keep == BackupKeep::FEWEST { 1 } else { HELD_AT_MOST };
        held.drain(..held.len().saturating_sub(most));
        // The library as it was before the last upgrade: for as long as the weekly copies stay.
        let before = list.iter().rposition(|p| is_before_upgrade(p)).filter(|i| now.saturating_sub(made[*i]) < keep.weeks * 7 * DAY_MS);
        for i in backups_to_drop(&made, now, keep) {
            if Some(i) != before && !held.contains(&made[i]) {
                let _ = fs::remove_file(&list[i]);
            }
        }
    }

    /// Room is needed on the drive at once: only as many backups stay as on a
    /// nearly full drive, without waiting for the next one to be made. The
    /// copies from before an upgrade and those that are held stay in any case
    /// (see [`Vault::hold_backups`]). Returns how many went.
    pub fn thin_backups(&self) -> usize {
        // (The library came from a backup, or its way back isn't there yet: not now.)
        if self.require_write().is_err() || self.fell_back() || self.misses_way_back() {
            return 0;
        }
        let Ok(list) = self.db_backups() else { return 0 };
        let made: Vec<u64> = list.iter().map(|p| backup_ms(p).unwrap_or(0)).collect();
        let now = now_millis() as u64;
        let held = self.held.lock().unwrap_or_else(|e| e.into_inner()).clone();
        backups_to_drop(&made, now, BackupKeep::FEWEST)
            .into_iter()
            .filter(|i| !is_before_upgrade(&list[*i]) && !held.iter().any(|(ms, until)| *ms == made[*i] && now < *until))
            .filter(|i| fs::remove_file(&list[*i]).is_ok())
            .count()
    }

    /// Database backups, oldest first (those dated in the future before all others).
    pub fn db_backups(&self) -> Result<Vec<PathBuf>> {
        list_backups(&self.root)
    }

    fn read_db_file(&self, path: &Path) -> Result<Zeroizing<Vec<u8>>> {
        let f = Slice::whole(File::open(path)?)?;
        let mut r = ObjectReader::open_with(f, &self.master, DB_OBJECT_ID, Some(ObjectKind::Database), self.any_plain())?;
        // Room for all of it at once: a buffer that grows leaves pieces of the library behind in memory.
        let mut out = Zeroizing::new(Vec::with_capacity(r.len() as usize));
        r.read_to_end(&mut out).map_err(damaged_or_unreadable)?;
        Ok(out)
    }

    /// Like `read_db_file`, waiting a moment for another program (a virus
    /// scanner, a sync app) to let go of the file.
    fn read_db_patiently(&self, path: &Path) -> Result<Zeroizing<Vec<u8>>> {
        let mut tries = 0;
        loop {
            match self.read_db_file(path) {
                Err(Error::Io(e)) if tries < 10 && held_elsewhere(&e) => {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(200));
                }
                r => return r,
            }
        }
    }

    /// vault.json and its copy are what they should be; one that is lost or
    /// damaged is written again. Returns how many weren't.
    pub fn mend_header_files(&self) -> Result<usize> {
        self.require_write()?;
        let want = serde_json::to_vec_pretty(&self.header)?;
        let mut bad = 0;
        for name in [HEADER_FILE, HEADER_BACKUP_FILE] {
            let p = self.root.join(name);
            match fs::read(&p) {
                // (Another build may have laid it out differently: what it says counts.)
                Ok(b) if serde_json::from_slice::<VaultHeader>(&b).ok().and_then(|h| serde_json::to_vec_pretty(&h).ok()).as_deref() == Some(&want[..]) => {}
                Ok(_) => {
                    atomic_write(&p, &want)?;
                    bad += 1;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound && self.root.is_dir() => {
                    atomic_write(&p, &want)?;
                    bad += 1;
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(bad)
    }

    /// The library file on disk was found damaged (while the library itself
    /// is open and fine): the next save puts it aside instead of keeping it
    /// as a backup.
    pub fn db_file_is_damaged(&self) {
        self.db_damaged.store(true, Ordering::SeqCst);
    }

    /// Check that a database file (the main one or a backup) decrypts.
    pub fn verify_db_file(&self, path: &Path) -> Result<()> {
        self.read_db_file(path).map(|_| ())
    }

    /// Read one of the library backups (from [`Vault::db_backups`]) into
    /// memory, to put it back. Only a file in meta-backups/ is read; it is
    /// decrypted in memory and never written anywhere unencrypted.
    pub fn read_db_backup(&self, path: &Path) -> Result<Zeroizing<Vec<u8>>> {
        if !self.db_backups()?.iter().any(|b| b == path) {
            return Err(Error::Corrupt("that library backup doesn't exist".into()));
        }
        self.read_db_file(path)
    }

    /// Load the database. If the main copy is damaged, the newest backup that
    /// still decrypts is used instead, and its file name is returned so the
    /// app can tell the user.
    pub fn load_db(&self) -> Result<(Zeroizing<Vec<u8>>, Option<PathBuf>)> {
        self.load_db_with(Ok).map(|l| (l.value, l.backup))
    }

    /// Load the library: the newest copy that decrypts *and* passes `check`
    /// (which opens it and looks whether it is sound inside). The library
    /// file first, then its backups, newest first. A file another program
    /// holds open is an error, not a reason to go back to an older copy.
    pub fn load_db_with<T>(&self, check: impl Fn(Zeroizing<Vec<u8>>) -> std::result::Result<T, Refused>) -> Result<LoadedDb<T>> {
        let main = self.root.join(DB_FILE);
        let main_err = match self.read_db_patiently(&main) {
            Ok(b) => match check(b) {
                Ok(value) => return Ok(LoadedDb { value, backup: None, why: None }),
                Err(Refused::Stop(e)) => return Err(e),
                Err(Refused::Damaged(e)) => e,
            },
            Err(Error::Io(e)) if held_elsewhere(&e) => return Err(Error::Io(e)),
            Err(e) => e,
        };
        for b in self.db_backups()?.into_iter().rev() {
            let Ok(bytes) = self.read_db_patiently(&b) else { continue };
            match check(bytes) {
                Ok(value) => {
                    self.db_damaged.store(true, Ordering::SeqCst);
                    return Ok(LoadedDb { value, backup: Some(b), why: Some(main_err.to_string()) });
                }
                Err(Refused::Stop(e)) => return Err(e),
                Err(Refused::Damaged(_)) => {}
            }
        }
        Err(main_err)
    }
}

/// `<name>.part`: a copy being made.
fn tmp_part(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".part");
    PathBuf::from(s)
}

/// The library backups in a vault folder, oldest first. One that is dated in
/// the future was made while the clock was wrong: it isn't the newest, so it
/// comes before the others.
pub(crate) fn list_backups(root: &Path) -> Result<Vec<PathBuf>> {
    let mut v: Vec<PathBuf> = match fs::read_dir(root.join(BACKUP_DIR)) {
        Ok(rd) => rd
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("meta-") && n.ends_with(".db.enc"))
            })
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e.into()),
    };
    let now = now_millis() as u64;
    v.sort_by_cached_key(|p| (!backup_ms(p).is_some_and(|ms| is_ahead(ms, now)), p.clone()));
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backups_thin_out_with_age_and_what_is_kept_stays_kept() {
        let hour = 3_600_000u64;
        let start = 20_000 * DAY_MS;
        let mut list: Vec<u64> = Vec::new();
        // Two months of use: a copy every hour, 8 hours a day.
        for day in 0..60 {
            for h in 0..8 {
                let now = start + day * DAY_MS + (9 + h) * hour;
                list.push(now);
                let gone = backups_to_drop(&list, now, BackupKeep::USUAL);
                list = list.iter().enumerate().filter(|(i, _)| !gone.contains(i)).map(|(_, m)| *m).collect();
                assert!(list.len() <= 3 + 7 + 4, "{} copies", list.len());
            }
        }
        let now = start + 59 * DAY_MS + 16 * hour;
        assert_eq!(&list[list.len() - 3..], &[now - 2 * hour, now - hour, now], "the newest three");
        for back in 0..7 {
            assert!(list.contains(&(start + (59 - back) * DAY_MS + 9 * hour)), "the first one {back} days ago");
        }
        // Something from each of the last four weeks.
        for w in 0..4 {
            assert!(list.iter().any(|m| m / (7 * DAY_MS) == now / (7 * DAY_MS) - w), "{w} weeks ago");
        }
        assert!(list.iter().all(|m| now - m < 35 * DAY_MS), "nothing older than about a month");
    }

    #[test]
    fn a_few_copies_are_never_thinned_and_a_wrong_clock_drops_nothing_new() {
        assert!(backups_to_drop(&[], 5, BackupKeep::USUAL).is_empty());
        let now = 20_000 * DAY_MS;
        assert!(backups_to_drop(&[now - 3, now - 2, now - 1], now, BackupKeep::USUAL).is_empty());
        // Copies "from the future" (the clock was wrong): the newest ones still stay.
        let future = [now + 400 * DAY_MS, now + 400 * DAY_MS + 1, now + 400 * DAY_MS + 2, now + 400 * DAY_MS + 3];
        let gone = backups_to_drop(&future, now, BackupKeep::FEWEST);
        assert!(!gone.contains(&2) && !gone.contains(&3));
    }
}
