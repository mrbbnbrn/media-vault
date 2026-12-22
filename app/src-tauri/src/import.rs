//! Importing: files, folders, .7z archives, split ones (.7z.001…) and .zip archives.
//!
//! Everything streams straight into the vault. Nothing decrypted is ever
//! written to disk, including archive contents.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use sevenz_rust2::{ArchiveReader, EncoderMethod, Password};
use vault_core::multipart::{MultiPartReader, find_parts};
use vault_core::{ObjectId, ObjectKind};
use zeroize::Zeroizing;

use crate::library::{self, now_secs};
use crate::session::Session;
use crate::transfer::playable;
use crate::unfinished::{self, Unfinished};
use crate::{unzip, viewable};

/// Pictures the web engine shows itself.
pub const IMAGE_EXT: &[&str] = &["jpg", "jpeg", "jpe", "jfif", "png", "apng", "webp", "avif", "bmp"];
pub const GIF_EXT: &[&str] = &["gif"];
pub const VIDEO_EXT: &[&str] = &["mp4", "m4v", "webm"];
/// Plain-text files shown as text (read-only).
pub const TEXT_EXT: &[&str] = &[
    "txt", "md", "log", "csv", "json", "xml", "nfo", "ini", "srt", "vtt", "yaml", "yml",
];
pub const PDF_EXT: &[&str] = &["pdf"];
/// Music the app plays itself (what the web engine can play).
pub const AUDIO_EXT: &[&str] = &["mp3", "m4a", "aac", "flac", "wav", "ogg", "oga", "opus", "weba"];

pub fn ext_of(name: &str) -> String {
    Path::new(name)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

/// "image", "gif", "video", "text" or "pdf" by file extension; None if the
/// app can't show it (it can still be stored: see [`stored_kind`]).
pub fn kind_by_ext(name: &str) -> Option<&'static str> {
    let e = ext_of(name);
    if IMAGE_EXT.contains(&e.as_str()) {
        Some("image")
    } else if GIF_EXT.contains(&e.as_str()) {
        Some("gif")
    } else if VIDEO_EXT.contains(&e.as_str()) {
        Some("video")
    } else if TEXT_EXT.contains(&e.as_str()) {
        Some("text")
    } else if PDF_EXT.contains(&e.as_str()) {
        Some("pdf")
    } else {
        None
    }
}

/// An animated WebP (VP8X chunk with the animation flag) behaves like a GIF.
pub fn is_animated_webp(head: &[u8]) -> bool {
    head.len() >= 21
        && &head[0..4] == b"RIFF"
        && &head[8..12] == b"WEBP"
        && &head[12..16] == b"VP8X"
        && head[20] & 0x02 != 0
}

/// The kind a file is stored as: what [`kind_by_ext`] says; "image" or
/// "video" for those the window can't show itself (HEIC, MOV…: kept as they
/// are, with a viewable copy next to them, transfer/playable.rs); "audio" for
/// music; else "file" (any other file: kept and exported, never opened).
pub fn stored_kind(name: &str) -> &'static str {
    match kind_by_ext(name) {
        Some(k) => k,
        None => match playable::needs_copy(&ext_of(name), "") {
            Some(playable::Target::Jpg) => "image",
            Some(_) => "video",
            None if AUDIO_EXT.contains(&ext_of(name).as_str()) => "audio",
            None => "file",
        },
    }
}

/// [`stored_kind`], corrected by the file's first bytes.
pub fn kind_for(name: &str, head: &[u8]) -> &'static str {
    match (stored_kind(name), ext_of(name).as_str()) {
        ("image", "webp") if is_animated_webp(head) => "gif",
        // ".ts" is also what TypeScript source files are called.
        ("video", "ts" | "mts" | "m2ts") if !is_transport_stream(head) => "file",
        (k, _) => k,
    }
}

/// An MPEG transport stream (camera and TV recordings): packets of 188 bytes
/// that each start with 0x47, in .m2ts / .mts with 4 bytes before each.
fn is_transport_stream(head: &[u8]) -> bool {
    let every = |first: usize, step: usize| (0..3).all(|k| head.get(first + k * step).is_none_or(|b| *b == 0x47));
    (head.len() >= 188 && every(0, 188)) || (head.len() >= 192 && every(4, 192))
}

/// The thumbnail an item starts with: none to make ('') for other files (the
/// grid draws their type instead), else NULL (made in the background; music
/// only has its length looked up there).
pub fn first_thumb(kind: &str) -> Option<&'static str> {
    (kind == "file").then_some("")
}

/// Files the system leaves in folders on its own (thumbnail caches, folder
/// settings, Office lock files, macOS extras): never imported.
pub fn is_junk(name: &str) -> bool {
    let n = Path::new(name)
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_else(|| name.to_ascii_lowercase());
    matches!(n.as_str(), "thumbs.db" | "ehthumbs.db" | "desktop.ini" | ".ds_store")
        || n.starts_with("~$")
        || n.starts_with("._")
}

pub fn is_archive_name(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    l.ends_with(".7z") || is_split_part(&l)
}

fn is_zip_name(name: &str) -> bool {
    ext_of(name) == "zip"
}

fn is_split_part(lower: &str) -> bool {
    match lower.rsplit_once('.') {
        Some((base, num)) => {
            base.ends_with(".7z") && num.len() >= 3 && num.chars().all(|c| c.is_ascii_digit())
        }
        None => false,
    }
}

/// "Beach 2024.7z", "Beach 2024.7z.003" and "Beach 2024.zip" all become "Beach 2024".
pub fn archive_stem(name: &str) -> String {
    let mut n = name.to_string();
    if is_split_part(&n.to_ascii_lowercase())
        && let Some((base, _)) = n.rsplit_once('.')
    {
        n = base.to_string();
    }
    if n.to_ascii_lowercase().ends_with(".7z") {
        n.truncate(n.len() - 3);
    } else if is_zip_name(&n) {
        n.truncate(n.len() - 4);
    }
    if n.trim().is_empty() {
        "Archive".into()
    } else {
        n
    }
}

// ---- inspecting a drop ----------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveInfo {
    pub path: String,
    pub name: String,
    pub parts: usize,
    pub needs_password: bool,
    /// A .zip: without its password it is added as it is.
    pub zip: bool,
    pub media: usize,
    pub error: Option<String>,
}

/// Passwords of dropped archives, by the archive's path (as [`inspect`] gave it). Never saved; wiped when dropped.
#[derive(Default)]
pub struct Passwords {
    each: HashMap<String, Zeroizing<String>>,
    /// (Tests: one for all of them.)
    all: Option<Zeroizing<String>>,
}

impl Passwords {
    pub fn new(each: HashMap<String, String>) -> Option<Self> {
        let each: HashMap<_, _> = each.into_iter().map(|(path, p)| (path, Zeroizing::new(p))).collect();
        (!each.is_empty()).then_some(Passwords { each, all: None })
    }

    fn of(&self, path: &Path) -> Option<&str> {
        self.each.get(&path.display().to_string()).or(self.all.as_ref()).map(|p| p.as_str())
    }
}

#[cfg(test)]
impl From<&str> for Passwords {
    fn from(p: &str) -> Self {
        Passwords { all: Some(Zeroizing::new(p.to_string())), ..Default::default() }
    }
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DropSummary {
    pub files: usize,
    pub folders: usize,
    pub archives: Vec<ArchiveInfo>,
    pub unsupported: usize,
    /// What can't be imported, and why ("part .003 is missing").
    pub problems: Vec<(String, String)>,
}

enum Source {
    File(PathBuf),
    Dir(PathBuf),
    Archive { first: PathBuf, parts: Vec<PathBuf> },
    /// A .zip that can be unpacked, with its list of files, and its password once it was tried ([`unlock`]).
    Zip(PathBuf, Vec<unzip::Entry>, Option<unzip::Key>),
    /// One that can't, and why: added as it is.
    PackedZip(PathBuf, String),
}

fn zip_source(path: PathBuf) -> Source {
    let list = File::open(&path).map_err(|e| e.to_string()).and_then(|f| unzip::list(&mut io::BufReader::new(f)));
    match list {
        Ok(l) if l.iter().any(|e| e.kind == unzip::Kind::File && !is_junk(&e.name)) => Source::Zip(path, l, None),
        Ok(_) => Source::PackedZip(path, "there are no files in it".into()),
        Err(why) => Source::PackedZip(path, why),
    }
}

/// A locked .zip about to be unpacked: with the password that opens it, else it stays packed.
fn unlock(src: Source, passwords: Option<&Passwords>) -> Source {
    match src {
        Source::Zip(path, list, None) if list.iter().any(unzip::Entry::locked) => {
            let Some(p) = passwords.and_then(|x| x.of(&path)) else {
                return Source::PackedZip(path, "it has a password".into());
            };
            match File::open(&path).ok().and_then(|mut f| unzip::find_key(&mut f, &list, p)) {
                Some(key) => Source::Zip(path, list, Some(key)),
                None => Source::PackedZip(path, unzip::WRONG.into()),
            }
        }
        other => other,
    }
}

/// What was dropped. With `keep_archives`, a .7z (or each part of a split
/// one) or .zip is an ordinary file to store as it is.
fn classify(paths: &[String], keep_archives: bool) -> (Vec<Source>, Vec<(String, String)>) {
    let mut out = Vec::new();
    let mut errors = Vec::new();
    let mut seen_sets: Vec<PathBuf> = Vec::new();
    for p in paths {
        let path = PathBuf::from(p);
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if path.is_dir() {
            out.push(Source::Dir(path));
        } else if path.is_file() && !keep_archives && is_archive_name(&name) {
            let parts = match find_parts(&path) {
                Ok(Some(parts)) => parts,
                Ok(None) => vec![path.clone()],
                Err(e) => {
                    errors.push((name, e.to_string()));
                    continue;
                }
            };
            if seen_sets.contains(&parts[0]) {
                continue; // several parts of the same set were dropped
            }
            seen_sets.push(parts[0].clone());
            out.push(Source::Archive {
                first: parts[0].clone(),
                parts,
            });
        } else if path.is_file() && !keep_archives && is_zip_name(&name) {
            out.push(zip_source(path));
        } else if path.is_file() {
            out.push(Source::File(path));
        } else {
            errors.push((name, "not found".into()));
        }
    }
    (out, errors)
}

/// Every file in a folder and its subfolders, and what had to be left out:
/// (where, why). Links aren't followed (they can lead anywhere, also back up).
fn walk_files(dir: &Path) -> (Vec<PathBuf>, Vec<(String, String)>) {
    let mut out = Vec::new();
    let mut left_out = Vec::new();
    let shown = |p: &Path| {
        let top = dir.file_name().map(PathBuf::from).unwrap_or_default();
        p.strip_prefix(dir).map(|r| if r.as_os_str().is_empty() { top.clone() } else { top.join(r) }).unwrap_or_else(|_| p.to_path_buf()).display().to_string()
    };
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let rd = match std::fs::read_dir(&d) {
            Ok(rd) => rd,
            Err(e) => {
                left_out.push((shown(&d), format!("this folder couldn't be opened, so nothing in it was added ({e})")));
                continue;
            }
        };
        for e in rd {
            let kind = e.and_then(|e| Ok((e.file_type()?, e.path())));
            match kind {
                Ok((t, p)) if t.is_dir() => stack.push(p),
                Ok((t, p)) if t.is_file() => out.push(p),
                Ok((t, p)) if t.is_symlink() => left_out.push((shown(&p), "a link to somewhere else, so it was left out".into())),
                Ok((_, p)) => left_out.push((shown(&p), "not an ordinary file".into())),
                Err(e) => left_out.push((shown(&d), format!("not everything in this folder could be read ({e})"))),
            }
        }
    }
    out.sort_by_key(|p| p.to_string_lossy().to_lowercase());
    left_out.sort();
    (out, left_out)
}

/// A file inside an archive (an empty one has no data stream), not a folder.
fn is_archived_file(e: &sevenz_rust2::ArchiveEntry) -> bool {
    !e.is_directory && !e.is_anti_item
}

fn open_archive(
    parts: &[PathBuf],
    password: Option<&str>,
) -> Result<ArchiveReader<MultiPartReader>, sevenz_rust2::Error> {
    let reader = MultiPartReader::open(parts).map_err(sevenz_rust2::Error::from)?;
    let pw = match password {
        Some(p) => Password::from(p),
        None => Password::empty(),
    };
    ArchiveReader::new(reader, pw)
}

fn archive_encrypted(r: &ArchiveReader<MultiPartReader>) -> bool {
    r.archive().blocks.iter().any(|b| {
        b.coders
            .iter()
            .any(|c| c.encoder_method_id() == EncoderMethod::ID_AES256_SHA256)
    })
}

fn is_password_error(e: &sevenz_rust2::Error) -> bool {
    matches!(
        e,
        sevenz_rust2::Error::PasswordRequired | sevenz_rust2::Error::MaybeBadPassword(_)
    )
}

fn archive_info(first: &Path, parts: &[PathBuf]) -> ArchiveInfo {
    let name = first
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut info = ArchiveInfo {
        path: first.display().to_string(),
        name,
        parts: parts.len(),
        needs_password: false,
        zip: false,
        media: 0,
        error: None,
    };
    match open_archive(parts, None) {
        Ok(r) => {
            info.needs_password = archive_encrypted(&r);
            info.media = r
                .archive()
                .files
                .iter()
                .filter(|f| is_archived_file(f) && !is_junk(&f.name))
                .count();
        }
        // Encrypted file names: the contents can't be listed without the password.
        Err(e) if is_password_error(&e) => info.needs_password = true,
        Err(e) => info.error = Some(e.to_string()),
    }
    info
}

