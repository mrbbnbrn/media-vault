//! Organising the library: free copies and real copies, merging folders,
//! your own folder order, tag management, notes, "continue watching" and
//! where-should-this-go suggestions for quick sort.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use serde::{Deserialize, Serialize};
use vault_core::{ObjectId, ObjectKind};

use crate::faces;
use crate::library::{self, Item, R};
use crate::session::Session;

use crate::util::{Step, sql_err as e};

/// The columns an item copy takes over (everything except id, object ids,
/// folder, name, the trash and the copy link).
const COPY_COLS: &str = "kind, ext, size, width, height, duration_ms, has_audio, sha256, imported_at, favourite, weight, \
    taken_at, file_mtime, phash, sharpness, phash_state, note, sketch";

fn copy_tags(conn: &Connection, from: i64, to: i64) -> R<()> {
    conn.execute("INSERT OR IGNORE INTO media_tags(media_id, tag_id) SELECT ?2, tag_id FROM media_tags WHERE media_id = ?1", params![from, to])
        .map_err(e)?;
    Ok(())
}

/// The folder something is put in exists and isn't in the trash.
fn still_there(conn: &Connection, folder: Option<i64>) -> R<()> {
    match folder {
        Some(f) if !library::folder_exists(conn, f)? => Err("The target folder no longer exists.".into()),
        _ => Ok(()),
    }
}

// ---- free copies ---------------------------------------------------------------------------

/// The original an item belongs to (itself if it is one).
fn original_of(conn: &Connection, id: i64) -> R<i64> {
    let c: Option<i64> = conn
        .query_row("SELECT copy_of FROM media WHERE id = ?", [id], |r| r.get(0))
        .optional()
        .map_err(e)?
        .ok_or("That item no longer exists.")?;
    Ok(c.unwrap_or(id))
}

/// "Free copy to…": new items in `folder` that share the stored files of
/// `ids` (no extra space). Returns the new ids.
pub fn free_copy(conn: &Connection, ids: &[i64], folder: Option<i64>) -> R<Vec<i64>> {
    still_there(conn, folder)?;
    let tx = Step::begin(conn).map_err(e)?;
    let mut out = Vec::new();
    for &id in ids {
        let orig = original_of(&tx, id)?;
        tx.execute(
            &format!(
                "INSERT INTO media(object_id, thumb_object_id, preview_object_id, tiny_object_id, folder_id, original_name, copy_of, faces_state, faces_model, {COPY_COLS}) \
                 SELECT object_id, thumb_object_id, preview_object_id, tiny_object_id, ?2, original_name, ?3, faces_state, faces_model, {COPY_COLS} FROM media WHERE id = ?1"
            ),
            params![id, folder, orig],
        )
        .map_err(e)?;
        let new_id = tx.last_insert_rowid();
        copy_tags(&tx, id, new_id)?;
        // What the app already found out about the picture applies to the copy too.
        crate::faces::copy_faces(&tx, id, new_id)?;
        out.push(new_id);
    }
    tx.commit().map_err(e)?;
    Ok(out)
}

/// The other items sharing this item's stored file (original first).
pub fn copies_of(conn: &Connection, id: i64) -> R<Vec<Item>> {
    let obj: String = conn.query_row("SELECT object_id FROM media WHERE id = ?", [id], |r| r.get(0)).map_err(e)?;
    let ids: Vec<i64> = conn
        .prepare("SELECT id FROM media WHERE object_id = ? AND id <> ? AND deleted_at IS NULL ORDER BY copy_of IS NOT NULL, id")
        .map_err(e)?
        .query_map(params![obj, id], |r| r.get(0))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    ids.into_iter().map(|i| library::get_item(conn, i)).collect()
}

/// Free copies (not in the trash) of these originals: (original, its copies).
pub fn free_copies_of(conn: &Connection, originals: &[i64]) -> R<Vec<(i64, Vec<Item>)>> {
    let (list, args) = library::id_list(originals);
    let found: Vec<(i64, i64)> = conn
        .prepare(&format!("SELECT copy_of, id FROM media WHERE copy_of IN ({list}) AND deleted_at IS NULL ORDER BY id"))
        .map_err(e)?
        .query_map(params_from_iter(args), |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    let mut copies: HashMap<i64, Vec<Item>> = HashMap::new();
    for (o, id) in found {
        copies.entry(o).or_default().push(library::get_item(conn, id)?);
    }
    // In the order asked, each original once.
    Ok(originals.iter().filter_map(|o| copies.remove(o).map(|c| (*o, c))).collect())
}

/// Links before a promotion, so it can be undone.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Links {
    pub items: Vec<(i64, Option<i64>)>,
}

/// Make the free copy `new` the original of `old`'s file: the other free
/// copies point at it, and `old` becomes a free copy of it (so if it comes
/// back from the trash there is still just one original).
pub fn promote(conn: &Connection, old: i64, new: i64) -> R<Links> {
    let obj: String = conn.query_row("SELECT object_id FROM media WHERE id = ?", [old], |r| r.get(0)).map_err(e)?;
    let before: Vec<(i64, Option<i64>)> = conn
        .prepare("SELECT id, copy_of FROM media WHERE object_id = ?")
        .map_err(e)?
        .query_map([&obj], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    if !before.iter().any(|(i, _)| *i == new) {
        return Err("That isn't a copy of this item.".into());
    }
    let tx = Step::begin(conn).map_err(e)?;
    tx.execute("UPDATE media SET copy_of = ?1 WHERE object_id = ?2 AND id <> ?1", params![new, obj]).map_err(e)?;
    tx.execute("UPDATE media SET copy_of = NULL WHERE id = ?", [new]).map_err(e)?;
    tx.commit().map_err(e)?;
    Ok(Links { items: before })
}

pub fn restore_links(conn: &Connection, links: &Links) -> R<()> {
    let tx = Step::begin(conn).map_err(e)?;
    for (id, c) in &links.items {
        tx.execute("UPDATE media SET copy_of = ? WHERE id = ?", params![c, id]).map_err(e)?;
    }
    tx.commit().map_err(e)?;
    Ok(())
}

// ---- real copies (Ctrl+C / Ctrl+V) ------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Copied {
    pub items: Vec<i64>,
    pub folders: Vec<i64>,
    /// It stopped part way: why. What was copied until then stays (and can be undone).
    pub error: Option<String>,
    /// Stopped with the Stop button (the same goes for what was copied until then).
    pub cancelled: bool,
}

/// "copy-progress"
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CopyProgress {
    /// Items, and the bytes of their files.
    pub done: usize,
    pub total: usize,
    pub bytes: u64,
    pub total_bytes: u64,
}

/// A copy at work: how far it is, and whether it has to stop.
struct Copying<'a> {
    s: &'a Session,
    cancel: &'a AtomicBool,
    now: CopyProgress,
    tell: &'a mut dyn FnMut(&CopyProgress),
}

impl Copying<'_> {
    fn go_on(&self) -> Result<(), String> {
        if self.s.is_closed() {
            Err("The vault was locked.".into())
        } else if self.cancel.load(Ordering::SeqCst) {
            Err("stopped".into())
        } else {
            Ok(())
        }
    }

    fn copied(&mut self) {
        self.now.done += 1;
        (self.tell)(&self.now);
    }
}

/// Counts what is read of the file being copied, and ends it soon after Stop or a lock.
struct Counted<'c, 'a, T>(&'c mut Copying<'a>, T);

impl<T: Read> Read for Counted<'_, '_, T> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.go_on().map_err(std::io::Error::other)?;
        let n = self.1.read(buf)?;
        self.0.now.bytes += n as u64;
        (self.0.tell)(&self.0.now);
        Ok(n)
    }
}

