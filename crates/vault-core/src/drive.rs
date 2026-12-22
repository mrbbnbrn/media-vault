//! Reading a file back from the drive itself. Right after writing, a file is
//! usually read from what Windows still has in memory, and that says nothing
//! about what the drive kept. Here Windows is asked to leave its memory out
//! of it. Other systems, and drives that can't do that, are read as usual.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// Reads past the memory have to begin at a multiple of this, into memory
/// that does too (a sector is 512 or 4096 bytes).
const STEP: usize = 4096;
/// Read at a time.
const WINDOW: usize = 1 << 20;

#[cfg(test)]
thread_local! {
    /// Tests: how many windows were read on this thread.
    pub(crate) static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A file, or a part of it, as the drive has it.
pub(crate) struct DriveFile {
    file: File,
    path: PathBuf,
    /// Windows' memory is left out.
    direct: bool,
    /// The part that is read, and where in it.
    base: u64,
    len: u64,
    pos: u64,
    buf: Vec<u8>,
    /// Where in `buf` the window begins (a multiple of `STEP` in memory).
    pad: usize,
    /// What the window holds: from where in the file, and how much.
    at: u64,
    have: usize,
}

#[cfg(windows)]
fn open_direct(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
    std::fs::OpenOptions::new().read(true).custom_flags(FILE_FLAG_NO_BUFFERING).open(path)
}

#[cfg(not(windows))]
fn open_direct(path: &Path) -> io::Result<File> {
    File::open(path)
}

impl DriveFile {
    pub fn open(path: &Path) -> io::Result<Self> {
        let (file, direct) = match open_direct(path) {
            Ok(f) => (f, true),
            Err(_) => (File::open(path)?, false),
        };
        let len = file.metadata()?.len();
        let buf = vec![0u8; WINDOW + STEP];
        let pad = (STEP - buf.as_ptr() as usize % STEP) % STEP;
        Ok(Self { file, path: path.to_path_buf(), direct, base: 0, len, pos: 0, buf, pad, at: 0, have: 0 })
    }

    /// From now on only these bytes of the file, read from the start.
    pub fn part(&mut self, base: u64, len: u64) {
        (self.base, self.len, self.pos) = (base, len, 0);
    }

    fn fill(&mut self, from: u64) -> io::Result<()> {
        let r = self.fill_window(from);
        if r.is_err() && self.direct {
            // (A drive that can't be read like this: as usual.)
            self.file = File::open(&self.path)?;
            self.direct = false;
            return self.fill_window(from);
        }
        r
    }

    fn fill_window(&mut self, from: u64) -> io::Result<()> {
        #[cfg(test)]
        READS.set(READS.get() + 1);
        self.at = from - from % STEP as u64;
        self.have = 0;
        self.file.seek(SeekFrom::Start(self.at))?;
        while self.have < WINDOW {
            match self.file.read(&mut self.buf[self.pad + self.have..self.pad + WINDOW]) {
                Ok(0) => break,
                Ok(n) => {
                    self.have += n;
                    if !n.is_multiple_of(STEP) {
                        break; // the end of the file
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => {
                    self.have = 0;
                    return Err(e);
                }
            }
        }
        Ok(())
    }

    /// The checksum of the whole part, asking `stop` every megabyte (None: stopped).
    pub fn checksum(&mut self, stop: &dyn Fn() -> bool) -> io::Result<Option<Vec<u8>>> {
        self.pos = 0;
        let mut h = Sha256::new();
        let mut buf = vec![0u8; self.len.clamp(1, WINDOW as u64) as usize];
        while self.pos < self.len {
            if stop() {
                return Ok(None);
            }
            match self.read(&mut buf)? {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                n => h.update(&buf[..n]),
            }
        }
        Ok(Some(h.finalize().to_vec()))
    }
}

impl Read for DriveFile {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let want = out.len().min(self.len.saturating_sub(self.pos).min(WINDOW as u64) as usize);
        if want == 0 {
            return Ok(0);
        }
        let place = self.base + self.pos;
        if place < self.at || place >= self.at + self.have as u64 {
            self.fill(place)?;
        }
        let skip = (place - self.at) as usize;
        let n = want.min(self.have.saturating_sub(skip));
        out[..n].copy_from_slice(&self.buf[self.pad + skip..self.pad + skip + n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for DriveFile {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let new = match to {
            SeekFrom::Start(p) => p as i128,
            SeekFrom::End(d) => self.len as i128 + d as i128,
            SeekFrom::Current(d) => self.pos as i128 + d as i128,
        };
        self.pos = u64::try_from(new).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "seek before start"))?;
        Ok(self.pos)
    }
}

/// Something else came back than was written.
pub(crate) fn not_as_written() -> io::Error {
    io::Error::other("the drive gave back something else than was written to it")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_part_of_a_file_reads_like_the_file() {
        let t = tempfile::tempdir().unwrap();
        for size in [0usize, 1, STEP, WINDOW, WINDOW + STEP, 3 * WINDOW + 123] {
            let data: Vec<u8> = (0..size).map(|i| ((i * 31 + i / 4096) % 251) as u8).collect();
            let path = t.path().join(format!("{size}.bin"));
            std::fs::write(&path, &data).unwrap();
            let mut f = DriveFile::open(&path).unwrap();
            for (base, len) in [(0, size), (size / 3, size / 2), (size.saturating_sub(5), 5.min(size)), (7.min(size), 0)] {
                f.part(base as u64, len as u64);
                let mut out = Vec::new();
                f.read_to_end(&mut out).unwrap();
                assert!(out == data[base..base + len], "{size}: {len} from {base}");
                assert_eq!(f.checksum(&|| false).unwrap().unwrap(), Sha256::digest(&out).to_vec());
            }
            // More than there is.
            f.part(0, size as u64 + 1);
            assert_eq!(f.checksum(&|| false).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
            assert!(f.direct, "read past the memory");
        }
    }
}
