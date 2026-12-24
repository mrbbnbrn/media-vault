//! Commands that make or move media: files saved from the window, thumbnails
//! and preview clips (frame strips, tiny clips), importing, playing files
//! outside the vault, exporting, sharing as an encrypted .7z, the video tool
//! (convert, animations, cuts), copies made in the picture editor, saving a
//! rotation, and what background thumbnail work is still left. The tests of
//! storing thumbnails and preview clips are at the end.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::OptionalExtension;
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::session::Session;
use crate::{Shared, begin_task, blocking, edit_db, edit_db_derived, read_db, sess};
use crate::transfer::playable;
use crate::{analyse, binbody, diaglog, exporter, focus, import, picture, protocol, rotate, share7z, similar, sketch, throttle, takeplace, thumbpages, unfinished, videotool};

#[derive(serde::Deserialize)]
struct FileBytesArgs {
    folder: Option<i64>,
    name: String,
}

/// Save something made in the app (a video frame, a GIF) into a folder.
/// Raw body: {folder, name}, then the file (binbody.rs).
#[tauri::command]
pub(crate) async fn add_file_bytes(state: State<'_, Shared>, request: tauri::ipc::Request<'_>) -> Result<i64, String> {
    let s = sess(state.inner())?;
    let (FileBytesArgs { folder, name }, data) = binbody::request(&request)?;
    let data = zeroize::Zeroizing::new(data.to_vec());
    blocking(move || {
        let id = import::add_bytes(&s, folder, &name, &data)?;
        s.save_soon();
        Ok(id)
    })
    .await
}

// ---- thumbnails (made by the window from decrypted media, in memory) ----------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ThumbTask {
    id: i64,
    kind: String,
}

/// Items without a thumbnail, on screen first (reads only those: db.rs "speed indexes").
pub(crate) fn thumbs_needed_sql() -> String {
    format!(
        "SELECT id, kind FROM media WHERE thumb_object_id IS NULL{} ORDER BY {}id LIMIT ?",
        analyse::window_thumbs_sql(),
        focus::order()
    )
}

