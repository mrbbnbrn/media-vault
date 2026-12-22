//! The vault side of a transfer: what to offer, how to answer an offer, and
//! putting a received item into the library (§9–§11 of the protocol).
//! No sockets here; `conn.rs` drives these.

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::mvtp::{Answer, AnswerOne, Mark, Offer, OfferFolder, OfferItem, ans};
use crate::import::ext_of;
use crate::library::now_secs;

/// Kinds this vault stores from a phone.
pub const KINDS: &[&str] = &["image", "gif", "video"];

// ---- names (§10, r2) --------------------------------------------------------

fn clean_text(s: &str, bad: &[char]) -> String {
    s.chars()
        .filter(|c| !c.is_control() && !bad.contains(c))
        .collect::<String>()
        .trim()
        .to_string()
}

fn cut_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// A received folder name: trimmed, no control characters, max 120 characters.
/// Characters Windows doesn't allow in file names are left out too, because
/// exports use folder names.
pub fn clean_folder_name(name: &str) -> String {
    let n = clean_text(name, &['\\', '/', ':', '*', '?', '"', '<', '>', '|']);
    let n = cut_chars(&n, 120).trim().to_string();
    if n.is_empty() { "Folder".into() } else { n }
}

/// A received item name: trimmed, no control characters or slashes, max 200
/// characters keeping the extension, empty → "file" (r2).
pub fn clean_item_name(name: &str) -> String {
    let n = clean_text(name, &['\\', '/', ':', '*', '?', '"', '<', '>', '|']);
    if n.is_empty() || n == "." {
        return "file".into();
    }
    if n.chars().count() <= 200 {
        return n;
    }
    match n.rfind('.') {
        Some(dot) if n.len() - dot <= 12 && dot > 0 => {
            let ext = &n[dot..];
            let stem = cut_chars(&n[..dot], 200 - ext.chars().count());
            format!("{}{ext}", stem.trim_end())
        }
        _ => cut_chars(&n, 200),
    }
}

pub fn mime_of(ext: &str) -> &'static str {
    match ext {
        "jpg" | "jpeg" | "jpe" | "jfif" => "image/jpeg",
        "png" => "image/png",
        "apng" => "image/apng",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "heic" => "image/heic",
        "heif" | "hif" => "image/heif",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "3gp" => "video/3gpp",
        "avi" => "video/x-msvideo",
        "pdf" => "application/pdf",
        "txt" | "md" | "log" | "srt" | "vtt" | "nfo" | "ini" => "text/plain",
        "csv" => "text/csv",
        "json" => "application/json",
        "xml" => "application/xml",
        _ => "application/octet-stream",
    }
}

// ---- sending: what to offer --------------------------------------------------

/// One item to send: its library row and what goes in the offer.
pub struct Outgoing {
    pub media_id: i64,
    pub object_id: String,
    pub item: OfferItem,
}

/// Everything the user picked, ready to offer: the folder tree and items.
pub struct Outbox {
    pub folders: Vec<OfferFolder>,
    pub items: Vec<Outgoing>,
    /// Items left out: the phone's vault takes only [`PHONE_KINDS`].
    pub skipped: usize,
    /// Left out: the other half of an original and its viewable copy (`playable::doubles`).
    pub doubles: usize,
}

/// What the phone's hidden vault takes; anything else (music, other files,
/// text, PDFs) stays on the PC. Not a protocol change: it is only offered less.
pub const PHONE_KINDS: &[&str] = &["image", "gif", "video"];

/// What the window says about items left out of a send.
pub fn skipped_text(n: usize) -> String {
    let what = if n == 1 { "1 file was".to_string() } else { format!("{n} files were") };
    format!("{what} skipped: the phone's vault takes only pictures, GIFs and videos.")
}

/// Nothing in what was picked can go to the phone: why.
pub fn nothing_to_send(skipped: usize) -> String {
    if skipped > 0 {
        format!("Nothing was sent. {}", skipped_text(skipped))
    } else {
        "There's nothing to send in what you picked.".into()
    }
}

/// Items in these folders and all folders under them (not in the trash).
fn items_under(conn: &Connection, folders: &[i64]) -> Result<Vec<i64>, String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut todo: Vec<i64> = folders.to_vec();
    while let Some(f) = todo.pop() {
        if !seen.insert(f) {
            continue;
        }
        let mut st = conn
            .prepare_cached("SELECT id FROM folders WHERE parent_id = ? AND deleted_at IS NULL")
            .map_err(|e| e.to_string())?;
        todo.extend(st.query_map([f], |r| r.get::<_, i64>(0)).map_err(|e| e.to_string())?.flatten());
        let mut st = conn
            .prepare_cached("SELECT id FROM media WHERE folder_id = ? AND deleted_at IS NULL ORDER BY id")
            .map_err(|e| e.to_string())?;
        out.extend(st.query_map([f], |r| r.get::<_, i64>(0)).map_err(|e| e.to_string())?.flatten());
    }
    Ok(out)
}