pub fn inspect(paths: &[String]) -> DropSummary {
    let (sources, errors) = classify(paths, false);
    let mut s = DropSummary {
        unsupported: errors.len(),
        problems: errors,
        ..Default::default()
    };
    for src in sources {
        match src {
            Source::File(p) => {
                if !is_junk(&p.to_string_lossy()) {
                    s.files += 1
                } else {
                    s.unsupported += 1
                }
            }
            Source::Dir(d) => {
                s.folders += 1;
                for f in walk_files(&d).0 {
                    if !is_junk(&f.to_string_lossy()) {
                        s.files += 1
                    } else {
                        s.unsupported += 1
                    }
                }
            }
            Source::Archive { first, parts } => s.archives.push(archive_info(&first, &parts)),
            Source::PackedZip(..) => s.files += 1,
            Source::Zip(path, list, _) => s.archives.push(ArchiveInfo {
                name: display_name(&path.to_string_lossy()),
                path: path.display().to_string(),
                parts: 1,
                needs_password: list.iter().any(unzip::Entry::locked),
                zip: true,
                media: list.iter().filter(|e| e.kind == unzip::Kind::File && !is_junk(&e.name)).count(),
                error: None,
            }),
        }
    }
    s
}

/// Check an archive password before importing. For a .7z only possible when the
/// file names are encrypted too; otherwise a wrong password shows up on the first file.
pub fn check_password(path: &str, password: &str) -> Result<(), String> {
    if is_zip_name(path) {
        let mut f = File::open(path).map_err(|e| e.to_string())?;
        let list = unzip::list(&mut f)?;
        return unzip::find_key(&mut f, &list, password).map(|_| ()).ok_or_else(|| "That password doesn't open this archive.".into());
    }
    let parts = find_parts(Path::new(path))
        .map_err(|e| e.to_string())?
        .unwrap_or_else(|| vec![PathBuf::from(path)]);
    match open_archive(&parts, Some(password)) {
        Ok(_) => Ok(()),
        Err(e) if is_password_error(&e) => Err("That password doesn't open this archive.".into()),
        Err(e) => Err(e.to_string()),
    }
}

// ---- running an import -------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub job: u64,
    pub done: usize,
    pub total: usize,
    pub bytes: u64,
    pub current: String,
    pub source: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub job: u64,
    pub imported: usize,
    pub duplicates: usize,
    /// Which files were there already (the first 50, by name).
    pub duplicate_names: Vec<String>,
    /// Files the system made by itself, like Thumbs.db (listed by name, first 50).
    pub skipped: Vec<String>,
    pub skipped_count: usize,
    pub failed: Vec<(String, String)>,
    /// Added, but not as one might expect: (name, what happened instead).
    pub notes: Vec<(String, String)>,
    pub cancelled: bool,
    pub bytes: u64,
    pub seconds: f64,
    /// The new items, in the order they were added ("Show them", "Tag them" after the import).
    pub ids: Vec<i64>,
    /// How many folders the new items are in (not in a folder counts as one), and which it is when it is only one.
    pub folders: usize,
    pub folder: Option<i64>,
    /// New items whose very same file was in another folder before: (the new one, the one there), and their size together.
    pub elsewhere: Vec<(i64, i64)>,
    pub elsewhere_bytes: i64,
    /// The folders it made, each after the one it is in (for Ctrl+Z).
    pub new_folders: Vec<i64>,
    /// Items the window can't show itself (HEIC, MOV…), new or there already
    /// without one: a viewable copy of each is made after the import (viewable.rs).
    #[serde(skip)]
    pub need_copy: Vec<i64>,
}

pub struct Job {
    pub id: u64,
    pub paths: Vec<String>,
    pub target: Option<i64>,
    pub password: Option<Passwords>,
    /// Put each archive's contents in a new folder named after it (default).
    pub archive_folder: bool,
    /// Store .7z and .zip archives as they are (one file each) instead of unpacking them.
    pub keep_archives: bool,
}

/// What the window's own imports have beside the job.
#[derive(Default)]
pub struct Extra {
    /// Put what needs a viewable copy on the list for it (viewable.rs).
    pub copies: bool,
    /// Its number in the notes about unfinished imports (unfinished.rs).
    pub noted: Option<i64>,
    /// It goes on with this one, which was cut short.
    pub before: Option<Unfinished>,
}

struct Ctx<'a> {
    s: &'a Session,
    extra: &'a Extra,
    cancel: &'a AtomicBool,
    bytes: &'a AtomicU64,
    report: Report,
    done: usize,
    total: usize,
    source: String,
    last_emit: Instant,
    last_save: Instant,
    progress: &'a mut dyn FnMut(&Progress),
    /// The vault's drive is full: the import stops (with one message).
    full: bool,
    /// Folders deleted while this import was adding files to them (said once
    /// for each): the rest of their files are left out.
    gone: HashSet<i64>,
}

/// What an import says when the vault's drive fills up.
const FULL_NAME: &str = "Drive full";
/// Why a file wasn't recorded: its folder went to the trash meanwhile.
const FOLDER_GONE: &str = "its folder was deleted";
const FULL_WHY: &str = "The vault's drive is full, so the import stopped here. Free up some space there and import the rest again (files already added stay).";

impl Ctx<'_> {
    fn stopped(&self) -> bool {
        self.full || self.cancel.load(Ordering::SeqCst) || self.s.is_closed()
    }

    /// A failure because the drive is full? (Then it is said once and the import stops.)
    fn note_full(&mut self, e: &str) -> bool {
        if self.full {
            return true;
        }
        let root = self.s.vault().root().to_path_buf();
        if crate::diskspace::is_full_error(e) || !crate::diskspace::has_room(&root, 0, 16 << 20) {
            self.full = true;
            self.report.failed.push((FULL_NAME.into(), FULL_WHY.into()));
            return true;
        }
        false
    }

    /// Was this folder deleted (put in the trash) since the import began?
    /// Files must not be added to it: they would be neither there nor in the trash.
    fn folder_gone(&mut self, folder: Option<i64>) -> bool {
        let Some(f) = folder else { return false };
        if !self.gone.contains(&f) && library::folder_exists(&self.s.db(), f).unwrap_or(true) {
            return false;
        }
        self.note_gone(f);
        true
    }

    fn note_gone(&mut self, f: i64) {
        if self.gone.insert(f) {
            let name: Option<String> = self.s.db().query_row("SELECT name FROM folders WHERE id = ?", [f], |r| r.get(0)).ok();
            self.report.failed.push((
                name.unwrap_or_else(|| "Folder".into()),
                "That folder was deleted while files were being added to it, so the rest of its files were left out.".into(),
            ));
        }
    }

    /// This file's turn came already before the import was cut short. (They come in the same order again.)
    fn had_its_turn(&self) -> bool {
        self.extra.before.as_ref().is_some_and(|b| self.done < b.done)
    }

    /// The folder `name` in `parent`, made if it isn't there.
    fn folder(&mut self, parent: Option<i64>, name: &str) -> Result<i64, String> {
        let db = self.s.db();
        let last: i64 = db.query_row("SELECT IFNULL(MAX(id), 0) FROM folders", [], |r| r.get(0)).map_err(|e| e.to_string())?;
        let id = library::get_or_create_folder(&db, parent, name)?;
        drop(db);
        if id > last {
            self.report.new_folders.push(id);
        }
        self.s.mark_dirty();
        Ok(id)
    }

    fn emit(&mut self, current: &str, force: bool) {
        if force || self.last_emit.elapsed() >= crate::throttle::GAP {
            self.last_emit = Instant::now();
            if let Some(id) = self.extra.noted {
                let done = self.done.max(self.extra.before.as_ref().map_or(0, |b| b.done));
                unfinished::far(&self.s.db(), id, done, self.total.max(done));
            }
            (self.progress)(&Progress {
                job: self.report.job,
                done: self.done,
                total: self.total.max(self.done),
                bytes: self.bytes.load(Ordering::Relaxed),
                current: current.to_string(),
                source: self.source.clone(),
            });
        }
        if self.last_save.elapsed() >= Duration::from_secs(30) {
            self.last_save = Instant::now();
            let _ = self.s.save();
        }
    }

    fn skip(&mut self, name: &str) {
        self.report.skipped_count += 1;
        if self.report.skipped.len() < 50 {
            self.report.skipped.push(name.to_string());
        }
    }
}

/// How much of the start of each file is kept in memory while importing:
/// enough for format sniffing and the EXIF date.
const HEAD_KEEP: usize = 256 * 1024;

fn secs_of(t: std::time::SystemTime) -> Option<i64> {
    t.duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs() as i64)
        .filter(|s| *s > 0)
}

/// Reads from the source while counting bytes, keeping the first bytes (for
/// format sniffing) and stopping promptly on cancel or lock.
struct Tap<'a, R: Read> {
    inner: R,
    head: Vec<u8>,
    bytes: &'a AtomicU64,
    cancel: &'a AtomicBool,
    s: &'a Session,
}

impl<R: Read> Read for Tap<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.load(Ordering::SeqCst) || self.s.is_closed() {
            // Not `Interrupted`: that means "try again", and io::copy would, for ever.
            return Err(io::Error::other("cancelled"));
        }
        let n = self.inner.read(buf)?;
        if self.head.len() < HEAD_KEEP {
            let take = (HEAD_KEEP - self.head.len()).min(n);
            self.head.extend_from_slice(&buf[..take]);
        }
        self.bytes.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

enum Added {
    /// The new item; `copy`: the window can't show it itself (it gets a viewable copy).
    New { id: i64, copy: bool },
    /// The one that is there already.
    Duplicate(i64),
}

/// Encrypt one file into the vault and record it in `folder`.
fn add_one(
    ctx: &mut Ctx,
    folder: Option<i64>,
    name: &str,
    reader: &mut dyn Read,
    mtime: Option<i64>,
) -> Result<Added, String> {
    let mut tap = Tap {
        inner: reader,
        head: Vec::new(),
        bytes: ctx.bytes,
        cancel: ctx.cancel,
        s: ctx.s,
    };
    let (id, written) = {
        let vault = ctx.s.vault();
        vault
            .add_object(ObjectKind::Media, &mut tap)
            .map_err(|e| e.to_string())?
    };
    if let Some(there) = duplicate(ctx, folder, name, &tap.head, &written.sha256_hex) {
        let _ = ctx.s.vault().delete_object(ObjectKind::Media, &id);
        return Ok(Added::Duplicate(there));
    }
    insert_item(ctx, folder, name, mtime, id, &written, &tap.head).inspect_err(|_| {
        // Not recorded: the stored file isn't left behind.
        let _ = ctx.s.vault().delete_object(ObjectKind::Media, &id);
    })
}

/// The same file (same SHA-256) already in this folder? For ordinary files
/// and text, and for empty files, only with the same name too: a folder of
/// documents can well hold the same one under two names, and both matter.
///
/// Going on with an import: what it had added before it was cut short counts
/// wherever it is now, also in the trash (you may have sorted it meanwhile).
fn duplicate(ctx: &Ctx, folder: Option<i64>, name: &str, head: &[u8], sha256_hex: &str) -> Option<i64> {
    let by_name = head.is_empty() || matches!(kind_for(name, head), "file" | "text");
    ctx.s
        .db()
        .query_row(
            "SELECT id FROM media WHERE sha256 = ?1 AND ((IFNULL(folder_id, 0) = IFNULL(?2, 0) AND deleted_at IS NULL) OR imported_at >= ?4) \
             AND (?3 IS NULL OR original_name = ?3 COLLATE NOCASE) ORDER BY deleted_at IS NOT NULL LIMIT 1",
            params![sha256_hex, folder, by_name.then(|| display_name(name)), added_since(ctx)],
            |r| r.get(0),
        )
        .ok()
}

/// What was imported from then on (seconds) was added by the import that goes on here. (Else: never.)
fn added_since(ctx: &Ctx) -> i64 {
    ctx.extra.before.as_ref().filter(|_| ctx.had_its_turn()).map_or(i64::MAX, |b| b.since)
}

/// A file's own name, without folders before it.
fn display_name(name: &str) -> String {
    Path::new(name).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| name.to_string())
}

/// Record a stored file as a new item in `folder`.
fn insert_item(
    ctx: &Ctx,
    folder: Option<i64>,
    name: &str,
    mtime: Option<i64>,
    id: ObjectId,
    written: &vault_core::stream::WrittenObject,
    head: &[u8],
) -> Result<Added, String> {
    let kind = kind_for(name, head);
    let db = ctx.s.db();
    if let Some(f) = folder
        && !library::folder_exists(&db, f)?
    {
        return Err(FOLDER_GONE.into());
    }
    let display = display_name(name);
    // Date taken: pictures carry it near the start; a video whose header is
    // at the end is looked at later by the background pass (NULL = not yet).
    let ext = ext_of(name);
    let taken: Option<i64> =
        match crate::meta::media_date::<std::io::Cursor<&[u8]>>(&ext, head, None) {
            Some(t) => Some(t),
            None if matches!(ext.as_str(), "mp4" | "m4v" | "mov") && head.len() >= HEAD_KEEP => None,
            None => Some(0),
        };
    db.execute(
        "INSERT INTO media(object_id, folder_id, kind, original_name, ext, size, sha256, imported_at, taken_at, file_mtime, thumb_object_id) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![id.to_hex(), folder, kind, display, ext, written.plaintext_len as i64, written.sha256_hex, now_secs(), taken, mtime, first_thumb(kind)],
    )
    .map_err(|e| e.to_string())?;
    let new = db.last_insert_rowid();
    let cant_show = playable::window_cant_show(&ext, kind);
    if cant_show {
        // (It is recorded already: if this fails, thumbnails are only tried in vain.)
        let _ = playable::mark_unshowable(&db, new);
        // On the list together with the item: an import that is cut short doesn't leave it without a copy.
        if ctx.extra.copies {
            let _ = viewable::note(&db, new);
        }
    }
    drop(db);
    ctx.s.mark_dirty();
    Ok(Added::New { id: new, copy: cant_show })
}

