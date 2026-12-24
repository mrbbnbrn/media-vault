//! Storage housekeeping: how many files the vault uses, converting vaults
//! from the one-file-per-item layout to pack files, and reclaiming the space
//! left inside packs by deleted items. Also deleting data the app made
//! (face recognition, library backups, and what smart search left behind:
//! smart search no longer exists, but older libraries still hold its analysis).

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;
use vault_core::pack::{CompactPlan, Mended, PackSizes};
use vault_core::vault::{backup_ms, is_before_upgrade};
use vault_core::{Error, ObjectId, ObjectKind, Vault};

use crate::session::Session;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StorageInfo {
    /// Every file in the vault folder (what a backup has to copy).
    pub files: usize,
    pub total_bytes: u64,
    pub pack_files: usize,
    /// Unused space inside packs (deleted items), freed by "reclaim space".
    pub reclaimable_bytes: u64,
    /// Items still stored as separate files (only in vaults from the first
    /// version: a file from the phone that waits for a pack isn't one).
    pub loose_objects: usize,
}

fn walk(dir: &Path, files: &mut usize, bytes: &mut u64) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        match e.file_type() {
            Ok(t) if t.is_dir() => walk(&e.path(), files, bytes),
            Ok(_) => {
                *files += 1;
                *bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
            }
            Err(_) => {}
        }
    }
}

pub fn info(s: &Session) -> Result<StorageInfo, String> {
    let v = s.vault();
    let (mut files, mut total_bytes) = (0, 0);
    walk(v.root(), &mut files, &mut total_bytes);
    let usage = v.pack_usage().map_err(|e| e.to_string())?;
    let loose = if v.is_first_version().map_err(|e| e.to_string())? {
        v.own_files(false).map_err(|e| e.to_string())?.len() + v.own_files(true).map_err(|e| e.to_string())?.len()
    } else {
        0
    };
    Ok(StorageInfo {
        files,
        total_bytes,
        pack_files: usage.len(),
        reclaimable_bytes: usage
            .iter()
            .map(|u| u.size.saturating_sub(u.live_bytes))
            .sum(),
        loose_objects: loose,
    })
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CacheInfo {
    pub thumbs: usize,
    pub thumb_bytes: u64,
    pub previews: usize,
    pub preview_bytes: u64,
    /// Thumbnail pages (thumbpages.rs; made again by themselves) and their size.
    pub pages: i64,
    pub page_bytes: i64,
}

fn cache_ids(s: &Session, column: &str) -> Result<Vec<(i64, ObjectId)>, String> {
    let db = s.db();
    let mut st = db
        .prepare(&format!("SELECT id, {column} FROM media WHERE {column} IS NOT NULL AND {column} <> ''"))
        .map_err(|e| e.to_string())?;
    let rows = st
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| e.to_string())?
        .filter_map(|r| r.ok())
        .filter_map(|(id, h)| ObjectId::from_hex(&h).ok().map(|o| (id, o)))
        .collect();
    Ok(rows)
}

/// How many thumbnails and preview clips there are, and the space they take.
pub fn cache_info(s: &Session) -> Result<CacheInfo, String> {
    let size = |ids: &[(i64, ObjectId)]| -> u64 {
        let v = s.vault();
        ids.iter().filter_map(|(_, o)| v.object_location(ObjectKind::Thumbnail, o)).map(|(_, _, len)| len).sum()
    };
    let t = cache_ids(s, "thumb_object_id")?;
    // "Preview clips" are both kinds: frame strips and tiny clips.
    let p = cache_ids(s, "preview_object_id")?;
    let tiny = cache_ids(s, "tiny_object_id")?;
    let (pages, page_bytes) = crate::thumbpages::usage(&s.db());
    Ok(CacheInfo {
        thumbs: t.len(),
        thumb_bytes: size(&t),
        previews: p.len().max(tiny.len()),
        preview_bytes: size(&p) + size(&tiny),
        pages,
        page_bytes,
    })
}

/// Delete every thumbnail (they are made again as needed) or every preview
/// clip, then give the space back.
pub fn delete_cache(s: &Session, thumbs: bool) -> Result<String, String> {
    let columns: &[&str] = if thumbs { &["thumb_object_id"] } else { &["preview_object_id", "tiny_object_id"] };
    let mut ids = Vec::new();
    for column in columns {
        ids.extend(cache_ids(s, column)?);
    }
    {
        let db = s.db();
        for column in columns {
            db.execute(&format!("UPDATE media SET {column} = NULL WHERE {column} IS NOT NULL"), [])
                .map_err(|e| e.to_string())?;
        }
    }
    // Free copies share them: each stored file once.
    ids.sort_by_key(|(_, o)| o.to_hex());
    ids.dedup_by_key(|(_, o)| o.to_hex());
    // Thumbnail pages are made from the thumbnails: they go with them.
    if thumbs {
        crate::thumbpages::delete_all(s);
    }
    for (_, o) in &ids {
        s.delete_after_save(ObjectKind::Thumbnail, *o);
    }
    s.mark_dirty();
    s.save()?;
    let freed = reclaim(s).map(|r| r.reclaimed_bytes).unwrap_or(0);
    Ok(format!(
        "Deleted {} {}; {:.1} MB freed.{}",
        ids.len(),
        if thumbs { "thumbnails" } else { "preview clips" },
        freed as f64 / 1e6,
        if thumbs { " Thumbnails are made again in the background as you browse." } else { "" }
    ))
}

/// "Delete preview clips here": the frame strips and tiny clips of the videos
/// in these folders and everything inside them. A clip shared with a free
/// copy outside them stays (only the reference here goes). Returns how many
/// videos lost their clips and how many stored files were deleted.
pub fn delete_folder_previews(s: &Session, folders: &[i64]) -> Result<(usize, usize), String> {
    let e = |x: rusqlite::Error| x.to_string();
    let (videos, gone) = {
        let db = s.db();
        let tree = crate::library::descendants(&db, folders)?;
        if tree.is_empty() {
            return Ok((0, 0));
        }
        let list = crate::util::id_list(&tree);
        let mut objects: Vec<String> = Vec::new();
        for column in ["preview_object_id", "tiny_object_id"] {
            let mut st = db
                .prepare(&format!("SELECT DISTINCT {column} FROM media WHERE folder_id IN ({list}) AND IFNULL({column}, '') <> ''"))
                .map_err(e)?;
            objects.extend(st.query_map([], |r| r.get::<_, String>(0)).map_err(e)?.flatten());
        }
        let videos = db
            .execute(
                &format!("UPDATE media SET preview_object_id = NULL, tiny_object_id = NULL WHERE folder_id IN ({list}) AND (preview_object_id IS NOT NULL OR tiny_object_id IS NOT NULL)"),
                [],
            )
            .map_err(e)?;
        // Only files nothing else points to any more.
        let unused = crate::library::unused_only(&db, crate::library::Orphans { media: Vec::new(), thumbs: objects })?;
        let gone: Vec<ObjectId> = unused.thumbs.iter().filter_map(|o| ObjectId::from_hex(o).ok()).collect();
        (videos, gone)
    };
    if videos == 0 {
        return Ok((0, 0));
    }
    // They go with the save of the library that doesn't point at them.
    for o in &gone {
        s.delete_after_save(ObjectKind::Thumbnail, *o);
    }
    s.mark_dirty();
    s.save()?;
    Ok((videos, gone.len()))
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DataInfo {
    /// Faces found by face recognition and the space their data takes.
    pub faces: i64,
    pub face_bytes: u64,
    /// Items smart search analysed before it was removed (its saved
    /// analysis is still in older libraries until deleted).
    pub clip_items: i64,
    pub clip_bytes: u64,
    /// Copies of the library kept in meta-backups/.
    pub backups: usize,
    pub backup_bytes: u64,
    /// Of those, the ones made right before an upgrade (the way back to an older build): when the newest was made (ms), and their size.
    pub way_back_at: Option<u64>,
    pub way_back_bytes: u64,
    /// The library itself (unencrypted size).
    pub library_bytes: u64,
    /// Why the last library backup couldn't be made (None: it was).
    pub backup_trouble: Option<String>,
}

pub fn data_info(s: &Session) -> Result<DataInfo, String> {
    let e = |x: rusqlite::Error| x.to_string();
    let mut d = DataInfo::default();
    {
        let db = s.db();
        (d.faces, d.face_bytes) = db
            .query_row(
                "SELECT COUNT(*), IFNULL(SUM(length(descriptor)) + COUNT(*) * 64, 0) + (SELECT IFNULL(SUM(length(data)), 0) FROM face_graph) FROM faces",
                [],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?.max(0) as u64)),
            )
            .map_err(e)?;
        (d.clip_items, d.clip_bytes) = db
            .query_row("SELECT COUNT(*), IFNULL(SUM(length(vec)), 0) FROM clip", [], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?.max(0) as u64))
            })
            .map_err(e)?;
        d.library_bytes = library_bytes(&db)?;
    }
    let backups = s.vault().db_backups().map_err(|x| x.to_string())?;
    d.backups = backups.len();
    d.backup_trouble = s.backup_trouble();
    let way_back: Vec<_> = backups.iter().filter(|p| is_before_upgrade(p)).collect();
    d.way_back_at = way_back.last().and_then(|p| backup_ms(p));
    d.way_back_bytes = way_back.iter().filter_map(|p| std::fs::metadata(p).ok()).map(|m| m.len()).sum();
    d.backup_bytes = backups.iter().filter_map(|p| std::fs::metadata(p).ok()).map(|m| m.len()).sum();
    Ok(d)
}