/// Re-encrypt a stored file as a new, independent one.
fn duplicate_object(s: &Session, kind: ObjectKind, hex: &str, counted: Option<&mut Copying>) -> Result<String, String> {
    let id = ObjectId::from_hex(hex).map_err(|x| x.to_string())?;
    let reader = s.vault().open_object(kind, &id).map_err(|x| x.to_string())?;
    let made = match counted {
        Some(c) => s.vault().add_object(kind, Counted(c, reader)),
        None => s.vault().add_object(kind, reader),
    };
    Ok(made.map_err(|x| x.to_string())?.0.to_hex())
}

fn copy_one(work: &mut Copying, id: i64, folder: Option<i64>) -> Result<i64, String> {
    let s = work.s;
    work.go_on()?;
    let (obj, thumb, preview, tiny): (String, Option<String>, Option<String>, Option<String>) = {
        let db = s.db();
        still_there(&db, folder)?;
        db.query_row("SELECT object_id, thumb_object_id, preview_object_id, tiny_object_id FROM media WHERE id = ?", [id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .map_err(e)?
    };
    // (Stopped in the middle of a file: what was written of it goes again.)
    let new_obj = duplicate_object(s, ObjectKind::Media, &obj, Some(&mut *work)).map_err(|x| work.go_on().err().unwrap_or(x))?;
    let dup = |o: Option<String>| -> Option<String> {
        match o.as_deref() {
            Some("") => Some(String::new()),
            Some(x) => duplicate_object(s, ObjectKind::Thumbnail, x, None).ok(),
            None => None,
        }
    };
    let new_thumb = dup(thumb);
    let new_preview = dup(preview);
    let new_tiny = dup(tiny.clone());
    let made = (|| -> R<i64> {
        let db = s.db();
        // (It may have been deleted while the file was being copied.)
        still_there(&db, folder)?;
        let tx = Step::begin(&db).map_err(e)?;
        tx.execute(
            &format!(
                "INSERT INTO media(object_id, thumb_object_id, preview_object_id, tiny_object_id, folder_id, original_name, faces_state, faces_model, {COPY_COLS}) \
                 SELECT ?2, ?3, ?4, ?6, ?5, original_name, faces_state, faces_model, {COPY_COLS} FROM media WHERE id = ?1"
            ),
            params![id, new_obj, new_thumb, new_preview, folder, new_tiny],
        )
        .map_err(e)?;
        let new_id = tx.last_insert_rowid();
        // (A copy of a preview clip of the new kind is one too: cmd_media.rs `OLD_CLIP`.)
        tx.execute(
            "INSERT OR IGNORE INTO clips_sharp(object_id) SELECT ?1 WHERE ?1 > '' AND EXISTS(SELECT 1 FROM clips_sharp WHERE object_id = ?2)",
            params![new_tiny, tiny],
        )
        .map_err(e)?;
        copy_tags(&tx, id, new_id)?;
        crate::faces::copy_faces(&tx, id, new_id)?;
        tx.commit().map_err(e)?;
        Ok(new_id)
    })();
    if made.is_err() {
        // Not recorded: the new stored files aren't left behind.
        let v = s.vault();
        let thumbs = [&new_thumb, &new_preview, &new_tiny].into_iter().flatten().map(|x| (ObjectKind::Thumbnail, x));
        for (kind, x) in thumbs.chain([(ObjectKind::Media, &new_obj)]) {
            if let Ok(x) = ObjectId::from_hex(x) {
                let _ = v.delete_object(kind, &x);
            }
        }
    } else {
        work.copied();
    }
    made
}

/// Real copies of items and folders (with everything inside) into `target`.
/// Folder names that are taken get " (2)". Undo = trash what was made. If it
/// stops part way, what was made until then is returned with the reason.
pub fn copy_into(
    s: &Session,
    ids: &[i64],
    folders: &[i64],
    target: Option<i64>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&CopyProgress),
) -> Result<Copied, String> {
    // Refuse copying a folder into itself.
    if let Some(t) = target {
        let inside = library::descendants(&s.db(), folders)?;
        if inside.contains(&t) {
            return Err("A folder can't be copied into itself.".into());
        }
    }
    let (total, bytes) = {
        let db = s.db();
        still_there(&db, target)?;
        let count = |sql: &str, ids: &[i64]| -> R<(i64, i64)> {
            let (list, args) = library::id_list(ids);
            db.query_row(&format!("SELECT COUNT(*), IFNULL(SUM(size), 0) FROM media WHERE {sql} IN ({list})"), params_from_iter(args), |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(e)
        };
        let (_, own) = count("id", ids)?;
        let (inside, below) = count("deleted_at IS NULL AND folder_id", &library::descendants(&db, folders)?)?;
        (ids.len() + inside as usize, (own + below).max(0) as u64)
    };
    // Not enough room: said before anything is copied.
    if let Some(free) = crate::diskspace::free_bytes(s.vault().root())
        && free < bytes.saturating_add(64 << 20)
    {
        return Err(format!(
            "There isn't enough free space on the vault's drive to copy this: it needs about {}, and {} is free. “Copy to…” in the right-click menu makes copies that take no space.",
            crate::diskspace::size_text(bytes),
            crate::diskspace::size_text(free)
        ));
    }
    let mut out = Copied::default();
    let mut work = Copying { s, cancel, now: CopyProgress { done: 0, total, bytes: 0, total_bytes: bytes }, tell: progress };
    (work.tell)(&work.now);
    let all = (|| -> Result<(), String> {
        for &id in ids {
            out.items.push(copy_one(&mut work, id, target)?);
        }
        for &f in folders {
            work.go_on()?;
            copy_folder(&mut work, f, target, Some(&mut out.folders))?;
        }
        Ok(())
    })();
    if !out.items.is_empty() || !out.folders.is_empty() {
        s.mark_dirty();
    }
    match all {
        Err(_) if cancel.load(Ordering::SeqCst) && !s.is_closed() => {
            out.cancelled = true;
            Ok(out)
        }
        Err(why) if out.items.is_empty() && out.folders.is_empty() => Err(why),
        Err(why) => {
            out.error = Some(if crate::diskspace::is_full_error(&why) { "The vault's drive is full.".into() } else { why });
            Ok(out)
        }
        Ok(()) => Ok(out),
    }
}

/// `made`: the copy of a chosen folder itself is noted there (what is inside goes with it).
fn copy_folder(work: &mut Copying, f: i64, parent: Option<i64>, made: Option<&mut Vec<i64>>) -> Result<(), String> {
    let s = work.s;
    let (name, color, emoji): (String, Option<String>, Option<String>) = s
        .db()
        .query_row("SELECT name, color, emoji FROM folders WHERE id = ?", [f], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .map_err(e)?;
    let new_f = {
        let db = s.db();
        let free = library::numbered_name(&db, parent, &name)?;
        let id = library::create_folder(&db, parent, &free)?;
        db.execute("UPDATE folders SET color = ?, emoji = ? WHERE id = ?", params![color, emoji, id]).map_err(e)?;
        db.execute("INSERT OR IGNORE INTO folder_tags(folder_id, tag_id) SELECT ?2, tag_id FROM folder_tags WHERE folder_id = ?1", params![f, id])
            .map_err(e)?;
        id
    };
    if let Some(made) = made {
        made.push(new_f);
    }
    let (items, kids): (Vec<i64>, Vec<i64>) = {
        let db = s.db();
        let items = db
            .prepare("SELECT id FROM media WHERE folder_id = ? AND deleted_at IS NULL ORDER BY id")
            .map_err(e)?
            .query_map([f], |r| r.get(0))
            .map_err(e)?
            .collect::<rusqlite::Result<_>>()
            .map_err(e)?;
        let kids = db
            .prepare("SELECT id FROM folders WHERE parent_id = ? AND deleted_at IS NULL ORDER BY sort_order, name COLLATE NOCASE")
            .map_err(e)?
            .query_map([f], |r| r.get(0))
            .map_err(e)?
            .collect::<rusqlite::Result<_>>()
            .map_err(e)?;
        (items, kids)
    };
    let mut copied = Vec::with_capacity(items.len());
    for id in items {
        copied.push((id, copy_one(work, id, Some(new_f))?));
    }
    // The copy keeps the banner (its own copy of the picture when that was copied too).
    crate::banner::copy(&s.db(), f, new_f, &copied)?;
    for k in kids {
        work.go_on()?;
        copy_folder(work, k, Some(new_f), None)?;
    }
    Ok(())
}

// ---- merging folders ------------------------------------------------------------------------

fn child_named(conn: &Connection, parent: i64, name: &str) -> R<Option<i64>> {
    library::find_child(conn, Some(parent), name)
}

/// Where each item of the merged folders ends up, keyed by destination folder.
fn plan_dest(conn: &Connection, src: i64, dst: i64, out: &mut HashMap<i64, Vec<i64>>) -> R<()> {
    let items: Vec<i64> = conn
        .prepare("SELECT id FROM media WHERE folder_id = ? AND deleted_at IS NULL")
        .map_err(e)?
        .query_map([src], |r| r.get(0))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    out.entry(dst).or_default().extend(items);
    let kids: Vec<(i64, String)> = conn
        .prepare("SELECT id, name FROM folders WHERE parent_id = ? AND deleted_at IS NULL")
        .map_err(e)?
        .query_map([src], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    for (k, name) in kids {
        // A same-named folder in the destination merges; the others move as they are.
        match child_named(conn, dst, &name)? {
            Some(d) if d != k => plan_dest(conn, k, d, out)?,
            _ => {}
        }
    }
    Ok(())
}

fn check_merge(conn: &Connection, target: i64, sources: &[i64]) -> R<()> {
    if sources.is_empty() {
        return Err("Choose at least one other folder to merge.".into());
    }
    let below_target = library::descendants(conn, &[target])?;
    let below_sources = library::descendants(conn, sources)?;
    if sources.iter().any(|s| *s == target || below_target.contains(s)) || below_sources.contains(&target) {
        return Err("A folder can't be merged with a folder inside it.".into());
    }
    Ok(())
}

/// Groups of identical files (same content) that would end up in the same
/// folder after merging, best first. Empty = nothing to ask.
pub fn merge_plan(conn: &Connection, target: i64, sources: &[i64]) -> R<Vec<Vec<Item>>> {
    check_merge(conn, target, sources)?;
    let mut dest: HashMap<i64, Vec<i64>> = HashMap::new();
    // What's already in the target (and its subfolders) counts too.
    for f in library::descendants(conn, &[target])? {
        let items: Vec<i64> = conn
            .prepare("SELECT id FROM media WHERE folder_id = ? AND deleted_at IS NULL")
            .map_err(e)?
            .query_map([f], |r| r.get(0))
            .map_err(e)?
            .collect::<rusqlite::Result<_>>()
            .map_err(e)?;
        dest.entry(f).or_default().extend(items);
    }
    for &s in sources {
        plan_dest(conn, s, target, &mut dest)?;
    }
    let mut groups = Vec::new();
    for (_, ids) in dest {
        let mut by_sha: HashMap<String, Vec<i64>> = HashMap::new();
        for id in ids {
            let sha: String = conn.query_row("SELECT sha256 FROM media WHERE id = ?", [id], |r| r.get(0)).map_err(e)?;
            by_sha.entry(sha).or_default().push(id);
        }
        for (_, g) in by_sha {
            let mut g: Vec<i64> = g.into_iter().collect::<HashSet<_>>().into_iter().collect();
            if g.len() > 1 {
                g.sort();
                let mut items = g.into_iter().map(|i| library::get_item(conn, i)).collect::<R<Vec<_>>>()?;
                crate::similar::rank_best(conn, &mut items)?;
                groups.push(items);
            }
        }
    }
    groups.sort_by(|a, b| b.len().cmp(&a.len()).then(a[0].id.cmp(&b[0].id)));
    Ok(groups)
}

/// Everything a merge changed, so it can be undone.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Merged {
    pub items: Vec<(i64, Option<i64>)>,
    pub folders: Vec<(i64, Option<i64>)>,
    /// Emptied folders that went to the trash.
    pub emptied: Vec<i64>,
    /// Identical files you chose to trash.
    pub trashed: Vec<i64>,
    /// Person folders that were joined (their faces and answers).
    #[serde(default)]
    pub people: Vec<crate::faces::PeopleMerge>,
    /// Person folders left where they are, empty: the target isn't a person,
    /// and their names on faces would have been lost with them.
    #[serde(default)]
    pub kept_people: Vec<i64>,
    /// Tags (item or subfolder, tag) that came from a merged-away folder and were written onto what moved.
    #[serde(default)]
    pub item_tags: Vec<(i64, i64)>,
    #[serde(default)]
    pub folder_tags: Vec<(i64, i64)>,
    /// Folders left out of the river and picks (leftout.rs) because one that was merged into them was.
    #[serde(default)]
    pub left_out: Vec<i64>,
}

fn is_person(conn: &Connection, folder: i64) -> R<bool> {
    conn.query_row("SELECT person FROM folders WHERE id = ?", [folder], |r| r.get::<_, i64>(0)).map(|p| p != 0).map_err(e)
}

/// The tags of these folders themselves.
fn own_folder_tags(conn: &Connection, folder: i64) -> R<Vec<i64>> {
    conn.prepare("SELECT tag_id FROM folder_tags WHERE folder_id = ? ORDER BY tag_id")
        .map_err(e)?
        .query_map([folder], |r| r.get(0))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)
}

/// The tags everything in this folder has through it and the folders it is in.
fn tags_given_by(conn: &Connection, folder: i64) -> R<HashSet<i64>> {
    let mut out = HashSet::new();
    let mut seen = HashSet::new();
    let mut at = Some(folder);
    while let Some(f) = at.filter(|f| seen.insert(*f)) {
        out.extend(own_folder_tags(conn, f)?);
        at = conn.query_row("SELECT parent_id FROM folders WHERE id = ?", [f], |r| r.get(0)).optional().map_err(e)?.flatten();
    }
    Ok(out)
}

/// `carried`: tags of merged-away folders further up, which everything in
/// `src` had through them. `make_person`: `dst` may become a person folder.
fn merge_into(conn: &Connection, src: i64, dst: i64, carried: &[i64], make_person: bool, m: &mut Merged) -> R<()> {
    // The folder's tags go with it: what moves gets those its new place doesn't give it.
    let mut tags = own_folder_tags(conn, src)?;
    tags.extend(carried.iter().filter(|t| !tags.contains(t)).copied().collect::<Vec<_>>());
    let given = tags_given_by(conn, dst)?;
    let extra: Vec<i64> = tags.iter().copied().filter(|t| !given.contains(t)).collect();
    // Left out of the river and picks: what was in it must not come up again now.
    if crate::leftout::chosen(conn)?.contains(&src) && !crate::leftout::hidden(conn, &[])?.contains(&dst) {
        crate::leftout::set(conn, &[dst], true)?;
        m.left_out.push(dst);
    }
    // Who its faces are goes to the target (and "not them" answers with it).
    let mut stays = false;
    if is_person(conn, src)? {
        if make_person || is_person(conn, dst)? {
            m.people.push(crate::faces::join_people(conn, dst, src)?);
        } else {
            stays = true;
        }
    }
    let items: Vec<i64> = conn
        .prepare("SELECT id FROM media WHERE folder_id = ? AND deleted_at IS NULL")
        .map_err(e)?
        .query_map([src], |r| r.get(0))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    for id in items {
        conn.execute("UPDATE media SET folder_id = ? WHERE id = ?", params![dst, id]).map_err(e)?;
        m.items.push((id, Some(src)));
        for &t in &extra {
            if conn.execute("INSERT OR IGNORE INTO media_tags(media_id, tag_id) VALUES (?, ?)", [id, t]).map_err(e)? > 0 {
                m.item_tags.push((id, t));
            }
        }
    }
    let kids: Vec<(i64, String)> = conn
        .prepare("SELECT id, name FROM folders WHERE parent_id = ? AND deleted_at IS NULL")
        .map_err(e)?
        .query_map([src], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    for (k, name) in kids {
        match child_named(conn, dst, &name)? {
            Some(d) if d != k => merge_into(conn, k, d, &tags, true, m)?,
            _ => {
                conn.execute("UPDATE folders SET parent_id = ? WHERE id = ?", params![dst, k]).map_err(e)?;
                m.folders.push((k, Some(src)));
                for &t in &extra {
                    if conn.execute("INSERT OR IGNORE INTO folder_tags(folder_id, tag_id) VALUES (?, ?)", [k, t]).map_err(e)? > 0 {
                        m.folder_tags.push((k, t));
                    }
                }
            }
        }
    }
    if stays {
        m.kept_people.push(src);
        return Ok(());
    }
    library::trash_folder(conn, src)?;
    m.emptied.push(src);
    Ok(())
}

/// Merge `sources` into `target`; same-named subfolders merge too. `trash`
/// = identical files you chose not to keep.
pub fn merge(conn: &Connection, target: i64, sources: &[i64], trash: &[i64]) -> R<Merged> {
    check_merge(conn, target, sources)?;
    // (Not one transaction: the trash helpers use their own.)
    let mut m = Merged::default();
    // One person merged into an ordinary folder: that folder is the person
    // now. Several different ones: the folder can't be all of them.
    let mut persons = 0;
    for &s in sources {
        persons += is_person(conn, s)? as usize;
    }
    for &s in sources {
        merge_into(conn, s, target, &[], persons == 1, &mut m)?;
    }
    if !trash.is_empty() {
        library::trash_items(conn, trash)?;
        m.trashed = trash.to_vec();
    }
    Ok(m)
}

pub fn unmerge(conn: &Connection, m: &Merged) -> R<()> {
    let tx = conn;
    for f in m.emptied.iter().rev() {
        library::restore_folder(tx, *f)?;
    }
    for (f, p) in &m.folders {
        tx.execute("UPDATE folders SET parent_id = ? WHERE id = ?", params![p, f]).map_err(e)?;
    }
    for (i, f) in &m.items {
        tx.execute("UPDATE media SET folder_id = ? WHERE id = ?", params![f, i]).map_err(e)?;
    }
    if !m.trashed.is_empty() {
        library::restore_items(tx, &m.trashed)?;
    }
    for (i, t) in &m.item_tags {
        tx.execute("DELETE FROM media_tags WHERE media_id = ? AND tag_id = ?", [i, t]).map_err(e)?;
    }
    for (f, t) in &m.folder_tags {
        tx.execute("DELETE FROM folder_tags WHERE folder_id = ? AND tag_id = ?", [f, t]).map_err(e)?;
    }
    crate::leftout::set(tx, &m.left_out, false)?;
    for p in m.people.iter().rev() {
        crate::faces::split_people(tx, p)?;
    }
    Ok(())
}

// ---- your own folder order -----------------------------------------------------------------

/// Put these folders (siblings) in this order; returns the old order values.
pub fn set_order(conn: &Connection, ids: &[i64]) -> R<Vec<(i64, i64)>> {
    let tx = Step::begin(conn).map_err(e)?;
    let mut before = Vec::new();
    for (k, id) in ids.iter().enumerate() {
        let old: i64 = tx.query_row("SELECT sort_order FROM folders WHERE id = ?", [id], |r| r.get(0)).map_err(e)?;
        before.push((*id, old));
        tx.execute("UPDATE folders SET sort_order = ? WHERE id = ?", params![k as i64 + 1, id]).map_err(e)?;
    }
    tx.commit().map_err(e)?;
    Ok(before)
}

pub fn restore_order(conn: &Connection, before: &[(i64, i64)]) -> R<()> {
    for (id, o) in before {
        conn.execute("UPDATE folders SET sort_order = ? WHERE id = ?", params![o, id]).map_err(e)?;
    }
    Ok(())
}

// ---- tags -----------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagInfo {
    pub name: String,
    pub color: Option<String>,
    pub items: i64,
    pub folders: i64,
}

pub fn tag_list(conn: &Connection) -> R<Vec<TagInfo>> {
    conn.prepare(
        "SELECT t.name, t.color, (SELECT COUNT(*) FROM media_tags mt JOIN media m ON m.id = mt.media_id WHERE mt.tag_id = t.id AND m.deleted_at IS NULL), \
         (SELECT COUNT(*) FROM folder_tags ft JOIN folders f ON f.id = ft.folder_id WHERE ft.tag_id = t.id AND f.deleted_at IS NULL) \
         FROM tags t ORDER BY t.name COLLATE NOCASE",
    )
    .map_err(e)?
    .query_map([], |r| Ok(TagInfo { name: r.get(0)?, color: r.get(1)?, items: r.get(2)?, folders: r.get(3)? }))
    .map_err(e)?
    .collect::<rusqlite::Result<_>>()
    .map_err(e)
}

/// Who had a tag, so deleting or merging it can be undone.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagUse {
    pub name: String,
    pub color: Option<String>,
    pub items: Vec<i64>,
    pub folders: Vec<i64>,
    /// After merging it into another tag: who had that one already (undoing leaves it on them).
    #[serde(default)]
    pub both_items: Vec<i64>,
    #[serde(default)]
    pub both_folders: Vec<i64>,
}

fn tag_use(conn: &Connection, name: &str) -> R<Option<(i64, TagUse)>> {
    let Some((id, real, color)) = conn
        .query_row("SELECT id, name, color FROM tags WHERE name = ? COLLATE NOCASE", [name], |r| Ok((r.get::<_, i64>(0)?, r.get(1)?, r.get(2)?)))
        .optional()
        .map_err(e)?
    else {
        return Ok(None);
    };
    let ids = |sql: &str| -> R<Vec<i64>> {
        conn.prepare(sql).map_err(e)?.query_map([id], |r| r.get(0)).map_err(e)?.collect::<rusqlite::Result<_>>().map_err(e)
    };
    Ok(Some((
        id,
        TagUse {
            name: real,
            color,
            items: ids("SELECT media_id FROM media_tags WHERE tag_id = ?")?,
            folders: ids("SELECT folder_id FROM folder_tags WHERE tag_id = ?")?,
            ..Default::default()
        },
    )))
}

/// Rename a tag; if the new name exists, the two are merged.
pub fn rename_tag(conn: &Connection, old: &str, new: &str) -> R<TagUse> {
    let new = new.trim().trim_start_matches('#').trim();
    if new.is_empty() {
        return Err("Give the tag a name.".into());
    }
    let (id, mut before) = tag_use(conn, old)?.ok_or("That tag doesn't exist any more.")?;
    let tx = Step::begin(conn).map_err(e)?;
    let other: Option<i64> = tx
        .query_row("SELECT id FROM tags WHERE name = ? COLLATE NOCASE AND id <> ?", params![new, id], |r| r.get(0))
        .optional()
        .map_err(e)?;
    if let Some(o) = other {
        let both = |sql: &str| -> R<Vec<i64>> {
            tx.prepare(sql).map_err(e)?.query_map([id, o], |r| r.get(0)).map_err(e)?.collect::<rusqlite::Result<_>>().map_err(e)
        };
        before.both_items = both("SELECT media_id FROM media_tags WHERE tag_id = ?1 INTERSECT SELECT media_id FROM media_tags WHERE tag_id = ?2")?;
        before.both_folders = both("SELECT folder_id FROM folder_tags WHERE tag_id = ?1 INTERSECT SELECT folder_id FROM folder_tags WHERE tag_id = ?2")?;
        tx.execute("INSERT OR IGNORE INTO media_tags(media_id, tag_id) SELECT media_id, ?2 FROM media_tags WHERE tag_id = ?1", params![id, o]).map_err(e)?;
        tx.execute("INSERT OR IGNORE INTO folder_tags(folder_id, tag_id) SELECT folder_id, ?2 FROM folder_tags WHERE tag_id = ?1", params![id, o]).map_err(e)?;
        tx.execute("DELETE FROM media_tags WHERE tag_id = ?", [id]).map_err(e)?;
        tx.execute("DELETE FROM folder_tags WHERE tag_id = ?", [id]).map_err(e)?;
        tx.execute("DELETE FROM tags WHERE id = ?", [id]).map_err(e)?;
    } else {
        tx.execute("UPDATE tags SET name = ? WHERE id = ?", params![new, id]).map_err(e)?;
    }
    tx.commit().map_err(e)?;
    Ok(before)
}

pub fn delete_tag(conn: &Connection, name: &str) -> R<TagUse> {
    let (id, before) = tag_use(conn, name)?.ok_or("That tag doesn't exist any more.")?;
    let tx = Step::begin(conn).map_err(e)?;
    tx.execute("DELETE FROM media_tags WHERE tag_id = ?", [id]).map_err(e)?;
    tx.execute("DELETE FROM folder_tags WHERE tag_id = ?", [id]).map_err(e)?;
    tx.execute("DELETE FROM tags WHERE id = ?", [id]).map_err(e)?;
    tx.commit().map_err(e)?;
    Ok(before)
}

/// Undo a delete or rename: the tag (with its colour) is back on exactly
/// what had it. `current` = its name now (after a rename), if any.
pub fn restore_tag(conn: &Connection, u: &TagUse, current: Option<&str>) -> R<()> {
    let tx = Step::begin(conn).map_err(e)?;
    if let Some(c) = current
        && let Some((cid, now)) = tag_use(&tx, c)?
    {
        // Take the tag off what only got it through the rename/merge.
        let had = |all: &[i64], both: &[i64]| -> HashSet<i64> { all.iter().copied().collect::<HashSet<_>>().difference(&both.iter().copied().collect()).copied().collect() };
        let (items, folders) = (had(&u.items, &u.both_items), had(&u.folders, &u.both_folders));
        for i in now.items.iter().filter(|i| items.contains(i)) {
            tx.execute("DELETE FROM media_tags WHERE media_id = ? AND tag_id = ?", params![i, cid]).map_err(e)?;
        }
        for f in now.folders.iter().filter(|f| folders.contains(f)) {
            tx.execute("DELETE FROM folder_tags WHERE folder_id = ? AND tag_id = ?", params![f, cid]).map_err(e)?;
        }
        let left: i64 = tx
            .query_row("SELECT (SELECT COUNT(*) FROM media_tags WHERE tag_id = ?1) + (SELECT COUNT(*) FROM folder_tags WHERE tag_id = ?1)", [cid], |r| r.get(0))
            .map_err(e)?;
        if left == 0 {
            tx.execute("DELETE FROM tags WHERE id = ?", [cid]).map_err(e)?;
        }
    }
    tx.execute("INSERT OR IGNORE INTO tags(name) VALUES (?)", [&u.name]).map_err(e)?;
    let id: i64 = tx.query_row("SELECT id FROM tags WHERE name = ? COLLATE NOCASE", [&u.name], |r| r.get(0)).map_err(e)?;
    tx.execute("UPDATE tags SET name = ?, color = ? WHERE id = ?", params![u.name, u.color, id]).map_err(e)?;
    for i in &u.items {
        tx.execute("INSERT OR IGNORE INTO media_tags(media_id, tag_id) VALUES (?, ?)", params![i, id]).map_err(e)?;
    }
    for f in &u.folders {
        tx.execute("INSERT OR IGNORE INTO folder_tags(folder_id, tag_id) VALUES (?, ?)", params![f, id]).map_err(e)?;
    }
    tx.commit().map_err(e)?;
    Ok(())
}

pub fn set_tag_color(conn: &Connection, name: &str, color: Option<&str>) -> R<Option<String>> {
    let c = color.filter(|c| c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|x| x.is_ascii_hexdigit()));
    let old: Option<String> = conn
        .query_row("SELECT color FROM tags WHERE name = ? COLLATE NOCASE", [name], |r| r.get(0))
        .optional()
        .map_err(e)?
        .flatten();
    conn.execute("UPDATE tags SET color = ? WHERE name = ? COLLATE NOCASE", params![c, name]).map_err(e)?;
    Ok(old)
}