fn record(ctx: &mut Ctx, name: &str, r: Result<Added, String>) {
    match r {
        Ok(Added::New { id, copy }) => {
            ctx.report.imported += 1;
            ctx.report.ids.push(id);
            if copy {
                ctx.report.need_copy.push(id);
            }
        }
        Ok(Added::Duplicate(id)) => {
            ctx.report.duplicates += 1;
            if ctx.extra.copies && viewable::note(&ctx.s.db(), id).unwrap_or(false) {
                ctx.report.need_copy.push(id);
                ctx.s.mark_dirty_bg();
            }
            if ctx.report.duplicate_names.len() < 50 {
                ctx.report.duplicate_names.push(name.to_string());
            }
        }
        Err(_) if ctx.stopped() => {}
        Err(e) if ctx.note_full(&e) => {}
        Err(e) => ctx.report.failed.push((name.to_string(), e)),
    }
    ctx.done += 1;
    ctx.emit(name, false);
}

/// Folder for a relative path like "a/b" under `base`, creating it if needed.
fn folder_for(
    ctx: &mut Ctx,
    base: Option<i64>,
    rel_dirs: &[String],
    cache: &mut HashMap<Vec<String>, Option<i64>>,
) -> Result<Option<i64>, String> {
    if let Some(id) = cache.get(rel_dirs) {
        return Ok(*id);
    }
    let mut cur = base;
    let mut key = Vec::new();
    for d in rel_dirs {
        key.push(d.clone());
        if let Some(id) = cache.get(&key) {
            cur = *id;
            continue;
        }
        cur = Some(ctx.folder(cur, d)?);
        cache.insert(key.clone(), cur);
    }
    Ok(cur)
}

// ---- files on disk: several at once ---------------------------------------------------
//
// Files are read, hashed and encrypted on all cores at once (each file once,
// on one core, into memory), then stored and recorded strictly in the order
// they were found, so item order, duplicates and progress are exactly as if
// they were imported one by one. At most about IN_FLIGHT bytes of files are
// being worked on at a time; bigger files are streamed straight into the
// vault (encrypted on all cores, a few chunks at a time) when their turn comes.

/// Files up to this size are encrypted in memory by a worker.
#[cfg(not(test))]
const SMALL_FILE: u64 = 32 << 20;
/// Bytes of files being encrypted or waiting for their turn, at most.
#[cfg(not(test))]
const IN_FLIGHT: u64 = 192 << 20;

// Smaller in tests, so both ways are tried (and changeable for measuring).
#[cfg(test)]
pub static TEST_SMALL_FILE: AtomicU64 = AtomicU64::new(64 << 10);
#[cfg(test)]
pub static TEST_IN_FLIGHT: AtomicU64 = AtomicU64::new(256 << 10);

/// Encrypted in memory by a worker (else streamed in when its turn comes).
#[cfg(not(test))]
fn pooled(size: u64) -> bool {
    size <= SMALL_FILE
}
#[cfg(test)]
fn pooled(size: u64) -> bool {
    size <= TEST_SMALL_FILE.load(Ordering::SeqCst)
}

#[cfg(not(test))]
fn in_flight_limit() -> u64 {
    IN_FLIGHT
}
#[cfg(test)]
fn in_flight_limit() -> u64 {
    TEST_IN_FLIGHT.load(Ordering::SeqCst)
}

/// One file to import.
struct FileJob {
    folder: Option<i64>,
    name: String,
    path: PathBuf,
    mtime: Option<i64>,
    size: u64,
    /// Shown as the source while it is imported (files dropped on their own).
    source: Option<String>,
}

/// A file's job, or None for a file the system made on its own (counted as skipped).
fn file_job(ctx: &mut Ctx, folder: Option<i64>, path: &Path, source: bool) -> Option<FileJob> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if is_junk(&name) {
        ctx.skip(&name);
        ctx.done += 1;
        return None;
    }
    let meta = std::fs::metadata(path).ok();
    Some(FileJob {
        folder,
        mtime: meta.as_ref().and_then(|m| m.modified().ok()).and_then(secs_of),
        size: meta.map(|m| m.len()).unwrap_or(u64::MAX),
        source: source.then(|| name.clone()),
        name,
        path: path.to_path_buf(),
    })
}

/// What a worker made of a file.
enum Prepared {
    Ready(vault_core::Encrypted, Vec<u8>),
    /// Too big for memory: streamed in when its turn comes.
    Big,
    /// Not read at all: its folder is gone.
    Skipped,
    Failed(String),
}

fn prepare(s: &Session, cancel: &AtomicBool, bytes: &AtomicU64, path: &Path, size: u64) -> Prepared {
    let f = match File::open(path) {
        Ok(f) => f,
        Err(e) => return Prepared::Failed(e.to_string()),
    };
    let mut tap = Tap { inner: f, head: Vec::new(), bytes, cancel, s };
    let r = s.vault().encrypt_to_memory(ObjectKind::Media, &mut tap, size);
    match r {
        Ok(enc) => Prepared::Ready(enc, tap.head),
        Err(e) => Prepared::Failed(e.to_string()),
    }
}

/// Store and record one prepared file (its turn has come).
fn commit(ctx: &mut Ctx, job: &FileJob, p: Prepared) {
    if let Some(src) = &job.source {
        ctx.source = src.clone();
    }
    if ctx.folder_gone(job.folder) {
        // Said once for the folder.
        ctx.done += 1;
        ctx.emit(&job.name, false);
        return;
    }
    let r = match p {
        Prepared::Skipped => return, // (its folder is gone: above)
        Prepared::Failed(e) => Err(e),
        Prepared::Big => add_big(ctx, job),
        Prepared::Ready(enc, head) => {
            if let Some(there) = duplicate(ctx, job.folder, &job.name, &head, &enc.written().sha256_hex) {
                // Never stored at all.
                Ok(Added::Duplicate(there))
            } else {
                let stored = ctx.s.vault().add_encrypted(&enc).map_err(|e| e.to_string());
                stored.and_then(|()| {
                    insert_item(ctx, job.folder, &job.name, job.mtime, enc.id(), enc.written(), &head).inspect_err(|_| {
                        // Not recorded: the stored file isn't left behind.
                        let _ = ctx.s.vault().delete_object(ObjectKind::Media, &enc.id());
                    })
                })
            }
        }
    };
    if let (Err(e), Some(f)) = (&r, job.folder)
        && e == FOLDER_GONE
    {
        ctx.note_gone(f); // it went just now
        ctx.done += 1;
        return;
    }
    record(ctx, &job.name, r);
}

/// A file too big for memory, streamed into the vault. Only when an item of
/// exactly its size is already in the folder can it be a duplicate: then it
/// is read once to compare first (reading it twice beats writing gigabytes
/// into the vault just to remove them again).
fn add_big(ctx: &mut Ctx, job: &FileJob) -> Result<Added, String> {
    let same_size = ctx
        .s
        .db()
        .prepare_cached("SELECT 1 FROM media WHERE size = ?1 AND ((IFNULL(folder_id, 0) = IFNULL(?2, 0) AND deleted_at IS NULL) OR imported_at >= ?3) LIMIT 1")
        .and_then(|mut st| st.exists(params![job.size as i64, job.folder, added_since(ctx)]))
        .unwrap_or(false);
    if same_size {
        let counted = AtomicU64::new(0);
        let f = File::open(&job.path).map_err(|e| e.to_string())?;
        let mut tap = Tap { inner: f, head: Vec::new(), bytes: &counted, cancel: ctx.cancel, s: ctx.s };
        let (hash, _) = vault_core::stream::sha256_of(&mut tap).map_err(|e| e.to_string())?;
        if let Some(there) = duplicate(ctx, job.folder, &job.name, &tap.head, &hash) {
            ctx.bytes.fetch_add(job.size, Ordering::Relaxed);
            return Ok(Added::Duplicate(there));
        }
    }
    let mut f = File::open(&job.path).map_err(|e| e.to_string())?;
    add_one(ctx, job.folder, &job.name, &mut f, job.mtime)
}

/// Import these files, several at once (see above).
fn import_files(ctx: &mut Ctx, jobs: Vec<FileJob>) {
    if jobs.is_empty() {
        return;
    }
    let workers = vault_core::stream::default_threads().clamp(1, 8).min(jobs.len());
    let (s, cancel, bytes) = (ctx.s, ctx.cancel, ctx.bytes);
    let (job_tx, job_rx) = std::sync::mpsc::sync_channel::<(usize, PathBuf, u64)>(workers * 2);
    let job_rx = std::sync::Mutex::new(job_rx);
    let (done_tx, done_rx) = std::sync::mpsc::channel::<(usize, Prepared)>();
    std::thread::scope(|sc| {
        for _ in 0..workers {
            let (job_rx, done_tx) = (&job_rx, done_tx.clone());
            sc.spawn(move || {
                loop {
                    let next = job_rx.lock().unwrap_or_else(|x| x.into_inner()).recv();
                    let Ok((k, path, size)) = next else { break };
                    if done_tx.send((k, prepare(s, cancel, bytes, &path, size))).is_err() {
                        break;
                    }
                }
            });
        }
        drop(done_tx);
        let mut waiting: std::collections::BTreeMap<usize, Prepared> = Default::default();
        let (mut sent, mut next, mut in_flight) = (0usize, 0usize, 0u64);
        while next < jobs.len() && !ctx.stopped() {
            // Hand out more work while there is room.
            while sent < jobs.len() && sent - next < workers * 3 && (in_flight < in_flight_limit() || sent == next) {
                let size = jobs[sent].size;
                if jobs[sent].folder.is_some_and(|f| ctx.gone.contains(&f)) {
                    waiting.insert(sent, Prepared::Skipped);
                } else if pooled(size) {
                    if job_tx.send((sent, jobs[sent].path.clone(), size)).is_err() {
                        break;
                    }
                    in_flight += size;
                } else {
                    waiting.insert(sent, Prepared::Big);
                }
                sent += 1;
            }
            // Store whatever is next in line, else wait for a worker.
            if let Some(p) = waiting.remove(&next) {
                if pooled(jobs[next].size) && !matches!(p, Prepared::Skipped) {
                    in_flight -= jobs[next].size;
                }
                commit(ctx, &jobs[next], p);
                next += 1;
                continue;
            }
            match done_rx.recv() {
                Ok((k, p)) => {
                    waiting.insert(k, p);
                }
                Err(_) => break,
            }
        }
        // Workers finish what they have (quickly when cancelled) and stop.
        drop(job_tx);
    });
}