/// Delete face-recognition data or the library backups ("backups": not the
/// copy made right before an upgrade, the only way back to an older build;
/// "backupsAndWayBack": that one too).
/// Your folders, person folders and files are not touched.
pub fn delete_data(s: &Session, what: &str) -> Result<String, String> {
    let e = |x: rusqlite::Error| x.to_string();
    let msg = match what {
        "faces" => {
            let db = s.db();
            let n: i64 = db.query_row("SELECT COUNT(*) FROM faces", [], |r| r.get(0)).map_err(e)?;
            db.execute_batch(
                "DELETE FROM face_rejects; DELETE FROM faces; DELETE FROM face_not_same; DELETE FROM face_graph; \
                 UPDATE media SET faces_state = 0, faces_model = 0; VACUUM;",
            )
            .map_err(e)?;
            // (Nothing is scanned again by itself.)
            crate::faces::leave_unscanned(&db, "1")?;
            drop(db);
            // Not even the look-alike graph kept in memory survives (it would be saved again).
            crate::faces::forget_cache();
            format!("Deleted {n} faces. Person folders stay; scan again to find faces.")
        }
        "backups" | "backupsAndWayBack" => {
            let mut list = s.vault().db_backups().map_err(|x| x.to_string())?;
            list.retain(|p| what == "backupsAndWayBack" || !is_before_upgrade(p));
            let mut freed = 0u64;
            for p in &list {
                freed += std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
                let _ = std::fs::remove_file(p);
            }
            return Ok(format!("Deleted {} library backups ({:.1} MB). A new one is made with the next change.", list.len(), freed as f64 / 1e6));
        }
        _ => return Err("Unknown data.".into()),
    };
    s.mark_dirty();
    s.save()?;
    Ok(msg)
}

/// The library's own size in memory (what is encrypted and saved).
fn library_bytes(db: &rusqlite::Connection) -> Result<u64, String> {
    let e = |x: rusqlite::Error| x.to_string();
    let pages: i64 = db.query_row("PRAGMA page_count", [], |r| r.get(0)).map_err(e)?;
    let size: i64 = db.query_row("PRAGMA page_size", [], |r| r.get(0)).map_err(e)?;
    Ok((pages * size).max(0) as u64)
}

/// Delete everything smart search left in the library: its saved analysis
/// of every picture, and the "analysed" mark on each item (back to 0, as if
/// never analysed). The table and the column stay, so older versions of the
/// app still open the library. The library is then compacted (VACUUM) and
/// saved, so the file really shrinks. Returns the bytes freed (0, and
/// nothing done, when there is nothing left).
pub fn smart_data_delete(s: &Session) -> Result<u64, String> {
    let e = |x: rusqlite::Error| x.to_string();
    let freed = {
        let db = s.db();
        let left: i64 = db
            .query_row("SELECT EXISTS(SELECT 1 FROM clip) OR EXISTS(SELECT 1 FROM media WHERE clip_state <> 0)", [], |r| r.get(0))
            .map_err(e)?;
        if left == 0 {
            return Ok(0);
        }
        let before = library_bytes(&db)?;
        db.execute_batch("DELETE FROM clip; UPDATE media SET clip_state = 0 WHERE clip_state <> 0; VACUUM;").map_err(e)?;
        before.saturating_sub(library_bytes(&db)?)
    };
    s.mark_dirty();
    s.save()?;
    Ok(freed)
}

/// What smart search left next to the app (folder "models"): exactly these files were its own.
const OLD_MODELS: [&str; 8] = [
    "clip-text.onnx",
    "clip-text-dense.safetensors",
    "clip-text-tokenizer.json",
    "clip-text-tokenizer_config.json",
    "clip-vision.onnx",
    "clip-en-text.onnx",
    "clip-en-tokenizer.json",
    "clip-en-tokenizer_config.json",
];

/// Those of them that are there, with their sizes. (Only in a real folder, only real files: no links.)
fn old_model_files(app: &Path) -> Vec<(std::path::PathBuf, u64)> {
    let dir = app.join("models");
    if !std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
        return Vec::new();
    }
    OLD_MODELS.iter().map(|n| dir.join(n)).filter_map(|p| std::fs::symlink_metadata(&p).ok().filter(|m| m.is_file()).map(|m| (p, m.len()))).collect()
}

/// Delete them, and the folder when nothing else is in it. Returns the bytes freed.
fn delete_old_models(app: &Path) -> Result<u64, String> {
    let mut freed = 0;
    for (p, len) in old_model_files(app) {
        std::fs::remove_file(&p).map_err(|e| format!("Not everything could be deleted: {e}"))?;
        freed += len;
    }
    let _ = std::fs::remove_dir(app.join("models")); // (only an empty folder goes)
    Ok(freed)
}

fn app_folder() -> Option<std::path::PathBuf> {
    Some(std::env::current_exe().ok()?.parent()?.to_path_buf())
}

/// The size of what the removed smart search left in the app's folder.
#[tauri::command]
pub async fn old_models() -> Result<u64, String> {
    crate::blocking(|| Ok(app_folder().map_or(0, |d| old_model_files(&d).iter().map(|f| f.1).sum::<u64>()))).await
}

#[tauri::command]
pub async fn old_models_delete() -> Result<u64, String> {
    crate::blocking(|| delete_old_models(&app_folder().ok_or("The app's folder wasn't found.")?)).await
}

/// Separate files go into packs one job at a time.
static PACKING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// What became of separate files that were to go into packs.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Packed {
    pub packed: usize,
    /// Of those: damaged already, carried over as they are.
    pub damaged: usize,
    /// Left because the drive is too full: this much has to be free for the biggest one.
    pub no_room: u64,
    /// Left because they couldn't be read.
    pub failed: usize,
    /// Left because the drive didn't give their packed copy back as it was written.
    pub bad: usize,
}

type OwnFile = (ObjectKind, ObjectId, std::path::PathBuf);

/// Copy these separate files into packs. They stay until [`drop_packed`]. The
/// vault isn't held meanwhile: nothing waits for gigabytes to be copied.
fn pack_files(s: &Session, files: &[OwnFile], stop: &dyn Fn() -> bool, progress: &mut dyn FnMut(usize, usize)) -> Packed {
    let mut out = Packed::default();
    let (packs, root) = {
        let v = s.vault();
        (v.packs(), v.root().to_path_buf())
    };
    let mut in_a_row = 0;
    for (i, (kind, id, file)) in files.iter().enumerate() {
        if stop() || in_a_row >= 5 {
            break; // (That many one after another: it's the drive, not the files.)
        }
        let size = file.metadata().map_or(0, |m| m.len());
        let need = size + (256 << 20);
        if !crate::diskspace::has_room(&root, need, 0) {
            out.no_room = out.no_room.max(need);
            continue;
        }
        match packs.take_in(*kind, *id, file, stop) {
            Ok(Some(damaged)) => {
                in_a_row = 0;
                out.packed += 1;
                out.damaged += usize::from(damaged);
                s.mark_dirty_bg();
                progress(i + 1, files.len());
            }
            Ok(None) => break, // stopped
            Err(_) if stop() => break,
            Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {} // deleted for good meanwhile
            Err(Error::Io(e)) if crate::diskspace::is_full_error(&e.to_string()) => out.no_room = out.no_room.max(need),
            // It stays as it is; "Check for damage" tells about it.
            Err(e) => {
                in_a_row += 1;
                out.failed += 1;
                if out.failed <= 5 {
                    crate::diaglog::note(&format!("a separate file couldn't be put into a pack: {}", crate::session::log_error(&e)));
                }
            }
        }
    }
    if out.damaged > 0 {
        crate::diaglog::note(&format!("{} separate files were damaged already, put into a pack as they are", out.damaged));
    }
    out
}

/// Delete the separate files whose copy in a pack is saved and comes back
/// whole from the drive itself. Returned are those whose copy didn't: it is
/// forgotten, and their files stay.
pub fn drop_packed(s: &Session, stop: &dyn Fn() -> bool) -> Result<Vec<ObjectId>, String> {
    let (packs, files) = {
        let v = s.vault();
        (v.packs(), v.own_files(true).map_err(|e| e.to_string())?)
    };
    let done = packs.drop_files(&files, stop);
    if !s.is_closed() {
        s.vault().clear_own_folders();
    }
    if !done.bad.is_empty() {
        s.mark_dirty_bg();
    }
    for n in packs.take_notes() {
        crate::diaglog::note(&n);
    }
    Ok(done.bad)
}

/// Move items stored as separate files into packs ("Tidy now"). Safe to
/// interrupt: a separate file is only deleted after the library recording its
/// packed copy has been saved, and that copy was read back from the drive.
pub fn convert(s: &Session, progress: &mut dyn FnMut(usize, usize), cancel: &AtomicBool) -> Result<Packed, String> {
    let _one = PACKING.lock().unwrap_or_else(|e| e.into_inner());
    let stop = || cancel.load(Ordering::SeqCst) || s.is_closed();
    let files = s.vault().own_files(false).map_err(|e| e.to_string())?;
    let mut done = pack_files(s, &files, &stop, progress);
    s.mark_dirty();
    s.save()?;
    done.bad = drop_packed(s, &stop)?.len();
    if done.bad > 0 {
        s.save()?;
    }
    s.vault_mut().mark_packed().map_err(|e| e.to_string())?;
    Ok(done)
}

/// What "Tidy now" says when it is done. An error: something was left.
pub fn tidied(p: &Packed) -> Result<String, String> {
    let mut m = format!("{} items moved into pack files.", p.packed - p.bad.min(p.packed));
    if p.damaged > 0 {
        m.push_str(&format!(" {} of them were damaged already and were kept as they are. Run “Check for damage”.", p.damaged));
    }
    let whole = m.len();
    if p.no_room > 0 {
        m.push_str(&format!(" The rest stay separate files: the drive is too full ({} has to be free for a moment). Free some space there and press Tidy now again.", crate::diskspace::size_text(p.no_room)));
    }
    if p.failed > 0 {
        m.push_str(&format!(" {} couldn't be read and stay separate files.", p.failed));
    }
    if p.bad > 0 {
        m.push_str(&format!(" For {} of them the drive gave back something else than was written to it. Nothing was lost (they stay separate files), but have a look at that drive or its cable.", p.bad));
    }
    if m.len() == whole { Ok(m) } else { Err(m) }
}

