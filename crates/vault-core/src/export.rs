//! Decrypt a vault back into ordinary files with their original names and
//! folder structure. Used by vault-export.exe and the app's "Export decrypted".

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime};

use rusqlite::Connection;

use crate::db;
use crate::error::{Error, Result};
use crate::stream::{ObjectId, ObjectKind};
use crate::vault::Vault;

#[derive(Debug, Default)]
pub struct ExportReport {
    pub exported: u64,
    pub bytes: u64,
    /// (original name, what went wrong). Export continues past failures so
    /// one damaged file never blocks the rest.
    pub failed: Vec<(String, String)>,
}

pub struct ExportItem {
    pub media_id: i64,
    pub object_id: String,
    pub original_name: String,
    pub folder_id: Option<i64>,
    pub size: u64,
    /// Its own date (seconds, [`DATE_SQL`]): the written file gets it.
    pub date: i64,
    /// In the app's trash: written too, in a folder of its own.
    pub trashed: bool,
}

/// SQL: the date a file gets when it leaves the vault. The one it had when it
/// was added, else the date taken, else when it was added.
pub const DATE_SQL: &str = "COALESCE(NULLIF(file_mtime, 0), NULLIF(taken_at, 0), imported_at)";

/// A date from the library (seconds since 1970) as a file date.
pub fn file_date(secs: i64) -> Option<SystemTime> {
    let d = Duration::from_secs(secs.unsigned_abs());
    if secs >= 0 { SystemTime::UNIX_EPOCH.checked_add(d) } else { SystemTime::UNIX_EPOCH.checked_sub(d) }
}

/// Makes sure written files have really reached the drive. Waiting for that
/// after every single file makes exporting small ones several times slower, so
/// a few threads do it while the next files are being written.
pub struct Flusher {
    tx: Option<SyncSender<(String, File)>>,
    threads: Vec<JoinHandle<()>>,
    failed: Arc<Mutex<Vec<(String, String)>>>,
}

impl Default for Flusher {
    fn default() -> Self {
        Self::new()
    }
}

impl Flusher {
    pub fn new() -> Self {
        let (tx, rx) = sync_channel::<(String, File)>(32);
        let rx: Arc<Mutex<Receiver<(String, File)>>> = Arc::new(Mutex::new(rx));
        let failed: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
        let threads = (0..8)
            .map(|_| {
                let (rx, failed) = (rx.clone(), failed.clone());
                std::thread::spawn(move || {
                    loop {
                        // (The lock is held only while waiting for the next one.)
                        let next = rx.lock().unwrap_or_else(|e| e.into_inner()).recv();
                        let Ok((name, file)) = next else { return };
                        if let Err(e) = file.sync_all() {
                            failed.lock().unwrap_or_else(|e| e.into_inner()).push((name, e.to_string()));
                        }
                    }
                })
            })
            .collect();
        Flusher { tx: Some(tx), threads, failed }
    }

    /// A finished file. Waits when many are still on their way to the drive.
    pub fn push(&self, name: &str, file: File) {
        if let Some(tx) = &self.tx {
            let _ = tx.send((name.to_string(), file));
        }
    }