fn import_dir(ctx: &mut Ctx, target: Option<i64>, dir: &Path) {
    let dir_name = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Imported".into());
    let base = match ctx.folder(target, &dir_name) {
        Ok(id) => Some(id),
        Err(e) => {
            ctx.report.failed.push((dir_name, e));
            return;
        }
    };
    let mut cache = HashMap::new();
    let mut jobs = Vec::new();
    let (files, left_out) = walk_files(dir);
    ctx.report.failed.extend(left_out);
    for f in files {
        if ctx.stopped() {
            return;
        }
        let rel: Vec<String> = f
            .parent()
            .and_then(|p| p.strip_prefix(dir).ok())
            .map(|p| {
                p.components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        match folder_for(ctx, base, &rel, &mut cache) {
            Ok(folder) => jobs.extend(file_job(ctx, folder, &f, false)),
            Err(e) => ctx.report.failed.push((f.display().to_string(), e)),
        }
    }
    import_files(ctx, jobs);
}

fn import_archive(
    ctx: &mut Ctx,
    target: Option<i64>,
    first: &Path,
    parts: &[PathBuf],
    password: Option<&str>,
    own_folder: bool,
) {
    let shown = first
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut reader = match open_archive(parts, password) {
        Ok(r) => r,
        Err(e) if is_password_error(&e) => {
            let msg = if password.is_some() {
                "wrong password"
            } else {
                "needs a password"
            };
            ctx.report.failed.push((shown, msg.into()));
            return;
        }
        Err(e) => {
            ctx.report.failed.push((shown, e.to_string()));
            return;
        }
    };
    if archive_encrypted(&reader) && password.is_none() {
        ctx.report.failed.push((shown, "needs a password".into()));
        return;
    }
    let base = if own_folder {
        match ctx.folder(target, &archive_stem(&shown)) {
            Ok(id) => Some(id),
            Err(e) => {
                ctx.report.failed.push((shown, e));
                return;
            }
        }
    } else {
        target
    };
    ctx.s.mark_dirty();
    let mut cache = HashMap::new();
    let mut first_failure: Option<String> = None;
    let res = reader.for_each_entries(|entry, rd| {
        if ctx.stopped() {
            return Ok(false);
        }
        // (Empty files have no data stream, but they are files.)
        if !is_archived_file(entry) {
            return Ok(true);
        }
        if ctx.folder_gone(base) {
            return Ok(false); // the rest has nowhere to go
        }
        let full = entry.name.replace('\\', "/");
        let mut segs: Vec<String> = full
            .split('/')
            .filter(|s| !s.is_empty() && *s != "." && *s != "..")
            .map(String::from)
            .collect();
        let Some(name) = segs.pop() else {
            return Ok(true);
        };
        if is_junk(&name) {
            ctx.skip(&name);
            ctx.done += 1;
            io::copy(rd, &mut io::sink())?; // keep the stream in step
            return Ok(true);
        }
        let folder = match folder_for(ctx, base, &segs, &mut cache) {
            Ok(f) => f,
            Err(e) => {
                ctx.report.failed.push((full, e));
                io::copy(rd, &mut io::sink())?;
                return Ok(true);
            }
        };
        if ctx.folder_gone(folder) {
            ctx.done += 1;
            io::copy(rd, &mut io::sink())?;
            return Ok(true);
        }
        let mtime = if entry.has_last_modified_date {
            secs_of(entry.last_modified_date.into())
        } else {
            None
        };
        let r = add_one(ctx, folder, &name, rd, mtime);
        if let (Err(e), Some(f)) = (&r, folder)
            && e == FOLDER_GONE
        {
            ctx.note_gone(f);
            ctx.done += 1;
            return Ok(true);
        }
        if let Err(e) = &r
            && !ctx.stopped()
        {
            // A read error inside an archive (wrong password, damage) means
            // the rest of this archive can't be trusted either.
            first_failure = Some(e.clone());
            record(ctx, &name, r);
            return Ok(false);
        }
        record(ctx, &name, r);
        Ok(true)
    });
    if ctx.full {
        // Already said once, for the whole import.
    } else if let Some(f) = first_failure {
        let msg = if password.is_some() && ctx.report.imported == 0 {
            format!("stopped: {f} (is the password right?)")
        } else {
            format!("stopped: {f}")
        };
        ctx.report.failed.push((shown, msg));
    } else if let Err(e) = res
        && !ctx.stopped()
    {
        ctx.report.failed.push((shown, e.to_string()));
    }
}

/// The files of a .zip, one after the other. (Each is packed on its own: a damaged one doesn't take the others with it.)
fn import_zip(ctx: &mut Ctx, target: Option<i64>, path: &Path, list: &[unzip::Entry], key: Option<&unzip::Key>, own_folder: bool) {
    let shown = display_name(&path.to_string_lossy());
    let mut f = match File::open(path) {
        Ok(f) => f,
        Err(e) => return ctx.report.failed.push((shown, e.to_string())),
    };
    let base = if own_folder {
        match ctx.folder(target, &archive_stem(&shown)) {
            Ok(id) => Some(id),
            Err(e) => return ctx.report.failed.push((shown, e)),
        }
    } else {
        target
    };
    let mut cache = HashMap::new();
    let mut sure = key.is_none_or(|k| k.sure);
    for e in list {
        if ctx.stopped() || ctx.folder_gone(base) {
            return;
        }
        // Names that lead elsewhere ("../", "/", "C:\\") only ever become folders inside this one.
        let full = e.name.replace('\\', "/");
        let mut segs: Vec<String> = full.split('/').filter(|s| !s.is_empty() && *s != "." && *s != "..").map(String::from).collect();
        let Some(name) = segs.pop() else { continue };
        match e.kind {
            unzip::Kind::Dir => continue,
            unzip::Kind::Link => {
                ctx.report.failed.push((full, "a link to somewhere else, so it was left out".into()));
                continue;
            }
            unzip::Kind::File => {}
        }
        if is_junk(&name) {
            ctx.skip(&name);
            ctx.done += 1;
            continue;
        }
        let folder = match folder_for(ctx, base, &segs, &mut cache) {
            Ok(f) => f,
            Err(why) => {
                ctx.report.failed.push((full, why));
                ctx.done += 1;
                continue;
            }
        };
        if ctx.folder_gone(folder) {
            ctx.done += 1;
            continue;
        }
        let r = unzip::open(&mut f, e, key).and_then(|mut rd| add_one(ctx, folder, &name, &mut rd, e.mtime));
        if let (Err(why), Some(f)) = (&r, folder)
            && why == FOLDER_GONE
        {
            ctx.note_gone(f);
            ctx.done += 1;
            continue;
        }
        // Only the start of a big file was tried with the password. The first one read to its end tells.
        if e.locked() && !sure && !ctx.stopped() {
            match &r {
                Ok(_) => sure = true,
                Err(why) if why.contains(unzip::DAMAGED) || why == unzip::WRONG => {
                    ctx.report.failed.push((shown, "wrong password".into()));
                    return;
                }
                Err(_) => {}
            }
        }
        record(ctx, &name, r);
    }
}

/// Run one import job. `progress` is called a few times a second.
pub fn run(
    s: &Session,
    job: &Job,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&Progress),
) -> Report {
    run_with(s, job, &Extra::default(), cancel, progress)
}

pub fn run_with(
    s: &Session,
    job: &Job,
    extra: &Extra,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&Progress),
) -> Report {
    let started = Instant::now();
    let (sources, errors) = classify(&job.paths, job.keep_archives);
    let sources: Vec<Source> = sources.into_iter().map(|src| unlock(src, job.password.as_ref())).collect();
    let bytes = AtomicU64::new(0);
    let mut ctx = Ctx {
        s,
        extra,
        cancel,
        bytes: &bytes,
        report: Report {
            job: job.id,
            failed: errors,
            ..Default::default()
        },
        done: 0,
        total: 0,
        source: String::new(),
        last_emit: Instant::now() - Duration::from_secs(1),
        last_save: Instant::now(),
        progress,
        full: false,
        gone: HashSet::new(),
    };
    // Count first so the progress bar is honest (and see how much room it needs).
    let size_of = |p: &Path| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    let mut need: u64 = 0;
    for src in &sources {
        ctx.total += match src {
            Source::File(p) => {
                need += size_of(p);
                1
            }
            Source::Dir(d) => {
                let files = walk_files(d).0;
                need += files.iter().filter(|f| !is_junk(&f.to_string_lossy())).map(|f| size_of(f)).sum::<u64>();
                files.len()
            }
            Source::Archive { first, parts } => {
                // Packed files are usually about their archive's size (pictures and videos don't shrink).
                need += parts.iter().map(|p| size_of(p)).sum::<u64>();
                let i = archive_info(first, parts);
                if i.needs_password && i.media == 0 {
                    open_archive(parts, job.password.as_ref().and_then(|p| p.of(first)))
                        .map(|r| r.archive().files.iter().filter(|f| is_archived_file(f)).count())
                        .unwrap_or(0)
                } else {
                    i.media
                }
            }
            Source::Zip(_, list, _) => {
                need = list.iter().fold(need, |n, e| n.saturating_add(e.size));
                list.iter().filter(|e| e.kind == unzip::Kind::File).count()
            }
            Source::PackedZip(p, _) => {
                need += size_of(p);
                1
            }
        };
    }
    // Not enough room for it all: one clear message before anything is added.
    let root = s.vault().root().to_path_buf();
    if let Some(free) = crate::diskspace::free_bytes(&root)
        && free < need.saturating_add(64 << 20)
    {
        ctx.report.failed.push((
            FULL_NAME.into(),
            format!(
                "There isn't enough free space on the vault's drive for this import: it needs about {}, and {} is free. Free up some space there, or import fewer files at a time.",
                crate::diskspace::size_text(need),
                crate::diskspace::size_text(free)
            ),
        ));
        ctx.full = true;
    }
    ctx.emit("", true);
    let mut loose: Vec<FileJob> = Vec::new();
    for (i, src) in sources.iter().enumerate() {
        if ctx.stopped() {
            break;
        }
        match src {
            Source::File(p) => {
                // Files dropped on their own are imported together, several at once.
                loose.extend(file_job(&mut ctx, job.target, p, true));
                if !matches!(sources.get(i + 1), Some(Source::File(_))) {
                    import_files(&mut ctx, std::mem::take(&mut loose));
                }
            }
            Source::Dir(d) => {
                ctx.source = d
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                import_dir(&mut ctx, job.target, d)
            }
            Source::Zip(p, list, key) => {
                ctx.source = display_name(&p.to_string_lossy());
                import_zip(&mut ctx, job.target, p, list, key.as_ref(), job.archive_folder)
            }
            Source::PackedZip(p, why) => {
                let one: Vec<FileJob> = file_job(&mut ctx, job.target, p, true).into_iter().collect();
                import_files(&mut ctx, one);
                if !ctx.stopped() {
                    ctx.report.notes.push((display_name(&p.to_string_lossy()), format!("added as it is, not unpacked: {why}")));
                }
            }
            Source::Archive { first, parts } => {
                ctx.source = first
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                import_archive(
                    &mut ctx,
                    job.target,
                    first,
                    parts,
                    job.password.as_ref().and_then(|p| p.of(first)),
                    job.archive_folder,
                )
            }
        }
    }
    ctx.report.cancelled = ctx.stopped();
    ctx.report.bytes = ctx.bytes.load(Ordering::Relaxed);
    ctx.report.seconds = started.elapsed().as_secs_f64();
    ctx.emit("", true);
    if !s.is_closed() {
        // Ended, or stopped by hand. (Locked: the note stays, and it is offered again.)
        if let Some(id) = extra.noted {
            let _ = unfinished::end(&s.db(), id);
        }
        let _ = s.save();
        let homes = library::homes_of(&s.db(), &ctx.report.ids).unwrap_or_default();
        ctx.report.folders = homes.len();
        ctx.report.folder = if let [(one, _)] = homes[..] { one } else { None };
        (ctx.report.elsewhere, ctx.report.elsewhere_bytes) = there_before(&s.db(), &ctx.report.ids).unwrap_or_default();
    }
    ctx.report
}

/// Which of these new items were in the vault already, in another folder: (the
/// new one, the one there before), and how much space the new ones take.
fn there_before(conn: &Connection, ids: &[i64]) -> rusqlite::Result<(Vec<(i64, i64)>, i64)> {
    // (The same file twice in one import isn't meant: those came together.)
    let Some(first) = ids.iter().min() else { return Ok(Default::default()) };
    let mut st = conn.prepare(
        "SELECT o.id, n.size FROM media n JOIN media o ON o.sha256 = n.sha256 AND o.size = n.size \
         WHERE n.id = ?1 AND n.size > 0 AND o.id < ?2 AND o.deleted_at IS NULL AND o.object_id <> n.object_id ORDER BY o.copy_of IS NOT NULL, o.id LIMIT 1",
    )?;
    let mut out = (Vec::new(), 0);
    for id in ids {
        if let Some((there, size)) = st.query_row([id, first], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))).optional()? {
            out.0.push((*id, there));
            out.1 += size;
        }
    }
    Ok(out)
}

/// What Ctrl+Z after an import put in the trash (for doing it again).
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TakenBack {
    pub items: Vec<i64>,
    pub folders: Vec<i64>,
}

/// Undo an import: its items go to the trash, with the viewable copies made of
/// them since, and so do the folders it made that hold nothing else.
pub fn take_back(conn: &Connection, ids: &[i64], folders: &[i64]) -> Result<TakenBack, String> {
    let e = crate::util::sql_err;
    crate::util::whole(conn, |c| {
        let mut all = ids.to_vec();
        for id in ids {
            // (Only one made after it: an older one was yours before.)
            all.extend(playable::linked_copy(c, *id).map_err(e)?.filter(|copy| copy > id));
        }
        let (list, args) = library::id_list(&all);
        let items: Vec<i64> = c
            .prepare(&format!("SELECT id FROM media WHERE deleted_at IS NULL AND id IN ({list}) ORDER BY id"))
            .map_err(e)?
            .query_map(rusqlite::params_from_iter(args), |r| r.get(0))
            .map_err(e)?
            .collect::<rusqlite::Result<_>>()
            .map_err(e)?;
        library::trash_items(c, &items)?;
        let mut gone = Vec::new();
        // The inner ones first.
        for &f in folders.iter().rev() {
            let used: bool = c
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM media WHERE folder_id = ?1 AND deleted_at IS NULL) \
                     OR EXISTS(SELECT 1 FROM folders WHERE parent_id = ?1 AND deleted_at IS NULL)",
                    [f],
                    |r| r.get(0),
                )
                .map_err(e)?;
            if !used && library::folder_exists(c, f)? {
                library::trash_folder(c, f)?;
                gone.insert(0, f);
            }
        }
        Ok(TakenBack { items, folders: gone })
    })
}

/// Add a file made inside the app (a saved video frame, a GIF made from a
/// video) straight from memory. Returns the new item's id.
pub fn add_bytes(
    s: &Session,
    folder: Option<i64>,
    name: &str,
    bytes: &[u8],
) -> Result<i64, String> {
    let kind = kind_for(name, bytes);
    let id = add_bytes_as(s, folder, name, bytes, kind)?;
    if playable::window_cant_show(&ext_of(name), kind) {
        let _ = playable::mark_unshowable(&s.db(), id);
    }
    Ok(id)
}

/// `add_bytes` with the kind chosen by the caller (files received from the
/// phone in formats the window can't show: transfer/playable.rs).
pub fn add_bytes_as(
    s: &Session,
    folder: Option<i64>,
    name: &str,
    bytes: &[u8],
    kind: &'static str,
) -> Result<i64, String> {
    if let Some(f) = folder {
        let live: bool = s
            .db()
            .query_row(
                "SELECT 1 FROM folders WHERE id = ? AND deleted_at IS NULL",
                [f],
                |_| Ok(()),
            )
            .is_ok();
        if !live {
            return Err("The folder no longer exists.".into());
        }
    }
    let (id, written) = s
        .vault()
        .add_object(ObjectKind::Media, bytes)
        .map_err(|e| e.to_string())?;
    let db = s.db();
    let inserted = db.execute(
        "INSERT INTO media(object_id, folder_id, kind, original_name, ext, size, sha256, imported_at, taken_at, thumb_object_id) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9)",
        params![id.to_hex(), folder, kind, name, ext_of(name), written.plaintext_len as i64, written.sha256_hex, now_secs(), first_thumb(kind)],
    );
    if let Err(err) = inserted {
        drop(db);
        // Not recorded: the stored file isn't left behind.
        let _ = s.vault().delete_object(ObjectKind::Media, &id);
        return Err(err.to_string());
    }
    let new_id = db.last_insert_rowid();
    drop(db);
    s.mark_dirty();
    Ok(new_id)
}