/// Files that came from the phone while the pack was busy (each is a file of
/// its own, see `Vault::add_received`) go into a pack. As safe to interrupt as
/// [`convert`]; those of a vault from the first version wait for that button.
pub fn pack_apart(s: &Session, stop: &dyn Fn() -> bool) -> Result<Packed, String> {
    let _one = PACKING.lock().unwrap_or_else(|e| e.into_inner());
    // (While the encryption is changed they are changed from where they are.)
    let stop = || stop() || s.is_closed() || s.is_converting();
    let mut out = Packed::default();
    // Twice: a copy that isn't good (the power went while it was made) is made again.
    // (Not for ever: what the drive didn't keep then either waits for the next unlock.)
    for again in [false, true] {
        if stop() {
            break;
        }
        let (files, both, not_kept) = {
            let v = s.vault();
            if v.is_first_version().map_err(|e| e.to_string())? {
                break;
            }
            let mut files = v.own_files(false).map_err(|e| e.to_string())?;
            files.retain(|(_, id, _)| !s.is_retired(id));
            let all = files.len();
            let not_kept = s.not_kept.lock().unwrap_or_else(|e| e.into_inner());
            files.retain(|(_, id, _)| !not_kept.contains(id));
            let left = all - files.len();
            (files, !v.own_files(true).map_err(|e| e.to_string())?.is_empty(), left)
        };
        out.bad = not_kept;
        if files.is_empty() && !both {
            break;
        }
        let now = pack_files(s, &files, &stop, &mut |_, _| {});
        out = Packed { packed: out.packed + now.packed, damaged: out.damaged + now.damaged, bad: not_kept, ..now };
        if s.is_closed() {
            break;
        }
        if s.is_dirty() {
            s.save()?;
        }
        let bad = drop_packed(s, &stop)?;
        out.bad += bad.len();
        if bad.is_empty() {
            break;
        }
        if again {
            s.not_kept.lock().unwrap_or_else(|e| e.into_inner()).extend(bad);
        }
    }
    if out.packed > 0 {
        crate::diaglog::note(&format!("{} files from the phone that had waited beside the packs are in a pack now", out.packed));
    }
    if out.no_room > 0 {
        crate::diaglog::note("files from the phone stay beside the packs: not enough free space on the vault's drive");
    }
    Ok(out)
}

/// The vault's encryption is about to be changed: [`pack_apart`] stops for that, and has stopped when this returns.
pub fn packing_ends() {
    drop(PACKING.lock().unwrap_or_else(|e| e.into_inner()));
}

/// Tests: this original is a separate file, as one from the phone that found the pack busy.
#[cfg(test)]
pub fn as_from_the_phone(s: &Session, id: &ObjectId) {
    {
        let v = s.vault();
        let at = v.packs().location(id).unwrap();
        let pack = std::fs::read(v.packs().path(at.kind, at.pack)).unwrap();
        let file = v.object_path(at.kind, id);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, &pack[at.offset as usize..(at.offset + at.len) as usize]).unwrap();
        v.packs().remove(id);
    }
    s.mark_dirty();
    s.save().unwrap();
}

/// [`pack_apart`] in the background.
pub fn pack_apart_soon(s: std::sync::Arc<Session>) {
    let _ = std::thread::Builder::new().name("pack-apart".into()).spawn(move || {
        if let Err(e) = pack_apart(&s, &|| false)
            && !s.is_closed()
        {
            crate::diaglog::note(&format!("files from the phone couldn't be put into a pack: {e}"));
        }
    });
}

/// Compare the pack files with the library when they don't fit together
/// (an older library, a crash before the last save): see
/// `vault_core::pack::PackStore::mend`. One at a time; None: nothing to do.
pub fn mend(s: &Session) -> Result<Option<Mended>, String> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let packs = s.vault().packs();
    let t0 = std::time::Instant::now();
    let out = packs.mend(&|| s.is_closed()).map_err(|e| e.to_string())?;
    if let Some(m) = out {
        crate::diaglog::note(&format!(
            "pack files compared with the library in {} ms: {} files found at a new place, {} not found, {} originals and {} thumbnails it didn't know",
            t0.elapsed().as_millis(),
            m.moved,
            m.lost,
            m.strangers,
            m.thumbs
        ));
        s.mark_dirty_own();
    }
    Ok(out)
}

/// Is this file really there? Cheap when the index knows its place; else it
/// is looked for (and the index put right). An error: the drive can't be
/// read right now, so nothing can be told.
fn is_there(v: &Vault, sizes: &PackSizes, kind: ObjectKind, hex: &str) -> Result<bool, String> {
    let Ok(id) = ObjectId::from_hex(hex) else { return Ok(true) };
    if v.packs().in_place(&id, sizes) {
        return Ok(true);
    }
    match v.open_object(kind, &id) {
        Ok(_) => Ok(true),
        Err(Error::NotFound(_)) => Ok(false),
        Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(Error::Io(e)) => Err(format!("The vault's drive can't be read right now ({e}). Nothing was changed.")),
        // It is there, but damaged: "Check for damage" tells about it.
        Err(_) => Ok(true),
    }
}

/// Whether this original is in the vault.
pub(crate) fn original_is_there(s: &Session, object: &str) -> Result<bool, String> {
    let v = s.vault();
    let sizes = v.packs().sizes().map_err(|e| e.to_string())?;
    is_there(&v, &sizes, ObjectKind::Media, object)
}

/// Items (not in the trash) whose original isn't in the vault any more: id and name.
pub fn missing_originals(s: &Session, stop: &dyn Fn() -> bool) -> Result<Vec<(i64, String)>, String> {
    let e = |x: rusqlite::Error| x.to_string();
    let rows: Vec<(i64, String, String)> = {
        let db = s.db();
        let mut st = db.prepare("SELECT id, object_id, original_name FROM media WHERE deleted_at IS NULL").map_err(e)?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(e)?.collect::<rusqlite::Result<_>>().map_err(e)?
    };
    let sizes = s.vault().packs().sizes().map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for (id, object, name) in rows {
        if stop() {
            return Err("Stopped.".into());
        }
        if !is_there(&s.vault(), &sizes, ObjectKind::Media, &object)? {
            out.push((id, name));
        }
    }
    Ok(out)
}

/// Thumbnails, preview clips and 3D data that aren't in the vault any more:
/// the library forgets them, so they are made again (a reference to nothing
/// used to stop every reclaim, for ever). Returns how many.
fn forget_missing_made(s: &Session, stop: &dyn Fn() -> bool) -> Result<usize, String> {
    let e = |x: rusqlite::Error| x.to_string();
    let sizes = s.vault().packs().sizes().map_err(|e| e.to_string())?;
    let mut gone = 0;
    for (from, column) in [("media", "thumb_object_id"), ("media", "preview_object_id"), ("media", "tiny_object_id"), ("derived", "object_id")] {
        let objects: Vec<String> = {
            let db = s.db();
            let mut st = db.prepare(&format!("SELECT DISTINCT {column} FROM {from} WHERE IFNULL({column}, '') <> ''")).map_err(e)?;
            st.query_map([], |r| r.get(0)).map_err(e)?.collect::<rusqlite::Result<_>>().map_err(e)?
        };
        let mut missing = Vec::new();
        for o in objects {
            if stop() {
                return Err("Stopped.".into());
            }
            if !is_there(&s.vault(), &sizes, ObjectKind::Thumbnail, &o)? {
                missing.push(o);
            }
        }
        let db = s.db();
        for o in &missing {
            // By the object: a new one made meanwhile stays.
            let sql = if from == "derived" { "DELETE FROM derived WHERE object_id = ?".to_string() } else { format!("UPDATE media SET {column} = NULL WHERE {column} = ?") };
            gone += db.execute(&sql, [o]).map_err(e)?;
        }
    }
    if gone > 0 {
        s.mark_dirty_bg();
        crate::diaglog::note(&format!("{gone} thumbnails, previews or 3D files weren't in the vault any more: they are made again"));
    }
    Ok(gone)
}