// ---- notes ----------------------------------------------------------------------------------

/// Set a note on an item or folder; returns the old one (for undo).
pub fn set_note(conn: &Connection, folder: bool, id: i64, note: Option<&str>) -> R<Option<String>> {
    let table = if folder { "folders" } else { "media" };
    let note = note.map(str::trim).filter(|n| !n.is_empty());
    if note.is_some_and(|n| n.chars().count() > 5000) {
        return Err("That note is too long (5,000 characters at most).".into());
    }
    let old: Option<String> = conn
        .query_row(&format!("SELECT note FROM {table} WHERE id = ?"), [id], |r| r.get(0))
        .map_err(e)?;
    conn.execute(&format!("UPDATE {table} SET note = ? WHERE id = ?"), params![note, id]).map_err(e)?;
    Ok(old)
}

pub fn folder_note(conn: &Connection, id: i64) -> R<Option<String>> {
    conn.query_row("SELECT note FROM folders WHERE id = ?", [id], |r| r.get(0)).map_err(e)
}

// ---- continue watching ---------------------------------------------------------------------

pub fn continue_watching(conn: &Connection) -> R<Vec<Item>> {
    let ids: Vec<i64> = conn
        .prepare("SELECT id FROM media WHERE resume_ms IS NOT NULL AND deleted_at IS NULL ORDER BY IFNULL(last_viewed_at, 0) DESC LIMIT 200")
        .map_err(e)?
        .query_map([], |r| r.get(0))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    ids.into_iter().map(|i| library::get_item(conn, i)).collect()
}

