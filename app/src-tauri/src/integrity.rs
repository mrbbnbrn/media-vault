//! "Check for damage": read every encrypted item, thumbnail, preview clip,
//! 3D file, the library and its copies in full. AES-GCM authenticates every
//! chunk, so any changed or missing byte is found. What the app made itself
//! (thumbnails, previews, 3D data) is simply made again; damaged items are
//! listed so the user can decide what to do.
//!
//! A drive that doesn't answer is not damage: it is asked again a few times,
//! and if it stays silent the check stops and says so, instead of calling
//! everything after that damaged.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::State;
use vault_core::{Error, ObjectId, ObjectKind};

use crate::session::Session;
use crate::{Shared, read_db, util};

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Damaged {
    pub id: i64,
    pub name: String,
    /// "People › Alex", or "Not in a folder".
    pub location: String,
    pub in_trash: bool,
    /// What went wrong, in plain words.
    pub problem: String,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub items_checked: usize,
    pub bytes_checked: u64,
    pub damaged: Vec<Damaged>,
    /// Thumbnails that were damaged and will be made again.
    pub thumbs_redone: usize,
    /// The same for preview clips and prepared 3D files.
    pub made_redone: usize,
    pub backups_ok: usize,
    pub backups_bad: Vec<String>,
    /// vault.json, its copy or the library file was damaged and has been written again.
    pub vault_files_fixed: usize,
    /// The drive stopped answering: the check ended there (why).
    pub drive: Option<String>,
    pub cancelled: bool,
    pub seconds: f64,
}

/// The last check that ran to its end or was stopped by the drive (kept in
/// the library's settings, shown in Settings).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LastCheck {
    /// Milliseconds since 1970.
    pub at: i64,
    pub items: usize,
    pub damaged: usize,
    /// It got to the end.
    pub whole: bool,
}

const LAST_KEY: &str = "check:last";

/// How one stored file is.
#[derive(Debug, PartialEq)]
enum Found {
    Good,
    Missing,
    Damaged,
    /// The drive reports an error for this file alone (a bad spot).
    Unreadable,
    Stopped,
    /// Nothing can be read any more.
    NoAnswer(String),
}

/// Reading failed for this many files in a row: it's the drive, not the files.
const IN_A_ROW: u32 = 5;

struct Checker<'a> {
    s: &'a Session,
    stop: &'a dyn Fn() -> bool,
    /// Waits before asking a drive again.
    waits: &'a [Duration],
    /// Files in a row the drive couldn't read.
    silent: u32,
}

impl Checker<'_> {
    /// The vault's folder is there and can be listed.
    fn drive_answers(&self) -> bool {
        let root = self.s.vault().root().to_path_buf();
        std::fs::read(root.join(vault_core::vault::HEADER_FILE)).is_ok() || std::fs::read_dir(&root).is_ok_and(|mut d| d.next().is_some())
    }

    fn look(&mut self, kind: ObjectKind, hex: &str) -> Found {
        let Ok(id) = ObjectId::from_hex(hex) else { return Found::Missing };
        let mut waits = self.waits.iter();
        let mut damaged_before = false;
        loop {
            // The vault isn't held while a file is read.
            let opened = self.s.vault().open_object(kind, &id);
            let seen = match opened.and_then(|mut r| r.verify_until(self.stop)) {
                Ok(true) => Found::Good,
                Ok(false) => Found::Stopped,
                Err(Error::NotFound(_)) => Found::Missing,
                Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => Found::Missing,
                Err(Error::Io(e)) => Found::NoAnswer(e.to_string()),
                Err(_) => Found::Damaged,
            };
            match seen {
                Found::Good | Found::Stopped => {
                    self.silent = 0;
                    return seen;
                }
                // A folder that isn't there has no missing files in it.
                Found::Missing if self.drive_answers() => {
                    self.silent = 0;
                    return seen;
                }
                // Read once more: a loose cable gives wrong bytes too.
                Found::Damaged if damaged_before => {
                    self.silent = 0;
                    return seen;
                }
                Found::Damaged => damaged_before = true,
                _ => match waits.next() {
                    Some(w) if !(self.stop)() => std::thread::sleep(*w),
                    _ => {
                        self.silent += 1;
                        if self.silent < IN_A_ROW && self.drive_answers() {
                            return Found::Unreadable;
                        }
                        return match seen {
                            Found::NoAnswer(_) => seen,
                            _ => Found::NoAnswer("the vault's folder can't be reached".into()),
                        };
                    }
                },
            }
        }
    }
}