    /// Wait for all of them. Returns the ones that couldn't be written (name, why).
    pub fn finish(mut self) -> Vec<(String, String)> {
        self.tx = None;
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
        std::mem::take(&mut *self.failed.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

/// All media rows, optionally limited to some ids.
pub fn list_items(conn: &Connection, only: Option<&[i64]>) -> Result<Vec<ExportItem>> {
    let mut stmt =
        conn.prepare(&format!("SELECT id, object_id, original_name, folder_id, size, {DATE_SQL}, deleted_at IS NOT NULL FROM media ORDER BY folder_id, original_name"))?;
    let rows = stmt.query_map([], |r| {
        Ok(ExportItem {
            media_id: r.get(0)?,
            object_id: r.get(1)?,
            original_name: r.get(2)?,
            folder_id: r.get(3)?,
            size: r.get::<_, i64>(4)? as u64,
            date: r.get::<_, Option<i64>>(5)?.unwrap_or(0),
            trashed: r.get(6)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        let item = row?;
        if only.is_none_or(|ids| ids.contains(&item.media_id)) {
            out.push(item);
        }
    }
    Ok(out)
}

const WINDOWS_RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// The longest name written, in UTF-16 units (Windows allows 255: this leaves room for " (2)").
const MAX_NAME: usize = 200;

/// Shorten a name that is too long for Windows, but keep its extension:
/// without it the file can't be opened with a double-click.
fn shorten(name: &str) -> String {
    let units = |s: &str| s.encode_utf16().count();
    if units(name) <= MAX_NAME {
        return name.to_string();
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 && units(&name[i..]) <= 20 => name.split_at(i),
        _ => (name, ""),
    };
    let mut room = MAX_NAME - units(ext);
    let cut: String = stem
        .chars()
        .take_while(|c| {
            let fits = c.len_utf16() <= room;
            room = room.saturating_sub(c.len_utf16());
            fits
        })
        .collect();
    format!("{}{ext}", cut.trim_end_matches([' ', '.']))
}

/// Make a name safe to use as a Windows file or folder name.
pub fn safe_name(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| {
            if c.is_control() || r#"<>:"/\|?*"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    while s.ends_with('.') || s.ends_with(' ') {
        s.pop();
    }
    let s = s.trim_start().to_string();
    let mut s = if s.is_empty() { "_".to_string() } else { s };
    let stem = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    if WINDOWS_RESERVED.contains(&stem.as_str()) {
        s.insert(0, '_');
    }
    shorten(&s)
}

/// "photo.jpg" -> "photo (2).jpg" etc. until the name is free.
fn unique_path(dir: &Path, name: &str, taken: &mut HashSet<PathBuf>) -> PathBuf {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    let mut n = 1;
    loop {
        let candidate = if n == 1 {
            name.to_string()
        } else {
            format!("{stem} ({n}){ext}")
        };
        let p = dir.join(&candidate);
        let key = PathBuf::from(p.to_string_lossy().to_lowercase());
        if !taken.contains(&key) && !p.exists() {
            taken.insert(key);
            return p;
        }
        n += 1;
    }
}

/// The folder what is in the trash goes in: "Trash", unless there is a folder
/// of that name at the top level already ("Trash (2)" then, and so on).
fn trash_folder(folders: &HashMap<i64, Vec<String>>) -> String {
    let used: HashSet<String> = folders.values().filter(|p| p.len() == 1).map(|p| safe_name(&p[0]).to_lowercase()).collect();
    let mut name = "Trash".to_string();
    let mut n = 1;
    while used.contains(&name.to_lowercase()) {
        n += 1;
        name = format!("Trash ({n})");
    }
    name
}

/// Export `items` into `out_dir`, recreating the folder tree.
/// `progress` is called after each file with (done, total).
pub fn export_items(
    vault: &Vault,
    conn: &Connection,
    items: &[ExportItem],
    out_dir: &Path,
    mut progress: impl FnMut(usize, usize, &str),
) -> Result<ExportReport> {
    fs::create_dir_all(out_dir)?;
    let folders = db::folder_paths(conn)?;
    let trash = trash_folder(&folders);
    let mut taken = HashSet::new();
    let mut report = ExportReport::default();
    let flusher = Flusher::new();

    for (i, item) in items.iter().enumerate() {
        let result = (|| -> Result<u64> {
            let mut dir = out_dir.to_path_buf();
            if item.trashed {
                dir.push(&trash);
            }
            if let Some(fid) = item.folder_id {
                let parts = folders
                    .get(&fid)
                    .ok_or_else(|| Error::Corrupt(format!("folder {fid} missing")))?;
                for p in parts {
                    dir.push(safe_name(p));
                }
            }
            fs::create_dir_all(&dir)?;
            let target = unique_path(&dir, &safe_name(&item.original_name), &mut taken);
            let id = ObjectId::from_hex(&item.object_id)?;
            let mut reader = vault.open_object(ObjectKind::Media, &id)?;
            let mut out = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&target)?;
            match io::copy(&mut reader, &mut out) {
                Ok(n) => {
                    if let Some(d) = file_date(item.date) {
                        let _ = out.set_modified(d);
                    }
                    flusher.push(&item.original_name, out);
                    Ok(n)
                }
                Err(e) => {
                    drop(out);
                    let _ = fs::remove_file(&target);
                    Err(Error::Corrupt(e.to_string()))
                }
            }
        })();
        match result {
            Ok(n) => {
                report.exported += 1;
                report.bytes += n;
            }
            Err(e) => report
                .failed
                .push((item.original_name.clone(), e.to_string())),
        }
        progress(i + 1, items.len(), &item.original_name);
    }
    let lost = flusher.finish();
    report.exported -= (lost.len() as u64).min(report.exported);
    report.failed.extend(lost);
    Ok(report)
}