/// Whether any original the library lists (also in the trash) isn't where it
/// says it is. Cheap: nothing is read.
pub fn misses_originals(s: &Session, db: &rusqlite::Connection) -> Result<bool, String> {
    let e = |x: rusqlite::Error| x.to_string();
    let sizes = s.vault().packs().sizes().map_err(|e| e.to_string())?;
    let mut st = db.prepare("SELECT DISTINCT object_id FROM media").map_err(e)?;
    let mut rows = st.query([]).map_err(e)?;
    while let Some(r) = rows.next().map_err(e)? {
        if let Ok(id) = ObjectId::from_hex(&r.get::<_, String>(0).map_err(e)?)
            && !s.vault().has_original(&id, &sizes)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Before any pack is rewritten: every original the library lists has to be
/// there. One that isn't means library and pack files don't belong together.
/// What is in the trash is looked up as well, so it counts as used for as
/// long as it can be brought back (there, one that is gone stops nothing).
fn check_all_present(s: &Session) -> Result<(), String> {
    let stop = || s.is_closed();
    let trash: Vec<String> = {
        let e = |x: rusqlite::Error| x.to_string();
        let db = s.db();
        let mut st = db.prepare("SELECT DISTINCT object_id FROM media WHERE deleted_at IS NOT NULL").map_err(e)?;
        st.query_map([], |r| r.get(0)).map_err(e)?.collect::<rusqlite::Result<_>>().map_err(e)?
    };
    let sizes = s.vault().packs().sizes().map_err(|e| e.to_string())?;
    for object in &trash {
        if stop() {
            return Err("Stopped.".into());
        }
        is_there(&s.vault(), &sizes, ObjectKind::Media, object)?;
    }
    let missing = missing_originals(s, &stop)?;
    if !missing.is_empty() {
        crate::diaglog::note(&format!("reclaim: {} items miss their file, so nothing was rewritten", missing.len()));
        let names: Vec<&str> = missing.iter().take(3).map(|m| m.1.as_str()).collect();
        return Err(format!(
            "The files of {} item(s) aren't in the vault any more ({}{}), so nothing was rewritten. Run “Check for damage” to see them all; move them to the trash to go on.",
            missing.len(),
            names.join(", "),
            if missing.len() > names.len() { "…" } else { "" }
        ));
    }
    forget_missing_made(s, &stop)?;
    Ok(())
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReclaimReport {
    pub moved: usize,
    pub reclaimed_bytes: u64,
    pub packs_removed: usize,
    /// Packs nothing uses any more that couldn't be deleted (a sync app holding
    /// them open): deleted next time, without copying.
    pub packs_left: usize,
    /// Packs worth rewriting that were left because the drive is too full.
    pub skipped_for_space: usize,
    /// Packs left as they are because a file in them can't be read.
    pub unreadable: usize,
    /// Stored files that were damaged already (carried over as they are).
    pub damaged: usize,
    /// Copies the drive didn't give back as they were written (what they were made from stays).
    pub bad_copies: usize,
}

/// Who a reclaim steps aside for.
#[derive(Clone, Copy, Default)]
pub struct Manners<'a> {
    /// Held during a round only (imports wait for it), let go between rounds.
    /// None: the caller holds it already.
    gate: Option<&'a std::sync::Mutex<()>>,
    /// An import is waiting: end this round as soon as possible.
    waiting: Option<&'a dyn Fn() -> bool>,
    /// Wait while the window is used (the automatic reclaim).
    polite: bool,
    /// Only packs nothing was written to for this long.
    settled: std::time::Duration,
    /// Go on only while this holds (nobody is at the PC).
    only_while: Option<&'a dyn Fn() -> bool>,
}

/// Packs at least this much unused space are rewritten by the automatic
/// reclaim (after deleting, and after unlocking). Below that, a pack is left:
/// its deleted parts are unreadable anyway (their keys are gone), and
/// rewriting a 1 GB pack for a few MB costs disk writes and, in a synced
/// folder, uploading the whole pack again.
pub const AUTO_MIN_WASTE: f64 = 0.25;

/// At most this much is copied before the database is saved and the old packs
/// are deleted, so a reclaim never needs much more free space than this.
const BATCH_BYTES: u64 = 2 << 30;

/// Free space always left on the vault's drive while reclaiming.
const SPARE_BYTES: u64 = 1 << 30;

/// Rewrite packs that are at least 20% unused space.
pub fn reclaim(s: &Session) -> Result<ReclaimReport, String> {
    reclaim_over(s, 0.2, &AtomicBool::new(false), Manners::default(), "reclaim")
}

/// The Reclaim button: every pack holding anything deleted, stopping early
/// when cancelled or the vault locks (what was finished so far counts).
#[cfg(test)]
pub fn reclaim_until(s: &Session, cancel: &AtomicBool) -> Result<ReclaimReport, String> {
    reclaim_over(s, 1e-9, cancel, Manners::default(), "reclaim (button)")
}

/// Like [`reclaim_until`], letting imports go first: `gate` is only held a
/// round at a time, and a round ends early when one is `waiting`.
pub fn reclaim_button(s: &Session, cancel: &AtomicBool, gate: &std::sync::Mutex<()>, waiting: &dyn Fn() -> bool) -> Result<ReclaimReport, String> {
    reclaim_over(s, 1e-9, cancel, Manners { gate: Some(gate), waiting: Some(waiting), ..Manners::default() }, "reclaim (button)")
}

/// The automatic reclaim: packs at least `AUTO_MIN_WASTE` unused (every pack
/// holding anything deleted when `all`, the setting "Remove deleted files'
/// bytes right away"). Cheap when there is nothing to do.
#[cfg(test)]
pub fn reclaim_auto(s: &Session, all: bool) -> Result<ReclaimReport, String> {
    reclaim_auto_with(s, all, Manners::default())
}

fn reclaim_auto_with(s: &Session, all: bool, how: Manners) -> Result<ReclaimReport, String> {
    if s.vault().packs().is_older() {
        // An older library was used: only when the user asks for it (the button).
        crate::diaglog::note("reclaim (automatic): not this time, an older library was opened");
        return Ok(ReclaimReport::default());
    }
    reclaim_over(s, if all { 1e-9 } else { AUTO_MIN_WASTE }, &AtomicBool::new(false), how, "reclaim (automatic)")
}

/// While nobody is at the PC, packs with this much unused space are rewritten too…
const AWAY_MIN_WASTE: f64 = 0.05;
/// …but none that was written to within this time, so the same files aren't
/// copied over and over for a little deleted every day.
const AWAY_SETTLED: std::time::Duration = std::time::Duration::from_secs(7 * 86_400);

/// The second step of giving space back, while `away` holds: see
/// [`AWAY_MIN_WASTE`]. What is done until someone comes back counts. Imports go first.
pub(crate) fn reclaim_away(s: &Session, gate: &std::sync::Mutex<()>, waiting: &dyn Fn() -> bool, away: &dyn Fn() -> bool) -> Result<ReclaimReport, String> {
    if s.vault().packs().is_older() || s.vault().packs().is_pinned() {
        return Ok(ReclaimReport::default());
    }
    let how = Manners { gate: Some(gate), waiting: Some(waiting), polite: true, settled: AWAY_SETTLED, only_while: Some(away) };
    reclaim_over(s, AWAY_MIN_WASTE, &AtomicBool::new(false), how, "reclaim (nobody at the PC)")
}

/// How long after unlocking the automatic reclaim looks whether there is
/// anything to do at the earliest: by then the first pages are shown.
const AFTER_UNLOCK: std::time::Duration = std::time::Duration::from_secs(60);
/// …and at the latest: from the one to the other it waits until nobody is at the PC.
const AFTER_UNLOCK_AT_LATEST: std::time::Duration = std::time::Duration::from_secs(600);
/// With less free space than this on the vault's drive it doesn't wait for that.
const LOW_SPACE: u64 = 10_000_000_000;

/// Whether the reclaim after unlocking begins now.
fn after_unlock_due(since: std::time::Duration, away: bool, low: bool) -> bool {
    since >= AFTER_UNLOCK && (away || low || since >= AFTER_UNLOCK_AT_LATEST)
}

/// What the two settings ask for: nothing by itself (None), or whether every
/// pack holding anything deleted is rewritten. "Remove deleted files' bytes
/// right away" does that on its own, also with the other one off.
fn reclaims_by_itself(auto: bool, all: bool) -> Option<bool> {
    (auto || all).then_some(all)
}

/// How many jobs somebody asked for wait for the imports' turn (or go round by round with it).
static ASKED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// While this is kept, a clean-up nobody asked for ends its round and waits.
pub(crate) struct First(());

pub(crate) fn go_first() -> First {
    ASKED.fetch_add(1, Ordering::SeqCst);
    First(())
}

impl Drop for First {
    fn drop(&mut self) {
        ASKED.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Something you asked for wants the imports' turn.
pub(crate) fn someone_first() -> bool {
    ASKED.load(Ordering::SeqCst) > 0
}

/// The imports' turn, for something you asked for.
pub(crate) fn take_turn(gate: &std::sync::Mutex<()>) -> std::sync::MutexGuard<'_, ()> {
    let _first = go_first();
    gate.lock().unwrap_or_else(|e| e.into_inner())
}

/// With "Reclaim space automatically" on: `after` from now, packs that are
/// mostly unused space are rewritten in the background; every pack holding
/// anything deleted with "Remove deleted files' bytes right away" on. Steps
/// aside for imports, for what you ask for and while the window is used, and
/// ends when background work is paused (going on after that). Asked for several times
/// (several deletions in a row): one reclaim, at the earliest time asked for.
pub(crate) fn reclaim_soon(inner: crate::Shared, s: std::sync::Arc<Session>, after: std::time::Duration) {
    let all = {
        let c = inner.config.lock().unwrap_or_else(|e| e.into_inner());
        match reclaims_by_itself(c.auto_reclaim, c.reclaim_all) {
            Some(all) => all,
            None => return,
        }
    };
    {
        let at = std::time::Instant::now() + after;
        let mut due = s.reclaim_due.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(d) = due.as_mut() {
            *d = (*d).min(at);
            return;
        }
        *due = Some(at);
    }
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(std::time::Duration::from_millis(500));
            if s.is_closed() {
                return;
            }
            // The second copy is being updated (no pack could go), or background work is paused.
            if crate::userbusy::now().paused || s.vault().packs().is_pinned() {
                continue;
            }
            let mut due = s.reclaim_due.lock().unwrap_or_else(|e| e.into_inner());
            if due.is_none_or(|d| std::time::Instant::now() >= d) {
                *due = None;
                break;
            }
        }
        let waiting = || someone_first() || !inner.imports.lock().unwrap_or_else(|e| e.into_inner()).is_empty();
        // A pause ends it, so nothing waits for the imports' turn as long as that lasts.
        // (Asked in the middle of a copy: nothing here may wait for the vault.)
        let paused = std::cell::Cell::new(false);
        let on = || {
            if crate::userbusy::now().paused {
                paused.set(true);
            }
            !paused.get() && !s.is_converting()
        };
        let how = Manners { gate: Some(&inner.import_gate), waiting: Some(&waiting), polite: true, only_while: Some(&on), ..Manners::default() };
        if let Err(err) = reclaim_auto_with(&s, all, how) {
            // Also written to diagnostics.log by reclaim_over.
            eprintln!("Reclaiming space didn't finish: {err}");
            if !s.is_closed() {
                crate::strays::tell_missing(&s);
            }
        } else if paused.get() && !s.is_closed() {
            reclaim_soon(inner.clone(), s.clone(), std::time::Duration::from_secs(1)); // the rest when the pause is over
        }
    });
}

/// The automatic reclaim after unlocking. It may copy gigabytes, so it waits a
/// while for a moment when nobody is at the PC. With "Remove deleted files'
/// bytes right away" on it doesn't. `purged`: old items were just deleted from the trash.
pub(crate) fn reclaim_after_unlock(inner: crate::Shared, s: std::sync::Arc<Session>, purged: bool) {
    if inner.config.lock().unwrap_or_else(|e| e.into_inner()).reclaim_all {
        if purged {
            crate::cmd_library::reclaim_soon(inner.clone(), s.clone());
        }
        return reclaim_soon(inner, s, AFTER_UNLOCK);
    }
    std::thread::spawn(move || {
        const LOOK: std::time::Duration = std::time::Duration::from_secs(20);
        let begin = std::time::Instant::now();
        let root = s.vault().root().to_path_buf();
        // (Asked now and then only: a drive that sleeps would be woken.)
        let is_low = || crate::diskspace::free_bytes(&root).is_some_and(|f| f < LOW_SPACE);
        let (mut low, mut looked) = (is_low(), begin);
        while !after_unlock_due(begin.elapsed(), crate::userbusy::away(), low) {
            if s.is_closed() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
            if !low && looked.elapsed() >= LOOK {
                (low, looked) = (is_low(), std::time::Instant::now());
            }
        }
        reclaim_soon(inner, s, std::time::Duration::ZERO);
    });
}

/// After deleting for good: every pack holding anything deleted is rewritten,
/// so no deleted file's bytes stay in the vault folder.
pub fn reclaim_all_deleted(s: &Session) -> Result<ReclaimReport, String> {
    reclaim_over(s, 1e-9, &AtomicBool::new(false), Manners::default(), "reclaim (all deleted)")
}

/// Only packs that are (almost) all unused: cheap, nearly nothing to copy (while a vault is being converted).
pub fn reclaim_emptied(s: &Session) -> Result<ReclaimReport, String> {
    reclaim_over(s, 0.98, &AtomicBool::new(false), Manners::default(), "reclaim (emptied packs)")
}

