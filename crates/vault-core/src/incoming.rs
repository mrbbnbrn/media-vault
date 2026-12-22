//! A big file that arrives slowly (from the phone, over Wi-Fi).
//!
//! [`Vault::add_object`] holds the media pack from the first byte to the last,
//! which is right for a file read from a disk, but not for one that takes
//! minutes to arrive: nothing else could be stored meanwhile. Such a file is
//! written to a file of its own first, `incoming/<id>.part`, already encrypted
//! exactly as it will be in the pack. Once it is complete and checked it is
//! copied into the pack in one go (a few seconds at most), and the part goes.
//!
//! Nothing points at a part: the library only hears about the object after it
//! is in the pack. A part left by a crash is removed the next time the vault
//! is opened for writing. No other program needs to know this folder.
//!
//! The phone waits only two minutes to hear that a file is stored. When the
//! pack is busy (an import puts a very big file into it), or the file itself
//! is so big that copying it once more takes long, the part becomes a file of
//! its own at once, `media/xx/<id>.bin`, as in the first vaults: whole, and in
//! a place every build looks. The app puts it into a pack a little later.

use std::io::{Seek, SeekFrom};

use super::*;

/// Where parts wait, inside the vault's folder. Only there while something arrives.
pub const INCOMING_DIR: &str = "incoming";
const PART_EXT: &str = "part";
/// A file bigger than this isn't copied into the pack while the phone waits.
const APART_FROM: u64 = 2 << 30;

/// A file on its way in. Write its plain bytes, then hand it to
/// [`Vault::add_incoming`]; dropped before that, nothing of it stays.
pub struct Incoming {
    id: ObjectId,
    kind: ObjectKind,
    path: PathBuf,
    writer: Option<ObjectWriter<File>>,
}

impl Write for Incoming {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        match self.writer.as_mut() {
            Some(w) => w.write(data),
            None => Err(std::io::Error::other("already stored")),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for Incoming {
    fn drop(&mut self) {
        self.writer = None; // closed first
        let _ = fs::remove_file(&self.path);
        if let Some(dir) = self.path.parent() {
            let _ = fs::remove_dir(dir); // only when nothing else is in it
        }
    }
}

impl Vault {
    /// Room for a file that arrives slowly: it doesn't hold the packs (nor
    /// this vault) while it is written.
    pub fn incoming(&self, kind: ObjectKind) -> Result<Incoming> {
        self.require_write()?;
        if kind == ObjectKind::Database {
            return Err(Error::Invalid("the database is not stored in packs".into()));
        }
        let id = self.new_id();
        let (file, path) = self.part(&id)?;
        let mut inc = Incoming { id, kind, path, writer: None };
        inc.writer = Some(ObjectWriter::new(file, id, kind, DEFAULT_CHUNK_LOG2)?);
        Ok(inc)
    }