#[tauri::command]
pub(crate) async fn thumbs_needed(state: State<'_, Shared>, limit: i64) -> Result<Vec<ThumbTask>, String> {
    read_db(state.inner(), move |c| {
        // Pictures the native analysis pass reads are left to it (analyse.rs).
        let mut st = c.prepare_cached(&thumbs_needed_sql()).map_err(|e| e.to_string())?;
        let v = st
            .query_map([limit], |r| {
                Ok(ThumbTask {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        Ok(v)
    })
    .await
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThumbArgs {
    id: i64,
    #[serde(default)]
    width: Option<i64>,
    #[serde(default)]
    height: Option<i64>,
    #[serde(default)]
    duration_ms: Option<i64>,
    #[serde(default)]
    sharper: Option<bool>,
}

/// A thumbnail made by the window. Raw body: the other arguments, then the
/// picture (binbody.rs), so it isn't sent as a JSON list of numbers.
#[tauri::command]
pub(crate) async fn save_thumb(state: State<'_, Shared>, request: tauri::ipc::Request<'_>) -> Result<(), String> {
    let s = sess(state.inner())?;
    let (a, data): (ThumbArgs, &[u8]) = binbody::request(&request)?;
    let data = zeroize::Zeroizing::new(data.to_vec());
    blocking(move || store_thumb(&s, a.id, &data, a.width, a.height, a.duration_ms, a.sharper.unwrap_or(false))).await
}

/// Store a new thumbnail for an item (from the window, or made natively by
/// the analysis pass). `same_picture`: a sharper copy of the same picture,
/// so its look-alike fingerprint stays valid.
pub(crate) fn store_thumb(
    s: &Session,
    id: i64,
    data: &[u8],
    width: Option<i64>,
    height: Option<i64>,
    duration_ms: Option<i64>,
    same_picture: bool,
) -> Result<(), String> {
    {
        // The colour sketch shown while the thumbnail loads (sketch.rs).
        let sketch = sketch::sketch_from_encoded(data).unwrap_or_default();
        let (tid, _) = s.vault().add_object(vault_core::ObjectKind::Thumbnail, data).map_err(|e| e.to_string())?;
        let stored = (|| -> Result<Option<String>, String> {
            let db = s.db();
            let old = db.query_row("SELECT thumb_object_id FROM media WHERE id = ?", [id], |r| r.get(0)).ok().flatten();
            db.execute(
                // Free copies share the stored file, so they share the thumbnail too.
                "UPDATE media SET thumb_object_id = ?1, width = COALESCE(?2, width), height = COALESCE(?3, height), \
                 duration_ms = COALESCE(?4, duration_ms), sketch = ?6 WHERE object_id = (SELECT object_id FROM media WHERE id = ?5)",
                rusqlite::params![tid.to_hex(), width, height, duration_ms, id, sketch],
            )
            .map_err(|e| e.to_string())?;
            // A replaced thumbnail may show something else: analyse it again.
            if !same_picture {
                let _ = similar::reset(&db, id);
            }
            Ok(old)
        })();
        let old = match stored {
            Ok(old) => old,
            Err(err) => {
                // Not recorded: the new file isn't left behind.
                let _ = s.vault().delete_object(vault_core::ObjectKind::Thumbnail, &tid);
                return Err(err);
            }
        };
        s.mark_dirty_bg();
        retire_thumbnail(s, old);
        Ok(())
    }
}

/// A replaced thumbnail, frame strip or tiny clip goes: thumbnail pages
/// holding a copy of it at once (no copy left behind), the file itself once
/// the library no longer pointing at it is saved.
fn retire_thumbnail(s: &Session, old: Option<String>) {
    if let Some(o) = old.filter(|o| !o.is_empty())
        && let Ok(oid) = vault_core::ObjectId::from_hex(&o)
    {
        thumbpages::drop_pages_holding(s, &[oid]);
        s.delete_after_save(vault_core::ObjectKind::Thumbnail, oid);
    }
}

/// Older thumbnails (made smaller, before sharper thumbnails) still to remake:
/// items with a thumbnail and an id in `after < id <= upto`, oldest first.
#[tauri::command]
pub(crate) async fn thumbs_to_sharpen(state: State<'_, Shared>, after: i64, upto: i64, limit: i64) -> Result<Vec<ThumbTask>, String> {
    read_db(state.inner(), move |c| {
        let mut st = c
            .prepare(
                "SELECT id, kind FROM media WHERE id > ?1 AND id <= ?2 AND thumb_object_id IS NOT NULL AND thumb_object_id != '' \
                 AND kind IN ('image', 'gif', 'video') AND (copy_of IS NULL) ORDER BY id LIMIT ?3",
            )
            .map_err(|e| e.to_string())?;
        let v = st
            .query_map([after, upto, limit], |r| Ok(ThumbTask { id: r.get(0)?, kind: r.get(1)? }))
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        Ok(v)
    })
    .await
}

/// How many older thumbnails are still to remake.
#[tauri::command]
pub(crate) async fn count_to_sharpen(state: State<'_, Shared>, after: i64, upto: i64) -> Result<i64, String> {
    read_db(state.inner(), move |c| {
        c.query_row(
            "SELECT COUNT(*) FROM media WHERE id > ?1 AND id <= ?2 AND thumb_object_id IS NOT NULL AND thumb_object_id != '' \
             AND kind IN ('image', 'gif', 'video') AND (copy_of IS NULL)",
            [after, upto],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())
    })
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ToWebp {
    tasks: Vec<ThumbTask>,
    /// Looked at everything up to this item id.
    next: i64,
}

/// Older JPEG thumbnails to make again as WebP (smaller): items in
/// `after < id <= upto` whose thumbnail is a JPEG (found from its first
/// bytes), oldest first. Looks at no more than a few hundred items per call.
#[tauri::command]
pub(crate) async fn thumbs_to_webp(state: State<'_, Shared>, after: i64, upto: i64, limit: i64) -> Result<ToWebp, String> {
    let s = sess(state.inner())?;
    blocking(move || {
        let rows: Vec<(i64, String, String)> = {
            let db = s.db();
            let mut st = db
                .prepare(
                    "SELECT id, kind, thumb_object_id FROM media WHERE id > ?1 AND id <= ?2 AND thumb_object_id IS NOT NULL AND thumb_object_id != '' \
                     AND kind IN ('image', 'gif', 'video') AND (copy_of IS NULL) ORDER BY id LIMIT 300",
                )
                .map_err(|e| e.to_string())?;
            st.query_map([after, upto], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .map_err(|e| e.to_string())?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| e.to_string())?
        };
        let mut out = ToWebp { tasks: Vec::new(), next: if rows.is_empty() { upto } else { after } };
        for (id, kind, hex) in rows {
            if out.tasks.len() as i64 >= limit {
                break;
            }
            out.next = id;
            let Ok(oid) = vault_core::ObjectId::from_hex(&hex) else { continue };
            let mut head = [0u8; 3];
            let jpeg = s
                .vault()
                .open_object(vault_core::ObjectKind::Thumbnail, &oid)
                .and_then(|mut r| Ok(std::io::Read::read_exact(&mut r, &mut head)?))
                .is_ok()
                && picture::image_mime(&head) == Some("image/jpeg");
            if jpeg {
                out.tasks.push(ThumbTask { id, kind });
            }
        }
        Ok(out)
    })
    .await
}

/// The newest item id (where remaking older thumbnails stops).
#[tauri::command]
pub(crate) async fn newest_item_id(state: State<'_, Shared>) -> Result<i64, String> {
    read_db(state.inner(), |c| c.query_row("SELECT COALESCE(MAX(id), 0) FROM media", [], |r| r.get(0)).map_err(|e| e.to_string())).await
}

/// What failed for this item, and why, in diagnostics.log (its number and kind of file, never its name).
fn note_failed(c: &rusqlite::Connection, what: &'static str, id: i64, reason: Option<String>) {
    let Some(why) = reason else { return };
    let file: String = c
        .query_row("SELECT kind || ' .' || ext || ', ' || (size >> 20) || ' MB' FROM media WHERE id = ?", [id], |r| r.get(0))
        .unwrap_or_default();
    diaglog::note_few(what, 12, &format!("no {what} for item {id} ({file}): {}", diaglog::no_names(&why).chars().take(200).collect::<String>()));
}

/// Neither the window nor the video tool could read this file, or it has no
/// picture (music: `duration_ms` = its length, when found; no `reason`).
#[tauri::command]
pub(crate) async fn thumb_failed(state: State<'_, Shared>, id: i64, duration_ms: Option<i64>, reason: Option<String>) -> Result<(), String> {
    edit_db_derived(state.inner(), move |c| {
        note_failed(c, "thumbnail", id, reason);
        c.execute(
            "UPDATE media SET thumb_object_id = '', duration_ms = COALESCE(?2, duration_ms) WHERE id = ?1 AND thumb_object_id IS NULL",
            rusqlite::params![id, duration_ms.filter(|ms| *ms > 0)],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    })
    .await
}

/// The second try for a picture or video the window can't show: one frame
/// decoded by the video tool. Ok(false) = no video tool here.
#[tauri::command]
pub(crate) async fn make_thumb_with_tool(state: State<'_, Shared>, id: i64) -> Result<bool, String> {
    let Some(tool) = videotool::tool_path() else {
        return Ok(false);
    };
    let s = sess(state.inner())?;
    blocking(move || {
        let f = videotool::still(&s, &tool, id)?;
        let (_, webp) = picture::thumbnail(&f.picture)?;
        store_thumb(&s, id, &webp, f.width, f.height, f.duration_ms, false)?;
        Ok(true)
    })
    .await
}

/// SQL: not one of the phone's originals the window can't show on purpose
/// (they have a playable copy beside them: transfer/playable.rs).
fn not_phone_original() -> String {
    let exts = playable::PICTURE_EXT.iter().chain(playable::VIDEO_EXT).map(|x| format!("'{x}'")).collect::<Vec<_>>().join(", ");
    format!("lower(IFNULL(ext, '')) NOT IN ({exts})")
}

/// "Make the thumbnail again": these items' thumbnails go and are made new by
/// the usual background work; failed preview clips are tried again too.
/// Returns how many items that is.
fn thumbs_again_for(s: &Session, ids: &[i64]) -> Result<usize, String> {
    let e = |x: rusqlite::Error| x.to_string();
    let mut old: Vec<String> = Vec::new();
    let mut n = 0;
    {
        let db = s.db();
        let tx = db.unchecked_transaction().map_err(e)?;
        {
            let mut one = tx
                .prepare(&format!(
                    "SELECT object_id FROM media WHERE id = ? AND deleted_at IS NULL AND kind IN ('image', 'gif', 'video', 'text', 'pdf') AND {}",
                    not_phone_original()
                ))
                .map_err(e)?;
            // Free copies share the stored file: theirs are made again too (nearly always the same one).
            let mut had = tx.prepare("SELECT DISTINCT thumb_object_id FROM media WHERE object_id = ? AND IFNULL(thumb_object_id, '') <> ''").map_err(e)?;
            let mut clear = tx
                .prepare(
                    "UPDATE media SET thumb_object_id = NULL, sketch = NULL, preview_object_id = NULLIF(preview_object_id, ''), \
                     tiny_object_id = NULLIF(tiny_object_id, '') WHERE object_id = ?",
                )
                .map_err(e)?;
            for id in ids {
                let Some(object) = one.query_row([id], |r| r.get::<_, String>(0)).optional().map_err(e)? else { continue };
                for t in had.query_map([&object], |r| r.get(0)).map_err(e)? {
                    old.push(t.map_err(e)?);
                }
                clear.execute([&object]).map_err(e)?;
                n += 1;
            }
        }
        tx.commit().map_err(e)?;
    }
    if n > 0 {
        s.mark_dirty_bg();
        for t in old {
            retire_thumbnail(s, Some(t));
        }
    }
    Ok(n)
}

#[tauri::command]
pub(crate) async fn thumbs_again(state: State<'_, Shared>, ids: Vec<i64>) -> Result<usize, String> {
    let s = sess(state.inner())?;
    blocking(move || {
        let n = thumbs_again_for(&s, &ids)?;
        // (Pictures the app couldn't read itself are tried there again as well.)
        analyse::try_again(&ids);
        Ok(n)
    })
    .await
}

const RETRY_KEY: &str = "thumbs:retry-2026-12";

/// Once per library: pictures and videos whose thumbnail or preview clips
/// failed get another chance. Until December 2026 a failure was for ever,
/// also one for a passing reason (a long wait, a crash), and the video tool
/// wasn't tried. Returns how many items that was, None when it was done before.
pub(crate) fn retry_failed_once(s: &Session) -> Result<Option<usize>, String> {
    let e = |x: rusqlite::Error| x.to_string();
    let db = s.db();
    if db.query_row("SELECT 1 FROM settings WHERE key = ?", [RETRY_KEY], |_| Ok(())).is_ok() {
        return Ok(None);
    }
    let n = db
        .execute(
            &format!(
                "UPDATE media SET thumb_object_id = NULLIF(thumb_object_id, ''), preview_object_id = NULLIF(preview_object_id, ''), \
                 tiny_object_id = NULLIF(tiny_object_id, '') WHERE kind IN ('image', 'gif', 'video') \
                 AND (thumb_object_id = '' OR preview_object_id = '' OR tiny_object_id = '') AND {}",
                not_phone_original()
            ),
            [],
        )
        .map_err(e)?;
    db.execute("INSERT OR REPLACE INTO settings(key, value) VALUES (?, '1')", [RETRY_KEY]).map_err(e)?;
    drop(db);
    s.mark_dirty_bg();
    Ok(Some(n))
}

// ---- preview clips (made by the window, or by the video tool) -----------------------------
// Two kinds per video: the frame strip (one picture holding 48 small frames — WebP, older ones JPEG — for
// flip-books and seek-bar previews) and the clip, "tiny" in the code (a silent video of a few seconds, at
// most 960 wide, that grid tiles play). GIFs get a clip of their whole loop, except light ones (they cost
// no more as they are). All are stored encrypted with the thumbnails. NULL = not made yet, '' = couldn't
// be (or: a GIF that doesn't move).
//
// Clips made up to December 2026 are only 426 wide. They play until a sharper one is made, last of all.
// The table `clips_sharp` holds the ids of the clips of the new kind (a clip an older build makes isn't in
// it); an id of an old clip in it means: this one stays, a new one couldn't be made.

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PreviewTask {
    id: i64,
    /// The file they are made from: a clip that comes back after the item got another file (rotated) isn't kept.
    object: String,
    /// "video" or "gif".
    kind: String,
    duration_ms: Option<i64>,
    /// The frame strip is still missing.
    need_strip: bool,
    /// The clip is still missing, or it is an old, small one.
    need_tiny: bool,
    /// It has no clip at all yet (not only an old one).
    no_clip: bool,
}

/// GIFs this small play as they are: no clip (previewplan.ts `lightGif` is the same rule).
const LIGHT_GIF_BYTES: i64 = 1 << 20;
const LIGHT_GIF_PIXELS: i64 = 120_000;

/// SQL: the clip is one of the small ones made up to December 2026. (Videos about as small as that keep theirs.)
const OLD_CLIP: &str = "(tiny_object_id > '' AND MAX(IFNULL(width, 9999), IFNULL(height, 9999)) > 480 \
     AND NOT EXISTS (SELECT 1 FROM clips_sharp c WHERE c.object_id = media.tiny_object_id))";

/// SQL: what there is to make, in this order. (The first two are worded as their indexes in db.rs are.)
fn preview_queues() -> [String; 3] {
    [
        "kind = 'video' AND (preview_object_id IS NULL OR tiny_object_id IS NULL)".into(),
        format!("kind = 'gif' AND tiny_object_id IS NULL AND NOT (size <= {LIGHT_GIF_BYTES} AND IFNULL(width * height, 1 << 40) <= {LIGHT_GIF_PIXELS})"),
        format!("kind = 'video' AND preview_object_id IS NOT NULL AND {OLD_CLIP}"),
    ]
    .map(|q| format!("{q} AND deleted_at IS NULL AND thumb_object_id IS NOT NULL AND thumb_object_id <> ''"))
}

fn preview_task(r: &rusqlite::Row) -> rusqlite::Result<PreviewTask> {
    Ok(PreviewTask { id: r.get(0)?, kind: r.get(1)?, duration_ms: r.get(2)?, need_strip: r.get(3)?, need_tiny: r.get(4)?, no_clip: r.get(5)?, object: r.get(6)? })
}

/// The next clips to make: of `prefer` (what is on screen) first, those with none before those with an
/// old one, then of the rest of the library, newest items first.
fn next_previews(c: &rusqlite::Connection, limit: usize, prefer: &[i64]) -> Result<Vec<PreviewTask>, String> {
    let e = |x: rusqlite::Error| x.to_string();
    // Not in folders where preview clips are turned off (previewsoff.rs).
    let off = crate::previewsoff::off_sql(c)?;
    let cols = format!(
        "id, kind, duration_ms, kind = 'video' AND preview_object_id IS NULL, tiny_object_id IS NULL OR (kind = 'video' AND {OLD_CLIP}), tiny_object_id IS NULL, object_id"
    );
    let queues = preview_queues();
    let mut out: Vec<PreviewTask> = Vec::new();
    for q in &queues {
        let mut st = c.prepare_cached(&format!("SELECT {cols} FROM media WHERE id = ? AND {q}{off}")).map_err(e)?;
        for id in prefer.iter().take(64) {
            if out.len() >= limit {
                return Ok(out);
            }
            if let Some(t) = st.query_row([id], preview_task).optional().map_err(e)?
                && !out.iter().any(|x| x.id == t.id)
            {
                out.push(t);
            }
        }
    }
    for q in &queues {
        if out.len() >= limit {
            break;
        }
        let mut st = c.prepare_cached(&format!("SELECT {cols} FROM media WHERE {q}{off} ORDER BY id DESC LIMIT ?")).map_err(e)?;
        for t in st.query_map([(limit + out.len()) as i64], preview_task).map_err(e)?.flatten() {
            if out.len() < limit && !out.iter().any(|x| x.id == t.id) {
                out.push(t);
            }
        }
    }
    Ok(out)
}

/// Videos and GIFs whose preview clips are still to make; `prefer` (those on screen) first.
#[tauri::command]
pub(crate) async fn previews_needed(state: State<'_, Shared>, limit: i64, prefer: Vec<i64>) -> Result<Vec<PreviewTask>, String> {
    read_db(state.inner(), move |c| next_previews(c, limit.clamp(0, 1000) as usize, &prefer)).await
}

/// Store a preview object for an item (and its free copies), replacing the old one. `of`: the file it was
/// made from; when the item has another one by now (it was rotated meanwhile), nothing is stored.
fn store_preview_object(s: &Session, id: i64, of: &str, column: &str, data: &[u8]) -> Result<(), String> {
    let (pid, _) = s.vault().add_object(vault_core::ObjectKind::Thumbnail, data).map_err(|e| e.to_string())?;
    let stored = (|| -> Result<Option<String>, String> {
        let db = s.db();
        let (now, old): (String, Option<String>) =
            db.query_row(&format!("SELECT object_id, {column} FROM media WHERE id = ?"), [id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|e| e.to_string())?;
        if now != of {
            return Err("The file was changed meanwhile.".into());
        }
        if column == "tiny_object_id" {
            // One of the new kind (see `OLD_CLIP`).
            db.execute("INSERT OR IGNORE INTO clips_sharp(object_id) VALUES (?)", [pid.to_hex()]).map_err(|e| e.to_string())?;
            db.execute("DELETE FROM clips_sharp WHERE object_id = ?", [&old]).map_err(|e| e.to_string())?;
        }
        db.execute(
            &format!("UPDATE media SET {column} = ?1 WHERE object_id = ?2"),
            rusqlite::params![pid.to_hex(), of],
        )
        .map_err(|e| e.to_string())?;
        Ok(old)
    })();
    let old = match stored {
        Ok(old) => old,
        Err(err) => {
            let _ = s.vault().delete_object(vault_core::ObjectKind::Thumbnail, &pid);
            return Err(err);
        }
    };
    s.mark_dirty_bg();
    retire_thumbnail(s, old);
    Ok(())
}

#[derive(serde::Deserialize)]
struct MadeOf {
    id: i64,
    /// `PreviewTask::object`; none: the file it has now.
    object: Option<String>,
}

impl MadeOf {
    fn file(&self, s: &Session) -> Result<String, String> {
        match &self.object {
            Some(o) => Ok(o.clone()),
            None => s.db().query_row("SELECT object_id FROM media WHERE id = ?", [self.id], |r| r.get(0)).map_err(|e| e.to_string()),
        }
    }
}

/// Raw body: {id, object}, then the frame strip (binbody.rs).
#[tauri::command]
pub(crate) async fn save_preview(state: State<'_, Shared>, request: tauri::ipc::Request<'_>) -> Result<(), String> {
    let s = sess(state.inner())?;
    let (of, data): (MadeOf, &[u8]) = binbody::request(&request)?;
    let data = zeroize::Zeroizing::new(data.to_vec());
    blocking(move || {
        let strip = picture::strip_as_webp(&data);
        store_preview_object(&s, of.id, &of.file(&s)?, "preview_object_id", strip.as_deref().map_or(&data[..], |v| &v[..]))
    })
    .await
}

#[tauri::command]
pub(crate) async fn preview_failed(state: State<'_, Shared>, id: i64, reason: Option<String>) -> Result<(), String> {
    edit_db_derived(state.inner(), move |c| {
        note_failed(c, "preview clip", id, reason);
        c.execute("UPDATE media SET preview_object_id = '' WHERE id = ? AND preview_object_id IS NULL", [id])
            .map_err(|e| e.to_string())?;
        Ok(())
    })
    .await
}

/// A tiny clip made by the window (WebM or MP4 bytes). Raw body: {id, object},
/// then the clip (binbody.rs).
#[tauri::command]
pub(crate) async fn save_tiny(state: State<'_, Shared>, request: tauri::ipc::Request<'_>) -> Result<(), String> {
    let (of, data): (MadeOf, &[u8]) = binbody::request(&request)?;
    if protocol::tiny_mime(data).is_none() {
        return Err("That isn't a WebM or MP4 video.".into());
    }
    let data = zeroize::Zeroizing::new(data.to_vec());
    let s = sess(state.inner())?;
    blocking(move || store_preview_object(&s, of.id, &of.file(&s)?, "tiny_object_id", &data)).await
}

#[tauri::command]
pub(crate) async fn tiny_failed(state: State<'_, Shared>, id: i64) -> Result<(), String> {
    edit_db_derived(state.inner(), move |c| no_new_clip(c, id)).await
}

/// No clip can be made of this item (or needs to be): it isn't asked for again. An old one it has stays.
fn no_new_clip(c: &rusqlite::Connection, id: i64) -> Result<(), String> {
    let e = |x: rusqlite::Error| x.to_string();
    c.execute("UPDATE media SET tiny_object_id = '' WHERE id = ? AND tiny_object_id IS NULL", [id]).map_err(e)?;
    c.execute("INSERT OR IGNORE INTO clips_sharp(object_id) SELECT tiny_object_id FROM media WHERE id = ? AND tiny_object_id > ''", [id]).map_err(e)?;
    Ok(())
}

/// The ids in `clips_sharp` of clips that are gone (deleted items, clips deleted in the settings) go too.
pub(crate) fn tidy_clips(s: &Session) -> Result<usize, String> {
    let n = s
        .db()
        .execute("DELETE FROM clips_sharp WHERE object_id NOT IN (SELECT tiny_object_id FROM media WHERE tiny_object_id > '')", [])
        .map_err(|e| e.to_string())?;
    if n > 0 {
        s.mark_dirty_soft();
    }
    Ok(n)
}

/// Which of the two were made and stored.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MadePreviews {
    strip: bool,
    tiny: bool,
    /// A GIF that doesn't move: it needs no clip.
    still: bool,
}

/// Make a video's frame strip and / or tiny clip with the video tool (when it
/// is installed), in one go: see videotool::PreviewPlan; of a GIF its clip (the
/// plan doesn't matter then: it is the whole loop). None = no video tool
/// here (the window makes them instead). Nothing touches the disk (videotool.rs).
#[tauri::command]
pub(crate) async fn make_previews_with_tool(state: State<'_, Shared>, id: i64, plan: videotool::PreviewPlan) -> Result<Option<MadePreviews>, String> {
    let Some(tool) = videotool::tool_path() else {
        return Ok(None);
    };
    let s = sess(state.inner())?;
    blocking(move || {
        let (kind, of): (String, String) =
            s.db().query_row("SELECT kind, object_id FROM media WHERE id = ?", [id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|e| e.to_string())?;
        if kind == "gif" {
            let clip = videotool::make_gif_clip(&s, &tool, id)?;
            match &clip {
                Some(clip) => store_preview_object(&s, id, &of, "tiny_object_id", clip)?,
                None => {
                    no_new_clip(&s.db(), id)?;
                    s.mark_dirty_bg();
                }
            }
            return Ok(Some(MadePreviews { strip: false, tiny: clip.is_some(), still: clip.is_none() }));
        }
        let made = videotool::make_previews(&s, &tool, id, &plan)?;
        if let Some(strip) = &made.strip {
            store_preview_object(&s, id, &of, "preview_object_id", picture::strip_as_webp(strip).as_ref().unwrap_or(strip))?;
        }
        if let Some(tiny) = &made.tiny {
            store_preview_object(&s, id, &of, "tiny_object_id", tiny)?;
        }
        Ok(Some(MadePreviews { strip: made.strip.is_some(), tiny: made.tiny.is_some(), still: false }))
    })
    .await
}

// ---- import ------------------------------------------------------------------------------

#[tauri::command]
pub(crate) async fn inspect_drop(paths: Vec<String>) -> Result<import::DropSummary, String> {
    blocking(move || Ok(import::inspect(&paths))).await
}

#[tauri::command]
pub(crate) async fn check_archive_password(path: String, password: String) -> Result<(), String> {
    let password = zeroize::Zeroizing::new(password);
    blocking(move || import::check_password(&path, &password)).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub(crate) fn start_import(
    app: AppHandle,
    state: State<'_, Shared>,
    paths: Vec<String>,
    target: Option<i64>,
    // Of locked archives: path → password.
    passwords: Option<std::collections::HashMap<String, String>>,
    archive_folder: Option<bool>,
    keep_archives: Option<bool>,
    // Goes on with one that was cut short (unfinished.rs).
    rest: Option<i64>,
) -> Result<u64, String> {
    let s = sess(&state)?;
    let inner = state.inner().clone();
    let id = inner.next_job.fetch_add(1, Ordering::SeqCst) + 1;
    let cancel = Arc::new(AtomicBool::new(false));
    inner.imports.lock().unwrap_or_else(|e| e.into_inner()).insert(id, cancel.clone());
    std::thread::spawn(move || {
        let job = import::Job {
            id,
            paths,
            target,
            password: passwords.and_then(import::Passwords::new),
            archive_folder: archive_folder.unwrap_or(true),
            keep_archives: keep_archives.unwrap_or(false),
        };
        // Noted before it waits for its turn: a lock while it waits is told too.
        let before = rest.and_then(|id| unfinished::find(&s.db(), id));
        let noted = unfinished::begin(&s, &job, before.as_ref()).ok();
        let _turn = inner.import_gate.lock().unwrap_or_else(|e| e.into_inner());
        let copies = inner.config.lock().unwrap_or_else(|e| e.into_inner()).viewable_copies;
        let mut report = import::run_with(&s, &job, &import::Extra { copies, noted, before }, &cancel, &mut |p| {
            // import.rs already sends at most about ten a second.
            let _ = app.emit("import-progress", p);
        });
        if let Some(n) = noted {
            unfinished::stopped(n);
        }
        inner.imports.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
        if s.is_closed() {
            // Nothing for "Show them" or Ctrl+Z: another vault may be open by now.
            (report.ids, report.new_folders, report.folder) = Default::default();
        }
        let _ = app.emit("import-done", &report);
        // MOV, HEIC and the like: a viewable copy of each, as a job of its own.
        if !report.need_copy.is_empty() {
            crate::viewable::after_import(&inner, &s);
        }
    });
    Ok(id)
}

#[tauri::command]
pub(crate) fn cancel_import(state: State<'_, Shared>, job: u64) {
    if let Some(c) = state.imports.lock().unwrap_or_else(|e| e.into_inner()).get(&job) {
        c.store(true, Ordering::SeqCst);
    }
}

/// Ctrl+Z after an import: what it added goes to the trash, and the folders it made if nothing else is in them.
#[tauri::command]
pub(crate) async fn import_undo(state: State<'_, Shared>, ids: Vec<i64>, folders: Vec<i64>) -> Result<import::TakenBack, String> {
    edit_db(state.inner(), move |c| import::take_back(c, &ids, &folders)).await
}

// ---- playing files outside the vault ------------------------------------------------------

#[tauri::command]
pub(crate) async fn scan_local(
    state: State<'_, Shared>,
    paths: Vec<String>,
) -> Result<protocol::LocalSet, String> {
    let inner = state.inner().clone();
    blocking(move || protocol::scan_local(&inner.local, &paths)).await
}

// ---- export ------------------------------------------------------------------------------

/// Write items out as ordinary (unencrypted) files. "export-progress", then "export-done".
#[tauri::command]
pub(crate) fn export_start(app: AppHandle, state: State<'_, Shared>, mut request: exporter::ExportRequest) -> Result<(), String> {
    let s = sess(&state)?;
    request.strip = state.config.lock().unwrap_or_else(|e| e.into_inner()).strip_metadata;
    let inner = state.inner().clone();
    let cancel = begin_task(&inner, "export")?;
    std::thread::spawn(move || {
        let mut t = throttle::Throttle::new();
        let done = exporter::run(&s, &request, &cancel, &mut |p| {
            if t.ready(p.done == p.total) {
                let _ = app.emit("export-progress", p);
            }
        });
        inner.tasks.lock().unwrap_or_else(|e| e.into_inner()).remove("export");
        crate::outside::note("export", &done.folder);
        let _ = app.emit("export-done", done);
    });
    Ok(())
}

// ---- share as encrypted .7z --------------------------------------------------------

/// Put items and folders into a password-protected .7z. "share-progress"
/// (same shape as export progress), then "share-done". Cancel with task "share".
#[tauri::command]
pub(crate) fn share_7z_start(app: AppHandle, state: State<'_, Shared>, mut request: share7z::ShareRequest) -> Result<(), String> {
    let s = sess(&state)?;
    request.strip = state.config.lock().unwrap_or_else(|e| e.into_inner()).strip_metadata;
    let inner = state.inner().clone();
    let cancel = begin_task(&inner, "share")?;
    std::thread::spawn(move || {
        let mut t = throttle::Throttle::new();
        let done = share7z::run(&s, &request, &cancel, &mut |p| {
            if t.ready(p.done == p.total) {
                let _ = app.emit("share-progress", p);
            }
        });
        inner.tasks.lock().unwrap_or_else(|e| e.into_inner()).remove("share");
        crate::outside::note("share", done.parts.first().map_or("", String::as_str));
        let _ = app.emit("share-done", done);
    });
    Ok(())
}

// ---- video tool (ffmpeg): convert, animation from pictures ---------------------------

#[tauri::command]
pub(crate) async fn video_tool_info() -> Result<videotool::ToolInfo, String> {
    blocking(|| Ok(videotool::info())).await
}

/// Run a video-tool job in the background: "<task>-progress", then "<task>-done".
fn video_task<D: Serialize + Clone + 'static>(
    app: AppHandle,
    state: State<'_, Shared>,
    task: &'static str,
    job: impl FnOnce(&Arc<Session>, &std::path::Path, &AtomicBool, &mut dyn FnMut(&videotool::ToolProgress)) -> D + Send + 'static,
) -> Result<(), String> {
    let tool = videotool::tool_path()
        .ok_or("The video tool isn't here. It comes with the full Media Vault package (tools\\ffmpeg.exe next to the app).")?;
    let s = sess(&state)?;
    let inner = state.inner().clone();
    let cancel = begin_task(&inner, task)?;
    std::thread::spawn(move || {
        let mut t = throttle::Throttle::new();
        let done = job(&s, &tool, &cancel, &mut |p| {
            if t.ready(p.done == p.total) && !s.is_closed() {
                let _ = app.emit(&format!("{task}-progress"), p);
            }
        });
        inner.tasks.lock().unwrap_or_else(|e| e.into_inner()).remove(task);
        // (Closed meanwhile: its window is gone, and another vault may be open by now, where these numbers mean other items.)
        if !s.is_closed() {
            let _ = app.emit(&format!("{task}-done"), done);
        }
    });
    Ok(())
}

/// Convert items into new items. "convert-progress", then "convert-done".
#[tauri::command]
pub(crate) fn convert_start(app: AppHandle, state: State<'_, Shared>, request: videotool::ConvertRequest) -> Result<(), String> {
    video_task(app, state, "convert", move |s, tool, cancel, progress| {
        videotool::run_convert(s, tool, &request, cancel, progress)
    })
}

/// Ctrl+Z after converting (takeplace.rs).
#[tauri::command]
pub(crate) async fn convert_undo(state: State<'_, Shared>, swaps: Vec<takeplace::Swap>, made: Vec<i64>) -> Result<(), String> {
    edit_db(state.inner(), move |c| takeplace::undo(c, &swaps, &made)).await
}

/// Ctrl+Y: converted again. Returns the swaps for the next Ctrl+Z.
#[tauri::command]
pub(crate) async fn convert_redo(state: State<'_, Shared>, swaps: Vec<takeplace::Swap>, made: Vec<i64>) -> Result<Vec<takeplace::Swap>, String> {
    edit_db(state.inner(), move |c| takeplace::redo(c, &swaps, &made)).await
}

/// Make a GIF or MP4 from pictures. "animation-progress", then "animation-done".
#[tauri::command]
pub(crate) fn animation_start(app: AppHandle, state: State<'_, Shared>, request: videotool::AnimationRequest) -> Result<(), String> {
    video_task(app, state, "animation", move |s, tool, cancel, progress| {
        videotool::run_animation(s, tool, &request, cancel, progress)
    })
}

/// Save part of a video as a new MP4 (with its sound) next to it. "cut-progress", then "cut-done".
#[tauri::command]
pub(crate) fn cut_start(app: AppHandle, state: State<'_, Shared>, request: videotool::CutRequest) -> Result<(), String> {
    video_task(app, state, "cut", move |s, tool, cancel, progress| videotool::run_cut(s, tool, &request, cancel, progress))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct CopyBytesArgs {
    from: i64,
    name: String,
    width: Option<u32>,
    height: Option<u32>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SavedCopy {
    id: i64,
    /// An identical item was already there and is used instead (nothing new to undo).
    reused: bool,
}

/// Save a new picture made from item `from` in the window (the picture editor's
/// "Save as copy") next to it, with its date taken and tags. The original is
/// never changed. Raw body: {from, name, width, height}, then the file (binbody.rs).
#[tauri::command]
pub(crate) async fn add_copy_bytes(state: State<'_, Shared>, request: tauri::ipc::Request<'_>) -> Result<SavedCopy, String> {
    let s = sess(state.inner())?;
    let (CopyBytesArgs { from, name, width, height }, data) = binbody::request(&request)?;
    let data = zeroize::Zeroizing::new(data.to_vec());
    blocking(move || {
        let size = width.zip(height).filter(|(w, h)| *w > 0 && *h > 0);
        let (id, reused) = videotool::save_copy(&s, from, &name, &data, size)?;
        s.save_soon();
        Ok(SavedCopy { id, reused })
    })
    .await
}

// ---- saving a rotation from the viewer (rotate.rs) ------------------------------------

/// A JPEG: losslessly, by its EXIF orientation.
#[tauri::command]
pub(crate) async fn rotate_picture(state: State<'_, Shared>, item: i64, quarter: u8) -> Result<rotate::Turned, String> {
    let s = sess(state.inner())?;
    blocking(move || rotate::turn_jpeg_item(&s, item, quarter)).await
}

/// PNG, WebP, GIF: the window sends the turned file (length, JSON, bytes).
#[tauri::command]
pub(crate) async fn rotate_replace(state: State<'_, Shared>, request: tauri::ipc::Request<'_>) -> Result<rotate::Turned, String> {
    let s = sess(state.inner())?;
    let tauri::ipc::InvokeBody::Raw(body) = request.body() else {
        return Err("The rotated picture didn't arrive.".into());
    };
    let (req, bytes) = rotate::split_body(body)?;
    let bytes = zeroize::Zeroizing::new(bytes.to_vec());
    blocking(move || {
        if !matches!(rotate::item_ext(&s, req.item_id)?.as_str(), "png" | "webp" | "gif") {
            return Err("Only PNG, WebP and GIF pictures are saved this way.".into());
        }
        rotate::replace(&s, req.item_id, &bytes, req.quarter, req.lossless)
    })
    .await
}

/// A video: only its rotation changes, inside the file (unusual files need the video tool).
#[tauri::command]
pub(crate) async fn rotate_video(state: State<'_, Shared>, item: i64, quarter: u8) -> Result<rotate::Turned, String> {
    let s = sess(state.inner())?;
    blocking(move || videotool::rotate_video(&s, videotool::tool_path().as_deref(), item, quarter)).await
}

/// Ctrl+Z: the file from before the rotation comes back.
#[tauri::command]
pub(crate) async fn rotate_undo(state: State<'_, Shared>, turned: rotate::Turned) -> Result<(), String> {
    let s = sess(state.inner())?;
    blocking(move || rotate::undo(&s, &turned)).await
}

// ---- background jobs ------------------------------------------------------------------

/// Thumbnails and preview clips still to make (for the background-jobs ring).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BackgroundLeft {
    thumbs: i64,
    previews: i64,
}

/// "Don't make preview clips here" / "Make preview clips here again" (folder right-click; subfolders too).
#[tauri::command]
pub(crate) async fn previews_folder_off(state: State<'_, Shared>, folders: Vec<i64>, off: bool) -> Result<(), String> {
    edit_db(state.inner(), move |c| crate::previewsoff::set_off(c, &folders, off)).await
}

/// "Delete preview clips here" (folder right-click; subfolders too). Returns
/// how many videos lost their clips; the space comes back with the next reclaim.
#[tauri::command]
pub(crate) async fn previews_delete_folders(state: State<'_, Shared>, folders: Vec<i64>) -> Result<usize, String> {
    let s = sess(state.inner())?;
    let s2 = s.clone();
    let (videos, files) = blocking(move || crate::storage::delete_folder_previews(&s2, &folders)).await?;
    if files > 0 {
        crate::cmd_library::reclaim_soon(state.inner().clone(), s);
    }
    Ok(videos)
}

/// The folders where preview clips are turned off (for the folder menus).
#[tauri::command]
pub(crate) async fn previews_off_folders(state: State<'_, Shared>) -> Result<Vec<i64>, String> {
    read_db(state.inner(), crate::previewsoff::off_folders).await
}

#[tauri::command]
pub(crate) async fn background_left(state: State<'_, Shared>) -> Result<BackgroundLeft, String> {
    read_db(state.inner(), |c| {
        let one = |sql: &str| c.query_row(sql, [], |r| r.get::<_, i64>(0)).map_err(|e| e.to_string());
        Ok(BackgroundLeft {
            // The window's share (the native analysis pass counts its own).
            thumbs: one(&format!("SELECT COUNT(*) FROM media WHERE thumb_object_id IS NULL{}", analyse::window_thumbs_sql()))?,
            previews: {
                let off = crate::previewsoff::off_sql(c)?;
                let mut n = 0;
                for q in preview_queues() {
                    n += one(&format!("SELECT COUNT(*) FROM media WHERE {q}{off}"))?;
                }
                n
            },
        })
    })
    .await
}

#[cfg(test)]
mod store_tests {
    use super::*;
    use crate::session;
    use vault_core::{KdfParams, ObjectId, ObjectKind};

    fn vault(t: &std::path::Path) -> Session {
        session::create(t.to_str().unwrap(), "V", "long enough pw", KdfParams::TEST_ONLY).unwrap().0
    }

    fn thumb_of(s: &Session, id: i64) -> ObjectId {
        let hex: String = s.db().query_row("SELECT thumb_object_id FROM media WHERE id = ?", [id], |r| r.get(0)).unwrap();
        ObjectId::from_hex(&hex).unwrap()
    }

    #[test]
    fn a_replaced_thumbnail_goes_after_the_save() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path());
        let id = import::add_bytes(&s, None, "a.png", &[0x89, b'P', b'N', b'G', 1, 2, 3]).unwrap();
        store_thumb(&s, id, b"first thumbnail", None, None, None, false).unwrap();
        let first = thumb_of(&s, id);
        store_thumb(&s, id, b"second thumbnail", None, None, None, false).unwrap();
        assert_ne!(thumb_of(&s, id), first);
        // Still there until the library that no longer points at it is saved.
        let stored = |o: &ObjectId| s.vault().list_objects(ObjectKind::Thumbnail).unwrap().contains(o);
        assert!(stored(&first));
        s.save().unwrap();
        assert!(!stored(&first));
        assert!(stored(&thumb_of(&s, id)));
    }

    fn file_of(s: &Session, id: i64) -> String {
        s.db().query_row("SELECT object_id FROM media WHERE id = ?", [id], |r| r.get(0)).unwrap()
    }

    /// What is stored for an item: (thumbnail, preview strip, tiny clip).
    fn made(s: &Session, id: i64) -> (Option<String>, Option<String>, Option<String>) {
        s.db().query_row("SELECT thumb_object_id, preview_object_id, tiny_object_id FROM media WHERE id = ?", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap()
    }

    #[test]
    fn a_thumbnail_is_made_again_when_asked() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path());
        let id = import::add_bytes(&s, None, "a.mp4", b"a video, let's say").unwrap();
        let copy = crate::organize::free_copy(&s.db(), &[id], None).unwrap()[0];
        let phone = import::add_bytes(&s, None, "b.mov", b"a phone's original").unwrap();
        store_thumb(&s, id, b"a black frame", None, None, None, false).unwrap();
        store_preview_object(&s, id, &file_of(&s, id), "preview_object_id", b"a good strip").unwrap();
        let old = thumb_of(&s, id);
        let strip = made(&s, id).1;
        // A copy that (rarely) has one of its own: that goes too.
        let (own, _) = s.vault().add_object(ObjectKind::Thumbnail, &b"the copy's own"[..]).unwrap();
        s.db().execute("UPDATE media SET thumb_object_id = ?1, preview_object_id = ?2 WHERE id = ?3", rusqlite::params![own.to_hex(), strip, copy]).unwrap();
        s.db().execute("UPDATE media SET kind = 'video', tiny_object_id = '' WHERE id IN (?, ?)", [id, copy]).unwrap();
        s.db().execute("UPDATE media SET kind = 'video', thumb_object_id = '' WHERE id = ?", [phone]).unwrap();
        s.save().unwrap();

        assert_eq!(thumbs_again_for(&s, &[id, phone, 999]).unwrap(), 1);
        // The copy shares it; what was made well stays, what had failed is tried again.
        assert_eq!(made(&s, id), (None, strip.clone(), None));
        assert_eq!(made(&s, copy), (None, strip, None));
        assert_eq!(made(&s, phone).0.as_deref(), Some(""), "the phone's original keeps its own tile");
        // The old picture goes with the save, not before.
        let stored = |o: &ObjectId| s.vault().list_objects(ObjectKind::Thumbnail).unwrap().contains(o);
        assert!(stored(&old) && stored(&own));
        s.save().unwrap();
        assert!(!stored(&old) && !stored(&own));
    }

    #[test]
    fn old_clips_are_made_again_last_and_known_apart() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path());
        let add = |name: &str, kind: &str, strip: Option<&str>, tiny: Option<&str>, side: i64, size: i64| {
            let id = import::add_bytes(&s, None, name, name.as_bytes()).unwrap();
            s.db()
                .execute(
                    "UPDATE media SET kind = ?1, thumb_object_id = 'aa', preview_object_id = ?2, tiny_object_id = ?3, width = ?4, height = ?4, size = ?5 WHERE id = ?6",
                    rusqlite::params![kind, strip, tiny, side, size, id],
                )
                .unwrap();
            id
        };
        let old = add("old.mp4", "video", Some("s1"), Some("t1"), 1920, 9);
        let small = add("small.mp4", "video", Some("s2"), Some("t2"), 400, 9);
        let none = add("none.mp4", "video", None, None, 1920, 9);
        let big = add("big.gif", "gif", None, None, 800, 5 << 20);
        let light = add("light.gif", "gif", None, None, 200, 90_000);
        let asked = |prefer: &[i64]| next_previews(&s.db(), 10, prefer).unwrap().iter().map(|t| (t.id, t.need_strip, t.need_tiny, t.no_clip)).collect::<Vec<_>>();
        assert_eq!(asked(&[]), [(none, true, true, true), (big, false, true, true), (old, false, true, false)]);
        // What is on screen first, and there the ones with no clip at all.
        assert_eq!(asked(&[small, light, old, big]).iter().map(|t| t.0).collect::<Vec<_>>(), [big, old, none]);
        assert_eq!(next_previews(&s.db(), 1, &[old]).unwrap()[0].id, old);
        // The new clip takes the old one's place, and isn't asked for again.
        // (Not one made from the file it had before it was rotated.)
        let stored = || s.vault().list_objects(ObjectKind::Thumbnail).unwrap().len();
        let before = stored();
        assert!(store_preview_object(&s, old, "ff", "tiny_object_id", b"the clip of the file before").is_err());
        assert_eq!((stored(), made(&s, old).2.as_deref()), (before, Some("t1")));
        assert_eq!(asked(&[old])[0].0, old);
        store_preview_object(&s, old, &file_of(&s, old), "tiny_object_id", b"a sharper clip").unwrap();
        assert_eq!(asked(&[old]).iter().map(|t| t.0).collect::<Vec<_>>(), [none, big]);
        // One that can't be made again keeps the old one.
        s.db().execute("UPDATE media SET tiny_object_id = 't3' WHERE id = ?", [old]).unwrap();
        assert_eq!(asked(&[old])[0].0, old, "an older build made a clip");
        no_new_clip(&s.db(), old).unwrap();
        no_new_clip(&s.db(), big).unwrap();
        assert_eq!((made(&s, old).2.as_deref(), made(&s, big).2.as_deref()), (Some("t3"), Some("")));
        assert_eq!(asked(&[old, big]).iter().map(|t| t.0).collect::<Vec<_>>(), [none]);
        // The list of new clips keeps only those there are.
        let rows = || s.db().query_row("SELECT COUNT(*) FROM clips_sharp", [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(rows(), 2);
        assert_eq!(tidy_clips(&s).unwrap(), 1);
        assert_eq!(rows(), 1);
    }

    #[test]
    fn old_failures_get_one_more_chance() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path());
        let add = |name: &str, kind: &str, thumb: &str, strip: &str| {
            let id = import::add_bytes(&s, None, name, name.as_bytes()).unwrap();
            s.db()
                .execute("UPDATE media SET kind = ?1, thumb_object_id = ?2, preview_object_id = ?3, tiny_object_id = ?3 WHERE id = ?4", rusqlite::params![kind, thumb, strip, id])
                .unwrap();
            id
        };
        let failed = add("a.mp4", "video", "", "");
        let half = add("b.mp4", "video", "aa", "");
        let fine = add("c.jpg", "image", "bb", "cc");
        let phone = add("d.MOV", "video", "", "");
        let song = add("e.mp3", "audio", "", "");
        assert_eq!(retry_failed_once(&s).unwrap(), Some(2));
        let some = |x: &str| Some(x.to_string());
        assert_eq!(made(&s, failed), (None, None, None));
        assert_eq!(made(&s, half), (some("aa"), None, None));
        assert_eq!(made(&s, fine), (some("bb"), some("cc"), some("cc")));
        assert_eq!(made(&s, phone).0, some(""));
        assert_eq!(made(&s, song).0, some(""), "music never has one");
        // Once: what fails from now on stays so.
        s.db().execute("UPDATE media SET thumb_object_id = '' WHERE id = ?", [failed]).unwrap();
        assert_eq!(retry_failed_once(&s).unwrap(), None);
        assert_eq!(made(&s, failed).0, some(""));
    }

    #[test]
    fn files_not_recorded_are_not_left_behind() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path());
        let id = import::add_bytes(&s, None, "a.png", &[0x89, b'P', b'N', b'G', 1, 2, 3]).unwrap();
        let count = |k: ObjectKind| s.vault().list_objects(k).unwrap().len();
        let (media, thumbs) = (count(ObjectKind::Media), count(ObjectKind::Thumbnail));
        // The library refuses the change (as a full or damaged library would).
        s.db()
            .execute_batch(
                "CREATE TEMP TRIGGER no_insert BEFORE INSERT ON main.media BEGIN SELECT RAISE(ABORT, 'refused'); END; \
                 CREATE TEMP TRIGGER no_update BEFORE UPDATE ON main.media BEGIN SELECT RAISE(ABORT, 'refused'); END;",
            )
            .unwrap();
        assert!(import::add_bytes(&s, None, "b.png", &[0x89, b'P', b'N', b'G', 9, 9]).is_err());
        assert!(store_thumb(&s, id, b"a thumbnail", None, None, None, false).is_err());
        assert!(store_preview_object(&s, id, &file_of(&s, id), "tiny_object_id", b"a clip").is_err());
        assert_eq!((count(ObjectKind::Media), count(ObjectKind::Thumbnail)), (media, thumbs));
    }
}