/// Whether any pack is at least `min_waste` unused space (cheap: no reading).
fn worth_it(s: &Session, min_waste: f64, settled: std::time::Duration) -> Result<bool, String> {
    let packs = s.vault().packs();
    Ok(s.vault().pack_usage().map_err(|e| e.to_string())?.iter().any(|u| {
        let waste = u.size.saturating_sub(u.live_bytes);
        u.size > 0 && waste > 0 && waste as f64 >= min_waste * u.size as f64 && packs.is_settled(u.kind, u.pack, settled)
    }))
}

fn gb(b: u64) -> String {
    format!("{:.2} GB", b as f64 / (1u64 << 30) as f64)
}

/// How long a clean-up nobody asked for rests in the middle of a big file,
/// after `worked` without a rest: about as long, while the window is used or
/// something plays in it. (Short: whoever wants to write to the pack waits.)
fn breath(u: crate::userbusy::Using, worked: std::time::Duration) -> Option<std::time::Duration> {
    use std::time::Duration;
    if (u.hands || u.watched()) && worked >= Duration::from_millis(25) { Some(worked.min(Duration::from_millis(100))) } else { None }
}

/// Copy what is still used out of wasteful packs, in rounds of at most
/// `BATCH_BYTES` (never more than the free space minus `SPARE_BYTES`): each
/// round saves the database, then deletes the packs it emptied, so the space
/// comes back as it goes and an interrupted reclaim leaves at most one round's
/// copies, which the next reclaim deletes (nothing uses them).
fn reclaim_over(s: &Session, min_waste: f64, cancel: &AtomicBool, how: Manners, what: &str) -> Result<ReclaimReport, String> {
    let mut rep = ReclaimReport::default();
    if !worth_it(s, min_waste, how.settled)? {
        return Ok(rep);
    }
    let t0 = std::time::Instant::now();
    let result = reclaim_rounds(s, min_waste, cancel, how, &mut rep);
    let mut line = format!(
        "{what}: {} packs removed, {} freed, {} objects copied in {:.1} s",
        rep.packs_removed,
        gb(rep.reclaimed_bytes),
        rep.moved,
        t0.elapsed().as_secs_f64()
    );
    if rep.packs_left > 0 {
        line.push_str(&format!("; {} unused packs couldn't be deleted yet (held open by another program?), next time", rep.packs_left));
    }
    if rep.skipped_for_space > 0 {
        line.push_str(&format!("; {} packs left: not enough free space on the drive", rep.skipped_for_space));
    }
    if rep.unreadable > 0 {
        line.push_str(&format!("; {} packs left as they are: a file in them can't be read", rep.unreadable));
    }
    if rep.damaged > 0 {
        line.push_str(&format!("; {} files were damaged already, carried over as they are", rep.damaged));
    }
    if rep.bad_copies > 0 {
        line.push_str("; THE DRIVE GAVE BACK SOMETHING ELSE THAN WAS WRITTEN: stopped, the old pack stays");
    }
    if result.is_err() {
        // (The reason may name an item: it is only shown in the window.)
        line.push_str("; stopped by an error");
    }
    crate::diaglog::note(&line);
    for n in s.vault().packs().take_notes() {
        crate::diaglog::note(&n);
    }
    result.map(|()| rep)
}