/// The library was changed and doesn't list these stored files any more: it
/// is saved, and they go with that save (those that something still uses
/// stay). A save that fails, or a crash before it, leaves both as they were;
/// after it, neither the library nor the pack index knows them.
pub fn remove_objects(s: &Session, o: &library::Orphans) -> Result<(), String> {
    let ids = |list: &[String]| -> Vec<ObjectId> { list.iter().filter_map(|x| ObjectId::from_hex(x).ok()).collect() };
    let thumbs = ids(&o.thumbs);
    // Thumbnail pages holding a copy of one of these thumbnails go too.
    crate::thumbpages::drop_pages_holding(s, &thumbs);
    for id in ids(&o.media) {
        s.delete_after_save(ObjectKind::Media, id);
    }
    for id in thumbs {
        s.delete_after_save(ObjectKind::Thumbnail, id);
    }
    s.mark_dirty();
    s.save()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session;
    use std::fs;

    fn names(s: &Session, folder: Option<i64>) -> Vec<String> {
        let mut v: Vec<String> = library::query_items(
            &s.db(),
            &library::ItemFilter {
                folder: Some(folder),
                ..Default::default()
            },
        )
        .unwrap()
        .into_iter()
        .map(|i| i.name)
        .collect();
        v.sort();
        v
    }

    #[test]
    fn kinds_and_names() {
        assert_eq!(kind_by_ext("A.JPG"), Some("image"));
        assert_eq!(kind_by_ext("x.webm"), Some("video"));
        assert_eq!(kind_by_ext("x.gif"), Some("gif"));
        assert_eq!(kind_by_ext("notes.txt"), Some("text"));
        assert_eq!(kind_by_ext("Book.PDF"), Some("pdf"));
        assert_eq!(kind_by_ext("setup.exe"), None);
        assert!(
            is_archive_name("Beach.7z") && is_archive_name("b.7z.002") && !is_archive_name("b.zip")
        );
        assert_eq!(archive_stem("Beach 2024.7z.001"), "Beach 2024");
        assert_eq!(archive_stem("x.7z"), "x");
        let mut anim = b"RIFF\0\0\0\0WEBPVP8X\0\0\0\0\x02".to_vec();
        anim.resize(32, 0);
        assert!(is_animated_webp(&anim));
        assert_eq!(kind_for("a.webp", &anim), "gif");
        assert_eq!(kind_for("a.webp", b"RIFF"), "image");
        // Everything else is stored too: music as audio, the rest as files.
        for n in ["a.mp3", "b.M4A", "c.aac", "d.flac", "e.wav", "f.ogg", "g.oga", "h.opus", "i.weba"] {
            assert_eq!(stored_kind(n), "audio", "{n}");
        }
        assert_eq!(stored_kind("setup.exe"), "file");
        assert_eq!(stored_kind("Report.DOCX"), "file");
        assert_eq!(stored_kind("backup.zip"), "file");
        assert_eq!(stored_kind("no extension"), "file");
        assert_eq!(stored_kind("a.jpg"), "image");
        assert_eq!(kind_for("song.mp3", b"ID3"), "audio");
        for j in ["Thumbs.db", "desktop.ini", ".DS_Store", "~$Report.docx", "._a.jpg", "sub/dir/thumbs.db", "ehthumbs.db"] {
            assert!(is_junk(j), "{j}");
        }
        for n in ["a.db", "desktop.ini.txt", "Report.docx", "x~$y.txt"] {
            assert!(!is_junk(n), "{n}");
        }
    }

    #[test]
    fn any_file_is_stored_and_a_7z_can_stay_packed() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path());
        let src = t.path().join("Mixed");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("song.mp3"), b"ID3 music").unwrap();
        fs::write(src.join("Report.docx"), b"PK docx").unwrap();
        fs::write(src.join("backup.zip"), b"PK zip").unwrap();
        fs::write(src.join("desktop.ini"), b"[x]").unwrap();
        fs::write(src.join("~$Report.docx"), b"lock").unwrap();
        let summary = inspect(&[src.display().to_string()]);
        assert_eq!((summary.files, summary.unsupported), (3, 2));
        let r = run(&s, &job(vec![src.display().to_string()], None), &AtomicBool::new(false), &mut |_| {});
        assert!(r.failed.is_empty(), "{:?}", r.failed);
        assert_eq!((r.imported, r.skipped_count), (3, 2));
        let mixed = library::find_child(&s.db(), None, "Mixed").unwrap().unwrap();
        let kinds: Vec<(String, String)> = s
            .db()
            .prepare("SELECT original_name, kind FROM media WHERE folder_id = ? ORDER BY original_name")
            .unwrap()
            .query_map([mixed], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            kinds,
            vec![
                ("Report.docx".to_string(), "file".to_string()),
                ("backup.zip".to_string(), "file".to_string()),
                ("song.mp3".to_string(), "audio".to_string()),
            ]
        );
        // Other files never wait for a thumbnail; music waits (its length is looked up then).
        let thumb = |n: &str| -> Option<String> {
            s.db().query_row("SELECT thumb_object_id FROM media WHERE original_name = ?", [n], |r| r.get(0)).unwrap()
        };
        assert_eq!(thumb("Report.docx").as_deref(), Some(""));
        assert_eq!(thumb("song.mp3"), None);
        // A .7z is unpacked (any kind inside is kept), or stored as it is when asked.
        let arc = t.path().join("Box.7z");
        make_7z(&arc, None, false, &[("a.jpg", b"jpeg"), ("notes.odt", b"odt"), ("Thumbs.db", b"x")]);
        assert_eq!(inspect(&[arc.display().to_string()]).archives[0].media, 2);
        let r = run(&s, &job(vec![arc.display().to_string()], None), &AtomicBool::new(false), &mut |_| {});
        assert_eq!((r.imported, r.skipped_count), (2, 1));
        let unpacked = library::find_child(&s.db(), None, "Box").unwrap().unwrap();
        assert_eq!(names(&s, Some(unpacked)), vec!["a.jpg", "notes.odt"]);
        let keep = Job { keep_archives: true, ..job(vec![arc.display().to_string()], None) };
        let r = run(&s, &keep, &AtomicBool::new(false), &mut |_| {});
        assert_eq!(r.imported, 1);
        let packed: (String, i64) = s
            .db()
            .query_row("SELECT kind, size FROM media WHERE original_name = 'Box.7z' AND folder_id IS NULL", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!(packed, ("file".to_string(), fs::metadata(&arc).unwrap().len() as i64));
        // The originals outside the vault are left as they were.
        assert!(arc.is_file() && src.join("song.mp3").is_file());
    }

    #[test]
    fn imports_files_and_folders_with_structure_and_dedup() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(
            t.path().to_str().unwrap(),
            "V",
            "long enough pw",
            vault_core::KdfParams::TEST_ONLY,
        )
        .unwrap();
        let src = t.path().join("Trips");
        fs::create_dir_all(src.join("Beach")).unwrap();
        fs::write(src.join("a.jpg"), b"aaa").unwrap();
        fs::write(src.join("Beach/b.mp4"), b"bbb").unwrap();
        fs::write(src.join("Beach/Thumbs.db"), b"x").unwrap();
        let loose = t.path().join("loose.png");
        fs::write(&loose, b"ccc").unwrap();

        let target = library::create_folder(&s.db(), None, "Inbox").unwrap();
        let job = Job {
            id: 1,
            paths: vec![src.display().to_string(), loose.display().to_string()],
            target: Some(target),
            password: None,
            archive_folder: true, keep_archives: false,
        };
        let cancel = AtomicBool::new(false);
        let mut events = 0;
        let r = run(&s, &job, &cancel, &mut |_| events += 1);
        assert_eq!(r.imported, 3);
        assert_eq!(r.skipped_count, 1);
        assert!(r.failed.is_empty(), "{:?}", r.failed);
        assert!(events >= 2);

        let trips = library::find_child(&s.db(), Some(target), "Trips")
            .unwrap()
            .unwrap();
        let beach = library::find_child(&s.db(), Some(trips), "Beach")
            .unwrap()
            .unwrap();
        assert_eq!(names(&s, Some(trips)), vec!["a.jpg"]);
        assert_eq!(names(&s, Some(beach)), vec!["b.mp4"]);
        assert_eq!(names(&s, Some(target)), vec!["loose.png"]);

        // Same drop again: folders merge, files are recognised as duplicates.
        let r2 = run(&s, &Job { id: 2, ..job }, &cancel, &mut |_| {});
        assert_eq!(r2.imported, 0);
        assert_eq!(r2.duplicates, 3);
        assert_eq!(
            s.vault().list_objects(ObjectKind::Media).unwrap().len(),
            3,
            "duplicate copies are removed"
        );

        // The library was saved: reopening shows the same items.
        let path = s.info().path;
        drop(s);
        let s2 = session::unlock(&path, "long enough pw").unwrap();
        assert_eq!(s2.info().items, 3);
    }

    #[test]
    fn several_files_at_once_keep_their_order_and_contents() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path());
        let src = t.path().join("Many");
        fs::create_dir_all(src.join("sub")).unwrap();
        let mut want: Vec<(String, Vec<u8>)> = Vec::new();
        for i in 0..40usize {
            // Small, middling and (for tests) big files; some the same.
            let len = [10, 3000, 70_000, 200_000][i % 4] + i;
            let data: Vec<u8> = (0..len).map(|k| (k * 31 + i * 7) as u8).collect();
            let name = format!("f{i:02}.jpg");
            fs::write(src.join(&name), &data).unwrap();
            want.push((name, data));
        }
        fs::write(src.join("twin.jpg"), &want[5].1).unwrap(); // same as f05, same folder
        fs::write(src.join("sub/f05.jpg"), &want[5].1).unwrap(); // another folder: kept
        let cancel = AtomicBool::new(false);
        let mut last = None;
        let r = run(&s, &job(vec![src.display().to_string()], None), &cancel, &mut |p| last = Some((p.done, p.total)));
        assert!(r.failed.is_empty(), "{:?}", r.failed);
        assert_eq!((r.imported, r.duplicates), (41, 1));
        assert_eq!(last, Some((42, 42)));
        let many = library::find_child(&s.db(), None, "Many").unwrap().unwrap();
        // In the order they were found (by id), with the right bytes.
        let rows: Vec<(String, String, i64)> = s
            .db()
            .prepare("SELECT original_name, object_id, size FROM media WHERE folder_id = ? ORDER BY id")
            .unwrap()
            .query_map([many], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(rows.iter().map(|r| r.0.clone()).collect::<Vec<_>>(), want.iter().map(|w| w.0.clone()).collect::<Vec<_>>());
        for ((_, obj, size), (_, data)) in rows.iter().zip(&want) {
            let back = s.vault().read_object(ObjectKind::Media, &ObjectId::from_hex(obj).unwrap()).unwrap();
            assert_eq!(*size as usize, data.len());
            assert!(back.as_slice() == data.as_slice());
        }
        let sub = library::find_child(&s.db(), Some(many), "sub").unwrap();
        assert_eq!(names(&s, sub), vec!["f05.jpg"]);
        // The duplicate never took up space.
        assert_eq!(s.vault().list_objects(ObjectKind::Media).unwrap().len(), 41);
        // Loose files dropped together, too.
        let loose: Vec<String> = (0..6).map(|i| {
            let p = t.path().join(format!("loose{i}.png"));
            fs::write(&p, vec![i as u8; 1000 + i * 30_000]).unwrap();
            p.display().to_string()
        }).collect();
        let r = run(&s, &job(loose, None), &cancel, &mut |_| {});
        assert_eq!(r.imported, 6);
        assert_eq!(names(&s, None), (0..6).map(|i| format!("loose{i}.png")).collect::<Vec<_>>());
    }

    #[test]
    fn a_big_duplicate_is_never_written() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path());
        let src = t.path().join("Big");
        fs::create_dir_all(&src).unwrap();
        // Bigger than the (test) in-memory limit: streamed in.
        let data: Vec<u8> = (0..300_000u32).map(|k| (k * 7) as u8).collect();
        fs::write(src.join("film.mp4"), &data).unwrap();
        let mut other = data.clone();
        other[0] ^= 1;
        fs::write(src.join("same size.mp4"), &other).unwrap();
        let cancel = AtomicBool::new(false);
        let r = run(&s, &job(vec![src.display().to_string()], None), &cancel, &mut |_| {});
        assert_eq!((r.imported, r.duplicates), (2, 0), "same size but different: both kept");
        let packs = || -> u64 { fs::read_dir(s.vault().root().join("packs")).unwrap().flatten().map(|e| e.metadata().unwrap().len()).sum() };
        let before = packs();
        let r = run(&s, &job(vec![src.display().to_string()], None), &cancel, &mut |_| {});
        assert_eq!((r.imported, r.duplicates), (0, 2));
        assert_eq!(packs(), before, "nothing was written for them");
        assert_eq!(s.vault().list_objects(ObjectKind::Media).unwrap().len(), 2);
    }

    #[test]
    fn a_full_drive_stops_an_import_with_one_message() {
        let _turn = crate::diskspace::TEST_TURN.lock().unwrap_or_else(|e| e.into_inner());
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path());
        let files: Vec<String> = (0..5)
            .map(|i| {
                let p = t.path().join(format!("p{i}.jpg"));
                fs::write(&p, vec![i as u8; 50_000]).unwrap();
                p.display().to_string()
            })
            .collect();
        let root = s.vault().root().to_path_buf();
        crate::diskspace::set_test_free(&root, Some(10 << 20));
        let r = run(&s, &job(files.clone(), None), &AtomicBool::new(false), &mut |_| {});
        crate::diskspace::set_test_free(&root, None);
        assert_eq!(r.imported, 0);
        assert_eq!(r.failed.len(), 1, "{:?}", r.failed);
        assert_eq!(r.failed[0].0, FULL_NAME);
        assert!(r.failed[0].1.contains("isn't enough free space"));
        // With room it goes in.
        let r = run(&s, &job(files, None), &AtomicBool::new(false), &mut |_| {});
        assert_eq!((r.imported, r.failed.len()), (5, 0));
    }

    fn make_7z(path: &Path, password: Option<&str>, encrypt_names: bool, files: &[(&str, &[u8])]) {
        use sevenz_rust2::encoder_options::AesEncoderOptions;
        use sevenz_rust2::{ArchiveEntry, ArchiveWriter, EncoderConfiguration};
        let mut w = ArchiveWriter::create(path).unwrap();
        let mut methods = vec![EncoderConfiguration::new(EncoderMethod::COPY)];
        if let Some(pw) = password {
            methods.insert(
                0,
                EncoderConfiguration::new(EncoderMethod::AES256_SHA256)
                    .with_options(AesEncoderOptions::new(Password::from(pw)).into()),
            );
            w.set_encrypt_header(encrypt_names);
        }
        w.set_content_methods(methods);
        for (name, data) in files {
            // (An empty file has no data stream in a .7z.)
            w.push_archive_entry(ArchiveEntry::new_file(name), (!data.is_empty()).then_some(*data))
                .unwrap();
        }
        w.finish().unwrap();
    }

    fn vault(t: &Path) -> Session {
        session::create(
            t.to_str().unwrap(),
            "V",
            "long enough pw",
            vault_core::KdfParams::TEST_ONLY,
        )
        .unwrap()
        .0
    }

    fn job(paths: Vec<String>, pw: Option<&str>) -> Job {
        Job {
            id: 1,
            paths,
            target: None,
            password: pw.map(Passwords::from),
            archive_folder: true, keep_archives: false,
        }
    }

    #[test]
    fn encrypted_7z_with_hidden_names_imports_straight_into_folders() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path());
        let arc = t.path().join("Beach 2024.7z");
        let big: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
        make_7z(
            &arc,
            Some("s3cret"),
            true,
            &[
                ("People/Alex/a.jpg", b"jpeg"),
                ("clip.mp4", &big),
                ("setup.exe", b"x"),
                ("Thumbs.db", b"x"),
            ],
        );

        let info = &inspect(&[arc.display().to_string()]).archives[0];
        assert!(info.needs_password);
        assert!(check_password(&arc.display().to_string(), "nope").is_err());
        check_password(&arc.display().to_string(), "s3cret").unwrap();

        let cancel = AtomicBool::new(false);
        let r = run(
            &s,
            &job(vec![arc.display().to_string()], None),
            &cancel,
            &mut |_| {},
        );
        assert_eq!(r.imported, 0);
        assert_eq!(r.failed[0].1, "needs a password");
        let r = run(
            &s,
            &job(vec![arc.display().to_string()], Some("wrong")),
            &cancel,
            &mut |_| {},
        );
        assert_eq!((r.imported, r.failed[0].1.as_str()), (0, "wrong password"));
        assert!(
            s.vault()
                .list_objects(ObjectKind::Media)
                .unwrap()
                .is_empty()
        );

        let r = run(
            &s,
            &job(vec![arc.display().to_string()], Some("s3cret")),
            &cancel,
            &mut |_| {},
        );
        assert!(r.failed.is_empty(), "{:?}", r.failed);
        assert_eq!((r.imported, r.skipped_count), (3, 1));
        let beach = library::find_child(&s.db(), None, "Beach 2024")
            .unwrap()
            .unwrap();
        let people = library::find_child(&s.db(), Some(beach), "People").unwrap();
        let alex = library::find_child(&s.db(), people, "Alex")
            .unwrap()
            .unwrap();
        assert_eq!(names(&s, Some(beach)), vec!["clip.mp4", "setup.exe"]);
        assert_eq!(names(&s, Some(alex)), vec!["a.jpg"]);
        let clip = library::query_items(
            &s.db(),
            &library::ItemFilter {
                folder: Some(Some(beach)),
                ..Default::default()
            },
        )
        .unwrap()
        .into_iter()
        .find(|i| i.name == "clip.mp4")
        .unwrap()
        .id;
        let obj: String = s
            .db()
            .query_row("SELECT object_id FROM media WHERE id = ?", [clip], |r| {
                r.get(0)
            })
            .unwrap();
        let got = s
            .vault()
            .read_object(ObjectKind::Media, &ObjectId::from_hex(&obj).unwrap())
            .unwrap();
        assert_eq!(&got[..], &big[..], "archive contents arrive byte-for-byte");
    }

    #[test]
    fn encrypted_7z_with_visible_names_and_wrong_password_stops_cleanly() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path());
        let arc = t.path().join("x.7z");
        make_7z(
            &arc,
            Some("pw"),
            false,
            &[("a.jpg", b"aaaa"), ("b.jpg", b"bbbb")],
        );
        let info = &inspect(&[arc.display().to_string()]).archives[0];
        assert!(info.needs_password);
        assert_eq!(info.media, 2);
        let cancel = AtomicBool::new(false);
        let r = run(
            &s,
            &job(vec![arc.display().to_string()], Some("bad")),
            &cancel,
            &mut |_| {},
        );
        assert_eq!(r.imported, 0);
        assert!(!r.failed.is_empty());
        assert!(
            s.vault()
                .list_objects(ObjectKind::Media)
                .unwrap()
                .is_empty(),
            "no garbage left behind"
        );
        let r = run(
            &s,
            &job(vec![arc.display().to_string()], Some("pw")),
            &cancel,
            &mut |_| {},
        );
        assert_eq!(r.imported, 2);
    }

    #[test]
    fn split_archive_from_any_part() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path());
        let whole = t.path().join("whole.7z");
        let data: Vec<u8> = (0..500_000u32).map(|i| (i * 7) as u8).collect();
        make_7z(
            &whole,
            Some("pw"),
            true,
            &[("v.webm", &data), ("p.png", b"png")],
        );
        let bytes = fs::read(&whole).unwrap();
        fs::remove_file(&whole).unwrap();
        for (i, chunk) in bytes.chunks(200_000).enumerate() {
            fs::write(t.path().join(format!("Clips.7z.{:03}", i + 1)), chunk).unwrap();
        }
        let cancel = AtomicBool::new(false);
        let part2 = t.path().join("Clips.7z.002").display().to_string();
        let part1 = t.path().join("Clips.7z.001").display().to_string();
        let r = run(
            &s,
            &job(vec![part2, part1], Some("pw")),
            &cancel,
            &mut |_| {},
        );
        assert!(r.failed.is_empty(), "{:?}", r.failed);
        assert_eq!(r.imported, 2, "both parts dropped = one archive");
        assert!(
            library::find_child(&s.db(), None, "Clips")
                .unwrap()
                .is_some()
        );

        fs::remove_file(t.path().join("Clips.7z.001")).unwrap();
        let s2 = inspect(&[t.path().join("Clips.7z.003").display().to_string()]);
        assert_eq!(s2.unsupported, 1, "missing first part is reported");
    }

    /// Run `f` on a thread of its own; fail instead of waiting for ever.
    fn within<T: Send + 'static>(secs: u64, f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        rx.recv_timeout(Duration::from_secs(secs)).expect("it never ended")
    }

    /// Endless data; Cancel is pressed while the second piece is read.
    struct CancelsItself {
        cancel: std::sync::Arc<AtomicBool>,
        reads: usize,
    }

    impl Read for CancelsItself {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.reads += 1;
            if self.reads == 2 {
                self.cancel.store(true, Ordering::SeqCst);
            }
            buf.fill(7);
            Ok(buf.len())
        }
    }

    #[test]
    fn cancel_in_the_middle_of_a_file_ends_every_way_of_reading_it() {
        use std::sync::Arc;
        for way in 0..4 {
            let out = within(60, move || {
                let t = tempfile::tempdir().unwrap();
                let s = vault(t.path());
                let cancel = Arc::new(AtomicBool::new(false));
                let bytes = AtomicU64::new(0);
                let mut tap = Tap { inner: CancelsItself { cancel: cancel.clone(), reads: 0 }, head: Vec::new(), bytes: &bytes, cancel: &cancel, s: &s };
                let v = s.vault();
                match way {
                    0 => v.add_object(ObjectKind::Media, &mut tap).map(|_| ()).map_err(|e| e.to_string()),
                    1 => v.encrypt_to_memory(ObjectKind::Media, &mut tap, 50 << 20).map(|_| ()).map_err(|e| e.to_string()),
                    2 => vault_core::stream::sha256_of(&mut tap).map(|_| ()).map_err(|e| e.to_string()),
                    _ => io::copy(&mut tap, &mut io::sink()).map(|_| ()).map_err(|e| e.to_string()),
                }
            });
            assert!(out.is_err(), "way {way}");
        }
    }

    /// 60 files in a folder: small ones and (for tests) big ones.
    fn sixty(dir: &Path) -> String {
        let src = dir.join("Many");
        fs::create_dir_all(&src).unwrap();
        for i in 0..60usize {
            fs::write(src.join(format!("f{i:02}.jpg")), vec![i as u8 + 1; [2000, 60_000, 400_000][i % 3]]).unwrap();
        }
        src.display().to_string()
    }

    #[test]
    fn cancel_from_the_progress_of_several_files() {
        let (r, rows, stored) = within(120, || {
            let t = tempfile::tempdir().unwrap();
            let s = vault(t.path());
            let cancel = AtomicBool::new(false);
            let r = run(&s, &job(vec![sixty(t.path())], None), &cancel, &mut |p| {
                if p.done == 3 {
                    cancel.store(true, Ordering::SeqCst);
                }
                std::thread::sleep(crate::throttle::GAP); // so that every file is told
            });
            let rows: i64 = s.db().query_row("SELECT COUNT(*) FROM media", [], |r| r.get(0)).unwrap();
            let stored = s.vault().list_objects(ObjectKind::Media).unwrap().len();
            (r, rows, stored)
        });
        assert!(r.cancelled && r.failed.is_empty(), "{r:?}");
        assert_eq!((r.imported, rows, stored), (3, 3, 3), "what was added stays, and nothing half done");
    }

    #[test]
    fn locking_during_an_import_lets_go_of_the_vault() {
        use std::sync::Arc;
        within(120, || {
            let t = tempfile::tempdir().unwrap();
            let s = Arc::new(vault(t.path()));
            let paths = vec![sixty(t.path())];
            let (tx, rx) = std::sync::mpsc::channel();
            let s2 = s.clone();
            let import = std::thread::spawn(move || {
                run(&s2, &job(paths, None), &AtomicBool::new(false), &mut |p| {
                    if p.done == 3 {
                        let _ = tx.send(());
                    }
                    std::thread::sleep(crate::throttle::GAP);
                })
            });
            rx.recv().unwrap();
            // As "Lock" does it: close, save, let go of the vault.
            s.close();
            s.save().unwrap();
            s.release();
            let r = import.join().unwrap();
            assert!(r.cancelled && r.imported < 60, "{r:?}");
            // It can be opened again at once, with what was added until then.
            let again = session::unlock(&s.info().path, "long enough pw").unwrap();
            let n: i64 = again.db().query_row("SELECT COUNT(*) FROM media", [], |r| r.get(0)).unwrap();
            assert!((3..=r.imported as i64).contains(&n), "{n} of {}", r.imported);
        });
    }

    #[test]
    fn a_folder_deleted_during_an_import_gets_nothing_more() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path());
        // From a folder on disk…
        let r = run(&s, &job(vec![sixty(t.path())], None), &AtomicBool::new(false), &mut |p| {
            if p.done == 2 {
                let many = library::find_child(&s.db(), None, "Many").unwrap().unwrap();
                library::trash_folder(&s.db(), many).unwrap();
            }
            if p.done < 4 {
                std::thread::sleep(crate::throttle::GAP);
            }
        });
        assert_eq!((r.imported, r.failed.len(), r.cancelled), (2, 1, false), "{r:?}");
        assert!(r.failed[0].0 == "Many" && r.failed[0].1.contains("deleted"), "{:?}", r.failed);
        let live = |s: &Session| -> i64 { s.db().query_row("SELECT COUNT(*) FROM media WHERE deleted_at IS NULL", [], |r| r.get(0)).unwrap() };
        assert_eq!((live(&s), s.vault().list_objects(ObjectKind::Media).unwrap().len()), (0, 2));
        // …from an archive (only one of its folders is deleted)…
        let arc = t.path().join("Box.7z");
        make_7z(&arc, None, false, &[("a/1.jpg", b"1"), ("a/2.jpg", b"2"), ("b/3.jpg", b"3"), ("a/4.jpg", b"4")]);
        let r = run(&s, &job(vec![arc.display().to_string()], None), &AtomicBool::new(false), &mut |p| {
            if p.done == 1 {
                let b = library::find_child(&s.db(), None, "Box").unwrap().unwrap();
                let a = library::find_child(&s.db(), Some(b), "a").unwrap().unwrap();
                library::trash_folder(&s.db(), a).unwrap();
            }
            std::thread::sleep(crate::throttle::GAP);
        });
        assert_eq!((r.imported, r.failed.len()), (2, 1), "{r:?}");
        assert_eq!(live(&s), 1);
        // …and the trash can still be emptied.
        library::empty_trash(&s.db()).unwrap();
        assert_eq!(live(&s), 1);
    }

    #[test]
    fn empty_files_and_files_with_the_same_contents_are_kept() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path());
        let arc = t.path().join("Box.7z");
        make_7z(&arc, None, false, &[("a.jpg", b"1"), ("empty.txt", b""), ("sub/also empty.log", b"")]);
        assert_eq!(inspect(&[arc.display().to_string()]).archives[0].media, 3);
        let mut last = None;
        let r = run(&s, &job(vec![arc.display().to_string()], None), &AtomicBool::new(false), &mut |p| last = Some((p.done, p.total)));
        assert_eq!((r.imported, r.failed.len(), last), (3, 0, Some((3, 3))), "{r:?}");
        let b = library::find_child(&s.db(), None, "Box").unwrap().unwrap();
        assert_eq!(names(&s, Some(b)), vec!["a.jpg", "empty.txt"]);
        assert_eq!((r.ids.len(), r.folders, r.folder), (3, 2, None), "Box and Box/sub: {r:?}");

        let src = t.path().join("Docs");
        fs::create_dir_all(src.join("inner")).unwrap();
        for (name, data) in [("Offer.docx", "same"), ("Offer final.docx", "same"), ("a.txt", ""), ("b.txt", ""), ("x.jpg", "pic"), ("y.jpg", "pic")] {
            fs::write(src.join(name), data).unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&src, src.join("inner/back up")).unwrap();
        let go = || run(&s, &job(vec![src.display().to_string()], None), &AtomicBool::new(false), &mut |_| {});
        let r = go();
        // Documents and empty files are told apart by name, pictures only by what is in them.
        assert_eq!((r.imported, r.duplicates, r.duplicate_names.clone()), (5, 1, vec!["y.jpg".to_string()]), "{r:?}");
        // The new ones, by number, and where they all are (what was there already isn't among them).
        let docs = library::find_child(&s.db(), None, "Docs").unwrap().unwrap();
        assert_eq!((r.folders, r.folder), (1, Some(docs)));
        let got: Vec<String> = r.ids.iter().map(|id| library::get_item(&s.db(), *id).unwrap().name).collect();
        assert_eq!(got.len(), 5);
        assert!(got.contains(&"x.jpg".to_string()) && !got.contains(&"y.jpg".to_string()), "{got:?}");
        #[cfg(unix)]
        assert!(r.failed.len() == 1 && r.failed[0].0.ends_with("back up") && r.failed[0].1.contains("link"), "{:?}", r.failed);
        // Again: all there already.
        let r = go();
        assert_eq!((r.imported, r.duplicates), (0, 6));
        assert_eq!((r.ids.len(), r.folders, r.folder), (0, 0, None));
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_cant_be_opened_is_told() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path());
        let src = t.path().join("Src");
        fs::create_dir_all(src.join("private")).unwrap();
        fs::write(src.join("a.jpg"), b"a").unwrap();
        fs::write(src.join("private/b.jpg"), b"b").unwrap();
        fs::set_permissions(src.join("private"), fs::Permissions::from_mode(0o000)).unwrap();
        let readable = fs::read_dir(src.join("private")).is_ok(); // (root reads everything)
        let r = run(&s, &job(vec![src.display().to_string()], None), &AtomicBool::new(false), &mut |_| {});
        fs::set_permissions(src.join("private"), fs::Permissions::from_mode(0o755)).unwrap();
        if !readable {
            assert_eq!((r.imported, r.failed.len()), (1, 1), "{r:?}");
            assert!(r.failed[0].0.contains("private") && r.failed[0].1.contains("couldn't be opened"));
        }
    }

    #[test]
    fn files_the_window_cant_show_are_pictures_and_videos_waiting_for_a_copy() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path());
        let src = t.path().join("Cam");
        fs::create_dir_all(&src).unwrap();
        let mut ts = vec![0u8; 188 * 5];
        ts.iter_mut().step_by(188).for_each(|b| *b = 0x47);
        let files: [(&str, &[u8]); 10] = [
            ("a.HEIC", b"heic"), ("b.mov", b"mov"), ("c.mkv", b"mkv"), ("d.jfif", b"\xff\xd8\xff"), ("e.avif", b"avif"), ("f.bmp", b"BM"),
            ("g.ts", &ts), ("h.ts", b"export {}"), ("i.zip", b"PK"), ("j.tiff", b"II*\0"),
        ];
        for (name, data) in files {
            fs::write(src.join(name), data).unwrap();
        }
        let r = run(&s, &job(vec![src.display().to_string()], None), &AtomicBool::new(false), &mut |_| {});
        assert_eq!((r.imported, r.failed.len()), (10, 0));
        let rows: Vec<(i64, String, String, Option<String>)> = s
            .db()
            .prepare("SELECT id, original_name, kind, thumb_object_id FROM media ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let want = [
            ("a.HEIC", "image", true), ("b.mov", "video", true), ("c.mkv", "video", true), ("d.jfif", "image", false), ("e.avif", "image", false),
            ("f.bmp", "image", false), ("g.ts", "video", true), ("h.ts", "file", false), ("i.zip", "file", false), ("j.tiff", "image", true),
        ];
        for ((id, name, kind, thumb), w) in rows.iter().zip(want) {
            assert_eq!((name.as_str(), kind.as_str(), r.need_copy.contains(id)), w);
            // Those and plain files are left alone by background work; the rest gets a thumbnail.
            assert_eq!(thumb.is_none(), !w.2 && kind != "file", "{name}");
        }
        assert_eq!(r.need_copy.len(), 5);
        // What opens straight from a folder on the PC: only what the window shows itself.
        for (ext, kind) in [("jfif", Some("image")), ("jpe", Some("image")), ("apng", Some("image")), ("avif", Some("image")), ("bmp", Some("image")),
            ("mov", None), ("heic", None), ("tif", None), ("mkv", None)] {
            assert_eq!(kind_by_ext(&format!("x.{ext}")), kind, "{ext}");
        }
    }

    #[test]
    fn an_import_cut_short_goes_on_where_it_was() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path());
        let src = t.path().join("Cam");
        fs::create_dir_all(src.join("sub")).unwrap();
        for i in 0..30 {
            fs::write(src.join(format!("{i:02}.{}", ["jpg", "heic", "mov"][i % 3])), format!("file {i}")).unwrap();
        }
        // The very same file twice in what is imported: both belong in the vault.
        fs::write(src.join("sub/zz.jpg"), "file 0").unwrap();
        let mut j = job(vec![src.display().to_string()], Some("pw"));
        let noted = unfinished::begin(&s, &j, None).unwrap();
        assert!(unfinished::left(&s.db()).unwrap().is_empty(), "it is running");
        // Windows locks in the middle.
        let copies = |noted, before| Extra { copies: true, noted, before };
        let r = run_with(&s, &j, &copies(Some(noted), None), &AtomicBool::new(false), &mut |_| {
            std::thread::sleep(crate::throttle::GAP * 2); // (so that it is called after every file)
            let n: i64 = s.db().query_row("SELECT COUNT(*) FROM media", [], |r| r.get(0)).unwrap();
            if n >= 9 {
                s.close();
            }
        });
        unfinished::stopped(noted);
        assert!(r.cancelled && (9..30).contains(&r.imported), "{}", r.imported);
        s.save().unwrap();
        let path = s.info().path;
        drop(s);

        let s = session::unlock(&path, "long enough pw").unwrap();
        let left = unfinished::left(&s.db()).unwrap();
        assert_eq!(left.len(), 1);
        let u = left[0].clone();
        assert!(u.password && u.paths == j.paths && u.total == 31 && u.done >= 1 && u.done <= r.imported, "{u:?}");
        // What was in already has its place on the list for viewable copies.
        let listed = |s: &Session| -> Vec<i64> {
            let v: String = s.db().query_row("SELECT value FROM settings WHERE key = 'viewable:pending'", [], |r| r.get(0)).unwrap();
            serde_json::from_str(&v).unwrap()
        };
        assert_eq!(listed(&s), r.need_copy);
        // Meanwhile one was sorted elsewhere and one deleted: neither comes back.
        let other = library::create_folder(&s.db(), None, "Sorted").unwrap();
        library::move_items(&s.db(), &r.ids[..1], Some(other)).unwrap();
        s.db().execute("UPDATE settings SET value = ?1 WHERE key = ?2", params![format!("{}/31", r.imported), format!("import:far:{noted}")]).unwrap();
        library::trash_items(&s.db(), &r.ids[1..2]).unwrap();
        let before = unfinished::find(&s.db(), noted);
        assert_eq!(before.as_ref().map(|b| b.done), Some(r.imported));
        j.password = None;
        let again = unfinished::begin(&s, &j, before.as_ref()).unwrap();
        let r2 = run_with(&s, &j, &copies(Some(again), before), &AtomicBool::new(false), &mut |_| {});
        unfinished::stopped(again);
        assert_eq!((r2.imported, r2.duplicates), (31 - r.imported, r.imported));
        let count: i64 = s.db().query_row("SELECT COUNT(*) FROM media", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 31);
        let cam = library::find_child(&s.db(), None, "Cam").unwrap();
        let sub = library::find_child(&s.db(), cam, "sub").unwrap();
        assert_eq!(names(&s, sub), vec!["zz.jpg"]);
        assert_eq!(listed(&s).len(), 20);
        // Finished: nothing is offered any more.
        assert!(unfinished::left(&s.db()).unwrap().is_empty());
        let notes: i64 = s.db().query_row("SELECT COUNT(*) FROM settings WHERE key LIKE 'import:%'", [], |r| r.get(0)).unwrap();
        assert_eq!(notes, 0);
        // An ordinary import of the same folder fills it up again, as always.
        assert_eq!(run(&s, &j, &AtomicBool::new(false), &mut |_| {}).imported, 2);
        // Its folder went meanwhile: not offered.
        let j = Job { target: Some(other), ..j };
        let id = unfinished::begin(&s, &j, None).unwrap();
        unfinished::stopped(id);
        assert_eq!(unfinished::left(&s.db()).unwrap().len(), 1);
        library::trash_folder(&s.db(), other).unwrap();
        assert!(unfinished::left(&s.db()).unwrap().is_empty());
    }

    #[test]
    fn a_file_there_already_without_a_viewable_copy_gets_one() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path());
        let (a, b) = (t.path().join("a.heic"), t.path().join("b.heic"));
        fs::write(&a, b"heic a").unwrap();
        fs::write(&b, b"heic b").unwrap();
        let j = job(vec![a.display().to_string(), b.display().to_string()], None);
        let first = run(&s, &j, &AtomicBool::new(false), &mut |_| {});
        assert_eq!(first.imported, 2);
        // b has its copy.
        add_bytes(&s, None, "b.jpg", b"\xff\xd8\xff b").unwrap();
        let extra = Extra { copies: true, ..Default::default() };
        let r = run_with(&s, &j, &extra, &AtomicBool::new(false), &mut |_| {});
        assert_eq!((r.duplicates, r.need_copy), (2, vec![first.ids[0]]));
    }

    #[test]
    fn says_what_was_in_other_folders_before_and_stores_it_once() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path());
        let old = library::create_folder(&s.db(), None, "Old").unwrap();
        let there = add_bytes(&s, Some(old), "first.jpg", b"the same picture").unwrap();
        let gone = add_bytes(&s, Some(old), "gone.jpg", b"deleted meanwhile").unwrap();
        library::trash_items(&s.db(), &[gone]).unwrap();
        let src = t.path().join("New");
        fs::create_dir_all(src.join("sub")).unwrap();
        for (n, b) in [("a.jpg", &b"the same picture"[..]), ("b.jpg", b"new"), ("c.jpg", b"deleted meanwhile"), ("empty.txt", b""), ("sub/b2.jpg", b"new")] {
            fs::write(src.join(n), b).unwrap();
        }
        let r = run(&s, &job(vec![src.display().to_string()], None), &AtomicBool::new(false), &mut |_| {});
        assert_eq!((r.imported, r.elsewhere.clone(), r.elsewhere_bytes), (5, vec![(r.ids[0], there)], 16));
        // "Keep them as copies that take no space": the one that was there stays the original.
        let once = crate::once::store_once(&s, &[vec![there, r.ids[0]]], &|| false, &mut |_, _| {}).unwrap();
        assert_eq!((once.items, once.bytes), (1, 16));
        let copy = library::get_item(&s.db(), r.ids[0]).unwrap();
        assert_eq!((copy.copy_of, copy.name.as_str()), (Some(there), "a.jpg"));
        // Those share their file now: nothing more to say about them.
        assert_eq!(there_before(&s.db(), &r.ids).unwrap(), (vec![], 0));
    }

    #[test]
    fn undoing_an_import_takes_only_what_it_brought() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path());
        let src = t.path().join("Trip");
        fs::create_dir_all(src.join("day 1/morning")).unwrap();
        fs::create_dir_all(src.join("day 2")).unwrap();
        fs::write(src.join("day 1/morning/a.heic"), b"a").unwrap();
        fs::write(src.join("day 2/b.jpg"), b"b").unwrap();
        // "Trip" was there before, with a picture; "day 1" and "day 2" are new.
        let trip = library::create_folder(&s.db(), None, "Trip").unwrap();
        let mine = add_bytes(&s, Some(trip), "mine.jpg", b"mine").unwrap();
        let r = run(&s, &job(vec![src.display().to_string()], None), &AtomicBool::new(false), &mut |_| {});
        assert_eq!((r.imported, r.new_folders.len()), (2, 3));
        let db = s.db();
        let day = |n: &str| library::find_child(&db, Some(trip), n).unwrap();
        let (one, two) = (day("day 1").unwrap(), day("day 2").unwrap());
        let morning = library::find_child(&db, Some(one), "morning").unwrap().unwrap();
        // A viewable copy was made since; an older picture counts as the copy of the other one (not ours to take).
        db.execute("INSERT INTO media(object_id, folder_id, kind, original_name, ext, size, sha256, imported_at) VALUES ('c', ?, 'image', 'a.jpg', 'jpg', 1, 'c', 1)", [morning]).unwrap();
        let copy = db.last_insert_rowid();
        playable::link_copy(&db, r.ids[0], copy).unwrap();
        playable::link_copy(&db, r.ids[1], mine).unwrap();
        // And something of yours was put in "day 2" meanwhile.
        db.execute("INSERT INTO media(object_id, folder_id, kind, original_name, ext, size, sha256, imported_at) VALUES ('d', ?, 'image', 'd.jpg', 'jpg', 1, 'd', 1)", [two]).unwrap();
        let back = take_back(&db, &r.ids, &r.new_folders).unwrap();
        assert_eq!(back, TakenBack { items: vec![r.ids[0], r.ids[1], copy], folders: vec![one, morning] });
        assert_eq!((day("day 1"), day("day 2")), (None, Some(two)));
        let live: Vec<String> = db
            .prepare("SELECT original_name FROM media WHERE deleted_at IS NULL ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(live, vec!["mine.jpg", "d.jpg"]);
        // Again (Ctrl+Y): folders first, then the items, all where they were.
        for f in &back.folders {
            library::restore_folder(&db, *f).unwrap();
        }
        assert_eq!(library::restore_items(&db, &back.items).unwrap().homeless, 0);
        assert_eq!(library::find_child(&db, Some(one), "morning").unwrap(), Some(morning));
        // Nothing left to take: nothing happens.
        take_back(&db, &r.ids, &r.new_folders).unwrap();
        assert_eq!(take_back(&db, &r.ids, &r.new_folders).unwrap(), TakenBack::default());
    }

    #[test]
    fn a_zip_is_unpacked_into_a_folder_of_its_own() {
        use crate::update::zip::make;
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path());
        let zip = t.path().join("Trip 2024.ZIP");
        let big: Vec<u8> = (0..300_000u32).map(|i| (i / 9) as u8).collect();
        fs::write(&zip, make(&[
            ("day 1/", b"", false), ("day 1/a.jpg", b"aaa", false), ("day 1/big.bin", &big, true), ("Thumbs.db", b"x", false),
            ("../../out.jpg", b"tricky", true), ("C:\\Windows\\w.jpg", b"tricky too", false), ("empty.txt", b"", false), ("day 1/twin.jpg", b"aaa", true),
        ])).unwrap();
        let j = job(vec![zip.display().to_string()], None);
        let d = inspect(&j.paths);
        assert_eq!((d.files, d.archives.len(), d.archives[0].media, d.archives[0].needs_password), (0, 1, 6, false));
        let r = run(&s, &j, &AtomicBool::new(false), &mut |_| {});
        assert!(r.failed.is_empty() && r.notes.is_empty(), "{:?} {:?}", r.failed, r.notes);
        assert_eq!((r.imported, r.duplicates, r.skipped_count), (5, 1, 1));
        let find = |p: Option<i64>, n: &str| library::find_child(&s.db(), p, n).unwrap();
        let trip = find(None, "Trip 2024");
        assert_eq!(names(&s, trip), vec!["empty.txt", "out.jpg"]);
        assert_eq!(names(&s, find(trip, "day 1")), vec!["a.jpg", "big.bin"]);
        // Nothing got out of the folder: "C:" is only a name inside it.
        assert_eq!(names(&s, find(find(trip, "C:"), "Windows")), vec!["w.jpg"]);
        assert_eq!(library::all_folders(&s.db()).unwrap().iter().filter(|f| f.parent_id.is_none()).count(), 1);
        let oid: String = s.db().query_row("SELECT object_id FROM media WHERE original_name = 'big.bin'", [], |r| r.get(0)).unwrap();
        assert!(s.vault().read_object(ObjectKind::Media, &ObjectId::from_hex(&oid).unwrap()).unwrap().to_vec() == big);
        // Again: all there already. Kept packed when asked, and inside a folder.
        assert_eq!(run(&s, &j, &AtomicBool::new(false), &mut |_| {}).imported, 0);
        let packed = run(&s, &Job { keep_archives: true, ..job(j.paths.clone(), None) }, &AtomicBool::new(false), &mut |_| {});
        assert_eq!((packed.imported, names(&s, None)), (1, vec!["Trip 2024.ZIP".to_string()]));
    }

    #[test]
    fn a_zip_that_cant_be_unpacked_is_added_as_it_is() {
        use crate::update::zip::make;
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path());
        let good = make(&[("a.jpg", b"aaa", false), ("b.jpg", b"bbbb", false)]);
        let locked = unzip::samples::bytes(unzip::samples::OLD);
        let files = [("locked.zip", locked), ("cut.zip", good[..good.len() - 9].to_vec()), ("none.zip", make(&[]))];
        let paths: Vec<String> = files
            .iter()
            .map(|(n, b)| {
                fs::write(t.path().join(n), b).unwrap();
                t.path().join(n).display().to_string()
            })
            .collect();
        let r = run(&s, &job(paths.clone(), None), &AtomicBool::new(false), &mut |_| {});
        assert_eq!((r.imported, r.failed.len(), r.notes.len()), (3, 0, 3), "{r:?}");
        assert!(r.notes[0].1.contains("password") && r.notes[0].0 == "locked.zip");
        assert_eq!(names(&s, None), vec!["cut.zip", "locked.zip", "none.zip"]);
        // One damaged file inside: the others come in, and nothing of it is left behind.
        let mut bad = good.clone();
        bad[36] ^= 1;
        fs::write(t.path().join("bad.zip"), bad).unwrap();
        let before = s.vault().list_objects(ObjectKind::Media).unwrap().len();
        let r = run(&s, &job(vec![t.path().join("bad.zip").display().to_string()], None), &AtomicBool::new(false), &mut |_| {});
        assert_eq!((r.imported, r.failed.len()), (1, 1), "{r:?}");
        assert!(r.failed[0].0 == "a.jpg" && r.failed[0].1.contains("damaged"));
        assert_eq!(s.vault().list_objects(ObjectKind::Media).unwrap().len(), before + 1);
        // Locked in the middle: it stops, without an error.
        let many: Vec<(String, Vec<u8>)> = (0..20).map(|i| (format!("{i:02}.jpg"), format!("file {i}").into_bytes())).collect();
        let entries: Vec<(&str, &[u8], bool)> = many.iter().map(|(n, b)| (n.as_str(), b.as_slice(), true)).collect();
        fs::write(t.path().join("many.zip"), make(&entries)).unwrap();
        let mut calls = 0;
        let r = run(&s, &job(vec![t.path().join("many.zip").display().to_string()], None), &AtomicBool::new(false), &mut |_| {
            std::thread::sleep(crate::throttle::GAP * 2);
            calls += 1;
            if calls == 5 {
                s.close();
            }
        });
        assert!(r.cancelled && r.failed.is_empty() && r.imported < 20, "{r:?}");
    }

    #[test]
    fn zips_with_passwords_each_with_its_own() {
        use unzip::samples::{AES256, OLD, bytes};
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path());
        let paths: Vec<String> = [("one.zip", OLD), ("two.zip", AES256), ("three.zip", AES256)]
            .iter()
            .map(|(n, z)| {
                fs::write(t.path().join(n), bytes(z)).unwrap();
                t.path().join(n).display().to_string()
            })
            .collect();
        let d = inspect(&paths);
        assert!(d.archives.len() == 3 && d.archives.iter().all(|a| a.needs_password && a.zip && a.media == 2));
        assert!(check_password(&paths[0], "nope").is_err() && check_password(&paths[1], "nope").is_err());
        check_password(&paths[0], "secret").unwrap();
        check_password(&paths[1], "secret").unwrap();
        // One wrong (checked again here), one not given: both are added as they are.
        let given = HashMap::from([(paths[0].clone(), "secret".to_string()), (paths[1].clone(), "nope".to_string())]);
        let j = Job { password: Passwords::new(given), ..job(paths.clone(), None) };
        let r = run(&s, &j, &AtomicBool::new(false), &mut |_| {});
        assert_eq!((r.imported, r.failed.len()), (4, 0), "{r:?}");
        assert_eq!(names(&s, None), vec!["three.zip", "two.zip"]);
        assert!(r.notes[0].1.contains(unzip::WRONG) && r.notes[1].1.contains("it has a password"));
        let one = library::find_child(&s.db(), None, "one").unwrap();
        assert_eq!(names(&s, one), vec!["a.txt", "b.txt"]);
        // Nothing about the passwords is noted for going on after a lock, only that there was one.
        let id = unfinished::begin(&s, &j, None).unwrap();
        unfinished::stopped(id);
        let note: String = s.db().query_row("SELECT value FROM settings WHERE key = ?", [format!("import:rest:{id}")], |r| r.get(0)).unwrap();
        assert!(note.contains("\"password\":true") && !note.contains("secret") && !note.contains("nope"));
        // A changed file: the others come in, and nothing of it stays.
        let mut bad = bytes(AES256);
        bad[70] ^= 1; // in a.txt
        fs::write(t.path().join("bad.zip"), bad).unwrap();
        let before = s.vault().list_objects(ObjectKind::Media).unwrap().len();
        let r = run(&s, &job(vec![t.path().join("bad.zip").display().to_string()], Some("secret")), &AtomicBool::new(false), &mut |_| {});
        assert_eq!((r.imported, r.failed.len(), r.failed[0].0.as_str()), (1, 1, "a.txt"), "{r:?}");
        assert_eq!(s.vault().list_objects(ObjectKind::Media).unwrap().len(), before + 1);
        // Only the start of a file was tried (a big one): its checksum then says "wrong password", and it ends there.
        let z = t.path().join("one.zip");
        let list = unzip::list(&mut File::open(&z).unwrap()).unwrap();
        let mut key = unzip::find_key(&mut File::open(&z).unwrap(), &list, "secret").unwrap();
        key.sure = false;
        assert_eq!(import_unsure(&s, &z, &list, &key), (2, vec![]));
        let mut b = bytes(OLD);
        b[35 + 21] ^= 1; // the last byte of a.txt
        fs::write(&z, b).unwrap();
        assert_eq!(import_unsure(&s, &z, &list, &key), (0, vec![("one.zip".to_string(), "wrong password".to_string())]));
    }

    /// `import_zip` into a new folder with a key as it is: (imported, failed).
    fn import_unsure(s: &Session, z: &Path, list: &[unzip::Entry], key: &unzip::Key) -> (usize, Vec<(String, String)>) {
        let (extra, cancel, bytes) = (Extra::default(), AtomicBool::new(false), AtomicU64::new(0));
        let n: i64 = s.db().query_row("SELECT COUNT(*) FROM folders", [], |r| r.get(0)).unwrap();
        let to = library::create_folder(&s.db(), None, &format!("to {n}")).unwrap();
        let mut ctx = Ctx {
            s,
            extra: &extra,
            cancel: &cancel,
            bytes: &bytes,
            report: Report::default(),
            done: 0,
            total: 0,
            source: String::new(),
            last_emit: Instant::now(),
            last_save: Instant::now(),
            progress: &mut |_| {},
            full: false,
            gone: HashSet::new(),
        };
        import_zip(&mut ctx, Some(to), z, list, Some(key), true);
        (ctx.report.imported, ctx.report.failed)
    }

    #[test]
    fn a_missing_part_is_named() {
        let t = tempfile::tempdir().unwrap();
        for n in ["001", "002", "004"] {
            fs::write(t.path().join(format!("x.7z.{n}")), b"part").unwrap();
        }
        let d = inspect(&[t.path().join("x.7z.001").display().to_string()]);
        assert_eq!((d.files, d.archives.len(), d.problems.len()), (0, 0, 1));
        assert!(d.problems[0].1.contains("x.7z.003 is missing"), "{:?}", d.problems);
    }

    #[test]
    fn cancel_stops_quickly() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(
            t.path().to_str().unwrap(),
            "V",
            "long enough pw",
            vault_core::KdfParams::TEST_ONLY,
        )
        .unwrap();
        let f = t.path().join("a.jpg");
        fs::write(&f, b"x").unwrap();
        let cancel = AtomicBool::new(true);
        let r = run(
            &s,
            &Job {
                id: 1,
                paths: vec![f.display().to_string()],
                target: None,
                password: None,
                archive_folder: true, keep_archives: false,
            },
            &cancel,
            &mut |_| {},
        );
        assert!(r.cancelled);
        assert_eq!(r.imported, 0);
    }
}