// ---- quick sort suggestions ----------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    pub folder: i64,
    /// "face" (a person recognised).
    pub reason: String,
    pub score: f32,
}

/// Where this item probably belongs: person folders of recognised faces.
/// Best first.
pub fn suggest(conn: &Connection, item: i64) -> R<Vec<Suggestion>> {
    let here: Option<i64> = conn.query_row("SELECT folder_id FROM media WHERE id = ?", [item], |r| r.get(0)).map_err(e)?;
    let mut out: Vec<Suggestion> = Vec::new();
    // Faces: people recognised in it, else the person its faces are most like.
    for (p, score) in faces::person_matches(conn, item)? {
        out.push(Suggestion { folder: p, reason: "face".into(), score });
    }
    let mut seen = HashSet::new();
    out.retain(|s| Some(s.folder) != here && seen.insert(s.folder));
    out.truncate(4);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vault_core::db;

    fn add(c: &Connection, name: &str, folder: Option<i64>, obj: &str, sha: &str) -> i64 {
        c.execute(
            "INSERT INTO media(object_id, folder_id, kind, original_name, ext, size, sha256, imported_at, thumb_object_id) \
             VALUES (?1, ?2, 'image', ?3, 'jpg', 1, ?4, 0, 't')",
            params![obj, folder, name, sha],
        )
        .unwrap();
        c.last_insert_rowid()
    }

    #[test]
    fn free_copies_share_and_promote() {
        let c = db::create_empty().unwrap();
        let f = library::create_folder(&c, None, "F").unwrap();
        let a = add(&c, "a.jpg", None, "o1", "s1");
        library::tag_items(&c, &[a], &["sun".into()]).unwrap();
        let copies = free_copy(&c, &[a, a], Some(f)).unwrap();
        assert_eq!(copies.len(), 2);
        let it = library::get_item(&c, copies[0]).unwrap();
        assert_eq!((it.copy_of, it.linked, it.folder_id), (Some(a), true, Some(f)));
        assert!(library::get_item(&c, a).unwrap().linked);
        assert_eq!(library::item_tags(&c, copies[0]).unwrap().own, vec!["sun".to_string()]);
        // A free copy of a free copy points at the original.
        let c3 = free_copy(&c, &[copies[0]], None).unwrap()[0];
        assert_eq!(library::get_item(&c, c3).unwrap().copy_of, Some(a));
        assert_eq!(free_copies_of(&c, &[a]).unwrap()[0].1.len(), 3);
        // Deleting a free copy for good never frees the shared file.
        library::trash_items(&c, &[copies[1]]).unwrap();
        let o = library::delete_forever(&c, &[copies[1]]).unwrap();
        assert!(o.media.is_empty() && o.thumbs.is_empty());
        // Promote: copies[0] becomes the original; a becomes its copy.
        let links = promote(&c, a, copies[0]).unwrap();
        assert_eq!(library::get_item(&c, copies[0]).unwrap().copy_of, None);
        assert_eq!(library::get_item(&c, a).unwrap().copy_of, Some(copies[0]));
        assert_eq!(library::get_item(&c, c3).unwrap().copy_of, Some(copies[0]));
        restore_links(&c, &links).unwrap();
        assert_eq!(library::get_item(&c, copies[0]).unwrap().copy_of, Some(a));
        // Only when the last one goes is the file freed.
        library::trash_items(&c, &[a, copies[0], c3]).unwrap();
        let o = library::delete_forever(&c, &[a, copies[0], c3]).unwrap();
        assert_eq!(o.media, vec!["o1".to_string()]);
    }

    #[test]
    fn what_was_left_out_stays_left_out_when_its_folder_is_merged() {
        let c = vault_core::db::create_empty().unwrap();
        let f = |name: &str, parent| library::create_folder(&c, parent, name).unwrap();
        let (a, b, both) = (f("A", None), f("B", None), f("C", None));
        crate::leftout::set(&c, &[a], true).unwrap();
        let m = merge(&c, b, &[a], &[]).unwrap();
        assert!(crate::leftout::hidden(&c, &[]).unwrap().contains(&b));
        assert_eq!(m.left_out, [b]);
        unmerge(&c, &m).unwrap();
        assert_eq!(crate::leftout::hidden(&c, &[]).unwrap(), [a]);
        // One that was left out already stays so after an undo.
        crate::leftout::set(&c, &[both], true).unwrap();
        let m = merge(&c, both, &[a], &[]).unwrap();
        assert!(m.left_out.is_empty());
        unmerge(&c, &m).unwrap();
        assert_eq!(crate::leftout::hidden(&c, &[]).unwrap(), [a, both]);
    }

    #[test]
    fn merge_asks_about_identical_files_and_undoes() {
        let c = db::create_empty().unwrap();
        let t = library::create_folder(&c, None, "Trips").unwrap();
        let s = library::create_folder(&c, None, "Trips old").unwrap();
        let t_rome = library::create_folder(&c, Some(t), "Rome").unwrap();
        let s_rome = library::create_folder(&c, Some(s), "Rome").unwrap();
        let s_paris = library::create_folder(&c, Some(s), "Paris").unwrap();
        let a = add(&c, "a.jpg", Some(t_rome), "o1", "same");
        let b = add(&c, "b.jpg", Some(s_rome), "o2", "same");
        let x = add(&c, "x.jpg", Some(s), "o3", "x");
        let plan = merge_plan(&c, t, &[s]).unwrap();
        assert_eq!(plan.len(), 1);
        assert_eq!(plan[0].len(), 2);
        assert!(merge_plan(&c, t_rome, &[t]).is_err(), "not into its own subfolder");
        let m = merge(&c, t, &[s], &[b]).unwrap();
        assert_eq!(library::get_item(&c, x).unwrap().folder_id, Some(t));
        assert!(library::get_item(&c, b).unwrap().deleted_at.is_some());
        let paris = library::all_folders(&c).unwrap().into_iter().find(|f| f.id == s_paris).unwrap();
        assert_eq!(paris.parent_id, Some(t));
        assert!(!library::all_folders(&c).unwrap().iter().any(|f| f.id == s));
        unmerge(&c, &m).unwrap();
        assert_eq!(library::get_item(&c, x).unwrap().folder_id, Some(s));
        assert_eq!(library::get_item(&c, b).unwrap().folder_id, Some(s_rome));
        assert!(library::get_item(&c, b).unwrap().deleted_at.is_none());
        assert_eq!(library::get_item(&c, a).unwrap().folder_id, Some(t_rome));
        let all = library::all_folders(&c).unwrap();
        assert_eq!(all.iter().find(|f| f.id == s_paris).unwrap().parent_id, Some(s));
    }

    fn face(c: &Connection, media: i64, person: Option<i64>) -> i64 {
        c.execute(
            "INSERT INTO faces(media_id, x, y, w, h, score, descriptor, model, person_id, px, sharp, turn) VALUES (?1, 0.1, 0.1, 0.2, 0.2, 0.9, x'00', 1, ?2, 120, 40, 7)",
            params![media, person],
        )
        .unwrap();
        c.last_insert_rowid()
    }

    /// Everything a merge may touch, to compare before and after an undo.
    fn everything(c: &Connection) -> Vec<String> {
        let mut out = Vec::new();
        for sql in [
            "SELECT 'item ' || id || ' in ' || IFNULL(folder_id, 'top') || ' ' || (deleted_at IS NOT NULL) FROM media ORDER BY id",
            "SELECT 'folder ' || id || ' in ' || IFNULL(parent_id, 'top') || ' person ' || person || ' gone ' || (deleted_at IS NOT NULL) FROM folders ORDER BY id",
            "SELECT 'face ' || id || ' is ' || IFNULL(person_id, 'nobody') FROM faces ORDER BY id",
            "SELECT 'not ' || face_id || ' ' || folder_id FROM face_rejects ORDER BY 1",
            "SELECT 'two ' || a || ' ' || b FROM face_not_same ORDER BY 1",
            "SELECT 'tagged ' || media_id || ' ' || tag_id FROM media_tags ORDER BY 1",
            "SELECT 'folder tagged ' || folder_id || ' ' || tag_id FROM folder_tags ORDER BY 1",
        ] {
            let mut st = c.prepare(sql).unwrap();
            out.extend(st.query_map([], |r| r.get::<_, String>(0)).unwrap().map(|x| x.unwrap()));
        }
        out
    }

    fn person_of(c: &Connection, face: i64) -> Option<i64> {
        c.query_row("SELECT person_id FROM faces WHERE id = ?", [face], |r| r.get(0)).unwrap()
    }

    #[test]
    fn merging_person_folders_keeps_who_is_who() {
        let c = db::create_empty().unwrap();
        let person = |name: &str| {
            let f = library::create_folder(&c, None, name).unwrap();
            crate::faces::set_person(&c, f, true).unwrap();
            f
        };
        let (a, a2, carl) = (person("Anna"), person("Anna 2"), person("Carl"));
        let inside = add(&c, "1.jpg", Some(a2), "o1", "s1");
        let elsewhere = add(&c, "2.jpg", None, "o2", "s2");
        let (f1, f2, f3) = (face(&c, inside, Some(a2)), face(&c, elsewhere, Some(a2)), face(&c, elsewhere, None));
        crate::faces::reject(&c, &[f3], a2).unwrap();
        crate::faces::not_same(&c, a2, carl).unwrap();
        assert_eq!(crate::faces::named_elsewhere(&c, &[a2]).unwrap(), 1);
        let before = everything(&c);
        let m = merge(&c, a, &[a2], &[]).unwrap();
        assert_eq!((person_of(&c, f1), person_of(&c, f2), person_of(&c, f3)), (Some(a), Some(a), None));
        let left: i64 = c.query_row("SELECT (SELECT COUNT(*) FROM face_rejects WHERE folder_id = ?1) + (SELECT COUNT(*) FROM face_not_same WHERE a = ?1 OR b = ?1)", [a2], |r| r.get(0)).unwrap();
        assert_eq!(left, 0, "nothing is left on the folder that goes");
        // Emptying the trash takes no name away now.
        c.execute_batch("SAVEPOINT gone").unwrap();
        c.execute("DELETE FROM folders WHERE id = ?", [a2]).unwrap();
        assert_eq!(person_of(&c, f2), Some(a));
        c.execute_batch("ROLLBACK TO gone; RELEASE gone").unwrap();
        // Undo (as the window sends it back): exactly as before.
        let m: Merged = serde_json::from_str(&serde_json::to_string(&m).unwrap()).unwrap();
        unmerge(&c, &m).unwrap();
        assert_eq!(everything(&c), before);
        // What an older window kept for undo still reads.
        let old: Merged = serde_json::from_str(r#"{"items":[],"folders":[],"emptied":[],"trashed":[]}"#).unwrap();
        assert!(old.people.is_empty());
    }

    #[test]
    fn people_merged_into_an_ordinary_folder() {
        let c = db::create_empty().unwrap();
        let plain = library::create_folder(&c, None, "Family").unwrap();
        let person = |name: &str| {
            let f = library::create_folder(&c, None, name).unwrap();
            crate::faces::set_person(&c, f, true).unwrap();
            let m = add(&c, "p.jpg", Some(f), &format!("o{f}"), &format!("s{f}"));
            (f, face(&c, m, Some(f)), m)
        };
        let (anna, bea) = (person("Anna"), person("Bea"));
        let before = everything(&c);
        // Two different people: the folder can't be both, so theirs stay (empty) and the names with them.
        let m = merge(&c, plain, &[anna.0, bea.0], &[]).unwrap();
        assert_eq!((m.kept_people.clone(), m.emptied.len(), m.people.len()), (vec![anna.0, bea.0], 0, 0));
        assert_eq!((person_of(&c, anna.1), person_of(&c, bea.1)), (Some(anna.0), Some(bea.0)));
        assert_eq!(library::get_item(&c, anna.2).unwrap().folder_id, Some(plain));
        assert!(library::all_folders(&c).unwrap().iter().any(|f| f.id == anna.0));
        unmerge(&c, &m).unwrap();
        assert_eq!(everything(&c), before);
        // One person: the folder is that person from now on.
        let m = merge(&c, plain, &[anna.0], &[]).unwrap();
        assert_eq!(person_of(&c, anna.1), Some(plain));
        assert!(is_person(&c, plain).unwrap() && !is_person(&c, anna.0).unwrap());
        unmerge(&c, &m).unwrap();
        assert_eq!(everything(&c), before);
    }

    #[test]
    fn a_merged_folders_tags_stay_on_what_moved() {
        let c = db::create_empty().unwrap();
        let t = library::create_folder(&c, None, "Trips").unwrap();
        let t_rome = library::create_folder(&c, Some(t), "Rome").unwrap();
        let s = library::create_folder(&c, None, "Old").unwrap();
        let s_rome = library::create_folder(&c, Some(s), "Rome").unwrap();
        let s_paris = library::create_folder(&c, Some(s), "Paris").unwrap();
        library::tag_folder(&c, t, &["travel".into()]).unwrap();
        library::tag_folder(&c, s, &["travel".into(), "2019".into()]).unwrap();
        library::tag_folder(&c, s_rome, &["sun".into()]).unwrap();
        let (x, r, p) = (add(&c, "x.jpg", Some(s), "o1", "1"), add(&c, "r.jpg", Some(s_rome), "o2", "2"), add(&c, "p.jpg", Some(s_paris), "o3", "3"));
        library::tag_items(&c, &[x], &["2019".into()]).unwrap();
        let all = |id: i64| -> Vec<String> {
            let t = library::item_tags(&c, id).unwrap();
            let mut v: Vec<String> = t.own.iter().cloned().chain(t.inherited.iter().map(|i| i.0.clone())).collect();
            v.sort();
            v.dedup();
            v
        };
        let tags_before = [all(x), all(r), all(p)];
        assert_eq!(tags_before[1], vec!["2019", "sun", "travel"]);
        let before = everything(&c);
        let m = merge(&c, t, &[s], &[]).unwrap();
        assert_eq!(library::get_item(&c, r).unwrap().folder_id, Some(t_rome));
        assert_eq!([all(x), all(r), all(p)], tags_before, "each item has the tags it had");
        assert_eq!(library::item_tags(&c, p).unwrap().own.len(), 0, "Paris moved whole: its folder has the tag, not every item");
        unmerge(&c, &m).unwrap();
        assert_eq!(everything(&c), before);
    }

    #[test]
    fn copies_keep_the_faces_found_in_them() {
        let c = db::create_empty().unwrap();
        let anna = library::create_folder(&c, None, "Anna").unwrap();
        crate::faces::set_person(&c, anna, true).unwrap();
        let a = add(&c, "a.jpg", None, "o1", "s1");
        c.execute("UPDATE media SET faces_state = 1, faces_model = 1 WHERE id = ?", [a]).unwrap();
        let (named, other) = (face(&c, a, Some(anna)), face(&c, a, None));
        crate::faces::reject(&c, &[other], anna).unwrap();
        let copy = free_copy(&c, &[a], None).unwrap()[0];
        let look = |media: i64| -> Vec<(Option<i64>, f64, f64, f64, i64)> {
            c.prepare("SELECT person_id, px, sharp, turn, (SELECT COUNT(*) FROM face_rejects r WHERE r.face_id = f.id) FROM faces f WHERE media_id = ? ORDER BY id")
                .unwrap()
                .query_map([media], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        assert_eq!(look(copy), vec![(Some(anna), 120.0, 40.0, 7.0, 0), (None, 120.0, 40.0, 7.0, 1)]);
        assert_eq!(look(a), look(copy));
        assert_eq!(c.query_row("SELECT faces_state FROM media WHERE id = ?", [copy], |r| r.get::<_, i64>(0)).unwrap(), 1);
        let _ = named;
    }

    #[test]
    fn a_merge_and_its_undo_work_as_one_step() {
        use crate::util::whole;
        // (A person's folder too: the parts of a merge must not start a transaction of their own.)
        let c = db::create_empty().unwrap();
        let a = library::create_folder(&c, None, "A").unwrap();
        let b = library::create_folder(&c, None, "B").unwrap();
        faces::set_person(&c, a, true).unwrap();
        faces::set_person(&c, b, true).unwrap();
        for (p, name) in [(a, "Trips"), (b, "Trips"), (b, "Home")] {
            let f = library::create_folder(&c, Some(p), name).unwrap();
            add(&c, &format!("{name}{p}"), Some(f), &format!("o{p}{name}"), "x");
        }
        add(&c, "b1", Some(b), "ob", "y");
        let state = || -> Vec<(i64, Option<i64>, bool)> {
            c.prepare("SELECT id, folder_id, deleted_at IS NOT NULL FROM media UNION ALL SELECT -id, parent_id, deleted_at IS NOT NULL FROM folders ORDER BY 1")
                .unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        let before = state();
        let m = whole(&c, |c| merge(c, a, &[b], &[])).unwrap();
        assert_ne!(state(), before);
        assert!(library::all_folders(&c).unwrap().iter().all(|f| f.id != b));
        whole(&c, |c| unmerge(c, &m)).unwrap();
        assert_eq!(state(), before);
    }

    #[test]
    fn nothing_is_put_in_a_deleted_folder_and_a_copy_can_stop_part_way() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = crate::session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        let mk = |name: &str, n: usize| crate::import::add_bytes(&s, None, name, &vec![n as u8; n]).unwrap();
        let go = AtomicBool::new(false);
        let ids: Vec<i64> = (1..=3).map(|k| mk(&format!("{k}.jpg"), 1000 * k)).collect();
        let files = || s.vault().list_objects(ObjectKind::Media).unwrap().len();
        let gone = library::create_folder(&s.db(), None, "Gone").unwrap();
        library::trash_folder(&s.db(), gone).unwrap();
        assert!(free_copy(&s.db(), &ids, Some(gone)).is_err());
        assert!(copy_into(&s, &ids, &[], Some(gone), &go, &mut |_| {}).is_err());
        assert_eq!(files(), 3);
        // The folder goes while files are copied into it: what was made stays in
        // the list (for undo), and the file that couldn't be recorded is removed.
        let into = library::create_folder(&s.db(), None, "Into").unwrap();
        let mut there = true;
        let out = copy_into(&s, &ids, &[], Some(into), &go, &mut |p| {
            if p.done == 2 && std::mem::take(&mut there) {
                library::trash_folder(&s.db(), into).unwrap();
            }
        })
        .unwrap();
        assert_eq!((out.items.len(), out.folders.len(), files()), (2, 0, 5));
        assert!(out.error.is_some());
        // Not enough room: refused before anything is copied.
        {
            let _turn = crate::diskspace::TEST_TURN.lock().unwrap_or_else(|e| e.into_inner());
            crate::diskspace::set_test_free(s.vault().root(), Some(1 << 20));
            let r = copy_into(&s, &ids, &[], None, &go, &mut |_| {});
            crate::diskspace::set_test_free(s.vault().root(), None);
            assert!(r.unwrap_err().contains("free space"));
        }
        // A whole folder, with the folder inside it.
        let top = library::create_folder(&s.db(), None, "Top").unwrap();
        let inner = library::create_folder(&s.db(), Some(top), "Inner").unwrap();
        crate::import::add_bytes(&s, Some(inner), "i.jpg", b"i").unwrap();
        // Stop in the middle of the second file: the first copy stays (for Ctrl+Z), nothing is left of the second.
        let before = files();
        let stop = AtomicBool::new(false);
        let mut last = (0, 0, 0);
        let out = copy_into(&s, &ids, &[], None, &stop, &mut |p| {
            last = (p.done, p.bytes, p.total_bytes);
            if p.done == 1 && p.bytes > 1000 {
                stop.store(true, Ordering::SeqCst);
            }
        })
        .unwrap();
        assert_eq!((out.items.len(), out.error, out.cancelled), (1, None, true));
        assert_eq!((last, files()), ((1, 3000, 6000), before + 1));
        // (The next one isn't stopped by that.)
        let out = copy_into(&s, &[], &[top], None, &go, &mut |_| {}).unwrap();
        assert_eq!((out.folders.len(), out.error), (1, None));
        assert!(library::find_child(&s.db(), Some(out.folders[0]), "Inner").unwrap().is_some());
        let name: String = s.db().query_row("SELECT name FROM folders WHERE id = ?", [out.folders[0]], |r| r.get(0)).unwrap();
        assert_eq!(name, "Top (2)");
    }

    #[test]
    fn tags_rename_merge_delete_and_restore() {
        let c = db::create_empty().unwrap();
        let a = add(&c, "a.jpg", None, "o1", "1");
        let b = add(&c, "b.jpg", None, "o2", "2");
        library::tag_items(&c, &[a], &["beach".into()]).unwrap();
        library::tag_items(&c, &[b], &["sea".into()]).unwrap();
        set_tag_color(&c, "beach", Some("#ff0000")).unwrap();
        let before = rename_tag(&c, "beach", "Sea").unwrap();
        let list = tag_list(&c).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].items, 2);
        restore_tag(&c, &before, Some("Sea")).unwrap();
        let list = tag_list(&c).unwrap();
        assert_eq!(list.iter().map(|t| (t.name.as_str(), t.items)).collect::<Vec<_>>(), vec![("beach", 1), ("sea", 1)]);
        assert_eq!(list[0].color.as_deref(), Some("#ff0000"));
        // Things that had both keep the other one.
        library::tag_items(&c, &[a, b], &["beach".into(), "sea".into()]).unwrap();
        library::untag_items(&c, &[b], "beach").unwrap();
        let f = library::create_folder(&c, None, "F").unwrap();
        library::tag_folder(&c, f, &["beach".into(), "sea".into()]).unwrap();
        let before = rename_tag(&c, "beach", "sea").unwrap();
        assert_eq!((&before.both_items, &before.both_folders), (&vec![a], &vec![f]));
        restore_tag(&c, &before, Some("sea")).unwrap();
        let list = tag_list(&c).unwrap();
        assert_eq!(list.iter().map(|t| (t.name.as_str(), t.items, t.folders)).collect::<Vec<_>>(), vec![("beach", 1, 1), ("sea", 2, 1)]);
        let gone = delete_tag(&c, "sea").unwrap();
        assert_eq!(tag_list(&c).unwrap().len(), 1);
        restore_tag(&c, &gone, None).unwrap();
        assert_eq!(tag_list(&c).unwrap().len(), 2);
    }

    #[test]
    fn notes_order_and_continue_watching() {
        let c = db::create_empty().unwrap();
        let a = add(&c, "a.jpg", None, "o1", "1");
        assert_eq!(set_note(&c, false, a, Some(" sunset at the pier ")).unwrap(), None);
        let found = library::query_items(&c, &library::ItemFilter { names: vec!["PIER".into()], ..Default::default() }).unwrap();
        assert_eq!(found.len(), 1);
        let x = library::create_folder(&c, None, "X").unwrap();
        let y = library::create_folder(&c, None, "Y").unwrap();
        let before = set_order(&c, &[y, x]).unwrap();
        let names: Vec<String> = library::all_folders(&c).unwrap().into_iter().map(|f| f.name).collect();
        assert_eq!(names, vec!["Y", "X"]);
        restore_order(&c, &before).unwrap();
        c.execute("UPDATE media SET resume_ms = 5000 WHERE id = ?", [a]).unwrap();
        assert_eq!(continue_watching(&c).unwrap().len(), 1);
    }
}