/// An item: id, object, thumbnail, name, folder, size, in trash
type Row = (i64, String, Option<String>, String, Option<i64>, i64, bool);

/// Run the whole check. `progress(done, total)` is called as it goes.
pub fn run(s: &Session, cancel: &AtomicBool, progress: &mut dyn FnMut(usize, usize)) -> Result<Report, String> {
    run_with(s, cancel, &[Duration::from_secs(1), Duration::from_secs(4)], progress)
}

fn run_with(s: &Session, cancel: &AtomicBool, waits: &[Duration], progress: &mut dyn FnMut(usize, usize)) -> Result<Report, String> {
    let e = |x: rusqlite::Error| x.to_string();
    let started = std::time::Instant::now();
    let rows: Vec<Row> = {
        let db = s.db();
        let mut st = db
            .prepare("SELECT id, object_id, thumb_object_id, original_name, folder_id, size, deleted_at IS NOT NULL FROM media ORDER BY id")
            .map_err(e)?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))
            .map_err(e)?
            .collect::<rusqlite::Result<_>>()
            .map_err(e)?
    };
    // Preview clips, tiny clips and prepared 3D files (a thumbnail page is one of these too).
    let made: Vec<String> = {
        let db = s.db();
        let mut st = db
            .prepare(
                "SELECT preview_object_id FROM media WHERE IFNULL(preview_object_id, '') <> '' UNION \
                 SELECT tiny_object_id FROM media WHERE IFNULL(tiny_object_id, '') <> '' UNION \
                 SELECT object_id FROM derived",
            )
            .map_err(e)?;
        st.query_map([], |r| r.get(0)).map_err(e)?.collect::<rusqlite::Result<_>>().map_err(e)?
    };
    let paths = vault_core::db::folder_paths(&s.db()).map_err(|e| e.to_string())?;
    let stop = || cancel.load(Ordering::SeqCst) || s.is_closed();
    let mut check = Checker { s, stop: &stop, waits, silent: 0 };
    let mut report = Report::default();
    let total = rows.len() + made.len();
    // Free copies share their files: each is read once.
    let mut originals: HashMap<String, Option<&'static str>> = HashMap::new();
    let mut redo: HashSet<String> = HashSet::new();
    let mut thumbs_seen: HashSet<String> = HashSet::new();
    let mut done = 0;
    'all: {
        for (id, obj, thumb, name, folder, size, in_trash) in rows {
            let problem = match originals.get(&obj) {
                Some(p) => *p,
                None => {
                    let p = match check.look(ObjectKind::Media, &obj) {
                        Found::Good => {
                            report.bytes_checked += size.max(0) as u64;
                            None
                        }
                        Found::Missing => Some("its encrypted data is missing"),
                        Found::Damaged => Some("its encrypted data is damaged"),
                        Found::Unreadable => Some("the drive can't read it (a bad spot on the drive?)"),
                        Found::Stopped => break 'all,
                        Found::NoAnswer(why) => {
                            report.drive = Some(why);
                            break 'all;
                        }
                    };
                    originals.insert(obj, p);
                    p
                }
            };
            if let Some(problem) = problem {
                report.damaged.push(Damaged {
                    id,
                    name,
                    location: folder.and_then(|f| paths.get(&f)).map(|p| p.join(" › ")).unwrap_or_else(|| "Not in a folder".into()),
                    in_trash,
                    problem: problem.into(),
                });
            }
            if let Some(t) = thumb.filter(|t| !t.is_empty())
                && thumbs_seen.insert(t.clone())
            {
                match check.look(ObjectKind::Thumbnail, &t) {
                    Found::Good => {}
                    Found::Stopped => break 'all,
                    Found::NoAnswer(why) => {
                        report.drive = Some(why);
                        break 'all;
                    }
                    _ => {
                        redo.insert(t);
                    }
                }
            }
            report.items_checked += 1;
            done += 1;
            progress(done, total);
        }
        for o in made {
            match check.look(ObjectKind::Thumbnail, &o) {
                Found::Good => {}
                Found::Stopped => break 'all,
                Found::NoAnswer(why) => {
                    report.drive = Some(why);
                    break 'all;
                }
                _ => {
                    redo.insert(o);
                }
            }
            done += 1;
            progress(done, total);
        }
    }
    report.cancelled = report.drive.is_none() && stop();
    if !redo.is_empty() {
        make_again(s, &redo, &mut report)?;
    }
    if report.drive.is_none() && !report.cancelled {
        check_vault_files(s, &mut report)?;
    }
    report.seconds = started.elapsed().as_secs_f64();
    if !report.cancelled {
        let last = LastCheck { at: util::now_ms(), items: report.items_checked, damaged: report.damaged.len(), whole: report.drive.is_none() };
        if let Ok(json) = serde_json::to_string(&last) {
            let _ = s.db().execute(
                "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [LAST_KEY, &json],
            );
            s.mark_dirty();
        }
    }
    crate::diaglog::note(&format!(
        "check for damage: {} of {total} files in {:.0} s, {} damaged, {} made again{}{}",
        done,
        report.seconds,
        report.damaged.len(),
        report.thumbs_redone + report.made_redone,
        if report.drive.is_some() { ", THE DRIVE STOPPED ANSWERING" } else { "" },
        if report.cancelled { ", stopped" } else { "" }
    ));
    Ok(report)
}

