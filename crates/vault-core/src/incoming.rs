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

use std::io::{BufReader, Seek, SeekFrom};

use super::*;

/// Where parts wait, inside the vault's folder. Only there while something arrives.
pub const INCOMING_DIR: &str = "incoming";
const PART_EXT: &str = "part";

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
        let id = ObjectId::random();
        let dir = self.root.join(INCOMING_DIR);
        let path = dir.join(format!("{}.{PART_EXT}", id.to_hex()));
        let mut tries = 0;
        let file = loop {
            fs::create_dir_all(&dir)?;
            match OpenOptions::new().read(true).write(true).create_new(true).open(&path) {
                Ok(f) => break f,
                // Another part that just ended took the empty folder with it.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound && tries < 3 => tries += 1,
                Err(e) => return Err(e.into()),
            }
        };
        let mut inc = Incoming { id, kind, path, writer: None };
        inc.writer = Some(ObjectWriter::new(file, id, kind, DEFAULT_CHUNK_LOG2)?);
        Ok(inc)
    }

    /// Store a complete [`Incoming`] file: from its part into the pack in one
    /// go. Returns its id, plaintext length and SHA-256, like
    /// [`Vault::add_object`]. Whatever happens, the part is gone afterwards.
    /// `stop` is asked all the time (locking doesn't wait for gigabytes to be
    /// copied): once it says true, nothing is stored and this fails.
    pub fn add_incoming(&self, mut inc: Incoming, stop: &dyn Fn() -> bool) -> Result<(ObjectId, WrittenObject)> {
        self.require_write()?;
        let writer = inc.writer.take().ok_or_else(|| Error::Invalid("already stored".into()))?;
        let (mut file, written) = writer.finish(&self.master)?;
        if self.writes_plain() {
            // A vault without encryption (or one just being changed to that): stored like any new file there.
            let reader = ObjectReader::open(file, &self.master, inc.id, Some(inc.kind))?;
            return self.add_object(inc.kind, Until { inner: reader, stop });
        }
        file.seek(SeekFrom::Start(0))?;
        // A copy that fails part way leaves the pack exactly as it was.
        self.packs.append_raw(inc.kind, inc.id, BufReader::with_capacity(1 << 20, Until { inner: file, stop }))?;
        Ok((inc.id, written))
    }
}

/// Reads until `stop` says so.
struct Until<'a, R> {
    inner: R,
    stop: &'a dyn Fn() -> bool,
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
