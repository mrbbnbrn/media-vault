//! Notes about files that came from the phone since the library was last saved.
//!
//! The phone is told "stored" for every file, but the library (names, folders,
//! dates, tags) is only written every now and then. So what belongs to a file
//! is first noted here, one short sealed record after another in
//! `incoming/received.notes`. After a power cut the app reads the notes and
//! gives the files their place back; after a save they aren't needed any more
//! and the file goes. Nothing else depends on it: a program that doesn't know
//! it can ignore or delete it.
//!
//! ```text
//! record: length of the rest u32 LE | nonce (12) | sealed text (AES-256-GCM)
//! ```
//!
//! The key is derived from the vault's master key, the vault's id is part of
//! the seal. A record cut off by a power cut ends the list.

use std::io::{Seek, SeekFrom};

use super::*;

const NOTES_FILE: &str = "received.notes";
/// Nobody's notes are bigger: what says so is damaged.
const LONGEST: usize = 16 << 20;

#[derive(Default)]
pub(super) struct Notes {
    /// Open while notes are written: the file, and how much of it counts.
    file: Option<(File, u64)>,
    /// The file is there.
    there: bool,
    /// From before this start and not read yet: a save doesn't remove them.
    unread: bool,
    /// Notes whose item isn't in the library yet.
    busy: usize,
    /// Goes up with every note.
    count: u64,
}

fn locked(n: &Mutex<Notes>) -> std::sync::MutexGuard<'_, Notes> {
    n.lock().unwrap_or_else(|e| e.into_inner())
}

/// From writing a note until its item is in the library: no save removes notes meanwhile.
pub struct NoteTurn(Arc<Mutex<Notes>>);

impl Drop for NoteTurn {
    fn drop(&mut self) {
        locked(&self.0).busy -= 1;
    }
}

impl Vault {
    fn notes_path(&self) -> PathBuf {
        self.root.join(INCOMING_DIR).join(NOTES_FILE)
    }

    fn notes_aad(&self) -> Vec<u8> {
        format!("media-vault/v1/received-notes/{}", self.header.vault_id).into_bytes()
    }

    /// When the vault is opened: are there notes from last time?
    pub(super) fn look_for_notes(&self) {
        let there = self.notes_path().is_file();
        let mut n = locked(&self.notes);
        (n.there, n.unread) = (there, there);
    }

    pub(super) fn close_notes(&self) {
        locked(&self.notes).file = None;
    }

    /// The whole notes in `bytes`, and where the last of them ends.
    fn open_notes(&self, bytes: &[u8]) -> (Vec<Zeroizing<Vec<u8>>>, u64) {
        let (key, aad) = (crypto::derive_notes_key(&self.master), self.notes_aad());
        let (mut out, mut at) = (Vec::new(), 0usize);
        while let Some(len) = bytes.get(at..at + 4) {
            let len = u32::from_le_bytes([len[0], len[1], len[2], len[3]]) as usize;
            let Some(rest) = bytes.get(at + 4..at + 4 + len).filter(|r| r.len() > NONCE_LEN && r.len() <= LONGEST) else { break };
            let mut nonce = [0u8; NONCE_LEN];
            nonce.copy_from_slice(&rest[..NONCE_LEN]);
            let Some(text) = crypto::open(&key, &nonce, &aad, &rest[NONCE_LEN..]) else { break };
            out.push(Zeroizing::new(text));
            at += 4 + len;
        }
        (out, at as u64)
    }

    /// Write a note down ([`Vault::flush_notes`] makes sure of it). Hold what
    /// is returned until the item is in the library.
    pub fn note_received(&self, text: &[u8]) -> Result<NoteTurn> {
        self.require_write()?;
        let nonce = crypto::random_bytes::<NONCE_LEN>();
        let sealed = crypto::seal(&crypto::derive_notes_key(&self.master), &nonce, &self.notes_aad(), text);
        let len = NONCE_LEN + sealed.len();
        if len > LONGEST {
            return Err(Error::Invalid("the note is too long".into()));
        }
        let record = [&(len as u32).to_le_bytes()[..], &nonce, &sealed].concat();
        let mut n = locked(&self.notes);
        if n.file.is_none() {
            let path = self.notes_path();
            let mut tries = 0;
            let mut f = loop {
                fs::create_dir_all(self.root.join(INCOMING_DIR))?;
                match OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&path) {
                    Ok(f) => break f,
                    // A part that just ended took the empty folder with it.
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound && tries < 3 => tries += 1,
                    Err(e) => return Err(e.into()),
                }
            };
            // Behind the last whole note (nothing after a broken one would ever be read).
            let mut old = Vec::new();
            f.read_to_end(&mut old)?;
            let end = self.open_notes(&old).1;
            f.set_len(end)?;
            n.file = Some((f, end));
            n.there = true;
        }
        let Some((f, end)) = n.file.as_mut() else { return Err(Error::Invalid("the notes aren't open".into())) };
        let at = *end;
        let wrote = f.seek(SeekFrom::Start(at)).and_then(|_| f.write_all(&record));
        if let Err(e) = wrote {
            // As if it never was (the next one opens the file afresh).
            let _ = f.set_len(at);
            n.file = None;
            return Err(e.into());
        }
        *end = at + record.len() as u64;
        n.busy += 1;
        n.count += 1;
        Ok(NoteTurn(self.notes.clone()))
    }

    /// The notes written so far are on the drive when this returns (removed
    /// ones aren't needed any more).
    pub fn flush_notes(&self) -> Result<()> {
        let file = match &locked(&self.notes).file {
            Some((f, _)) => f.try_clone()?,
            None => return Ok(()),
        };
        Ok(file.sync_all()?)
    }

    /// Notes from before this start, oldest first (none: everything was saved).
    pub fn unread_notes(&self) -> Result<Vec<Zeroizing<Vec<u8>>>> {
        let n = locked(&self.notes);
        if !n.unread {
            return Ok(Vec::new());
        }
        match fs::read(self.notes_path()) {
            Ok(b) => Ok(self.open_notes(&b).0),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e.into()),
        }
    }

    /// What they say is in the library: the next save may remove them.
    pub fn notes_are_read(&self) {
        locked(&self.notes).unread = false;
    }

    /// Before the library is copied for a save: what to give
    /// [`Vault::forget_notes`] once it is on the drive. None: the notes stay
    /// (there are none, or an item is still on its way into the library).
    pub fn notes_so_far(&self) -> Option<u64> {
        let n = locked(&self.notes);
        (n.there && !n.unread && n.busy == 0).then_some(n.count)
    }

    /// The library that was copied after `so_far` was asked for is saved: the
    /// notes go, unless more came since.
    pub fn forget_notes(&self, so_far: u64) {
        let mut n = locked(&self.notes);
        if n.unread || n.busy > 0 || n.count != so_far {
            return;
        }
        n.file = None;
        // (Left behind, they do no harm: what they name is in the library.)
        n.there = fs::remove_file(self.notes_path()).is_err() && self.notes_path().is_file();
        let _ = fs::remove_dir(self.root.join(INCOMING_DIR)); // only when nothing else is in it
    }
}