    /// A new, empty part for this object.
    fn part(&self, id: &ObjectId) -> Result<(File, PathBuf)> {
        let dir = self.root.join(INCOMING_DIR);
        let path = dir.join(format!("{}.{PART_EXT}", id.to_hex()));
        let mut tries = 0;
        loop {
            fs::create_dir_all(&dir)?;
            match OpenOptions::new().read(true).write(true).create_new(true).open(&path) {
                Ok(f) => return Ok((f, path)),
                // Another part that just ended took the empty folder with it.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound && tries < 3 => tries += 1,
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// A complete part becomes a file of its own: written out, then renamed.
    fn set_apart(&self, kind: ObjectKind, id: &ObjectId, file: File, part: &Path) -> Result<()> {
        file.sync_all()?;
        drop(file);
        let to = self.object_path(kind, id);
        let mut tries = 0;
        loop {
            if let Some(dir) = to.parent() {
                fs::create_dir_all(dir)?;
            }
            match rename_patiently(part, &to) {
                Ok(()) => {
                    self.apart.store(true, Ordering::SeqCst);
                    return Ok(());
                }
                // The empty folder was just tidied away (see `clear_own_folders`).
                Err(e) if e.kind() == std::io::ErrorKind::NotFound && tries < 3 => tries += 1,
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// Store a file that came from the phone and is in memory. It waits at
    /// most `patience` for the pack; then it becomes a file of its own.
    pub fn add_received(&self, bytes: &[u8], patience: Duration) -> Result<(ObjectId, WrittenObject)> {
        let e = self.encrypt_to_memory(ObjectKind::Media, bytes, bytes.len() as u64)?;
        if e.raw {
            self.add_encrypted(&e)?;
        } else if self.packs.append_raw_within(e.kind, e.id, &e.bytes[..], patience)?.is_none() {
            let (mut file, path) = self.part(&e.id)?;
            // (Removes the part if anything fails.)
            let _part = Incoming { id: e.id, kind: e.kind, path: path.clone(), writer: None };
            file.write_all(&e.bytes)?;
            self.set_apart(e.kind, &e.id, file, &path)?;
        }
        Ok((e.id, e.written))
    }

    /// Everything of this object is on the drive when this returns.
    pub fn flush_object(&self, id: &ObjectId) -> Result<()> {
        // (Ordinary files, and those set apart, were flushed when they were written.)
        self.packs.flush(id)
    }

    /// Store a complete [`Incoming`] file: from its part into the pack in one
    /// go. Returns its id, plaintext length and SHA-256, like
    /// [`Vault::add_object`]. Whatever happens, the part is gone afterwards.
    /// It waits at most `patience` for the pack; then, and when it is very big,
    /// it becomes a file of its own. `stop` is asked all the time (locking
    /// doesn't wait for gigabytes to be copied): once it says true, nothing is
    /// stored and this fails.
    pub fn add_incoming(&self, mut inc: Incoming, patience: Duration, stop: &dyn Fn() -> bool) -> Result<(ObjectId, WrittenObject)> {
        self.require_write()?;
        let writer = inc.writer.take().ok_or_else(|| Error::Invalid("already stored".into()))?;
        let (mut file, written) = writer.finish(&self.master)?;
        if self.writes_plain() {
            // A vault without encryption (or one just being changed to that): stored like any new file there.
            let reader = ObjectReader::open(file, &self.master, inc.id, Some(inc.kind))?;
            return self.add_object(inc.kind, Until { inner: reader, stop });
        }
        if file.metadata()?.len() <= APART_FROM {
            file.seek(SeekFrom::Start(0))?;
            // A copy that fails part way leaves the pack exactly as it was.
            if self.packs.append_raw_within(inc.kind, inc.id, Until { inner: &mut file, stop }, patience)?.is_some() {
                return Ok((inc.id, written));
            }
        }
        if stop() {
            return Err(Error::Invalid("stopped".into()));
        }
        self.set_apart(inc.kind, &inc.id, file, &inc.path)?;
        Ok((inc.id, written))
    }
}

/// Reads until `stop` says so.
pub(super) struct Until<'a, R> {
    pub(super) inner: R,
    pub(super) stop: &'a dyn Fn() -> bool,
}

impl<R: Read> Read for Until<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if (self.stop)() {
            return Err(std::io::Error::other("stopped"));
        }
        self.inner.read(buf)
    }
}

/// Parts left by a crash (called once the vault is locked for writing, so
/// nobody writes one). Only files that look like parts are removed.
pub(super) fn clear_leftovers(root: &Path) {
    let dir = root.join(INCOMING_DIR);
    let Ok(rd) = fs::read_dir(&dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let ours = p.extension().and_then(|x| x.to_str()) == Some(PART_EXT)
            && p.file_stem().and_then(|x| x.to_str()).is_some_and(|s| ObjectId::from_hex(s).is_ok());
        if ours {
            let _ = fs::remove_file(&p);
        }
    }
    let _ = fs::remove_dir(&dir);
}
