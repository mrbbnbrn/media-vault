//! "Export decrypted": write items back out as ordinary files with their
//! original names (and folders). The copies are NOT encrypted, so the window
//! warns before starting. Files are streamed straight from the vault to the
//! chosen folder; a half-written file is removed if it fails or is cancelled.
//! Each copy gets the date its file had (not when dates are to be removed).

use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use vault_core::export::{DATE_SQL, Flusher, file_date, safe_name};
use vault_core::{ObjectId, ObjectKind};

use crate::diskspace;
use crate::session::Session;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportRequest {
    /// These items (written side by side), or…
    #[serde(default)]
    pub ids: Vec<i64>,
    /// …this folder with everything inside it, or…
    #[serde(default)]
    pub folder: Option<i64>,
    /// …the whole library, with its folders.
    #[serde(default)]
    pub all: bool,
    /// Where to put the new export folder.
    pub dest: String,
    /// Remove camera info, location and dates (set from the app's settings,
    /// never by the window).
    #[serde(skip)]
    pub strip: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportProgress {
    pub done: usize,
    pub total: usize,
    pub bytes: u64,
    pub total_bytes: u64,
    pub name: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportDone {
    pub exported: usize,
    pub bytes: u64,
    /// (name, what went wrong)
    pub failed: Vec<(String, String)>,
    pub folder: String,
    /// Files whose camera info couldn't be removed although the setting asks for it.
    pub info_kept: crate::stripmeta::InfoKept,
    pub cancelled: bool,
    pub error: Option<String>,
}

struct Row {
    id: i64,
    object: String,
    name: String,
    folder: Option<i64>,
    size: u64,
    date: i64,
}

/// "photo.jpg" -> "photo (2).jpg" until the name is free.
fn unique_path(dir: &Path, name: &str, taken: &mut HashSet<String>) -> PathBuf {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    let mut n = 1;
    loop {
        let candidate = if n == 1 { name.to_string() } else { format!("{stem} ({n}){ext}") };
        let p = dir.join(&candidate);
        let key = p.to_string_lossy().to_lowercase();
        if !taken.contains(&key) && !p.exists() {
            taken.insert(key);
            return p;
        }
        n += 1;
    }
}

fn plan(s: &Session, req: &ExportRequest) -> Result<(String, Vec<(Row, PathBuf)>), String> {
    let db = s.db();
    let e = |x: rusqlite::Error| x.to_string();
    let folders: HashMap<i64, (Option<i64>, String)> = db
        .prepare("SELECT id, parent_id, name FROM folders")
        .map_err(e)?
        .query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    let rows: Vec<Row> = db
        .prepare(&format!("SELECT id, object_id, original_name, folder_id, size, {DATE_SQL} FROM media WHERE deleted_at IS NULL ORDER BY folder_id, original_name"))
        .map_err(e)?
        .query_map([], |r| {
            Ok(Row {
                id: r.get(0)?,
                object: r.get(1)?,
                name: r.get(2)?,
                folder: r.get(3)?,
                size: r.get::<_, i64>(4)?.max(0) as u64,
                date: r.get::<_, Option<i64>>(5)?.unwrap_or(0),
            })
        })
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    drop(db);

    // Folder chain from the top, as ids.
    let chain = |mut f: Option<i64>| -> Vec<i64> {
        let mut out = Vec::new();
        while let Some(id) = f {
            if out.len() > 256 {
                break;
            }
            out.push(id);
            f = folders.get(&id).and_then(|x| x.0);
        }
        out.reverse();
        out
    };
    let name_of = |id: i64| folders.get(&id).map(|x| x.1.clone()).unwrap_or_default();
    let today = chrono_like_today();

    let (title, picked): (String, Vec<(Row, PathBuf)>) = if req.all {
        let v = rows
            .into_iter()
            .map(|r| {
                let rel: PathBuf = chain(r.folder).into_iter().map(|f| safe_name(&name_of(f))).collect();
                (r, rel)
            })
            .collect();
        (format!("Media Vault export {today}"), v)
    } else if let Some(base) = req.folder {
        let v = rows
            .into_iter()
            .filter_map(|r| {
                let c = chain(r.folder);
                let at = c.iter().position(|f| *f == base)?;
                let rel: PathBuf = c[at + 1..].iter().map(|f| safe_name(&name_of(*f))).collect();
                Some((r, rel))
            })
            .collect();
        (name_of(base), v)
    } else {
        let want: HashSet<i64> = req.ids.iter().copied().collect();
        let v = rows.into_iter().filter(|r| want.contains(&r.id)).map(|r| (r, PathBuf::new())).collect();
        (format!("Media Vault export {today}"), v)
    };
    Ok((title, picked))
}

/// Today's date as YYYY-MM-DD (UTC is fine for a folder name).
pub(crate) fn chrono_like_today() -> String {
    let days = crate::library::now_secs().div_euclid(86_400);
    // Civil-from-days (Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:04}-{:02}-{:02}", if m <= 2 { y + 1 } else { y }, m, d)
}

pub fn run(s: &Session, req: &ExportRequest, cancel: &AtomicBool, progress: &mut dyn FnMut(&ExportProgress)) -> ExportDone {
    let mut done = ExportDone::default();
    let (title, items) = match plan(s, req) {
        Ok(p) => p,
        Err(e) => {
            done.error = Some(e);
            return done;
        }
    };
    if items.is_empty() {
        done.error = Some("There is nothing to export.".into());
        return done;
    }
    let dest = Path::new(&req.dest);
    if !dest.is_dir() {
        done.error = Some(format!("{} isn't a folder that can be written to.", dest.display()));
        return done;
    }
    let total_bytes: u64 = items.iter().map(|(r, _)| r.size).sum();
    if let Some(error) = no_room(dest, total_bytes, "export") {
        done.error = Some(error);
        return done;
    }
    let mut taken = HashSet::new();
    let root = unique_path(dest, &safe_name(&title), &mut taken);
    if let Err(e) = fs::create_dir_all(&root) {
        done.error = Some(format!("Couldn't create {}: {e}", root.display()));
        return done;
    }
    done.folder = root.display().to_string();
    let total = items.len();
    let mut full = false;
    let flusher = Flusher::new();
    let mut last_tick = Instant::now();
    let mut buf = vec![0u8; 1 << 20];
    for (i, (row, rel)) in items.iter().enumerate() {
        if cancel.load(Ordering::SeqCst) || s.is_closed() {
            done.cancelled = true;
            break;
        }
        let res = (|| -> Result<u64, String> {
            let dir = root.join(rel);
            fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let target = unique_path(&dir, &safe_name(&row.name), &mut taken);
            let oid = ObjectId::from_hex(&row.object).map_err(|e| e.to_string())?;
            let reader = s.vault().open_object(ObjectKind::Media, &oid).map_err(|e| e.to_string())?;
            let mut reader = crate::stripmeta::maybe(reader, &row.name, req.strip)?;
            let mut out = OpenOptions::new().write(true).create_new(true).open(&target).map_err(|e| e.to_string())?;
            let mut n = 0u64;
            let r = (|| -> Result<(), String> {
                loop {
                    if cancel.load(Ordering::SeqCst) || s.is_closed() {
                        return Err("cancelled".into());
                    }
                    let k = reader.read(&mut buf).map_err(|_| "its encrypted data is damaged".to_string())?;
                    if k == 0 {
                        break;
                    }
                    out.write_all(&buf[..k]).map_err(|e| e.to_string())?;
                    n += k as u64;
                    // A big file tells how far it is too.
                    if last_tick.elapsed() >= TICK {
                        last_tick = Instant::now();
                        progress(&ExportProgress { done: i, total, bytes: done.bytes + n, total_bytes, name: row.name.clone() });
                    }
                }
                Ok(())
            })();
            if let Err(e) = r {
                drop(out);
                let _ = fs::remove_file(&target);
                return Err(e);
            }
            if let Some(d) = file_date(row.date).filter(|_| !req.strip) {
                let _ = out.set_modified(d);
            }
            flusher.push(&row.name, out);
            Ok(n)
        })();
        match res {
            Ok(n) => {
                done.exported += 1;
                crate::stripmeta::note_kept(&mut done.info_kept, &row.name, req.strip);
                done.bytes += n;
            }
            Err(e) if e == "cancelled" => {
                done.cancelled = true;
                break;
            }
            // Every file after this one would fail the same way: said once.
            Err(e) if diskspace::is_full_error(&e) => {
                full = true;
                break;
            }
            Err(e) => done.failed.push((row.name.clone(), e)),
        }
        last_tick = Instant::now();
        progress(&ExportProgress { done: i + 1, total, bytes: done.bytes, total_bytes, name: row.name.clone() });
    }
    for (name, why) in flusher.finish() {
        done.exported = done.exported.saturating_sub(1);
        full |= diskspace::is_full_error(&why);
        done.failed.push((name, why));
    }
    if full {
        done.error = Some(format!("The drive is full. {} of {total} files were written to {}.", done.exported, done.folder));
    }
    done
}

/// How often a big file tells how far it is.
const TICK: Duration = if cfg!(test) { Duration::ZERO } else { Duration::from_millis(100) };

/// Not enough free space in `dest` for `need` bytes: what to tell (None: there is, or it can't be told).
pub(crate) fn no_room(dest: &Path, need: u64, what: &str) -> Option<String> {
    let free = diskspace::free_bytes(dest)?;
    (free < need.saturating_add(16 << 20)).then(|| {
        format!(
            "There isn't enough free space in {} for this {what}: it needs about {}, and {} is free.",
            dest.display(),
            diskspace::size_text(need),
            diskspace::size_text(free)
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{import, library, session};

    #[test]
    fn exports_selection_folder_and_everything() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        let src = t.path().join("src");
        std::fs::create_dir_all(src.join("Alex/Beach")).unwrap();
        std::fs::write(src.join("Alex/a.jpg"), vec![1u8; 3000]).unwrap();
        std::fs::write(src.join("Alex/Beach/b.jpg"), vec![2u8; 3000]).unwrap();
        std::fs::write(src.join("c.jpg"), vec![3u8; 3000]).unwrap();
        import::run(
            &s,
            &import::Job { id: 1, paths: vec![src.join("Alex").display().to_string(), src.join("c.jpg").display().to_string()], target: None, password: None, archive_folder: true, keep_archives: false },
            &AtomicBool::new(false),
            &mut |_| {},
        );
        let out = t.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        let go = |req: ExportRequest| run(&s, &req, &AtomicBool::new(false), &mut |_| {});

        let all = go(ExportRequest { ids: vec![], folder: None, all: true, dest: out.display().to_string(), strip: false });
        assert_eq!(all.exported, 3, "{:?}", all);
        let root = PathBuf::from(&all.folder);
        assert_eq!(std::fs::read(root.join("Alex/Beach/b.jpg")).unwrap(), vec![2u8; 3000]);
        assert!(root.join("c.jpg").exists());

        let alex = library::find_child(&s.db(), None, "Alex").unwrap().unwrap();
        let f = go(ExportRequest { ids: vec![], folder: Some(alex), all: false, dest: out.display().to_string(), strip: false });
        assert_eq!(f.exported, 2);
        assert!(PathBuf::from(&f.folder).ends_with("Alex"));
        assert!(PathBuf::from(&f.folder).join("Beach/b.jpg").exists());

        let id: i64 = s.db().query_row("SELECT id FROM media WHERE original_name = 'b.jpg'", [], |r| r.get(0)).unwrap();
        let one = go(ExportRequest { ids: vec![id], folder: None, all: false, dest: out.display().to_string(), strip: false });
        assert_eq!(one.exported, 1);
        assert!(PathBuf::from(&one.folder).join("b.jpg").exists());
        assert_ne!(one.folder, all.folder, "a new folder each time");
        assert_eq!(chrono_like_today().len(), 10);
    }

    #[test]
    fn a_full_drive_and_a_big_file_are_told_in_time() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        import::add_bytes(&s, None, "big.mp4", &vec![7u8; 30_000_000]).unwrap();
        let out = t.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        let req = ExportRequest { ids: vec![], folder: None, all: true, dest: out.display().to_string(), strip: false };
        {
            let _turn = diskspace::TEST_TURN.lock().unwrap_or_else(|e| e.into_inner());
            diskspace::set_test_free(&out, Some(40_000_000));
            let d = run(&s, &req, &AtomicBool::new(false), &mut |_| {});
            diskspace::set_test_free(&out, None);
            let why = d.error.unwrap();
            assert!(why.contains("30 MB") && why.contains("40 MB is free"), "{why}");
            assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0, "nothing was made");
        }
        // How far it is inside a file never runs ahead or backwards.
        let cancel = AtomicBool::new(false);
        let mut seen = Vec::new();
        let d = run(&s, &req, &cancel, &mut |p| seen.push((p.done, p.bytes)));
        assert_eq!((d.exported, d.bytes, d.error), (1, 30_000_000, None));
        assert_eq!(seen.last(), Some(&(1, 30_000_000)));
        assert!(seen.len() > 10 && seen.is_sorted(), "{seen:?}");
    }

    #[test]
    fn copies_keep_the_date_of_the_file() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        let src = t.path().join("old.txt");
        std::fs::write(&src, b"hello").unwrap();
        let old = std::time::UNIX_EPOCH + Duration::from_secs(1_234_567_890);
        std::fs::File::options().write(true).open(&src).unwrap().set_modified(old).unwrap();
        let job = import::Job { id: 1, paths: vec![src.display().to_string()], target: None, password: None, archive_folder: true, keep_archives: false };
        assert_eq!(import::run(&s, &job, &AtomicBool::new(false), &mut |_| {}).imported, 1);
        let out = t.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        for strip in [false, true] {
            let d = run(&s, &ExportRequest { ids: vec![], folder: None, all: true, dest: out.display().to_string(), strip }, &AtomicBool::new(false), &mut |_| {});
            let got = std::fs::metadata(PathBuf::from(&d.folder).join("old.txt")).unwrap().modified().unwrap();
            // With "Remove camera info, location and dates" on, the date stays behind.
            assert_eq!(got == old, !strip);
        }
    }

    #[test]
    fn camera_info_is_removed_when_asked() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        let src = t.path().join("cam.jpg");
        let original = crate::stripmeta::tiny_camera_jpeg();
        std::fs::write(&src, &original).unwrap();
        let job = import::Job { id: 1, paths: vec![src.display().to_string()], target: None, password: None, archive_folder: true, keep_archives: false };
        import::run(&s, &job, &AtomicBool::new(false), &mut |_| {});
        for name in ["a.HEIC", "b.heic", "c.mkv", "d.txt"] {
            import::add_bytes(&s, None, name, name.as_bytes()).unwrap();
        }
        let out = t.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        for strip in [false, true] {
            let d = run(&s, &ExportRequest { ids: vec![], folder: None, all: true, dest: out.display().to_string(), strip }, &AtomicBool::new(false), &mut |_| {});
            assert_eq!(d.exported, 5, "{d:?}");
            // Those that can't be cleaned are counted, when the setting is on.
            let kept: Vec<(&str, usize)> = d.info_kept.iter().map(|(k, n)| (k.as_str(), *n)).collect();
            assert_eq!(kept, if strip { vec![("HEIC", 2), ("MKV", 1)] } else { vec![] });
            let got = std::fs::read(PathBuf::from(&d.folder).join("cam.jpg")).unwrap();
            if strip {
                assert!(!got.windows(5).any(|w| w == b"Canon"));
                assert!(got.len() < original.len());
            } else {
                assert_eq!(got, original);
            }
        }
        assert_eq!(std::fs::read(&src).unwrap(), original, "the original is never touched");
    }
}