/// Developer helper: builds a demo vault for trying the app.
/// MV_SEED_DIR=<parent> MV_SEED_SRC=<folder with media> cargo test seed_demo_vault -- --ignored
#[cfg(test)]
mod seed {
    use super::*;

    #[test]
    #[ignore]
    fn seed_demo_vault() {
        let dir = std::env::var("MV_SEED_DIR").expect("MV_SEED_DIR");
        let src = PathBuf::from(std::env::var("MV_SEED_SRC").expect("MV_SEED_SRC"));
        let (s, _) = crate::session::create(
            &dir,
            "Photos",
            "demo password",
            vault_core::KdfParams::TEST_ONLY,
        )
        .unwrap();
        let paths: Vec<String> = ["People", "Trips", "Clips", "Docs"]
            .iter()
            .map(|p| src.join(p).display().to_string())
            .collect();
        let r = run(
            &s,
            &Job {
                id: 1,
                paths,
                target: None,
                password: None,
                archive_folder: true, keep_archives: false,
            },
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert!(r.failed.is_empty(), "{:?}", r.failed);
        let db = s.db();
        let people = library::find_child(&db, None, "People").unwrap().unwrap();
        let alex = library::find_child(&db, Some(people), "Alex")
            .unwrap()
            .unwrap();
        library::tag_folder(&db, alex, &["alex".into()]).unwrap();
        let beach = library::find_child(
            &db,
            library::find_child(&db, None, "Trips").unwrap(),
            "Beach 2024",
        )
        .unwrap()
        .unwrap();
        library::tag_folder(&db, beach, &["beach".into(), "summer".into()]).unwrap();
        let ids: Vec<i64> = library::query_items(&db, &library::ItemFilter::default())
            .unwrap()
            .iter()
            .map(|i| i.id)
            .collect();
        library::set_favourite(&db, &ids[..3], true).unwrap();
        library::set_weight(&db, &ids[3..5], 5.0).unwrap();
        drop(db);
        s.save().unwrap();
        println!("imported {}", r.imported);
    }
}