fn own_tags(conn: &Connection, sql: &str, id: i64) -> Vec<String> {
    conn.prepare_cached(sql)
        .and_then(|mut st| st.query_map([id], |r| r.get::<_, String>(0)).map(|r| r.flatten().collect()))
        .unwrap_or_default()
}

/// Build what to offer for these items and folders (folders count with
/// everything under them). Items are numbered from `first_ref`, staying
/// below [`super::mvtp::PC_REF_LIMIT`].
pub fn outbox(conn: &Connection, media: &[i64], folders: &[i64], first_ref: u32) -> Result<Outbox, String> {
    let first_ref = if first_ref == 0 || first_ref >= super::mvtp::PC_REF_LIMIT { 1 } else { first_ref };
    let mut ids: Vec<i64> = Vec::new();
    let mut seen = HashSet::new();
    for id in media.iter().copied().chain(items_under(conn, folders)?) {
        if seen.insert(id) {
            ids.push(id);
        }
    }
    let twice: HashSet<i64> = super::playable::doubles(conn, &ids).map_err(|e| e.to_string())?.into_iter().collect();
    ids.retain(|id| !twice.contains(id));
    let mut out_folders: Vec<OfferFolder> = Vec::new();
    // Library folder id → offer number.
    let mut fno: HashMap<i64, i64> = HashMap::new();
    let mut items = Vec::new();
    let mut skipped = 0;
    let mut next_ref = first_ref;
    for id in ids {
        type Row = (String, Option<i64>, String, String, i64, Option<i64>, Option<i64>, Option<i64>, String, Option<i64>, bool);
        let row: Option<Row> = conn
            .query_row(
                // The date the app itself shows (library.rs): a screenshot or a download has none inside.
                "SELECT object_id, folder_id, kind, original_name, size, width, height, duration_ms, sha256, \
                 COALESCE(NULLIF(taken_at, 0), NULLIF(file_mtime, 0), imported_at), favourite \
                 FROM media WHERE id = ? AND deleted_at IS NULL",
                [id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                        r.get(9)?,
                        r.get::<_, i64>(10)? != 0,
                    ))
                },
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let Some((object_id, folder, kind, name, size, w, h, dur, sha, taken, fav)) = row else { continue };
        if !PHONE_KINDS.contains(&kind.as_str()) {
            // Before its folders are numbered: a folder of only these isn't offered at all.
            skipped += 1;
            continue;
        }
        // The folder path, from the top down; each folder numbered once.
        let mut path = Vec::new();
        let mut cur = folder;
        while let Some(f) = cur {
            if fno.contains_key(&f) {
                break;
            }
            let (name, parent): (String, Option<i64>) = conn
                .query_row("SELECT name, parent_id FROM folders WHERE id = ?", [f], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(|e| e.to_string())?;
            path.push((f, name));
            cur = parent;
        }
        for (f, name) in path.into_iter().rev() {
            let parent: Option<i64> = conn
                .query_row("SELECT parent_id FROM folders WHERE id = ?", [f], |r| r.get(0))
                .map_err(|e| e.to_string())?;
            let n = out_folders.len() as i64;
            out_folders.push(OfferFolder {
                f: n,
                parent: parent.and_then(|p| fno.get(&p).copied()).unwrap_or(-1),
                name,
                tags: own_tags(
                    conn,
                    "SELECT t.name FROM folder_tags ft JOIN tags t ON t.id = ft.tag_id WHERE ft.folder_id = ? ORDER BY t.name",
                    f,
                ),
            });
            fno.insert(f, n);
        }
        let ext = ext_of(&name);
        let marks = if kind == "video" {
            conn.prepare_cached("SELECT position_ms, note FROM bookmarks WHERE media_id = ? ORDER BY position_ms")
                .and_then(|mut st| {
                    st.query_map([id], |r| Ok(Mark { ms: r.get(0)?, note: r.get(1)? })).map(|r| r.flatten().collect())
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        items.push(Outgoing {
            media_id: id,
            object_id,
            item: OfferItem {
                i: next_ref,
                sha256: sha.to_ascii_lowercase(),
                name,
                size: size.max(0) as u64,
                kind,
                mime: mime_of(&ext).into(),
                w: w.unwrap_or(0),
                h: h.unwrap_or(0),
                dur_ms: dur.unwrap_or(0),
                // Seconds in the library.
                taken: taken.filter(|t| *t > 0).map(|t| t * 1000),
                fav,
                tags: own_tags(
                    conn,
                    "SELECT t.name FROM media_tags mt JOIN tags t ON t.id = mt.tag_id WHERE mt.media_id = ? ORDER BY t.name",
                    id,
                ),
                marks,
                folder: folder.and_then(|f| fno.get(&f).copied()).unwrap_or(-1),
            },
        });
        next_ref = super::mvtp::next_pc_ref(next_ref);
    }
    Ok(Outbox { folders: out_folders, items, skipped, doubles: twice.len() })
}

// ---- receiving: answering an offer --------------------------------------------

/// Answer an offer: want / have / cant (a kind this vault doesn't take) /
/// nospace (§9.2). "have" only when the same file is already in the folder the
/// item would land in, or was already wanted for that folder in this offer
/// (r2 note 2026-11-25): a copy in another folder doesn't count.
pub fn answer(conn: &Connection, offer: &Offer, free: Option<u64>) -> Answer {
    let mut budget = free.map(|f| f.saturating_sub(256 << 20));
    let landing = super::store::landing_if_any(conn);
    let mut targets: HashMap<i64, String> = HashMap::new();
    let mut wanted = HashSet::new();
    let answers = offer
        .items
        .iter()
        .map(|it| {
            let a = if !KINDS.contains(&it.kind.as_str()) || !valid_sha(&it.sha256) {
                ans::CANT
            } else {
                let sha = it.sha256.to_ascii_lowercase();
                let t = targets.entry(it.folder).or_insert_with(|| target(conn, landing, offer, it.folder)).clone();
                let key = format!("{t}\0{sha}");
                if wanted.contains(&key) || t.parse::<i64>().is_ok_and(|fid| have_in(conn, fid, &sha)) {
                    ans::HAVE
                } else if budget.is_some_and(|b| b < it.size) {
                    ans::NOSPACE
                } else {
                    if let Some(b) = budget.as_mut() {
                        *b -= it.size;
                    }
                    wanted.insert(key);
                    ans::WANT
                }
            };
            AnswerOne { i: it.i, a: a.into() }
        })
        .collect();
    Answer { offer: offer.offer, answers }
}

/// Where `Tree::folder` would put an item of offer folder `f`, without making
/// anything: the folder's id when it exists already; else the last existing
/// folder's id (or "new") plus the missing names, so items for the same new
/// folder get the same key. A broken tree gives "bad" (its items fail later).
pub fn target(conn: &Connection, landing: Option<i64>, offer: &Offer, f: i64) -> String {
    let mut chain = Vec::new();
    let mut cur = f;
    while cur >= 0 {
        let Some(of) = offer.folders.iter().find(|x| x.f == cur) else { return "bad".into() };
        if chain.len() > 64 {
            return "bad".into();
        }
        chain.push(clean_folder_name(&of.name));
        cur = of.parent;
    }
    chain.reverse();
    let rest = |n: usize| chain[n..].iter().map(|x| format!("\0{}", x.trim().to_ascii_lowercase())).collect::<String>();
    let Some(mut parent) = landing else { return format!("new{}", rest(0)) };
    for (n, name) in chain.iter().enumerate() {
        match crate::library::find_child(conn, Some(parent), name) {
            Ok(Some(id)) => parent = id,
            _ => return format!("{parent}{}", rest(n)),
        }
    }
    parent.to_string()
}

pub fn valid_sha(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The same file (same SHA-256) in folder `folder`, not in the trash?
/// (The library keeps hashes in lowercase hex.)
pub fn have_in(conn: &Connection, folder: i64, sha: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM media WHERE folder_id = ?1 AND sha256 = ?2 AND deleted_at IS NULL LIMIT 1",
        params![folder, sha.to_ascii_lowercase()],
        |_| Ok(()),
    )
    .optional()
    .ok()
    .flatten()
    .is_some()
}

// ---- receiving: tags --------------------------------------------------------------

/// A tag as the phone writes it (VaultModel.normTag there): "_" for spaces,
/// small letters the Turkish way.
fn phone_tag(t: &str) -> String {
    let t = t.trim().trim_start_matches('#').split_whitespace().collect::<Vec<_>>().join("_");
    t.trim_matches('_').replace('İ', "i").replace('I', "ı").to_lowercase()
}

/// Tags that come from the phone, spelled as here: "new_york" is this vault's
/// "New York", when there is one and no "new_york" itself.
fn our_tags(conn: &Connection, tags: &[String]) -> Result<Vec<String>, String> {
    let e = |x: rusqlite::Error| x.to_string();
    let mut all: Option<HashMap<String, String>> = None;
    let mut out = Vec::with_capacity(tags.len());
    for t in tags {
        let known = conn.prepare_cached("SELECT 1 FROM tags WHERE name = ?").and_then(|mut st| st.exists([t.trim()])).map_err(e)?;
        if known {
            out.push(t.clone());
            continue;
        }
        if all.is_none() {
            let mut m = HashMap::new();
            let mut st = conn.prepare_cached("SELECT name FROM tags ORDER BY id").map_err(e)?;
            for name in st.query_map([], |r| r.get::<_, String>(0)).map_err(e)?.flatten() {
                m.entry(phone_tag(&name)).or_insert(name);
            }
            all = Some(m);
        }
        let ours = all.as_ref().and_then(|m| m.get(&phone_tag(t)));
        out.push(ours.unwrap_or(t).clone());
    }
    Ok(out)
}

// ---- receiving: the folder tree ------------------------------------------------

/// Turns an offer's folder numbers into library folders under the landing
/// folder, made only when an item actually arrives there (§10).
#[derive(Default)]
pub struct Tree {
    folders: HashMap<i64, OfferFolder>,
    made: HashMap<i64, i64>,
}

impl Tree {
    pub fn add(&mut self, folders: &[OfferFolder]) {
        for f in folders {
            self.folders.insert(f.f, f.clone());
        }
    }

    /// Where an item of offer folder `f` goes now, under the landing folder as
    /// it is now. Folders deleted while files were still arriving are made
    /// again: nothing that just arrived may land in the trash.
    pub fn place(&mut self, conn: &Connection, f: i64) -> Result<i64, String> {
        let landing = super::store::landing_folder(conn)?;
        if let Ok(id) = self.folder(conn, landing, f)
            && super::store::folder_alive(conn, id)?
        {
            return Ok(id);
        }
        self.made.clear();
        self.folder(conn, landing, f)
    }

    /// The library folder for offer folder `f` (−1 = the landing folder itself).
    fn folder(&mut self, conn: &Connection, landing: i64, f: i64) -> Result<i64, String> {
        if f < 0 {
            return Ok(landing);
        }
        if let Some(id) = self.made.get(&f) {
            return Ok(*id);
        }
        // Walk up to a known one (guarding against loops in a bad offer).
        let mut chain = Vec::new();
        let mut cur = f;
        while cur >= 0 && !self.made.contains_key(&cur) {
            if chain.contains(&cur) || chain.len() > 64 {
                return Err("bad folder tree".into());
            }
            chain.push(cur);
            cur = self.folders.get(&cur).map(|x| x.parent).ok_or("unknown folder")?;
        }
        let mut parent = if cur < 0 { landing } else { self.made[&cur] };
        for k in chain.into_iter().rev() {
            let of = &self.folders[&k];
            let id = crate::library::get_or_create_folder(conn, Some(parent), &clean_folder_name(&of.name))?;
            if !of.tags.is_empty() {
                crate::library::tag_folder(conn, id, &our_tags(conn, &of.tags)?)?;
            }
            self.made.insert(k, id);
            parent = id;
        }
        Ok(parent)
    }
}

/// What belongs to a received file, noted beside the library before the phone hears
/// "stored" (`Vault::note_received`): enough to do `place` and `insert_received` again.
#[derive(Serialize, Deserialize)]
pub struct Note {
    /// The stored file.
    object: String,
    /// When it arrived (seconds since 1970).
    at: i64,
    /// The offer's folders above it.
    folders: Vec<OfferFolder>,
    item: OfferItem,
}

impl Note {
    /// The stored file, and its SHA-256.
    pub fn about(&self) -> (&str, &str) {
        (&self.object, &self.item.sha256)
    }
}

impl Tree {
    pub fn note(&self, object_id: &str, it: &OfferItem) -> Note {
        let mut folders: Vec<OfferFolder> = Vec::new();
        let mut cur = it.folder;
        while let Some(f) = self.folders.get(&cur).filter(|_| folders.len() <= 64) {
            folders.push(f.clone());
            cur = f.parent;
        }
        let at = now_secs();
        let mut item = it.clone();
        // None = when it arrived (as in `insert_received`).
        item.taken = it.taken.filter(|t| *t > 0).or(Some(at * 1000));
        Note { object: object_id.into(), at, folders, item }
    }
}

/// Notes left by a crash or a power cut: files the library doesn't know
/// (`without_item`) get their name, folder, dates and tags. Returns the new items.
pub fn bring_back(conn: &Connection, notes: &[Note], without_item: &mut HashSet<String>) -> Vec<i64> {
    let mut ids = Vec::new();
    for n in notes {
        if !without_item.contains(&n.object) {
            continue; // saved in time, or deleted since
        }
        let put = crate::util::whole(conn, |c| {
            let mut tree = Tree::default();
            tree.add(&n.folders);
            let folder = tree.place(c, n.item.folder)?;
            let id = insert_received(c, folder, &n.object, &n.item, &n.item.sha256.to_ascii_lowercase(), n.item.size)?;
            c.execute("UPDATE media SET imported_at = ? WHERE id = ?", [n.at, id]).map_err(|e| e.to_string())?;
            Ok(id)
        });
        if let Ok(id) = put {
            without_item.remove(&n.object);
            ids.push(id);
        }
    }
    ids
}

/// Record a received, already stored item. Returns the new media id.
pub fn insert_received(
    conn: &Connection,
    folder: i64,
    object_id: &str,
    it: &OfferItem,
    sha_hex: &str,
    size: u64,
) -> Result<i64, String> {
    let name = clean_item_name(&it.name);
    let ext = ext_of(&name);
    let kind = if KINDS.contains(&it.kind.as_str()) { it.kind.as_str() } else { "image" };
    let now = now_secs();
    // ms → s; none = when it arrived (r2).
    let taken = it.taken.filter(|t| *t > 0).map(|t| t / 1000).unwrap_or(now);
    let pos = |v: i64| (v > 0).then_some(v);
    conn.execute(
        "INSERT INTO media(object_id, folder_id, kind, original_name, ext, size, width, height, duration_ms, sha256, imported_at, taken_at, favourite) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![
            object_id,
            folder,
            kind,
            name,
            ext,
            size as i64,
            pos(it.w),
            pos(it.h),
            pos(it.dur_ms),
            sha_hex,
            now,
            taken,
            it.fav as i64
        ],
    )
    .map_err(|e| e.to_string())?;
    let id = conn.last_insert_rowid();
    // A format this app can't show (HEIC, MOV…): background passes leave it
    // alone; a playable copy is made after the batch.
    if super::playable::needs_copy(&ext, kind).is_some() {
        super::playable::mark_unshowable(conn, id).map_err(|e| e.to_string())?;
    }
    if !it.tags.is_empty() {
        crate::library::tag_items(conn, &[id], &our_tags(conn, &it.tags)?)?;
    }
    if kind == "video" {
        for m in it.marks.iter().take(500) {
            if m.ms >= 0 {
                crate::extras::add_bookmark(conn, id, m.ms, &cut_chars(&m.note, 500))?;
            }
        }
    }
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        vault_core::db::create_empty().unwrap()
    }

    fn item(i: u32, sha: &str, kind: &str, folder: i64) -> OfferItem {
        OfferItem {
            i,
            sha256: sha.into(),
            name: format!("f{i}.jpg"),
            size: 10,
            kind: kind.into(),
            mime: String::new(),
            w: 4,
            h: 3,
            dur_ms: 0,
            taken: Some(1_751_371_200_000),
            fav: true,
            tags: vec!["deniz".into()],
            marks: vec![],
            folder,
        }
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(clean_item_name("  a/b\\c\u{7}.jpg "), "abc.jpg");
        assert_eq!(clean_item_name(""), "file");
        let long = format!("{}.heic", "x".repeat(300));
        let c = clean_item_name(&long);
        assert_eq!(c.chars().count(), 200);
        assert!(c.ends_with(".heic"));
        assert_eq!(clean_folder_name("  "), "Folder");
        assert_eq!(clean_folder_name("Tatil: 2026"), "Tatil 2026");
        assert_eq!(clean_folder_name(&"y".repeat(300)).chars().count(), 120);
    }

    #[test]
    fn answers() {
        let c = db();
        let landing = super::super::store::landing_folder(&c).unwrap();
        let sha_have = "aa".repeat(32);
        c.execute(
            "INSERT INTO media(object_id, folder_id, kind, original_name, ext, size, sha256, imported_at) VALUES ('o1',?1,'image','x.jpg','jpg',1,?2,1)",
            params![landing, sha_have],
        )
        .unwrap();
        let offer = Offer {
            offer: 3,
            last: true,
            folders: vec![],
            items: vec![
                item(1, &"bb".repeat(32), "image", -1),
                item(2, &sha_have.to_ascii_uppercase(), "video", -1),
                item(3, &"cc".repeat(32), "pdf", -1),
                item(4, &"bb".repeat(32), "image", -1), // twice in one offer
                item(5, "nothex", "image", -1),
            ],
        };
        let a = answer(&c, &offer, None);
        let got: Vec<&str> = a.answers.iter().map(|x| x.a.as_str()).collect();
        assert_eq!(got, ["want", "have", "cant", "have", "cant"]);
        let small = answer(&c, &offer, Some((256 << 20) + 5));
        assert_eq!(small.answers[0].a, "nospace");
    }

    /// §9.2 r2 note 2026-11-25: "have" only counts the folder the item lands in.
    #[test]
    fn have_only_in_target_folder() {
        let c = db();
        let (a, b, cc) = ("aa".repeat(32), "bb".repeat(32), "cc".repeat(32));
        // Nothing made yet: everything is new.
        let none = Offer { offer: 1, last: true, folders: vec![], items: vec![item(1, &a, "image", -1)] };
        assert_eq!(answer(&c, &none, None).answers[0].a, "want");
        assert!(super::super::store::landing_if_any(&c).is_none(), "answering makes no folder");
        let landing = super::super::store::landing_folder(&c).unwrap();
        let trees = crate::library::get_or_create_folder(&c, Some(landing), "Trees").unwrap();
        let autumn = crate::library::get_or_create_folder(&c, Some(landing), "Autumn").unwrap();
        let put = |obj: &str, folder: i64, sha: &str, deleted: Option<i64>| {
            c.execute(
                "INSERT INTO media(object_id, folder_id, kind, original_name, ext, size, sha256, imported_at, deleted_at) VALUES (?1,?2,'image','x.jpg','jpg',1,?3,1,?4)",
                params![obj, folder, sha, deleted],
            )
            .unwrap();
        };
        put("o1", autumn, &a, None); // a: only in Autumn
        put("o2", trees, &b, None); // b: in Trees
        put("o3", trees, &cc, Some(5)); // c: in Trees, but in the trash
        let f = |f: i64, parent: i64, name: &str| OfferFolder { f, parent, name: name.into(), tags: vec![] };
        let offer = Offer {
            offer: 2,
            last: true,
            folders: vec![f(0, -1, " trees "), f(1, -1, "New one"), f(2, 1, "Deep")],
            items: vec![
                item(1, &a, "image", 0),                 // only elsewhere → sent into Trees
                item(2, &b.to_ascii_uppercase(), "image", 0), // already in Trees
                item(3, &cc, "image", 0),                // only a trashed copy → sent
                item(4, &a, "image", 0),                 // twice for Trees in one offer
                item(5, &a, "image", 1),                 // a new folder → sent
                item(6, &a, "image", 1),                 // twice for that new folder
                item(7, &a, "image", 2),                 // a deeper new folder → sent
                item(8, &a, "image", -1),                // the landing folder holds nothing → sent
            ],
        };
        let got: Vec<String> = answer(&c, &offer, None).answers.into_iter().map(|x| x.a).collect();
        assert_eq!(got, ["want", "have", "want", "have", "want", "have", "want", "want"]);
        // Keys: an existing folder = its id; a missing one = the last existing id + the missing names.
        let l = Some(landing);
        assert_eq!(target(&c, l, &offer, 0), trees.to_string());
        assert_eq!(target(&c, l, &offer, 1), format!("{landing}\0new one"));
        assert_eq!(target(&c, l, &offer, 2), format!("{landing}\0new one\0deep"));
        assert_eq!(target(&c, None, &offer, 0), "new\0trees");
        let looped = Offer { offer: 3, last: true, folders: vec![f(0, 1, "a"), f(1, 0, "b")], items: vec![] };
        assert_eq!(target(&c, l, &looped, 0), "bad");
    }

    #[test]
    fn tree_and_insert() {
        let c = db();
        let landing = super::super::store::landing_folder(&c).unwrap();
        let mut t = Tree::default();
        t.add(&[
            OfferFolder { f: 0, parent: -1, name: "Tatil".into(), tags: vec!["yaz".into()] },
            OfferFolder { f: 1, parent: 0, name: "Bodrum 2026".into(), tags: vec![] },
        ]);
        let f = t.folder(&c, landing, 1).unwrap();
        let mut it = item(7, &"dd".repeat(32), "video", 1);
        it.marks = vec![Mark { ms: 12_000, note: "intro".into() }];
        let id = insert_received(&c, f, "obj", &it, &"dd".repeat(32), 10).unwrap();
        // Path: landing / Tatil / Bodrum 2026, with the folder tag on Tatil.
        let (parent, name): (i64, String) =
            c.query_row("SELECT parent_id, name FROM folders WHERE id = ?", [f], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(name, "Bodrum 2026");
        let (gp, pname): (i64, String) =
            c.query_row("SELECT parent_id, name FROM folders WHERE id = ?", [parent], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((gp, pname.as_str()), (landing, "Tatil"));
        let ftags: i64 = c.query_row("SELECT COUNT(*) FROM folder_tags WHERE folder_id = ?", [parent], |r| r.get(0)).unwrap();
        assert_eq!(ftags, 1);
        let (taken, fav): (i64, i64) =
            c.query_row("SELECT taken_at, favourite FROM media WHERE id = ?", [id], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((taken, fav), (1_751_371_200, 1));
        let marks: i64 = c.query_row("SELECT COUNT(*) FROM bookmarks WHERE media_id = ?", [id], |r| r.get(0)).unwrap();
        assert_eq!(marks, 1);
        // The same folder again is reused, and a bad parent loop is refused.
        assert_eq!(t.folder(&c, landing, 1).unwrap(), f);
        let mut bad = Tree::default();
        bad.add(&[
            OfferFolder { f: 0, parent: 1, name: "a".into(), tags: vec![] },
            OfferFolder { f: 1, parent: 0, name: "b".into(), tags: vec![] },
        ]);
        assert!(bad.folder(&c, landing, 0).is_err());
        // No date: the time it arrived.
        let mut it2 = item(8, &"ee".repeat(32), "image", -1);
        it2.taken = None;
        let id2 = insert_received(&c, landing, "obj2", &it2, &"ee".repeat(32), 10).unwrap();
        let t2: i64 = c.query_row("SELECT taken_at FROM media WHERE id = ?", [id2], |r| r.get(0)).unwrap();
        assert!(t2 > 1_700_000_000);
    }

    /// Deleting folders while files are still arriving: the next ones get them
    /// made again, instead of landing (and later being erased) in the trash.
    #[test]
    fn a_folder_deleted_meanwhile_is_made_again() {
        let c = db();
        let mut t = Tree::default();
        t.add(&[
            OfferFolder { f: 0, parent: -1, name: "Tatil".into(), tags: vec![] },
            OfferFolder { f: 1, parent: 0, name: "Bodrum".into(), tags: vec![] },
            OfferFolder { f: 2, parent: 0, name: "İzmir".into(), tags: vec![] },
        ]);
        let path = |id: i64| -> Vec<(String, bool)> {
            let mut out = Vec::new();
            let mut cur = Some(id);
            while let Some(f) = cur {
                let (name, parent, dead): (String, Option<i64>, bool) = c
                    .query_row("SELECT name, parent_id, deleted_at IS NOT NULL FROM folders WHERE id = ?", [f], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                    })
                    .unwrap();
                out.push((name, dead));
                cur = parent;
            }
            out.reverse();
            out
        };
        let want = |leaf: &str| ["Received from phone", "Tatil", leaf].map(|n| (n.to_string(), false)).to_vec();
        let first = t.place(&c, 1).unwrap();
        assert_eq!(path(first), want("Bodrum"));
        // The folder itself.
        crate::library::trash_folder(&c, first).unwrap();
        let second = t.place(&c, 1).unwrap();
        assert_ne!(second, first);
        assert_eq!(path(second), want("Bodrum"));
        // Its parent, for a folder that wasn't needed yet.
        let tatil: i64 = c.query_row("SELECT parent_id FROM folders WHERE id = ?", [second], |r| r.get(0)).unwrap();
        crate::library::trash_folder(&c, tatil).unwrap();
        assert_eq!(path(t.place(&c, 2).unwrap()), want("İzmir"));
        // Everything, the landing folder included.
        let landing = super::super::store::landing_folder(&c).unwrap();
        crate::library::trash_folder(&c, landing).unwrap();
        assert_eq!(path(t.place(&c, 1).unwrap()), want("Bodrum"));
        // Moved away by you instead: it keeps filling where it is.
        let there = t.place(&c, 2).unwrap();
        c.execute("UPDATE folders SET parent_id = NULL WHERE id = ?", [there]).unwrap();
        assert_eq!(t.place(&c, 2).unwrap(), there);
    }

    /// "New York" goes to the phone, comes back as "new_york", and is still one tag.
    #[test]
    fn a_tag_that_was_on_the_phone_is_still_the_same_one() {
        let c = db();
        let top = crate::library::get_or_create_folder(&c, None, "Trips").unwrap();
        crate::library::tag_folder(&c, top, &["New York".into(), "İstanbul Işık".into(), "deniz".into()]).unwrap();
        let mut tree = Tree::default();
        tree.add(&[OfferFolder { f: 0, parent: -1, name: "Back".into(), tags: vec!["new_york".into()] }]);
        let folder = tree.place(&c, 0).unwrap();
        let mut it = item(1, &"ab".repeat(32), "image", 0);
        it.tags = vec!["istanbul_ışık".into(), "deniz".into(), "brand_new".into()];
        insert_received(&c, folder, "o1", &it, &it.sha256, 10).unwrap();
        let mut all: Vec<String> = c.prepare("SELECT name FROM tags").unwrap().query_map([], |r| r.get(0)).unwrap().flatten().collect();
        all.sort();
        assert_eq!(all, ["New York", "brand_new", "deniz", "İstanbul Işık"]);
        let on: i64 = c.query_row("SELECT COUNT(*) FROM folder_tags WHERE folder_id = ?", [folder], |r| r.get(0)).unwrap();
        assert_eq!(on, 1);
        // One that is there in the phone's spelling as well stays itself.
        crate::library::tag_folder(&c, top, &["new_york".into()]).unwrap();
        assert_eq!(our_tags(&c, &["new_york".into()]).unwrap(), ["new_york"]);
    }

    /// An original and its viewable copy go to the phone once.
    #[test]
    fn an_original_and_its_copy_go_once() {
        let c = db();
        let f = crate::library::get_or_create_folder(&c, None, "Camera").unwrap();
        for (i, (name, kind)) in [("a.heic", "image"), ("a.jpg", "image"), ("b.avi", "video"), ("b.mp4", "video"), ("c.mov", "video"), ("c.mp4", "video")].iter().enumerate() {
            c.execute(
                "INSERT INTO media(object_id, folder_id, kind, original_name, ext, size, sha256, imported_at) VALUES (?1, ?2, ?3, ?4, ?5, 9, '', 7)",
                params![format!("o{i}"), f, kind, name, ext_of(name)],
            )
            .unwrap();
        }
        c.execute_batch("INSERT INTO settings(key, value) VALUES ('playable:1', '2'), ('playable:3', '4'), ('playable:5', '6')").unwrap();
        let names = |media: &[i64], folders: &[i64]| {
            let ob = outbox(&c, media, folders, 1).unwrap();
            (ob.items.iter().map(|o| o.item.name.clone()).collect::<Vec<_>>().join(" "), ob.doubles)
        };
        assert_eq!(names(&[], &[f]), ("a.heic b.mp4 c.mov".into(), 3));
        // Only one of the two was picked, or the other is in the trash: it goes.
        assert_eq!(names(&[2, 3], &[]), ("a.jpg b.avi".into(), 0));
        c.execute("UPDATE media SET deleted_at = 5 WHERE id IN (1, 4)", []).unwrap();
        assert_eq!(names(&[], &[f]), ("a.jpg b.avi c.mov".into(), 1));
    }

    /// A screenshot or a download has no date inside: the phone gets the one the app shows, not "today".
    #[test]
    fn an_item_without_a_camera_date_goes_with_the_date_shown() {
        let c = db();
        for (n, taken, mtime) in [("a", Some(0), Some(500)), ("b", None, Some(600)), ("c", None, None), ("d", Some(40), Some(600))] {
            c.execute(
                "INSERT INTO media(object_id, kind, original_name, ext, size, sha256, imported_at, taken_at, file_mtime) \
                 VALUES (?1, 'image', ?1, 'png', 9, '', 7000, ?2, ?3)",
                params![n, taken, mtime],
            )
            .unwrap();
        }
        let ob = outbox(&c, &[1, 2, 3, 4], &[], 1).unwrap();
        let shown = crate::library::query_items(&c, &crate::library::ItemFilter::default()).unwrap();
        for (o, want) in ob.items.iter().zip([500, 600, 7000, 40]) {
            assert_eq!(o.item.taken, Some(want * 1000), "{}", o.item.name);
            assert_eq!(shown.iter().find(|i| i.id == o.media_id).unwrap().taken_at, want);
        }
    }

    #[test]
    fn outbox_paths_tags_and_marks() {
        let c = db();
        let top = crate::library::get_or_create_folder(&c, None, "Trips").unwrap();
        let sub = crate::library::get_or_create_folder(&c, Some(top), "Bodrum").unwrap();
        crate::library::tag_folder(&c, top, &["summer".into()]).unwrap();
        c.execute(
            "INSERT INTO media(object_id, folder_id, kind, original_name, ext, size, sha256, imported_at, taken_at, favourite) \
             VALUES ('o1', ?1, 'video', 'clip.mp4', 'mp4', 99, ?2, 1, 1700000000, 1)",
            params![sub, "AB".repeat(32)],
        )
        .unwrap();
        let mid = c.last_insert_rowid();
        crate::library::tag_items(&c, &[mid], &["sea".into()]).unwrap();
        crate::extras::add_bookmark(&c, mid, 1500, "here").unwrap();
        // Picking the top folder sends everything under it.
        let ob = outbox(&c, &[], &[top], 10).unwrap();
        assert_eq!(ob.items.len(), 1);
        let it = &ob.items[0].item;
        assert_eq!(it.i, 10);
        assert_eq!(it.sha256, "ab".repeat(32));
        assert_eq!(it.taken, Some(1_700_000_000_000));
        assert_eq!(it.tags, vec!["sea".to_string()]);
        assert_eq!(it.marks, vec![Mark { ms: 1500, note: "here".into() }]);
        assert!(it.fav);
        assert_eq!(it.mime, "video/mp4");
        assert_eq!(ob.folders.len(), 2);
        assert_eq!((ob.folders[0].name.as_str(), ob.folders[0].parent), ("Trips", -1));
        assert_eq!(ob.folders[0].tags, vec!["summer".to_string()]);
        assert_eq!((ob.folders[1].name.as_str(), ob.folders[1].parent), ("Bodrum", 0));
        assert_eq!(it.folder, 1);
        // Picking the item itself still sends its whole folder path.
        let ob2 = outbox(&c, &[mid], &[], 0).unwrap();
        assert_eq!(ob2.folders.len(), 2);
        assert_eq!(ob2.skipped, 0);
    }

    #[test]
    fn outbox_leaves_out_what_the_phone_cant_keep() {
        let c = db();
        let top = crate::library::get_or_create_folder(&c, None, "Mixed").unwrap();
        let music = crate::library::get_or_create_folder(&c, Some(top), "Music").unwrap();
        for (i, (folder, kind, name)) in [
            (top, "image", "a.jpg"),
            (top, "file", "Report.docx"),
            (top, "pdf", "b.pdf"),
            (music, "audio", "song.mp3"),
        ]
        .into_iter()
        .enumerate()
        {
            c.execute(
                "INSERT INTO media(object_id, folder_id, kind, original_name, ext, size, sha256, imported_at) VALUES (?1, ?2, ?3, ?4, 'x', 1, ?5, 1)",
                params![format!("o{i}"), folder, kind, name, format!("{i}").repeat(64)],
            )
            .unwrap();
        }
        let ob = outbox(&c, &[], &[top], 1).unwrap();
        assert_eq!(ob.items.len(), 1);
        assert_eq!(ob.items[0].item.name, "a.jpg");
        assert_eq!(ob.skipped, 3);
        // The folder holding only music isn't offered.
        assert_eq!(ob.folders.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), vec!["Mixed"]);
        assert_eq!(skipped_text(1), "1 file was skipped: the phone's vault takes only pictures, GIFs and videos.");
        assert!(skipped_text(3).starts_with("3 files were skipped"));
    }
}