fn reclaim_rounds(s: &Session, min_waste: f64, cancel: &AtomicBool, how: Manners, rep: &mut ReclaimReport) -> Result<(), String> {
    let stop = || cancel.load(Ordering::SeqCst) || s.is_closed() || how.only_while.is_some_and(|w| !w());
    let waiting = || how.waiting.is_some_and(|w| w());
    // The packs themselves, not the vault: nothing else waits for a long copy.
    let packs = s.vault().packs();
    // (Once for each library: a backup may be put back between two rounds.)
    let mut checked = None;
    loop {
        if how.polite {
            crate::userbusy::give_way(&|| stop() || waiting());
        }
        // An import goes first (it may have ended the round before).
        while waiting() && !stop() {
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        if stop() {
            break;
        }
        let _turn = how.gate.map(|g| g.lock().unwrap_or_else(|e| e.into_inner()));
        if checked != Some(s.times_replaced()) {
            let this = s.times_replaced();
            s.save()?;
            mend(s)?;
            check_all_present(s)?;
            checked = Some(this);
        }
        let root = s.vault().root().to_path_buf();
        let room = match crate::diskspace::free_bytes(&root) {
            Some(free) => free.saturating_sub(SPARE_BYTES).min(BATCH_BYTES),
            None => BATCH_BYTES,
        };
        let between = || {
            if how.polite {
                crate::userbusy::give_way(&|| stop() || waiting());
            }
        };
        // Asked every few megabytes, also in the middle of a file, while the pack is held:
        // nothing in here may wait for the vault or the library, only rest a moment.
        let rested = std::cell::Cell::new(std::time::Instant::now());
        let halt = || {
            if how.polite
                && let Some(d) = breath(crate::userbusy::now(), rested.get().elapsed())
            {
                std::thread::sleep(d);
                rested.set(std::time::Instant::now());
            }
            stop() || waiting()
        };
        let plan = packs.compact_settled(min_waste, how.settled, room, &halt, &between).map_err(|e| e.to_string())?;
        rep.skipped_for_space = plan.skipped;
        rep.unreadable = plan.unreadable;
        rep.damaged += plan.damaged;
        rep.bad_copies += plan.bad_copies;
        if plan.moved == 0 && plan.retired.is_empty() {
            if waiting() && !stop() && plan.bad_copies == 0 {
                continue; // nothing done yet: an import came first
            }
            break;
        }
        if s.is_closed() {
            break; // locked meanwhile: the copies are used if they were saved, the old packs stay
        }
        s.mark_dirty();
        // The new locations must be saved before the old packs are deleted.
        s.save()?;
        let left = delete_emptied(s, &plan)?;
        if packs.has_changes() {
            s.mark_dirty(); // files nobody knew were found in a pack: it stays, and they are listed
        }
        rep.moved += plan.moved;
        rep.reclaimed_bytes += plan.reclaimed_bytes;
        let removed = plan.retired.len().saturating_sub(left.len());
        rep.packs_removed += removed;
        rep.packs_left = left.len();
        // No pack deleted this round (stopped part way, or the old packs are
        // held open by another program): stop, the next reclaim goes on.
        // Nor on a drive that doesn't keep what is written.
        if rep.bad_copies > 0 || (removed == 0 && !waiting()) {
            break;
        }
    }
    Ok(())
}

/// Delete the packs a reclaim emptied. Not while a library backup is being
/// put back: what it lists may be in one of them, and is in the index again after that.
pub(crate) fn delete_emptied(s: &Session, plan: &CompactPlan) -> Result<Vec<std::path::PathBuf>, String> {
    let _fast = crate::analyse::full_speed(); // (every save waits for this)
    let _saves = s.hold_saves();
    // (The vault itself isn't held: a pack another program holds is waited for.)
    let packs = s.vault().packs();
    packs.delete_retired(plan).map_err(|e| e.to_string())
}

#[cfg(test)]
#[path = "storage_walk_tests.rs"]
mod walk;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{import, library, session};
    use std::sync::atomic::AtomicBool;

    #[test]
    fn a_folders_preview_clips_go_but_ones_shared_outside_stay() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        let (top, sub, other) = {
            let c = s.db();
            let top = library::create_folder(&c, None, "Top").unwrap();
            let sub = library::create_folder(&c, Some(top), "Sub").unwrap();
            let other = library::create_folder(&c, None, "Other").unwrap();
            let add = |folder: i64, strip: &str, tiny: &str| {
                c.execute(
                    "INSERT INTO media(object_id, thumb_object_id, preview_object_id, tiny_object_id, folder_id, kind, original_name, ext, size, sha256, imported_at) \
                     VALUES (lower(hex(randomblob(16))), lower(hex(randomblob(16))), ?2, ?3, ?1, 'video', 'v.mp4', 'mp4', 1, 'h', 0)",
                    rusqlite::params![folder, strip, tiny],
                )
                .unwrap();
            };
            let shared = "11111111111111111111111111111111";
            add(top, "22222222222222222222222222222222", "33333333333333333333333333333333");
            add(sub, shared, "44444444444444444444444444444444");
            add(other, shared, "55555555555555555555555555555555"); // a free copy elsewhere shares the strip
            (top, sub, other)
        };
        let (videos, files) = delete_folder_previews(&s, &[top]).unwrap();
        assert_eq!(videos, 2, "the folder and its subfolder");
        assert_eq!(files, 3, "the shared strip stays for the copy outside");
        let c = s.db();
        let left = |f: i64| c.query_row("SELECT COUNT(*) FROM media WHERE folder_id = ? AND preview_object_id IS NOT NULL", [f], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!((left(top), left(sub), left(other)), (0, 0, 1));
    }

    #[test]
    fn thumbnails_and_preview_clips_can_be_counted_and_deleted() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        let src = t.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        for i in 0..3 {
            std::fs::write(src.join(format!("{i}.mp4")), vec![i as u8 + 1; 50_000]).unwrap();
        }
        import::run(
            &s,
            &import::Job { id: 1, paths: vec![src.display().to_string()], target: None, password: None, archive_folder: true, keep_archives: false },
            &AtomicBool::new(false),
            &mut |_| {},
        );
        let ids: Vec<i64> = s.db().prepare("SELECT id FROM media").unwrap().query_map([], |r| r.get(0)).unwrap().flatten().collect();
        for id in &ids {
            let (th, _) = s.vault().add_object(ObjectKind::Thumbnail, &[1u8; 4000][..]).unwrap();
            let (pv, _) = s.vault().add_object(ObjectKind::Thumbnail, &[2u8; 20_000][..]).unwrap();
            s.db().execute("UPDATE media SET thumb_object_id = ?, preview_object_id = ? WHERE id = ?", rusqlite::params![th.to_hex(), pv.to_hex(), id]).unwrap();
        }
        s.save().unwrap();
        let c = cache_info(&s).unwrap();
        assert_eq!((c.thumbs, c.previews), (3, 3));
        assert!(c.preview_bytes >= 60_000 && c.thumb_bytes >= 12_000);
        assert!(library::query_items(&s.db(), &Default::default()).unwrap().iter().all(|i| i.preview));

        delete_cache(&s, false).unwrap();
        let c = cache_info(&s).unwrap();
        assert_eq!((c.thumbs, c.previews), (3, 0));
        assert!(library::query_items(&s.db(), &Default::default()).unwrap().iter().all(|i| !i.preview));
        // The videos themselves are untouched.
        check_all_present(&s).unwrap();
        delete_cache(&s, true).unwrap();
        assert_eq!(cache_info(&s).unwrap().thumbs, 0);
        check_all_present(&s).unwrap();
    }

    #[test]
    fn face_and_smart_search_data_and_backups_can_be_deleted() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        s.db()
            .execute_batch(
                "INSERT INTO folders(id, name, created_at, person) VALUES (1, 'Ayşe', 0, 1);
                 INSERT INTO media(id, object_id, kind, original_name, ext, size, sha256, imported_at, faces_state, clip_state)
                   VALUES (1, 'aa', 'image', 'a.jpg', 'jpg', 1, 'h', 0, 1, 1);",
            )
            .unwrap();
        s.db().execute("INSERT INTO faces(media_id, x, y, w, h, score, descriptor, person_id) VALUES (1, 0, 0, 1, 1, 0.9, ?, 1)", [vec![0u8; 512]]).unwrap();
        s.db().execute("INSERT INTO clip(media_id, vec) VALUES (1, ?)", [vec![7u8; 2048]]).unwrap();
        s.save().unwrap();
        s.save().unwrap(); // a backup copy exists now
        let d = data_info(&s).unwrap();
        assert_eq!((d.faces, d.clip_items), (1, 1));
        assert!(d.face_bytes >= 512 && d.clip_bytes >= 2048 && d.backups >= 1 && d.library_bytes > 0);

        delete_data(&s, "faces").unwrap();
        assert!(delete_data(&s, "clip").is_err(), "smart search data has its own command");
        smart_data_delete(&s).unwrap();
        // The copy from before an upgrade goes only when that is asked for.
        assert_eq!(s.vault().keep_before_upgrade(None, 0), vault_core::vault::BackupMade::Made);
        delete_data(&s, "backups").unwrap();
        let d = data_info(&s).unwrap();
        assert!(d.backups == 1 && d.way_back_at.is_some() && d.way_back_bytes == d.backup_bytes);
        delete_data(&s, "backupsAndWayBack").unwrap();
        let d = data_info(&s).unwrap();
        assert_eq!((d.faces, d.clip_items, d.backups), (0, 0, 0));
        let (person, fs, cs): (i64, i64, i64) = s
            .db()
            .query_row("SELECT f.person, m.faces_state, m.clip_state FROM folders f, media m", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        assert_eq!((person, fs, cs), (1, 0, 0), "person folders stay; items can be scanned again");
        assert!(delete_data(&s, "everything").is_err());
    }

    #[test]
    fn past_smart_search_data_is_deleted_and_the_library_shrinks() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        let path = s.info().path;
        {
            let db = s.db();
            for i in 1..=600i64 {
                db.execute(
                    "INSERT INTO media(id, object_id, kind, original_name, ext, size, sha256, imported_at, clip_state) VALUES (?1, ?2, 'image', 'a.jpg', 'jpg', 1, 'h', 0, ?3)",
                    rusqlite::params![i, format!("{i:032x}"), if i % 50 == 0 { -1 } else { 1 }],
                )
                .unwrap();
                db.execute("INSERT INTO clip(media_id, vec, f16) VALUES (?, ?, 1)", rusqlite::params![i, vec![(i % 251) as u8; 1024]]).unwrap();
            }
        }
        s.mark_dirty();
        s.save().unwrap();
        let d = data_info(&s).unwrap();
        assert_eq!((d.clip_items, d.clip_bytes), (600, 600 * 1024));
        let before = d.library_bytes;

        let freed = smart_data_delete(&s).unwrap();
        assert!(freed >= 500 * 1024, "only {freed} bytes freed");
        let d = data_info(&s).unwrap();
        assert_eq!((d.clip_items, d.clip_bytes), (0, 0));
        assert_eq!(d.library_bytes, before - freed);
        assert!(!s.is_dirty(), "saved straight away");
        // The table and the column stay (older versions still open the library); nothing is left in them.
        drop(s);
        let s = session::unlock(&path, "long enough pw").unwrap();
        let (rows, marked): (i64, i64) = s
            .db()
            .query_row("SELECT (SELECT COUNT(*) FROM clip), (SELECT COUNT(*) FROM media WHERE clip_state <> 0)", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!((rows, marked), (0, 0));
        // Nothing there: nothing to free, and it says so.
        assert_eq!(smart_data_delete(&s).unwrap(), 0);
    }

    #[test]
    fn a_small_deletion_is_reclaimed_completely_after_deleting_for_good() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        let src = t.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        for i in 0..20 {
            std::fs::write(src.join(format!("{i:02}.jpg")), vec![i as u8; 100_000 + i]).unwrap();
        }
        let job = import::Job { id: 1, paths: vec![src.display().to_string()], target: None, password: None, archive_folder: true, keep_archives: false };
        assert_eq!(import::run(&s, &job, &AtomicBool::new(false), &mut |_| {}).imported, 20);
        // One item of 20 (5%): below the 20% the Reclaim button waits for.
        let items = library::query_items(&s.db(), &library::ItemFilter::default()).unwrap();
        let one = items.iter().find(|i| i.name == "00.jpg").unwrap().id;
        library::trash_items(&s.db(), &[one]).unwrap();
        let o = library::delete_forever(&s.db(), &[one]).unwrap();
        s.save().unwrap();
        import::remove_objects(&s, &o).unwrap();
        assert!(info(&s).unwrap().reclaimable_bytes >= 100_000);
        assert_eq!(reclaim(&s).unwrap().reclaimed_bytes, 0, "the button's rule leaves it");
        let rep = reclaim_all_deleted(&s).unwrap();
        assert!(rep.reclaimed_bytes >= 100_000, "{rep:?}");
        assert_eq!(info(&s).unwrap().reclaimable_bytes, 0, "nothing of it left in the packs");
        // The bytes of the deleted file are nowhere in the vault folder.
        let path = s.info().path;
        drop(s);
        let s = session::unlock(&path, "long enough pw").unwrap();
        assert_eq!(library::query_items(&s.db(), &library::ItemFilter::default()).unwrap().len(), 19);
        assert_eq!(reclaim_all_deleted(&s).unwrap().reclaimed_bytes, 0, "nothing to do the second time");
    }

    #[test]
    fn automatic_reclaim_leaves_little_waste_and_waits_for_free_space() {
        let _turn = crate::diskspace::TEST_TURN.lock().unwrap_or_else(|e| e.into_inner());
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        let src = t.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        for i in 0..20 {
            std::fs::write(src.join(format!("{i:02}.jpg")), vec![i as u8 + 1; 100_000 + i]).unwrap();
        }
        let job = import::Job { id: 1, paths: vec![src.display().to_string()], target: None, password: None, archive_folder: true, keep_archives: false };
        assert_eq!(import::run(&s, &job, &AtomicBool::new(false), &mut |_| {}).imported, 20);
        let items = library::query_items(&s.db(), &library::ItemFilter::default()).unwrap();
        let delete = |names: &[&str]| {
            let ids: Vec<i64> = items.iter().filter(|i| names.contains(&i.name.as_str())).map(|i| i.id).collect();
            library::trash_items(&s.db(), &ids).unwrap();
            let o = library::delete_forever(&s.db(), &ids).unwrap();
            s.save().unwrap();
            import::remove_objects(&s, &o).unwrap();
        };
        // One of 20 (5%): the automatic reclaim leaves it.
        delete(&["00.jpg"]);
        assert_eq!(reclaim_auto(&s, false).unwrap(), ReclaimReport::default());
        assert!(info(&s).unwrap().reclaimable_bytes >= 100_000);
        // Most of it deleted, but the drive is full: nothing copied, nothing lost, said so.
        delete(&["01.jpg", "02.jpg", "03.jpg", "04.jpg", "05.jpg", "06.jpg", "07.jpg", "08.jpg", "09.jpg", "10.jpg"]);
        let root = s.vault().root().to_path_buf();
        crate::diskspace::set_test_free(&root, Some(SPARE_BYTES + 100_000));
        let full = reclaim_auto(&s, false);
        crate::diskspace::set_test_free(&root, None);
        let full = full.unwrap();
        assert_eq!((full.moved, full.packs_removed), (0, 0), "{full:?}");
        assert!(full.skipped_for_space > 0, "{full:?}");
        check_all_present(&s).unwrap();
        // With space: done, and nothing deleted is left.
        let rep = reclaim_auto(&s, false).unwrap();
        assert!(rep.reclaimed_bytes > 1_000_000 && rep.skipped_for_space == 0, "{rep:?}");
        assert_eq!(info(&s).unwrap().reclaimable_bytes, 0);
        assert_eq!(library::query_items(&s.db(), &library::ItemFilter::default()).unwrap().len(), 9);
        check_all_present(&s).unwrap();
    }

    /// A vault with `n` items of 60 kB ("0.bin", "1.bin"…).
    fn filled(t: &Path, n: usize) -> Session {
        let (s, _) = session::create(t.to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        for i in 0..n {
            import::add_bytes(&s, None, &format!("{i}.bin"), &vec![i as u8 + 1; 60_000]).unwrap();
        }
        s.save().unwrap();
        s
    }

    fn delete_for_good(s: &Session, name: &str) {
        let id: i64 = s.db().query_row("SELECT id FROM media WHERE original_name = ?", [name], |r| r.get(0)).unwrap();
        library::trash_items(&s.db(), &[id]).unwrap();
        let o = library::delete_forever(&s.db(), &[id]).unwrap();
        s.save().unwrap();
        import::remove_objects(s, &o).unwrap();
    }

    fn object_of(s: &Session, name: &str) -> ObjectId {
        let hex: String = s.db().query_row("SELECT object_id FROM media WHERE original_name = ?", [name], |r| r.get(0)).unwrap();
        ObjectId::from_hex(&hex).unwrap()
    }

    #[test]
    fn a_file_from_the_phone_beside_the_packs_isnt_an_old_vault() {
        let _turn = crate::diskspace::TEST_TURN.lock().unwrap_or_else(|e| e.into_inner());
        let t = tempfile::tempdir().unwrap();
        let s = filled(t.path(), 3);
        let id = object_of(&s, "1.bin");
        as_from_the_phone(&s, &id);
        assert_eq!(info(&s).unwrap().loose_objects, 0, "nothing to tidy");
        let whole = |s: &Session| s.vault().read_object(ObjectKind::Media, &id).unwrap()[..] == [2u8; 60_000][..];
        // Not while the drive is too full, and that is told.
        let root = s.vault().root().to_path_buf();
        crate::diskspace::set_test_free(&root, Some(200 << 20));
        let full = pack_apart(&s, &|| false);
        crate::diskspace::set_test_free(&root, None);
        let full = full.unwrap();
        assert!(full.packed == 0 && full.no_room > 60_000 && s.vault().is_apart(&id) && whole(&s));
        assert_eq!(pack_apart(&s, &|| false).unwrap(), Packed { packed: 1, ..Packed::default() });
        assert!(s.vault().is_packed(&id) && !root.join("media").exists() && whole(&s));

        // The first version kept everything like that: only the button moves it.
        let mut header: serde_json::Value = serde_json::from_slice(&std::fs::read(root.join("vault.json")).unwrap()).unwrap();
        header["version"] = 1.into();
        let id2 = object_of(&s, "2.bin");
        as_from_the_phone(&s, &id2);
        s.close();
        s.release();
        for name in ["vault.json", "vault.json.bak"] {
            std::fs::write(root.join(name), serde_json::to_vec(&header).unwrap()).unwrap();
        }
        let s = session::unlock(root.to_str().unwrap(), "long enough pw").unwrap();
        assert_eq!(info(&s).unwrap().loose_objects, 1);
        assert_eq!(pack_apart(&s, &|| false).unwrap(), Packed::default());
        let done = convert(&s, &mut |_, _| {}, &AtomicBool::new(false)).unwrap();
        assert_eq!(tidied(&done), Ok("1 items moved into pack files.".into()));
        assert!(info(&s).unwrap().loose_objects == 0 && s.vault().header().version == 2);
        assert!(whole(&s) && s.vault().read_object(ObjectKind::Media, &id2).unwrap()[..] == [3u8; 60_000][..]);
    }

    /// The power went while a file was put into a pack: the entry has the
    /// right id and length, but what belongs in it never reached the drive.
    #[test]
    fn a_power_cut_while_a_file_goes_into_a_pack_loses_nothing() {
        let t = tempfile::tempdir().unwrap();
        let s = filled(t.path(), 3);
        let id = object_of(&s, "1.bin");
        as_from_the_phone(&s, &id);
        let root = s.vault().root().to_path_buf();
        let at = {
            let v = s.vault();
            assert!(v.pack_loose_object(ObjectKind::Media, &id, &|| false).unwrap());
            v.packs().location(&id).unwrap()
        };
        let pack = s.vault().packs().path(at.kind, at.pack);
        s.release(); // nothing is saved
        drop(s);
        let mut bytes = std::fs::read(&pack).unwrap();
        bytes[(at.offset + 4096) as usize..(at.offset + at.len) as usize].fill(0);
        std::fs::write(&pack, bytes).unwrap();

        let s = std::sync::Arc::new(session::unlock(root.to_str().unwrap(), "long enough pw").unwrap());
        crate::strays::after_unlock(&s);
        let whole = |s: &Session| s.vault().read_object(ObjectKind::Media, &id).unwrap()[..] == [2u8; 60_000][..];
        assert!(s.vault().is_packed(&id), "listed, as nobody has looked into it");
        assert!(whole(&s), "read from its own file all the same");
        let done = pack_apart(&s, &|| false).unwrap();
        assert_eq!((done.packed, done.bad), (1, 0), "put into a pack once more");
        assert!(!root.join("media").exists() && whole(&s));
        s.save().unwrap();
        let path = s.info().path;
        drop(s);
        assert!(whole(&session::unlock(&path, "long enough pw").unwrap()));
    }

    /// A drive that never gives back what was written: the file is tried
    /// twice, and then stays as it is until the vault is opened again.
    #[test]
    fn a_drive_that_keeps_nothing_isnt_filled_with_copies() {
        use std::io::{Seek, SeekFrom, Write};
        let t = tempfile::tempdir().unwrap();
        let s = filled(t.path(), 2);
        let bytes: Vec<u8> = (0..3_500_000u32).map(|n| (n * 7 / 5) as u8).collect();
        import::add_bytes(&s, None, "big.mp4", &bytes).unwrap();
        s.save().unwrap();
        let id = object_of(&s, "big.mp4");
        as_from_the_phone(&s, &id);
        let packs = s.vault().packs();
        // Its end is lost as soon as it is in a pack.
        let loses_it = || {
            if let Some(at) = packs.location(&id) {
                let mut f = std::fs::OpenOptions::new().write(true).open(packs.path(at.kind, at.pack)).unwrap();
                f.seek(SeekFrom::Start(at.offset + at.len - 5000)).unwrap();
                f.write_all(&[0; 5000]).unwrap();
            }
            false
        };
        let first = pack_apart(&s, &loses_it).unwrap();
        assert_eq!((first.packed, first.bad), (2, 1));
        assert_eq!(pack_apart(&s, &|| false).unwrap(), Packed { bad: 1, ..Packed::default() }, "not again, and still told");
        assert!(s.vault().is_apart(&id) && !s.vault().is_packed(&id));
        assert!(s.vault().read_object(ObjectKind::Media, &id).unwrap()[..] == bytes[..]);
        s.save().unwrap();
        let path = s.info().path;
        drop(s);
        let s = session::unlock(&path, "long enough pw").unwrap();
        assert_eq!(pack_apart(&s, &|| false).unwrap(), Packed { packed: 1, ..Packed::default() });
        assert!(s.vault().read_object(ObjectKind::Media, &id).unwrap()[..] == bytes[..]);
    }

    /// A file goes into a pack, an import (which has the vault) waits for that
    /// pack, and a new password waits for the vault: nobody waits for ever.
    #[test]
    fn packing_never_waits_for_the_vault_while_it_has_the_pack() {
        use std::sync::mpsc;
        use std::time::Duration;
        let t = tempfile::tempdir().unwrap();
        let s = std::sync::Arc::new(filled(t.path(), 2));
        let id = object_of(&s, "1.bin");
        as_from_the_phone(&s, &id);
        let (done, all) = mpsc::channel();
        let (begun, has_begun) = mpsc::channel();
        let (s1, done1) = (s.clone(), done.clone());
        std::thread::spawn(move || {
            // Asked the third time, it is copying: then the others get time to queue up.
            let asked = std::cell::Cell::new(0);
            let stop = || {
                asked.set(asked.get() + 1);
                if asked.get() == 3 {
                    let _ = begun.send(());
                    std::thread::sleep(Duration::from_secs(1));
                }
                false
            };
            let _ = done1.send(pack_apart(&s1, &stop).unwrap().packed);
        });
        has_begun.recv_timeout(Duration::from_secs(60)).unwrap();
        let (s2, done2) = (s.clone(), done.clone());
        std::thread::spawn(move || {
            s2.vault().add_object(ObjectKind::Media, &[9u8; 5000][..]).unwrap();
            let _ = done2.send(1);
        });
        std::thread::sleep(Duration::from_millis(300));
        std::thread::spawn(move || {
            drop(s.vault_mut());
            let _ = done.send(1);
        });
        for _ in 0..3 {
            assert_eq!(all.recv_timeout(Duration::from_secs(60)), Ok(1), "they wait for each other");
        }
    }

    /// Another program has a file open that is to go: it is deleted with a
    /// later save, and never counts as a file without an item.
    #[test]
    fn a_file_that_cant_be_deleted_now_goes_later() {
        let t = tempfile::tempdir().unwrap();
        let s = filled(t.path(), 2);
        let id = object_of(&s, "1.bin");
        as_from_the_phone(&s, &id);
        // (A folder of that name can't be deleted as a file: the same on every system.)
        let file = s.vault().object_path(ObjectKind::Media, &id);
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        delete_for_good(&s, "1.bin");
        assert!(file.exists() && s.is_retired(&id));
        std::fs::remove_dir(&file).unwrap();
        std::fs::write(&file, b"still here").unwrap();
        assert!(!crate::strays::unused(&s).unwrap().contains(&id));
        assert_eq!(pack_apart(&s, &|| false).unwrap().packed, 0);
        s.save().unwrap();
        assert!(!file.exists() && !s.is_retired(&id));
    }

    #[test]
    fn only_the_files_of_smart_search_leave_the_models_folder() {
        let t = tempfile::tempdir().unwrap();
        assert_eq!((old_model_files(t.path()).len(), delete_old_models(t.path())), (0, Ok(0)));
        let dir = t.path().join("models");
        std::fs::create_dir_all(dir.join("clip-vision.onnx")).unwrap(); // a folder of that name
        for n in ["clip-text.onnx", "clip-en-text.onnx", "clip-mine.onnx", "other.txt"] {
            std::fs::write(dir.join(n), b"12345").unwrap();
        }
        assert_eq!(old_model_files(t.path()).iter().map(|f| f.1).sum::<u64>(), 10);
        assert_eq!(delete_old_models(t.path()), Ok(10));
        assert!(dir.join("clip-mine.onnx").is_file() && dir.join("other.txt").is_file() && dir.join("clip-vision.onnx").is_dir());
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("clip-vision.onnx"), b"1").unwrap();
        assert_eq!(delete_old_models(t.path()), Ok(1));
        assert!(!dir.exists(), "nothing else was in it");
    }

    #[test]
    fn removing_deleted_bytes_right_away_works_on_its_own() {
        assert_eq!(reclaims_by_itself(false, false), None);
        assert_eq!(reclaims_by_itself(true, false), Some(false));
        assert_eq!(reclaims_by_itself(true, true), Some(true));
        assert_eq!(reclaims_by_itself(false, true), Some(true), "also with the other one off");
    }

    #[test]
    fn while_nobody_is_there_little_waste_goes_too_but_not_from_packs_just_written() {
        let t = tempfile::tempdir().unwrap();
        let s = filled(t.path(), 12);
        delete_for_good(&s, "0.bin"); // one of 12: under a quarter
        assert_eq!(reclaim_auto(&s, false).unwrap(), ReclaimReport::default());
        let gate = std::sync::Mutex::new(());
        let away = |there: bool| reclaim_away(&s, &gate, &|| false, &|| !there).unwrap();
        assert_eq!(away(false), ReclaimReport::default(), "written to just now");
        let age = |days: u64| {
            for u in s.vault().pack_usage().unwrap() {
                let f = std::fs::OpenOptions::new().write(true).open(s.vault().packs().path(u.kind, u.pack)).unwrap();
                f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(days * 86_400)).unwrap();
            }
        };
        age(8);
        let back = away(true);
        assert_eq!((back.moved, back.packs_removed), (0, 0), "somebody is there");
        let r = away(false);
        assert!(r.reclaimed_bytes >= 60_000 && r.packs_removed == 1, "{r:?}");
        assert_eq!(info(&s).unwrap().reclaimable_bytes, 0);
        // The next day a little is deleted again: the pack that was just written stays as it is.
        delete_for_good(&s, "1.bin");
        assert_eq!(away(false), ReclaimReport::default());
        age(8);
        assert_eq!(away(false).packs_removed, 1);
        check_all_present(&s).unwrap();
    }

    #[test]
    fn a_missing_thumbnail_is_made_again_and_a_missing_original_is_named() {
        let t = tempfile::tempdir().unwrap();
        let s = filled(t.path(), 4);
        let nothing = "12121212121212121212121212121212";
        s.db().execute("UPDATE media SET thumb_object_id = ?1, preview_object_id = ?1 WHERE original_name = '1.bin'", [nothing]).unwrap();
        delete_for_good(&s, "0.bin");
        let r = reclaim_all_deleted(&s).unwrap();
        assert!(r.reclaimed_bytes >= 60_000, "{r:?}");
        let left: i64 = s.db().query_row("SELECT COUNT(*) FROM media WHERE thumb_object_id = ?1 OR preview_object_id = ?1", [nothing], |r| r.get(0)).unwrap();
        assert_eq!(left, 0, "the library forgot them, so they are made again");

        // An original that isn't there: nothing is rewritten, and it says which one.
        s.db().execute("UPDATE media SET object_id = ? WHERE original_name = '2.bin'", [nothing]).unwrap();
        delete_for_good(&s, "3.bin");
        let why = reclaim_all_deleted(&s).unwrap_err();
        assert!(why.contains("2.bin"), "{why}");
        assert_eq!(crate::strays::missing_to_trash(&s).unwrap(), 1);
        assert!(reclaim_all_deleted(&s).unwrap().reclaimed_bytes >= 60_000);
    }

    #[test]
    fn the_reclaim_after_unlocking_waits_for_a_quiet_moment() {
        use std::time::Duration;
        let secs = Duration::from_secs;
        assert!(!after_unlock_due(secs(59), true, true), "the first pages come first");
        assert!(after_unlock_due(secs(60), true, false), "nobody there");
        assert!(after_unlock_due(secs(60), false, true), "the drive is nearly full");
        assert!(!after_unlock_due(secs(599), false, false));
        assert!(after_unlock_due(secs(600), false, false), "at the latest");
        // In the middle of a big file: as long as it worked, while somebody is there.
        let nobody = crate::userbusy::Using::default();
        let watching = crate::userbusy::Using { previews: true, ..nobody };
        let ms = Duration::from_millis;
        assert_eq!(breath(nobody, secs(9)), None);
        assert_eq!(breath(watching, ms(10)), None);
        assert_eq!(breath(watching, ms(60)), Some(ms(60)));
        assert_eq!(breath(crate::userbusy::Using { hands: true, ..nobody }, secs(9)), Some(ms(100)));
    }

    #[test]
    fn a_reclaim_while_a_video_plays_is_slower_but_does_it_all() {
        let _turn = crate::facescan::TEST_TURN.lock().unwrap_or_else(|e| e.into_inner());
        let t = tempfile::tempdir().unwrap();
        let s = filled(t.path(), 8);
        for i in 0..4 {
            delete_for_good(&s, &format!("{i}.bin"));
        }
        crate::userbusy::set(crate::userbusy::Using { video: true, ..Default::default() });
        let how = Manners { polite: true, ..Manners::default() };
        let r = reclaim_over(&s, 1e-9, &AtomicBool::new(false), how, "test");
        crate::userbusy::reset();
        assert!(r.unwrap().reclaimed_bytes >= 4 * 60_000);
        assert_eq!(info(&s).unwrap().reclaimable_bytes, 0);
        check_all_present(&s).unwrap();
    }

    #[test]
    fn reclaiming_lets_an_import_go_first() {
        let t = tempfile::tempdir().unwrap();
        let s = filled(t.path(), 6);
        delete_for_good(&s, "0.bin");
        let gate = std::sync::Mutex::new(());
        let import = AtomicBool::new(true);
        std::thread::scope(|x| {
            let waiting = || import.load(Ordering::SeqCst);
            let job = x.spawn(|| reclaim_button(&s, &AtomicBool::new(false), &gate, &|| import.load(Ordering::SeqCst)));
            std::thread::sleep(std::time::Duration::from_millis(300));
            assert!(gate.try_lock().is_ok(), "the gate is free while an import waits");
            assert!(!job.is_finished() && waiting());
            import.store(false, Ordering::SeqCst);
            assert!(job.join().unwrap().unwrap().reclaimed_bytes >= 60_000);
        });
        assert!(gate.try_lock().is_ok());
    }

    #[test]
    fn a_clean_up_nobody_asked_for_lets_go_of_the_turn_when_paused_or_when_you_want_it() {
        let t = tempfile::tempdir().unwrap();
        let s = filled(t.path(), 6);
        delete_for_good(&s, "0.bin");
        let gate = std::sync::Mutex::new(());
        // Paused from the start: it ends, and the turn is free.
        let how = Manners { gate: Some(&gate), polite: true, only_while: Some(&|| false), ..Manners::default() };
        assert_eq!(reclaim_over(&s, 1e-9, &AtomicBool::new(false), how, "test").unwrap().packs_removed, 0);
        assert!(gate.try_lock().is_ok());
        // Something you asked for comes first, and it goes on after that.
        let first = go_first();
        std::thread::scope(|x| {
            let job = x.spawn(|| {
                let how = Manners { gate: Some(&gate), waiting: Some(&someone_first), polite: true, ..Manners::default() };
                reclaim_over(&s, 1e-9, &AtomicBool::new(false), how, "test")
            });
            std::thread::sleep(std::time::Duration::from_millis(300));
            assert!(gate.try_lock().is_ok() && !job.is_finished());
            drop(first);
            assert!(job.join().unwrap().unwrap().reclaimed_bytes >= 60_000);
        });
    }

    #[test]
    fn newer_files_survive_an_old_library_that_was_put_back() {
        let t = tempfile::tempdir().unwrap();
        let s = filled(t.path(), 4);
        let root = s.vault().root().to_path_buf();
        let old = std::fs::read(root.join("meta.db.enc")).unwrap();
        delete_for_good(&s, "0.bin");
        reclaim_all_deleted(&s).unwrap();
        import::add_bytes(&s, None, "new.bin", &[99; 60_000]).unwrap();
        s.save().unwrap();
        s.close();
        s.release();
        drop(s);
        std::fs::write(root.join("meta.db.enc"), old).unwrap();

        let s = std::sync::Arc::new(session::unlock(root.to_str().unwrap(), "long enough pw").unwrap());
        // As right after unlocking, with "Remove deleted files' bytes right away" on.
        crate::strays::after_unlock(&s);
        assert_eq!(reclaim_auto(&s, true).unwrap(), ReclaimReport::default(), "not by itself");
        let found = crate::strays::look(&s).unwrap();
        assert_eq!((found.count, found.missing), (1, 1), "new.bin has no item, 0.bin has no file");
        crate::strays::missing_to_trash(&s).unwrap();
        reclaim_until(&s, &AtomicBool::new(false)).unwrap();
        assert_eq!(crate::strays::recover(&s, &AtomicBool::new(false), &mut |_, _| {}).unwrap(), (1, 0));
        let sizes: i64 = s.db().query_row("SELECT SUM(size) FROM media WHERE deleted_at IS NULL", [], |r| r.get(0)).unwrap();
        assert_eq!(sizes, 4 * 60_000);
        check_all_present(&s).unwrap();
    }

    #[test]
    fn delete_then_reclaim_keeps_the_rest_intact() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(
            t.path().to_str().unwrap(),
            "V",
            "long enough pw",
            vault_core::KdfParams::TEST_ONLY,
        )
        .unwrap();
        let src = t.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        for i in 0..12 {
            std::fs::write(src.join(format!("{i:02}.jpg")), vec![i as u8; 200_000 + i]).unwrap();
        }
        let r = import::run(
            &s,
            &import::Job {
                id: 1,
                paths: vec![src.display().to_string()],
                target: None,
                password: None,
                archive_folder: true, keep_archives: false,
            },
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert_eq!(r.imported, 12);
        let before = info(&s).unwrap();
        assert_eq!(before.loose_objects, 0);
        assert!(before.files < 20, "{} files", before.files);

        let items = library::query_items(&s.db(), &library::ItemFilter::default()).unwrap();
        let (gone, kept): (Vec<_>, Vec<_>) = items.iter().partition(|i| i.name.as_str() < "09");
        let gone_ids: Vec<i64> = gone.iter().map(|i| i.id).collect();
        library::trash_items(&s.db(), &gone_ids).unwrap();
        let o = library::delete_forever(&s.db(), &gone_ids).unwrap();
        s.save().unwrap();
        import::remove_objects(&s, &o).unwrap();
        assert!(info(&s).unwrap().reclaimable_bytes > 1_500_000);

        // Stopped straight away: nothing rewritten, nothing lost.
        let stopped = reclaim_until(&s, &AtomicBool::new(true)).unwrap();
        assert_eq!((stopped.moved, stopped.packs_removed), (0, 0));
        let rep = reclaim(&s).unwrap();
        assert!(rep.reclaimed_bytes > 1_500_000);
        assert!(info(&s).unwrap().total_bytes < before.total_bytes / 2);

        // Reopen: everything kept is still there and intact.
        let path = s.info().path;
        drop(s);
        let s = session::unlock(&path, "long enough pw").unwrap();
        for k in kept {
            let obj: String = s
                .db()
                .query_row("SELECT object_id FROM media WHERE id = ?", [k.id], |r| {
                    r.get(0)
                })
                .unwrap();
            let bytes = s
                .vault()
                .read_object(ObjectKind::Media, &ObjectId::from_hex(&obj).unwrap())
                .unwrap();
            assert_eq!(bytes.len() as i64, k.size);
        }
    }
}