/// The library forgets these damaged files of its own making: the window
/// makes them again in the background. What is left of them is removed
/// after the next save.
fn make_again(s: &Session, objects: &HashSet<String>, report: &mut Report) -> Result<(), String> {
    let e = |x: rusqlite::Error| x.to_string();
    let db = s.db();
    for o in objects {
        report.thumbs_redone += db.execute("UPDATE media SET thumb_object_id = NULL WHERE thumb_object_id = ?", [o]).map_err(e)?;
        for column in ["preview_object_id", "tiny_object_id"] {
            report.made_redone += db.execute(&format!("UPDATE media SET {column} = NULL WHERE {column} = ?"), [o]).map_err(e)?;
        }
        report.made_redone += db.execute("DELETE FROM derived WHERE object_id = ?", [o]).map_err(e)?;
    }
    drop(db);
    for id in objects.iter().filter_map(|o| ObjectId::from_hex(o).ok()) {
        s.delete_after_save(ObjectKind::Thumbnail, id);
    }
    s.mark_dirty();
    Ok(())
}

/// vault.json and its copy, the library file and its backups.
fn check_vault_files(s: &Session, report: &mut Report) -> Result<(), String> {
    report.vault_files_fixed = s.vault().mend_header_files().map_err(crate::session::friendly)?;
    let main = s.vault().root().join(vault_core::vault::DB_FILE);
    // (Read twice before it is called damaged. Saving replaces it in one
    // step, so it can be read at any time.)
    let damaged = |p: &std::path::Path| matches!(s.vault().verify_db_file(p), Err(Error::Corrupt(_)));
    if damaged(&main) && damaged(&main) {
        // The open library is fine: it is written again.
        s.vault().db_file_is_damaged();
        s.mark_dirty();
        s.save()?;
        report.vault_files_fixed += 1;
    }
    let backups = s.vault().db_backups().map_err(|e| e.to_string())?;
    for b in backups {
        let first = s.vault().verify_db_file(&b);
        let bad = match first {
            Ok(()) => false,
            Err(Error::Corrupt(_)) => damaged(&b),
            // Gone meanwhile (a save thinned them out), or held by another program.
            Err(Error::Io(_)) => continue,
            Err(_) => true,
        };
        if bad {
            report.backups_bad.push(b.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
        } else {
            report.backups_ok += 1;
        }
    }
    Ok(())
}

/// When the vault was last checked, and how that ended.
#[tauri::command]
pub async fn last_check(state: State<'_, Shared>) -> Result<Option<LastCheck>, String> {
    read_db(state.inner(), |c| {
        let v: Option<String> = c.query_row("SELECT value FROM settings WHERE key = ?", [LAST_KEY], |r| r.get(0)).ok();
        Ok(v.and_then(|v| serde_json::from_str(&v).ok()))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{import, session};
    use std::io::{Seek, SeekFrom, Write};

    #[test]
    fn finds_a_damaged_item_and_remakes_damaged_thumbnails() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        let src = t.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        for i in 0..4 {
            std::fs::write(src.join(format!("{i}.jpg")), vec![i as u8 + 1; 300_000]).unwrap();
        }
        import::run(
            &s,
            &import::Job { id: 1, paths: vec![src.display().to_string()], target: None, password: None, archive_folder: true, keep_archives: false },
            &AtomicBool::new(false),
            &mut |_| {},
        );
        // A thumbnail for one item.
        let thumb = s.vault().add_object(ObjectKind::Thumbnail, &[7u8; 5000][..]).unwrap().0;
        s.db().execute("UPDATE media SET thumb_object_id = ? WHERE original_name = '1.jpg'", [thumb.to_hex()]).unwrap();
        s.save().unwrap();

        let clean = run(&s, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        assert_eq!(clean.items_checked, 4);
        assert!(clean.damaged.is_empty());
        assert!(clean.backups_ok >= 1);

        // Flip one byte in the middle of item 2.jpg and inside the thumbnail.
        let corrupt = |kind: ObjectKind, hex: &str| {
            let (path, off, len) = s.vault().object_location(kind, &ObjectId::from_hex(hex).unwrap()).unwrap();
            let mut f = std::fs::OpenOptions::new().read(true).write(true).open(path).unwrap();
            // Changed for sure (writing a fixed byte would change nothing once in 256 runs).
            let mut b = [0u8; 1];
            f.seek(SeekFrom::Start(off + len / 2)).unwrap();
            std::io::Read::read_exact(&mut f, &mut b).unwrap();
            f.seek(SeekFrom::Start(off + len / 2)).unwrap();
            f.write_all(&[!b[0]]).unwrap();
        };
        let obj: String = s.db().query_row("SELECT object_id FROM media WHERE original_name = '2.jpg'", [], |r| r.get(0)).unwrap();
        corrupt(ObjectKind::Media, &obj);
        corrupt(ObjectKind::Thumbnail, &thumb.to_hex());

        let r = run(&s, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        assert_eq!(r.damaged.len(), 1);
        assert_eq!(r.damaged[0].name, "2.jpg");
        assert_eq!(r.damaged[0].location, "src");
        assert_eq!(r.thumbs_redone, 1);
        let t: Option<String> = s.db().query_row("SELECT thumb_object_id FROM media WHERE original_name = '1.jpg'", [], |r| r.get(0)).unwrap();
        assert!(t.is_none(), "the damaged thumbnail will be made again");
        // Remembered for Settings.
        let last: String = s.db().query_row("SELECT value FROM settings WHERE key = ?", [LAST_KEY], |r| r.get(0)).unwrap();
        let last: LastCheck = serde_json::from_str(&last).unwrap();
        assert_eq!((last.items, last.damaged, last.whole), (4, 1, true));
    }

    #[test]
    fn previews_are_checked_too_and_damaged_vault_files_are_written_again() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        import::add_bytes(&s, None, "a.mp4", &[5u8; 9000]).unwrap();
        // (An id the vault has no file for: a preview that went missing.)
        s.db().execute("UPDATE media SET preview_object_id = ?", ["11111111111111111111111111111111"]).unwrap();
        s.mark_dirty();
        s.save().unwrap();
        let root = s.vault().root().to_path_buf();
        std::fs::write(root.join("vault.json.bak"), b"{").unwrap();
        let main = root.join("meta.db.enc");
        let mut raw = std::fs::read(&main).unwrap();
        let mid = raw.len() / 2;
        raw[mid] ^= 1;
        std::fs::write(&main, &raw).unwrap();

        let r = run(&s, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        assert!(r.damaged.is_empty());
        assert_eq!((r.made_redone, r.thumbs_redone), (1, 0));
        assert_eq!(r.vault_files_fixed, 2, "the copy of vault.json and the library file");
        assert!(root.join("meta.db.enc.damaged").is_file(), "put aside, not among the backups");
        assert_eq!(std::fs::read(root.join("vault.json")).unwrap(), std::fs::read(root.join("vault.json.bak")).unwrap());
        s.vault().verify_db_file(&main).unwrap();
        let again = run(&s, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        assert_eq!((again.made_redone, again.vault_files_fixed), (0, 0));
    }

    /// The vault's folder goes away in the middle: that isn't damage.
    #[cfg(unix)] // Windows doesn't rename a folder with an open file in it
    #[test]
    fn a_drive_that_goes_away_is_not_called_damage() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        for i in 0..4u8 {
            import::add_bytes(&s, None, &format!("{i}.jpg"), &vec![i; 9000]).unwrap();
        }
        s.save().unwrap();
        let root = s.vault().root().to_path_buf();
        let away = t.path().join("unplugged");
        let waits = [Duration::from_millis(1)];
        let r = run_with(&s, &AtomicBool::new(false), &waits, &mut |done, _| {
            if done == 2 {
                std::fs::rename(&root, &away).unwrap();
            }
        })
        .unwrap();
        assert!(r.drive.is_some() && r.damaged.is_empty() && r.items_checked == 2, "{r:?}");
        assert_eq!(r.backups_bad.len(), 0);
        std::fs::rename(&away, &root).unwrap();
        let r = run_with(&s, &AtomicBool::new(false), &waits, &mut |_, _| {}).unwrap();
        assert!(r.drive.is_none() && r.damaged.is_empty() && r.items_checked == 4);
    }
}
