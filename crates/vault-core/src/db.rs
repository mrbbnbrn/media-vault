//! The library database: an ordinary SQLite database that only ever exists
//! in memory, and is saved to disk as one encrypted object (meta.db.enc).

use std::collections::HashMap;

pub use rusqlite::Connection;
use rusqlite::MAIN_DB;
use zeroize::Zeroizing;

use crate::error::{Error, Result};
use crate::pack::{IndexChange, Location};
use crate::prints::{self, SavedGraph};
use crate::stream::{ObjectId, ObjectKind};

pub const SCHEMA_VERSION: i64 = 23;

const SCHEMA_V1: &str = r#"
CREATE TABLE folders (
    id          INTEGER PRIMARY KEY,
    parent_id   INTEGER REFERENCES folders(id) ON DELETE RESTRICT,
    name        TEXT NOT NULL,
    sort_order  INTEGER NOT NULL DEFAULT 0,
    created_at  INTEGER NOT NULL,
    cover_media_id INTEGER REFERENCES media(id) ON DELETE SET NULL  -- picture on the folder's card
);
CREATE UNIQUE INDEX folders_unique_name ON folders(IFNULL(parent_id, 0), name COLLATE NOCASE);

CREATE TABLE media (
    id               INTEGER PRIMARY KEY,
    object_id        TEXT NOT NULL UNIQUE,      -- media/<xx>/<object_id>.bin
    thumb_object_id  TEXT,                      -- thumbs/<xx>/<id>.bin
    folder_id        INTEGER REFERENCES folders(id) ON DELETE RESTRICT, -- NULL = top level
    kind             TEXT NOT NULL CHECK (kind IN ('image', 'gif', 'video')),
    original_name    TEXT NOT NULL,
    ext              TEXT NOT NULL,
    size             INTEGER NOT NULL,
    width            INTEGER,
    height           INTEGER,
    duration_ms      INTEGER,
    has_audio        INTEGER,
    sha256           TEXT NOT NULL,
    imported_at      INTEGER NOT NULL,
    favourite        INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX media_folder ON media(folder_id);
CREATE INDEX media_sha256 ON media(sha256);
CREATE INDEX media_favourite ON media(favourite) WHERE favourite = 1;

CREATE TABLE tags (
    id    INTEGER PRIMARY KEY,
    name  TEXT NOT NULL UNIQUE COLLATE NOCASE
);

CREATE TABLE media_tags (
    media_id  INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
    tag_id    INTEGER NOT NULL REFERENCES tags(id)  ON DELETE CASCADE,
    PRIMARY KEY (media_id, tag_id)
) WITHOUT ROWID;
CREATE INDEX media_tags_tag ON media_tags(tag_id);

CREATE TABLE folder_tags (
    folder_id  INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    tag_id     INTEGER NOT NULL REFERENCES tags(id)    ON DELETE CASCADE,
    PRIMARY KEY (folder_id, tag_id)
) WITHOUT ROWID;
CREATE INDEX folder_tags_tag ON folder_tags(tag_id);

CREATE TABLE presets (
    id             INTEGER PRIMARY KEY,
    name           TEXT NOT NULL UNIQUE COLLATE NOCASE,
    settings_json  TEXT NOT NULL
);

CREATE TABLE layouts (
    id             INTEGER PRIMARY KEY,
    name           TEXT NOT NULL UNIQUE COLLATE NOCASE,
    settings_json  TEXT NOT NULL
);

CREATE TABLE settings (
    key    TEXT PRIMARY KEY,
    value  TEXT NOT NULL
);
"#;

/// The biggest library there can be: just under 2 GB. SQLite allows a library
/// held in memory 1 GiB unless told otherwise (then every edit fails with
/// "database or disk is full"), and it can't load one of 2 GiB or more again,
/// so a library must never grow past that.
pub const MAX_LIBRARY_BYTES: i64 = 0x7fff_0000;

/// `temp_store = MEMORY`: big sorts and VACUUM would otherwise write parts of
/// the library (names, notes, even all of it) to Windows' temp folder,
/// unencrypted. Nothing decrypted is ever written to disk.
fn configure(conn: &Connection) -> Result<()> {
    conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA temp_store = MEMORY;")?;
    let page: i64 = conn.pragma_query_value(None, "page_size", |r| r.get(0))?;
    conn.query_row(&format!("PRAGMA max_page_count = {}", MAX_LIBRARY_BYTES / page.max(512)), [], |r| r.get::<_, i64>(0))?;
    size_limit(conn, MAX_LIBRARY_BYTES);
    Ok(())
}

/// Set how big a library opened from its saved copy may grow (a negative
/// `want` only asks). Returns the limit now, or None when this library has no
/// such limit (one made new in memory: `max_page_count` holds for it).
fn size_limit(conn: &Connection, want: i64) -> Option<i64> {
    use rusqlite::ffi;
    let mut v: ffi::sqlite3_int64 = want;
    // SAFETY: the handle belongs to `conn`, which outlives the call; this
    // file control reads and writes one 64-bit number, which `v` is.
    let rc = unsafe {
        ffi::sqlite3_file_control(
            conn.handle(),
            c"main".as_ptr(),
            ffi::SQLITE_FCNTL_SIZE_LIMIT,
            (&mut v as *mut ffi::sqlite3_int64).cast::<std::ffi::c_void>(),
        )
    };
    (rc == ffi::SQLITE_OK).then_some(v)
}

/// A fresh, empty in-memory library.
pub fn create_empty() -> Result<Connection> {
    let conn = Connection::open_in_memory()?;
    configure(&conn)?;
    conn.execute_batch(SCHEMA_V1)?;
    conn.pragma_update(None, "user_version", 1)?;
    migrate(&conn)?;
    Ok(conn)
}

/// Turn the in-memory database into bytes for `Vault::save_db`.
pub fn serialize(conn: &Connection) -> Result<Zeroizing<Vec<u8>>> {
    let data = conn.serialize(MAIN_DB)?;
    Ok(Zeroizing::new(data.to_vec()))
}

/// Load bytes from `Vault::load_db` into an in-memory database, upgraded to
/// the current schema.
pub fn deserialize(bytes: &[u8]) -> Result<Connection> {
    upgrade(load(bytes)?)
}

/// The library as it was saved: checked (sound inside, and not made by a
/// newer version), but not upgraded yet (see [`upgrade`]).
pub fn load(bytes: &[u8]) -> Result<Connection> {
    let conn = open_bytes(bytes)?;
    let check: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    if check != "ok" {
        return Err(Error::Corrupt(format!("database check failed: {check}")));
    }
    let v = version(&conn)?;
    if v > SCHEMA_VERSION {
        return Err(Error::UnsupportedVersion(v as u32));
    }
    Ok(conn)
}

fn open_bytes(bytes: &[u8]) -> Result<Connection> {
    let mut conn = Connection::open_in_memory()?;
    conn.deserialize_read_exact(MAIN_DB, bytes, bytes.len(), false)?;
    configure(&conn)?;
    Ok(conn)
}

fn version(conn: &Connection) -> Result<i64> {
    Ok(conn.pragma_query_value(None, "user_version", |r| r.get(0))?)
}

/// Bring a library from [`load`] up to the current schema. All of it happens
/// in memory: the library file only changes when the upgraded one is saved,
/// whole, in its place. An error leaves nothing but the file as it was.
pub fn upgrade(conn: Connection) -> Result<Connection> {
    let from = version(&conn)?;
    migrate(&conn)?;
    // What v23 packed left its pages mostly empty: every save would go on writing those.
    Ok(if from < 23 { compacted(conn) } else { conn })
}

/// What the library takes when it is saved, in bytes.
pub fn size(conn: &Connection) -> u64 {
    let n = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap_or(0).max(0) as u64;
    n("PRAGMA page_count") * n("PRAGMA page_size")
}

/// The library without its empty space, in new memory of just its size (what
/// a library took once it keeps, however much is deleted from it). With too
/// little memory for that it stays as big as it is.
pub fn compacted(conn: Connection) -> Connection {
    if conn.execute_batch("VACUUM").is_err() {
        return conn;
    }
    let small = conn.serialize(MAIN_DB).ok().and_then(|bytes| open_bytes(&bytes).ok());
    small.unwrap_or(conn)
}

/// Run one upgrade step as a whole: all of it, or (on any error) none of it.
fn in_tx(conn: &Connection, step: impl FnOnce() -> Result<()>) -> Result<()> {
    conn.execute_batch("BEGIN;")?;
    match step() {
        Ok(()) => {
            conn.execute_batch("COMMIT;")?;
            Ok(())
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK;");
            Err(e)
        }
    }
}

fn has_column(conn: &Connection, table: &str, col: &str) -> Result<bool> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let names = stmt
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(names.iter().any(|n| n == col))
}

/// Bring an older library up to the current schema. Each step only adds
/// things, so older data is never lost.
fn migrate(conn: &Connection) -> Result<()> {
    let v: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if v < 2 {
        // v2: folder cover pictures and per-file slideshow weights.
        if !has_column(conn, "folders", "cover_media_id")? {
            conn.execute_batch("ALTER TABLE folders ADD COLUMN cover_media_id INTEGER REFERENCES media(id) ON DELETE SET NULL;")?;
        }
        if !has_column(conn, "media", "weight")? {
            conn.execute_batch(
                "ALTER TABLE media ADD COLUMN weight REAL NOT NULL DEFAULT 1 CHECK (weight >= 0);",
            )?;
        }
        conn.pragma_update(None, "user_version", 2)?;
    }
    if v < 3 {
        // v3: text and PDF files; the pack index (where each encrypted
        // object lives inside the pack files).
        // SQLite can't change a CHECK rule in place, so the media table is
        // rebuilt with the same rows (the standard SQLite procedure).
        conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
        let r = conn.execute_batch(
            r#"
            BEGIN;
            CREATE TABLE media_v3 (
                id               INTEGER PRIMARY KEY,
                object_id        TEXT NOT NULL UNIQUE,
                thumb_object_id  TEXT,
                folder_id        INTEGER REFERENCES folders(id) ON DELETE RESTRICT,
                kind             TEXT NOT NULL CHECK (kind IN ('image', 'gif', 'video', 'text', 'pdf')),
                original_name    TEXT NOT NULL,
                ext              TEXT NOT NULL,
                size             INTEGER NOT NULL,
                width            INTEGER,
                height           INTEGER,
                duration_ms      INTEGER,
                has_audio        INTEGER,
                sha256           TEXT NOT NULL,
                imported_at      INTEGER NOT NULL,
                favourite        INTEGER NOT NULL DEFAULT 0,
                weight           REAL NOT NULL DEFAULT 1 CHECK (weight >= 0)
            );
            INSERT INTO media_v3 (id, object_id, thumb_object_id, folder_id, kind, original_name, ext, size,
                                  width, height, duration_ms, has_audio, sha256, imported_at, favourite, weight)
                SELECT id, object_id, thumb_object_id, folder_id, kind, original_name, ext, size,
                       width, height, duration_ms, has_audio, sha256, imported_at, favourite, weight FROM media;
            DROP TABLE media;
            ALTER TABLE media_v3 RENAME TO media;
            CREATE INDEX media_folder ON media(folder_id);
            CREATE INDEX media_sha256 ON media(sha256);
            CREATE INDEX media_favourite ON media(favourite) WHERE favourite = 1;
            CREATE TABLE IF NOT EXISTS objects (
                object_id  TEXT PRIMARY KEY,   -- 32 hex characters
                kind       INTEGER NOT NULL,   -- 1 = media, 2 = thumbnail
                pack       INTEGER NOT NULL,   -- packs/<media|thumbs>-<pack, 6 digits>.pack
                offset     INTEGER NOT NULL,   -- first byte of the object in that file
                length     INTEGER NOT NULL
            ) WITHOUT ROWID;
            PRAGMA user_version = 3;
            COMMIT;
            "#,
        );
        if let Err(e) = r {
            let _ = conn.execute_batch("ROLLBACK;");
            conn.execute_batch("PRAGMA foreign_keys = ON;")?;
            return Err(e.into());
        }
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        let bad: i64 =
            conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| {
                r.get(0)
            })?;
        if bad != 0 {
            return Err(Error::Corrupt(format!(
                "{bad} broken references after upgrade"
            )));
        }
    }
    if v < 4 {
        // v4: trash (deleted_at), pinned folders, folder colour and emoji,
        // date taken, view counts, video bookmarks.
        in_tx(conn, || {
            conn.execute_batch(
                r#"
            ALTER TABLE folders ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE folders ADD COLUMN color TEXT;
            ALTER TABLE folders ADD COLUMN emoji TEXT;
            ALTER TABLE folders ADD COLUMN deleted_at INTEGER;   -- ms; items deleted together share it
            ALTER TABLE media ADD COLUMN deleted_at INTEGER;     -- ms; NULL = not in the trash
            ALTER TABLE media ADD COLUMN taken_at INTEGER;       -- s; NULL = not looked at yet, 0 = unknown
            ALTER TABLE media ADD COLUMN file_mtime INTEGER;     -- s; the original file's modified time
            ALTER TABLE media ADD COLUMN views INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE media ADD COLUMN last_viewed_at INTEGER;
            CREATE TABLE bookmarks (
                id           INTEGER PRIMARY KEY,
                media_id     INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
                position_ms  INTEGER NOT NULL,
                note         TEXT NOT NULL DEFAULT '',
                created_at   INTEGER NOT NULL
            );
            CREATE INDEX bookmarks_media ON bookmarks(media_id);
            DROP INDEX IF EXISTS folders_unique_name;
            CREATE UNIQUE INDEX folders_unique_name ON folders(IFNULL(parent_id, 0), name COLLATE NOCASE)
                WHERE deleted_at IS NULL;
            CREATE INDEX media_deleted ON media(deleted_at) WHERE deleted_at IS NOT NULL;
            PRAGMA user_version = 4;
            "#,
            )?;
            Ok(())
        })?;
    }
    if v < 5 {
        // v5: face recognition (person folders, faces found in each item)
        // and smart search (one picture fingerprint per item).
        in_tx(conn, || {
            conn.execute_batch(
                r#"
            ALTER TABLE folders ADD COLUMN person INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE media ADD COLUMN faces_state INTEGER NOT NULL DEFAULT 0;  -- 0 not scanned, 2 queued, 1 done, -1 failed
            ALTER TABLE media ADD COLUMN clip_state INTEGER NOT NULL DEFAULT 0;   -- 0 not analysed, 1 done, -1 failed
            CREATE TABLE faces (
                id          INTEGER PRIMARY KEY,
                media_id    INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
                frame_ms    INTEGER NOT NULL DEFAULT 0,   -- videos: where in the video
                x REAL NOT NULL, y REAL NOT NULL, w REAL NOT NULL, h REAL NOT NULL,  -- 0..1 of the picture
                score       REAL NOT NULL,
                descriptor  BLOB NOT NULL,                -- 128 little-endian f32
                person_id   INTEGER REFERENCES folders(id) ON DELETE SET NULL
            );
            CREATE INDEX faces_media ON faces(media_id);
            CREATE INDEX faces_person ON faces(person_id);
            CREATE TABLE face_rejects (
                face_id    INTEGER NOT NULL REFERENCES faces(id) ON DELETE CASCADE,
                folder_id  INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
                PRIMARY KEY (face_id, folder_id)
            ) WITHOUT ROWID;
            CREATE TABLE clip (
                media_id  INTEGER PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE,
                vec       BLOB NOT NULL                   -- 512 little-endian f32, unit length
            );
            PRAGMA user_version = 5;
            "#,
            )?;
            Ok(())
        })?;
    }
    if v < 6 {
        // v6: a small preview clip per video (a strip of frames, stored with
        // the thumbnails). NULL = not made yet, '' = couldn't be made.
        in_tx(conn, || {
            conn.execute_batch(
                r#"
            ALTER TABLE media ADD COLUMN preview_object_id TEXT;
            PRAGMA user_version = 6;
            "#,
            )?;
            Ok(())
        })?;
    }
    if v < 7 {
        // v7: smart search also looks at several moments of each video
        // (from its preview clip); videos that have one are analysed again.
        in_tx(conn, || {
            conn.execute_batch(
                r#"
            DELETE FROM clip WHERE media_id IN (SELECT id FROM media WHERE kind = 'video' AND IFNULL(preview_object_id, '') <> '');
            UPDATE media SET clip_state = 0 WHERE kind = 'video' AND IFNULL(preview_object_id, '') <> '';
            PRAGMA user_version = 7;
            "#,
            )?;
            Ok(())
        })?;
    }
    if v < 8 {
        // v8: a picture fingerprint (64-bit perceptual hash) and a sharpness
        // score per item, made from its thumbnail, for finding look-alikes.
        // phash_state: 0 not made, 1 made, -1 couldn't be made.
        in_tx(conn, || {
            conn.execute_batch(
                r#"
            ALTER TABLE media ADD COLUMN phash INTEGER;
            ALTER TABLE media ADD COLUMN sharpness REAL;
            ALTER TABLE media ADD COLUMN phash_state INTEGER NOT NULL DEFAULT 0;
            PRAGMA user_version = 8;
            "#,
            )?;
            Ok(())
        })?;
    }
    if v < 9 {
        // v9 needs several items to be able to share one stored file, so the
        // media table is rebuilt without the "one item per file" rule (the
        // standard SQLite procedure; every row and column is kept).
        let sql: String = conn.query_row("SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'media'", [], |r| r.get(0))?;
        if sql.contains("UNIQUE") {
            let cols: Vec<String> = {
                let mut st = conn.prepare("PRAGMA table_info(media)")?;
                st.query_map([], |r| r.get::<_, String>(1))?.collect::<rusqlite::Result<Vec<_>>>()?
            };
            let indexes: Vec<String> = {
                let mut st = conn.prepare("SELECT sql FROM sqlite_master WHERE type = 'index' AND tbl_name = 'media' AND sql IS NOT NULL")?;
                st.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?
            };
            let new_sql = sql.replacen("UNIQUE", "", 1).replacen("media", "media_v9", 1);
            let list = cols.iter().map(|c| format!("\"{c}\"")).collect::<Vec<_>>().join(", ");
            conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
            let r = conn.execute_batch(&format!(
                "BEGIN; {new_sql}; INSERT INTO media_v9 ({list}) SELECT {list} FROM media; DROP TABLE media; \
                 ALTER TABLE media_v9 RENAME TO media; {} ; COMMIT;",
                indexes.join("; ")
            ));
            if let Err(e) = r {
                let _ = conn.execute_batch("ROLLBACK;");
                conn.execute_batch("PRAGMA foreign_keys = ON;")?;
                return Err(e.into());
            }
            conn.execute_batch("PRAGMA foreign_keys = ON;")?;
            let bad: i64 = conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0))?;
            if bad != 0 {
                return Err(Error::Corrupt(format!("{bad} broken references after upgrade")));
            }
        }
        // v9: free copies (several items sharing one stored file; copy_of =
        // the original's id), notes, tag colours, where a video was left off,
        // and the duel ranking. Each column only if it isn't there yet.
        let adds: [(&str, &str, &str); 7] = [
            ("media", "copy_of", "INTEGER"),
            ("media", "note", "TEXT"),
            ("media", "resume_ms", "INTEGER"),
            ("media", "elo", "REAL"),
            ("media", "duels", "INTEGER NOT NULL DEFAULT 0"),
            ("folders", "note", "TEXT"),
            ("tags", "color", "TEXT"),
        ];
        in_tx(conn, || {
            for (t, c, def) in adds {
                if has_table(conn, t)? && !has_column(conn, t, c)? {
                    conn.execute_batch(&format!("ALTER TABLE {t} ADD COLUMN {c} {def};"))?;
                }
            }
            conn.execute_batch("CREATE INDEX IF NOT EXISTS media_object ON media(object_id); PRAGMA user_version = 9;")?;
            Ok(())
        })?;
    }
    if v < 10 {
        // v10: native face recognition (InsightFace). Which model found each
        // face and scanned each item (0 = built-in face-api, 1 = buffalo_l),
        // faces named automatically (and when), "not important" faces, and
        // pairs of people you said are not the same. Each part only if its
        // table is there and it isn't there yet.
        let adds: [(&str, &str, &str); 5] = [
            ("faces", "model", "INTEGER NOT NULL DEFAULT 0"),
            ("faces", "auto", "INTEGER NOT NULL DEFAULT 0"),
            ("faces", "named_at", "INTEGER"),
            ("faces", "hidden", "INTEGER NOT NULL DEFAULT 0"),
            ("media", "faces_model", "INTEGER NOT NULL DEFAULT 0"),
        ];
        in_tx(conn, || {
            for (t, c, def) in adds {
                if has_table(conn, t)? && !has_column(conn, t, c)? {
                    conn.execute_batch(&format!("ALTER TABLE {t} ADD COLUMN {c} {def};"))?;
                }
            }
            if has_table(conn, "faces")? {
                conn.execute_batch("CREATE INDEX IF NOT EXISTS faces_model ON faces(model);")?;
            }
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS face_not_same (a INTEGER NOT NULL, b INTEGER NOT NULL, PRIMARY KEY (a, b)) WITHOUT ROWID; \
                 PRAGMA user_version = 10;",
            )?;
            Ok(())
        })?;
    }
    if v < 11 {
        // v11: a tiny colour sketch of each thumbnail (a few cells of colour,
        // drawn blurred while the thumbnail loads). NULL = not made yet.
        if !has_column(conn, "media", "sketch")? {
            conn.execute_batch("ALTER TABLE media ADD COLUMN sketch TEXT;")?;
        }
        conn.pragma_update(None, "user_version", 11)?;
    }
    if v < 12 || !has_column(conn, "media", "tiny_object_id")? {
        // v12: a tiny silent preview video per video (about 240p, a few
        // seconds, stored with the thumbnails) that grids play straight away.
        // NULL = not made yet, '' = couldn't be made. Only added if it isn't
        // there yet, so this step is safe to run again.
        in_tx(conn, || {
            if !has_column(conn, "media", "tiny_object_id")? {
                conn.execute_batch("ALTER TABLE media ADD COLUMN tiny_object_id TEXT;")?;
            }
            if v < 12 {
                conn.execute_batch("PRAGMA user_version = 12;")?;
            }
            Ok(())
        })?;
    }
    if v < 13 || !has_table(conn, "folder_stats")? || !has_column(conn, "clip", "f16")? {
        // v13: speed. Item counts and sizes per folder kept up to date by
        // triggers (instead of counting on every folder load); smart-search
        // vectors stored as 16-bit floats (half the size, same results); the
        // face look-alike graph saved (face_graph) instead of worked out
        // again at every unlock. Every part only if it isn't there yet, so
        // this step is safe to run again.
        in_tx(conn, || {
            conn.execute_batch(FOLDER_STATS_SQL)?;
            rebuild_folder_stats(conn)?;
            if !has_column(conn, "clip", "f16")? {
                conn.execute_batch("ALTER TABLE clip ADD COLUMN f16 INTEGER NOT NULL DEFAULT 0;")?;
            }
            let old: Vec<(i64, Vec<u8>)> = conn
                .prepare("SELECT media_id, vec FROM clip WHERE f16 = 0")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let mut st = conn.prepare("UPDATE clip SET vec = ?2, f16 = 1 WHERE media_id = ?1")?;
            for (id, blob) in old {
                st.execute(rusqlite::params![id, crate::half::f32_blob_to_f16(&blob)])?;
            }
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS face_graph (model INTEGER PRIMARY KEY, data BLOB NOT NULL);",
            )?;
            if v < 13 {
                conn.execute_batch("PRAGMA user_version = 13;")?;
            }
            Ok(())
        })?;
    }
    if v < 14 || !has_table(conn, "thumb_bundles")? {
        // v14: thumbnail pages — a folder's thumbnails packed into a few
        // objects (stored like thumbnails) so a grid decrypts one per page.
        // Derived data: can be deleted at any time and is made again. Only
        // added if it isn't there yet, so this step is safe to run again.
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS thumb_bundles (
                object_id TEXT PRIMARY KEY,
                folder_id INTEGER,
                size      INTEGER NOT NULL,
                items     INTEGER NOT NULL,
                bytes     INTEGER NOT NULL,
                members   BLOB NOT NULL,
                made_at   INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS thumb_bundles_folder ON thumb_bundles(folder_id, size);",
        )?;
        if v < 14 {
            conn.pragma_update(None, "user_version", 14)?;
        }
    }
    // ---- folder banners (begin) ----
    if v < 15 || !has_column(conn, "folders", "banner_media_id")? || !has_column(conn, "folders", "banner_y")? {
        // v15: a wide banner picture at the top of a folder (one of its items)
        // and where in it to look (0 = top, 1 = bottom). NULL = no banner.
        // Each column only if it isn't there yet, so this is safe to run again.
        in_tx(conn, || {
            if !has_column(conn, "folders", "banner_media_id")? {
                conn.execute_batch("ALTER TABLE folders ADD COLUMN banner_media_id INTEGER REFERENCES media(id) ON DELETE SET NULL;")?;
            }
            if !has_column(conn, "folders", "banner_y")? {
                conn.execute_batch("ALTER TABLE folders ADD COLUMN banner_y REAL;")?;
            }
            if v < 15 {
                conn.execute_batch("PRAGMA user_version = 15;")?;
            }
            Ok(())
        })?;
    }
    // ---- folder banners (end) ----
    // ---- cover framing (begin) ----
    if v < 16 || !has_column(conn, "folders", "cover_x")? || !has_column(conn, "folders", "cover_y")? || !has_column(conn, "folders", "cover_zoom")? {
        // v16: which part of a folder's cover shows on its card, set by hand
        // in "Adjust cover…": the point of the picture to keep in view (x, y,
        // 0–1) and how far to zoom in (1 = the whole card filled, no more).
        // NULL = automatic (centred, or on the face for person folders).
        // Each column only if it isn't there yet, so this is safe to run again.
        in_tx(conn, || {
            for col in ["cover_x", "cover_y", "cover_zoom"] {
                if !has_column(conn, "folders", col)? {
                    conn.execute_batch(&format!("ALTER TABLE folders ADD COLUMN {col} REAL;"))?;
                }
            }
            if v < 16 {
                conn.execute_batch("PRAGMA user_version = 16;")?;
            }
            Ok(())
        })?;
    }
    // ---- cover framing (end) ----
    // ---- poor faces (begin) ----
    let faces_table = has_table(conn, "faces")?;
    if v < 17 || (faces_table && (!has_column(conn, "faces", "px")? || !has_column(conn, "faces", "sharp")? || !has_column(conn, "faces", "turn")?)) {
        // v17: what's needed to tell a "poor face" (too small, too blurry or
        // turned too far away to be trusted): its height in the item's own
        // pixels, how sharp it is (variance of the Laplacian of a small grey
        // crop; -1 = couldn't be measured) and how far it is turned (degrees,
        // 0 = looking straight at the camera). NULL = not measured yet, which
        // counts as fine. Whether a face is poor is decided when asked, from
        // the settings, so nothing here changes names. Heights are filled in
        // straight away from the item's size; sharpness and turn are measured
        // in the background. Each column only if it isn't there yet, so this
        // is safe to run again (with or without v16 before it).
        in_tx(conn, || {
            if faces_table {
                for col in ["px", "sharp", "turn"] {
                    if !has_column(conn, "faces", col)? {
                        conn.execute_batch(&format!("ALTER TABLE faces ADD COLUMN {col} REAL;"))?;
                    }
                }
                conn.execute_batch(
                    "UPDATE faces SET px = h * (SELECT m.height FROM media m WHERE m.id = faces.media_id) \
                     WHERE px IS NULL AND (SELECT m.height FROM media m WHERE m.id = faces.media_id) > 0;",
                )?;
            }
            if v < 17 {
                conn.execute_batch("PRAGMA user_version = 17;")?;
            }
            Ok(())
        })?;
    }
    // ---- poor faces (end) ----
    // ---- saved depth maps and outlines (begin) ----
    if v < 18 || !has_table(conn, "derived")? {
        // v18: depth maps and subject outlines made for still pictures, kept so
        // they needn't be made again: one encrypted object (stored like a
        // thumbnail) per item, kind ('depth' or 'outline') and model. `source`
        // is the item's object_id when it was made (a rotated picture gets a
        // new file, so its old maps no longer count). Derived data: can all be
        // deleted at any time. Rows go with their item (and its objects are
        // removed with the item's other files). Only added if it isn't there
        // yet, so this step is safe to run again.
        conn.execute_batch(DERIVED_SQL)?;
        if v < 18 {
            conn.pragma_update(None, "user_version", 18)?;
        }
    }
    // ---- saved depth maps and outlines (end) ----
    // ---- nothing left behind (begin) ----
    let faces_both = has_table(conn, "faces")? && has_table(conn, "face_not_same")?;
    if v < 19
        || (faces_both
            && (!has_trigger(conn, "face_not_same_folder_gone")? || has_trigger(conn, "face_not_same_gone")?))
    {
        // v19: "these two people aren't the same" (two person folder ids) goes
        // with either folder (a folder's number can be used again, and the new
        // folder must not inherit it). Pairs left by folders already gone are
        // removed. Builds up to 2026-11-22 tied the pairs to face ids by
        // mistake (trigger `face_not_same_gone`), which dropped real answers;
        // that trigger is removed whenever it is found (an older build may add
        // it back). Safe to run again.
        if faces_both {
            conn.execute_batch(NOT_SAME_SQL)?;
            conn.execute_batch(
                "DELETE FROM face_not_same WHERE a NOT IN (SELECT id FROM folders) OR b NOT IN (SELECT id FROM folders);",
            )?;
        }
        if v < 19 {
            conn.pragma_update(None, "user_version", 19)?;
        }
    }
    // ---- nothing left behind (end) ----
    // ---- vaults without encryption (begin) ----
    if v < 20 || !has_table(conn, "plain_files")? {
        // v20: where each media file of a vault without encryption is, as an
        // ordinary file under Files/ (path '/'-separated, relative to Files/).
        // `prev`: where it was before a move that may not have happened yet.
        // Empty in encrypted vaults. Safe to run again.
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS plain_files (object_id TEXT PRIMARY KEY, path TEXT NOT NULL, prev TEXT) WITHOUT ROWID;",
        )?;
        if v < 20 {
            conn.pragma_update(None, "user_version", 20)?;
        }
    }
    // ---- vaults without encryption (end) ----
    // ---- more kinds of saved 3D data (begin) ----
    if v < 21 || (has_table(conn, "derived")? && !derived_takes_tracks(conn)?) {
        // v21: `derived` also keeps Layered 3D's layers ('plate', 'fore'; the app
        // asked to save them before, but the v18 table only took 'depth' and
        // 'outline', so those were refused) and the prepared 3D of videos and
        // GIFs ('track'). SQLite can't change a CHECK, so the table is made
        // again with its rows, all at once. Safe to run again.
        if has_table(conn, "derived")? && !derived_takes_tracks(conn)? {
            in_tx(conn, || {
                conn.execute_batch(DERIVED_V21_SQL)?;
                Ok(())
            })?;
        }
        if v < 21 {
            conn.pragma_update(None, "user_version", 21)?;
        }
    }
    // ---- more kinds of saved 3D data (end) ----
    // ---- any kind of file (begin) ----
    if v < 22 || !media_takes_files(conn)? {
        // v22: the vault keeps any file: music ('audio', played in the app) and
        // every other file ('file', only stored and exported). SQLite can't
        // change a CHECK, so the media table is made again with every row,
        // column, index and trigger (the standard SQLite procedure). Safe to
        // run again.
        if !media_takes_files(conn)? {
            rebuild_media_for_files(conn)?;
        }
        if v < 22 {
            conn.pragma_update(None, "user_version", 22)?;
        }
    }
    // ---- any kind of file (end) ----
    // ---- a smaller library (begin) ----
    if v < 23 {
        // v23: face fingerprints at a quarter of the size and the saved
        // look-alike graph too (prints.rs), and nothing left of smart search.
        // Rows are changed a few thousand at a time (SQLite keeps what a step
        // changes until it ends: in one go that would be the whole library a
        // second time). Both forms can be read, so even a library that is
        // upgraded half way is whole, and this step safe to run again.
        pack_faces(conn)?;
        in_tx(conn, || {
            // Smart search was removed long ago. What it had worked out was only
            // kept for older versions of the app, and those can't open a library
            // of v23 anyway. The table and the column stay, empty.
            if has_table(conn, "clip")? {
                conn.execute_batch("DELETE FROM clip; UPDATE media SET clip_state = 0 WHERE clip_state <> 0;")?;
            }
            conn.execute_batch("DROP INDEX IF EXISTS media_need_smart; PRAGMA user_version = 23;")?;
            Ok(())
        })?;
    }
    // ---- a smaller library (end) ----
    // ---- speed indexes (begin) ----
    // Indexes for the background work queues (looked at every few seconds)
    // and for folder pages. Not a new format: they are made at every opening
    // if they aren't there yet (an older app opens the library just the same,
    // and simply doesn't use them). Partial indexes only hold the items still
    // waiting, so finding the next few is quick however large the library is.
    conn.execute_batch(SPEED_INDEXES_SQL)?;
    if has_table(conn, "face_rejects")? {
        conn.execute_batch("CREATE INDEX IF NOT EXISTS face_rejects_folder ON face_rejects(folder_id);")?;
    }
    if has_table(conn, "faces")? {
        // The named faces without their fingerprints (half a KB each): what the
        // person folders' covers depend on is added up from this alone.
        // And the faces not measured yet (poorfaces.rs), asked for all the time.
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS faces_named ON faces(person_id, auto, hidden, media_id) WHERE person_id IS NOT NULL; \
             CREATE INDEX IF NOT EXISTS faces_unmeasured ON faces(media_id) WHERE sharp IS NULL AND frame_ms = 0;",
        )?;
    }
    // ---- speed indexes (end) ----
    // ---- free-form layouts (begin) ----
    // Multi-screen layouts drawn in the layout editor. Not a new format: made
    // at every opening if missing (an older app simply doesn't see them).
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS free_layouts (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE COLLATE NOCASE, settings_json TEXT NOT NULL);",
    )?;
    // ---- free-form layouts (end) ----
    // Folders left out of the river, Today's pick, Memories and Random
    // journey. Made at every opening if missing, like the layouts above.
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS left_out (folder_id INTEGER PRIMARY KEY REFERENCES folders(id) ON DELETE CASCADE);",
    )?;
    // The preview clips of the sharper kind (960 wide, December 2026), by their object id. An older
    // app doesn't see the table: the clips it makes are the small ones, and aren't in here.
    conn.execute_batch("CREATE TABLE IF NOT EXISTS clips_sharp (object_id TEXT PRIMARY KEY) WITHOUT ROWID;")?;
    Ok(())
}

/// See "speed indexes" in `migrate`. Every column used here exists from v12 on.
const SPEED_INDEXES_SQL: &str = r#"
CREATE INDEX IF NOT EXISTS media_need_thumb ON media(id) WHERE thumb_object_id IS NULL;
CREATE INDEX IF NOT EXISTS media_need_sketch ON media(thumb_object_id) WHERE sketch IS NULL;
CREATE INDEX IF NOT EXISTS media_need_taken ON media(id) WHERE taken_at IS NULL;
CREATE INDEX IF NOT EXISTS media_faces_queued ON media(id) WHERE faces_state = 2;
CREATE INDEX IF NOT EXISTS media_need_print ON media(id) WHERE phash_state = 0;
CREATE INDEX IF NOT EXISTS media_need_previews ON media(id)
    WHERE kind = 'video' AND (preview_object_id IS NULL OR tiny_object_id IS NULL);
CREATE INDEX IF NOT EXISTS media_need_gif_clips ON media(id) WHERE kind = 'gif' AND tiny_object_id IS NULL;
-- (Clips of the smaller kind made before December 2026 are looked for among these.)
CREATE INDEX IF NOT EXISTS media_clips ON media(id) WHERE kind = 'video' AND tiny_object_id > '';
CREATE INDEX IF NOT EXISTS media_folder_items ON media(folder_id, imported_at, id);
-- Each folder's newest and oldest item date (sorting folders by date), looked
-- up per folder instead of reading the whole library after every change. Not
-- a partial index: the one it replaces (WHERE deleted_at IS NULL) was taken
-- for every question about the whole library too, which made those jump around
-- it item by item instead of reading straight through.
DROP INDEX IF EXISTS media_folder_dates;
CREATE INDEX IF NOT EXISTS media_folder_newest
    ON media(folder_id, deleted_at, COALESCE(NULLIF(taken_at, 0), NULLIF(file_mtime, 0), imported_at));
-- An original's free copies (asked before deleting), without reading the
-- whole library for every item.
CREATE INDEX IF NOT EXISTS media_copy_of ON media(copy_of) WHERE copy_of IS NOT NULL;
-- "Recently viewed", last one first.
CREATE INDEX IF NOT EXISTS media_viewed ON media(last_viewed_at) WHERE last_viewed_at IS NOT NULL;
CREATE INDEX IF NOT EXISTS folders_parent ON folders(parent_id);
CREATE INDEX IF NOT EXISTS folders_cover ON folders(cover_media_id);
CREATE INDEX IF NOT EXISTS folders_banner ON folders(banner_media_id);
"#;

const NOT_SAME_SQL: &str = r#"
CREATE INDEX IF NOT EXISTS face_not_same_b ON face_not_same(b);
DROP TRIGGER IF EXISTS face_not_same_gone;
CREATE TRIGGER IF NOT EXISTS face_not_same_folder_gone AFTER DELETE ON folders
BEGIN
    DELETE FROM face_not_same WHERE a = OLD.id OR b = OLD.id;
END;
"#;

fn has_trigger(conn: &Connection, t: &str) -> Result<bool> {
    Ok(conn.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger' AND name = ?", [t], |r| r.get::<_, i64>(0))? > 0)
}

/// The derived table already takes every kind of v21 (its CHECK names 'track').
fn derived_takes_tracks(conn: &Connection) -> Result<bool> {
    let n: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'derived' AND instr(sql, '''track''') > 0",
        [],
        |r| r.get(0),
    )?;
    Ok(n > 0)
}

/// v23: every face's fingerprint and the saved graphs in their smaller form.
fn pack_faces(conn: &Connection) -> Result<()> {
    if !has_table(conn, "faces")? {
        return Ok(());
    }
    // A graph names each face with a checksum of its fingerprint: before and after.
    let graphs: Vec<(i64, Vec<u8>)> = if has_table(conn, "face_graph")? {
        conn.prepare("SELECT model, data FROM face_graph")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
    } else {
        Vec::new()
    };
    let mut checks: HashMap<i64, (u64, u64)> = HashMap::new();
    let mut last = i64::MIN;
    loop {
        let some: Vec<(i64, Vec<u8>)> = conn
            .prepare_cached("SELECT id, descriptor FROM faces WHERE id > ?1 ORDER BY id LIMIT 2000")?
            .query_map([last], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let Some((end, _)) = some.last() else { break };
        last = *end;
        in_tx(conn, || {
            let mut st = conn.prepare_cached("UPDATE faces SET descriptor = ?2 WHERE id = ?1")?;
            for (id, was) in &some {
                let small = prints::smaller(was);
                if !graphs.is_empty() {
                    let now = small.as_ref().unwrap_or(was);
                    checks.insert(*id, (prints::check(&prints::unpack(was)), prints::check(&prints::unpack(now))));
                }
                if let Some(b) = small {
                    st.execute(rusqlite::params![id, b])?;
                }
            }
            Ok(())
        })?;
    }
    for (model, data) in graphs {
        let graph = SavedGraph::from_bytes(&data).map(|mut g| {
            for f in &mut g.faces {
                // (One whose fingerprint wasn't the one the graph was made with stays unknown to it.)
                if let Some((was, now)) = checks.get(&f.id)
                    && *was == f.check
                {
                    f.check = *now;
                }
            }
            g.to_bytes()
        });
        match graph {
            Some(b) => conn.execute("UPDATE face_graph SET data = ?2 WHERE model = ?1", rusqlite::params![model, b])?,
            // Not readable: the app makes it again.
            None => conn.execute("DELETE FROM face_graph WHERE model = ?1", [model])?,
        };
    }
    Ok(())
}

/// Every kind an item can be (the media table's CHECK from v22 on).
pub const MEDIA_KINDS_SQL: &str = "'image', 'gif', 'video', 'text', 'pdf', 'audio', 'file'";

/// The media table already takes music and other files (v22; its CHECK names 'file').
fn media_takes_files(conn: &Connection) -> Result<bool> {
    let n: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'media' AND instr(sql, '''file''') > 0",
        [],
        |r| r.get(0),
    )?;
    Ok(n > 0)
}

/// The media table's CREATE statement with its kind rule widened to every
/// kind of v22 (and named `to` instead of `media`). Columns added over the
/// years are part of the stored statement, so all of them are kept.
fn widen_media_kinds(sql: &str, to: &str, kinds: &str) -> Result<String> {
    let at = sql.find("kind IN (").ok_or_else(|| Error::Corrupt("media table without a kind rule".into()))?;
    let open = at + "kind IN (".len();
    let close = sql[open..].find(')').map(|i| open + i).ok_or_else(|| Error::Corrupt("media table's kind rule unreadable".into()))?;
    let widened = format!("{}{}{}", &sql[..open], kinds, &sql[close..]);
    // The first "media" is the table's name (`CREATE TABLE media (` or, after
    // an earlier rebuild, `CREATE TABLE "media" (`).
    Ok(widened.replacen("media", to, 1))
}

/// v22: make the media table again with the wider kind rule (see `migrate`).
fn rebuild_media_for_files(conn: &Connection) -> Result<()> {
    rebuild_media_with_kinds(conn, MEDIA_KINDS_SQL)
}

/// The media table made again, every row, column, index and trigger kept,
/// with `kinds` (a quoted SQL list) as its kind rule.
fn rebuild_media_with_kinds(conn: &Connection, kinds: &str) -> Result<()> {
    let sql: String = conn.query_row("SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'media'", [], |r| r.get(0))?;
    let new_sql = widen_media_kinds(&sql, "media_v22", kinds)?;
    let cols: Vec<String> = {
        let mut st = conn.prepare("PRAGMA table_info(media)")?;
        st.query_map([], |r| r.get::<_, String>(1))?.collect::<rusqlite::Result<Vec<_>>>()?
    };
    // Indexes and triggers go with the old table: made again afterwards.
    let again: Vec<String> = {
        let mut st = conn.prepare(
            "SELECT sql FROM sqlite_master WHERE type IN ('index', 'trigger') AND tbl_name = 'media' AND sql IS NOT NULL \
             ORDER BY type = 'trigger', name",
        )?;
        st.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let list = cols.iter().map(|c| format!("\"{c}\"")).collect::<Vec<_>>().join(", ");
    let mut batch = format!(
        "BEGIN; {new_sql}; INSERT INTO media_v22 ({list}) SELECT {list} FROM media; DROP TABLE media; \
         ALTER TABLE media_v22 RENAME TO media;"
    );
    for s in &again {
        batch.push(' ');
        batch.push_str(s);
        batch.push(';');
    }
    batch.push_str(" COMMIT;");
    conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
    let r = conn.execute_batch(&batch);
    if let Err(e) = r {
        let _ = conn.execute_batch("ROLLBACK;");
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        return Err(e.into());
    }
    conn.execute_batch("PRAGMA foreign_keys = ON;")?;
    let bad: i64 = conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0))?;
    if bad != 0 {
        return Err(Error::Corrupt(format!("{bad} broken references after upgrade")));
    }
    Ok(())
}

/// v21: the derived table made again with every kind (see `migrate`).
const DERIVED_V21_SQL: &str = r#"
CREATE TABLE derived_v21 (
    media_id   INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
    kind       TEXT NOT NULL CHECK (kind IN ('depth', 'outline', 'plate', 'fore', 'track')),
    model      TEXT NOT NULL,
    object_id  TEXT NOT NULL,
    source     TEXT NOT NULL,
    bytes      INTEGER NOT NULL,
    made_at    INTEGER NOT NULL,
    PRIMARY KEY (media_id, kind, model)
) WITHOUT ROWID;
INSERT INTO derived_v21 (media_id, kind, model, object_id, source, bytes, made_at)
    SELECT media_id, kind, model, object_id, source, bytes, made_at FROM derived;
DROP TABLE derived;
ALTER TABLE derived_v21 RENAME TO derived;
CREATE INDEX IF NOT EXISTS derived_kind ON derived(kind);
CREATE INDEX IF NOT EXISTS derived_object ON derived(object_id);
"#;

const DERIVED_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS derived (
    media_id   INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
    kind       TEXT NOT NULL CHECK (kind IN ('depth', 'outline', 'plate', 'fore', 'track')),
    model      TEXT NOT NULL,
    object_id  TEXT NOT NULL,      -- kind 2 object (derived.rs says what each kind holds)
    source     TEXT NOT NULL,      -- media.object_id it was made from
    bytes      INTEGER NOT NULL,
    made_at    INTEGER NOT NULL,   -- ms
    PRIMARY KEY (media_id, kind, model)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS derived_kind ON derived(kind);
CREATE INDEX IF NOT EXISTS derived_object ON derived(object_id);
"#;


/// Items (not in the trash) directly in each folder and their total size,
/// kept up to date by triggers on `media` for every insert, delete, move,
/// trash, restore and size change. (A future upgrade that rebuilds the media
/// table must create these triggers again: dropping a table drops them.)
const FOLDER_STATS_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS folder_stats (
    folder_id  INTEGER PRIMARY KEY,
    items      INTEGER NOT NULL,
    bytes      INTEGER NOT NULL
);
CREATE TRIGGER IF NOT EXISTS folder_stats_add AFTER INSERT ON media
WHEN NEW.folder_id IS NOT NULL AND NEW.deleted_at IS NULL
BEGIN
    INSERT INTO folder_stats(folder_id, items, bytes) VALUES (NEW.folder_id, 1, NEW.size)
        ON CONFLICT(folder_id) DO UPDATE SET items = items + 1, bytes = bytes + excluded.bytes;
END;
CREATE TRIGGER IF NOT EXISTS folder_stats_remove AFTER DELETE ON media
WHEN OLD.folder_id IS NOT NULL AND OLD.deleted_at IS NULL
BEGIN
    UPDATE folder_stats SET items = items - 1, bytes = bytes - OLD.size WHERE folder_id = OLD.folder_id;
END;
CREATE TRIGGER IF NOT EXISTS folder_stats_change AFTER UPDATE OF folder_id, deleted_at, size ON media
WHEN OLD.folder_id IS NOT NEW.folder_id OR OLD.deleted_at IS NOT NEW.deleted_at OR OLD.size IS NOT NEW.size
BEGIN
    UPDATE folder_stats SET items = items - 1, bytes = bytes - OLD.size
        WHERE folder_id = OLD.folder_id AND OLD.deleted_at IS NULL;
    INSERT INTO folder_stats(folder_id, items, bytes)
        SELECT NEW.folder_id, 1, NEW.size WHERE NEW.folder_id IS NOT NULL AND NEW.deleted_at IS NULL
        ON CONFLICT(folder_id) DO UPDATE SET items = items + 1, bytes = bytes + excluded.bytes;
END;
CREATE TRIGGER IF NOT EXISTS folder_stats_gone AFTER DELETE ON folders
BEGIN
    DELETE FROM folder_stats WHERE folder_id = OLD.id;
END;
-- A folder's first few pictures (its cover and stacked cards), found without sorting.
CREATE INDEX IF NOT EXISTS media_samples ON media(folder_id, kind <> 'image', id)
    WHERE deleted_at IS NULL AND thumb_object_id IS NOT NULL AND thumb_object_id <> '';
"#;

const FOLDER_STATS_COUNT: &str = "SELECT folder_id, COUNT(*), IFNULL(SUM(size), 0) FROM media \
     WHERE folder_id IS NOT NULL AND deleted_at IS NULL GROUP BY folder_id";

/// Count every folder's items again (after an upgrade, or if a check found
/// the kept counts wrong).
pub fn rebuild_folder_stats(conn: &Connection) -> Result<()> {
    conn.execute_batch(&format!(
        "DELETE FROM folder_stats; INSERT INTO folder_stats(folder_id, items, bytes) {FOLDER_STATS_COUNT};"
    ))?;
    Ok(())
}

/// Compare the kept counts with a real count; rebuild them if they differ.
/// Returns true if they were right.
pub fn check_folder_stats(conn: &Connection) -> Result<bool> {
    let real: HashMap<i64, (i64, i64)> = conn
        .prepare(FOLDER_STATS_COUNT)?
        .query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
        .collect::<rusqlite::Result<_>>()?;
    let kept: HashMap<i64, (i64, i64)> = conn
        .prepare("SELECT folder_id, items, bytes FROM folder_stats WHERE items <> 0 OR bytes <> 0")?
        .query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
        .collect::<rusqlite::Result<_>>()?;
    if real == kept {
        return Ok(true);
    }
    rebuild_folder_stats(conn)?;
    Ok(false)
}

fn has_table(conn: &Connection, t: &str) -> Result<bool> {
    Ok(conn.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?", [t], |r| r.get::<_, i64>(0))? > 0)
}

/// The pack index stored in the database.
/// Where the media files of a vault without encryption are (see `plain_files`).
pub fn load_plain_files(conn: &Connection) -> Result<Vec<(ObjectId, crate::vault::PlainFile)>> {
    if !has_table(conn, "plain_files")? {
        return Ok(Vec::new());
    }
    let mut st = conn.prepare("SELECT object_id, path, prev FROM plain_files")?;
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?)))?;
    let mut out = Vec::new();
    for row in rows {
        let (id, path, prev) = row?;
        if let Ok(id) = ObjectId::from_hex(&id) {
            out.push((id, crate::vault::PlainFile { path, prev }));
        }
    }
    Ok(out)
}

pub fn load_index(conn: &Connection) -> Result<Vec<(ObjectId, Location)>> {
    let mut st = conn.prepare("SELECT object_id, kind, pack, offset, length FROM objects")?;
    let rows = st.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, i64>(4)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (id, kind, pack, offset, len) = row?;
        let kind = match kind {
            1 => ObjectKind::Media,
            2 => ObjectKind::Thumbnail,
            _ => continue,
        };
        out.push((
            ObjectId::from_hex(&id)?,
            Location {
                kind,
                pack: pack as u32,
                offset: offset as u64,
                len: len as u64,
            },
        ));
    }
    Ok(out)
}

/// Write pack index changes into the database (done right before saving it).
pub fn apply_index_changes(conn: &Connection, changes: &[IndexChange]) -> Result<()> {
    if changes.is_empty() {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    for c in changes {
        match c {
            IndexChange::Put(id, l) => {
                // (Kept prepared: a reclaim moves up to 50,000 of them in one go.)
                tx.prepare_cached("INSERT OR REPLACE INTO objects(object_id, kind, pack, offset, length) VALUES (?1, ?2, ?3, ?4, ?5)")?
                    .execute(rusqlite::params![id.to_hex(), l.kind as u8 as i64, l.pack as i64, l.offset as i64, l.len as i64])?;
            }
            IndexChange::Remove(id) => {
                tx.prepare_cached("DELETE FROM objects WHERE object_id = ?")?.execute([id.to_hex()])?;
            }
        }
    }
    tx.commit()?;
    Ok(())
}

/// Folder id -> list of folder names from the top down.
pub fn folder_paths(conn: &Connection) -> Result<HashMap<i64, Vec<String>>> {
    let mut stmt = conn.prepare("SELECT id, parent_id, name FROM folders")?;
    let rows: Vec<(i64, Option<i64>, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let by_id: HashMap<i64, (Option<i64>, String)> =
        rows.into_iter().map(|(i, p, n)| (i, (p, n))).collect();
    let mut out = HashMap::new();
    for &id in by_id.keys() {
        let mut path = Vec::new();
        let mut cur = Some(id);
        let mut guard = 0;
        while let Some(c) = cur {
            let (parent, name) = by_id
                .get(&c)
                .ok_or_else(|| Error::Corrupt(format!("folder {c} missing")))?;
            path.push(name.clone());
            cur = *parent;
            guard += 1;
            if guard > 10_000 {
                return Err(Error::Corrupt("folder tree contains a loop".into()));
            }
        }
        path.reverse();
        out.insert(id, path);
    }
    Ok(out)
}

/// Lower-case for searching: "İ", "I", "ı" and "i" all match each other, and
/// so do "Ö" and "ö" (SQLite's own NOCASE only knows A–Z).
pub fn fold(s: &str) -> String {
    s.to_lowercase().replace('\u{307}', "").replace('ı', "i")
}

/// Media ids that carry *all* of `tags`, counting tags put on the item itself
/// and tags inherited from any folder above it. Upper and lower case match,
/// Turkish letters too (see [`fold`]); tags that only differ in that count as one.
pub fn search_by_tags(conn: &Connection, tags: &[&str]) -> Result<Vec<i64>> {
    let mut words: Vec<String> = tags.iter().map(|t| fold(t.trim())).filter(|t| !t.is_empty()).collect();
    words.sort();
    words.dedup();
    if words.is_empty() {
        return Ok(Vec::new());
    }
    // Each wanted word's tags, compared here: (tag id, which word).
    let mut wanted: Vec<(i64, usize)> = Vec::new();
    {
        let mut st = conn.prepare("SELECT id, name FROM tags")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            if let Ok(k) = words.binary_search(&fold(&r.get::<_, String>(1)?)) {
                wanted.push((r.get(0)?, k));
            }
        }
    }
    if (0..words.len()).any(|k| !wanted.iter().any(|(_, w)| *w == k)) {
        return Ok(Vec::new()); // a word no tag has: nothing carries them all
    }
    // (Only numbers go into the SQL text.)
    let list = wanted.iter().map(|(id, k)| format!("({id}, {k})")).collect::<Vec<_>>().join(", ");
    let sql = format!(
        "WITH RECURSIVE
            wanted(id, word) AS (VALUES {list}),
            folder_eff(folder_id, word) AS (
                SELECT ft.folder_id, w.word FROM wanted w JOIN folder_tags ft ON ft.tag_id = w.id
                UNION
                SELECT f.id, fe.word FROM folders f JOIN folder_eff fe ON f.parent_id = fe.folder_id
            ),
            media_eff(media_id, word) AS (
                SELECT mt.media_id, w.word FROM wanted w JOIN media_tags mt ON mt.tag_id = w.id
                UNION
                SELECT m.id, fe.word FROM media m JOIN folder_eff fe ON m.folder_id = fe.folder_id
            )
         SELECT media_id FROM media_eff
         GROUP BY media_id
         HAVING COUNT(DISTINCT word) = {}
         ORDER BY media_id",
        words.len()
    );
    let mut stmt = conn.prepare(&sql)?;
    let ids = stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<i64>>>()?;
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_can_share_a_stored_file_after_upgrade() {
        let c = create_empty().unwrap();
        let v: i64 = c.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        for name in ["a.jpg", "b.jpg"] {
            c.execute(
                "INSERT INTO media(object_id, kind, original_name, ext, size, sha256, imported_at) VALUES ('same', 'image', ?, 'jpg', 1, 'h', 0)",
                [name],
            )
            .unwrap();
        }
        let n: i64 = c.query_row("SELECT COUNT(*) FROM media WHERE object_id = 'same'", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 2);
        // Indexes came back, and the database round-trips.
        let idx: i64 = c.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND tbl_name = 'media'", [], |r| r.get(0)).unwrap();
        assert!(idx >= 4, "{idx}");
        let bytes = serialize(&c).unwrap();
        let c2 = deserialize(&bytes).unwrap();
        let n2: i64 = c2.query_row("SELECT COUNT(*) FROM media", [], |r| r.get(0)).unwrap();
        assert_eq!(n2, 2);
    }

    #[test]
    fn v10_keeps_faces_and_adds_the_model() {
        let c = create_empty().unwrap();
        c.execute("INSERT INTO media(object_id, kind, original_name, ext, size, sha256, imported_at) VALUES ('o', 'image', 'a', 'jpg', 1, 'h', 0)", []).unwrap();
        c.execute("INSERT INTO faces(media_id, x, y, w, h, score, descriptor) VALUES (1, 0, 0, 1, 1, 1, x'00')", []).unwrap();
        // Back to how a v9 library looked, then upgrade again.
        c.execute_batch(
            "DROP INDEX faces_model; DROP INDEX faces_named; ALTER TABLE faces DROP COLUMN model; ALTER TABLE faces DROP COLUMN auto; \
             ALTER TABLE faces DROP COLUMN named_at; ALTER TABLE faces DROP COLUMN hidden; ALTER TABLE media DROP COLUMN faces_model; \
             DROP TABLE face_not_same; PRAGMA user_version = 9;",
        )
        .unwrap();
        migrate(&c).unwrap();
        let (m, a, h, fm): (i64, i64, i64, i64) = c
            .query_row("SELECT f.model, f.auto, f.hidden, m.faces_model FROM faces f JOIN media m ON m.id = f.media_id", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap();
        assert_eq!((m, a, h, fm), (0, 0, 0, 0));
        c.execute("INSERT INTO face_not_same(a, b) VALUES (1, 2)", []).unwrap();
        // A library without the faces table still upgrades.
        c.execute_batch("DROP TABLE face_rejects; DROP TABLE faces; DROP TABLE face_not_same; PRAGMA user_version = 9;").unwrap();
        migrate(&c).unwrap();
        let v: i64 = c.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(v, SCHEMA_VERSION);
    }

    #[test]
    fn v11_adds_the_sketch_column() {
        let c = create_empty().unwrap();
        c.execute("INSERT INTO media(object_id, kind, original_name, ext, size, sha256, imported_at) VALUES ('o', 'image', 'a', 'jpg', 1, 'h', 0)", []).unwrap();
        c.execute_batch("DROP INDEX media_need_sketch; ALTER TABLE media DROP COLUMN sketch; PRAGMA user_version = 10;").unwrap();
        migrate(&c).unwrap();
        let s: Option<String> = c.query_row("SELECT sketch FROM media", [], |r| r.get(0)).unwrap();
        assert_eq!(s, None);
        // Running it again (column already there) is fine.
        c.execute_batch("PRAGMA user_version = 10;").unwrap();
        migrate(&c).unwrap();
        let v: i64 = c.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert!(v >= 11);
    }

    #[test]
    fn v12_adds_tiny_clips_and_keeps_preview_strips() {
        let c = create_empty().unwrap();
        c.execute(
            "INSERT INTO media(object_id, kind, original_name, ext, size, sha256, imported_at, preview_object_id) \
             VALUES ('o', 'video', 'a', 'mp4', 1, 'h', 0, 'strip')",
            [],
        )
        .unwrap();
        c.execute_batch("DROP INDEX media_need_previews; DROP INDEX media_need_gif_clips; DROP INDEX media_clips; ALTER TABLE media DROP COLUMN tiny_object_id; PRAGMA user_version = 11;").unwrap();
        migrate(&c).unwrap();
        let (p, t): (String, Option<String>) =
            c.query_row("SELECT preview_object_id, tiny_object_id FROM media", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((p.as_str(), t), ("strip", None));
        let v: i64 = c.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        // Running it again (or with the column already there) changes nothing.
        migrate(&c).unwrap();
        c.execute_batch("PRAGMA user_version = 11;").unwrap();
        migrate(&c).unwrap();
    }

    fn stats(c: &Connection) -> Vec<(i64, i64, i64)> {
        c.prepare("SELECT folder_id, items, bytes FROM folder_stats WHERE items <> 0 OR bytes <> 0 ORDER BY folder_id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    #[test]
    fn v13_counts_folders_with_triggers_through_every_change() {
        let c = create_empty().unwrap();
        for (id, name) in [(1, "A"), (2, "B")] {
            c.execute("INSERT INTO folders(id, name, created_at) VALUES (?, ?, 0)", rusqlite::params![id, name]).unwrap();
        }
        let add = |folder: Option<i64>, size: i64| {
            c.execute(
                "INSERT INTO media(object_id, folder_id, kind, original_name, ext, size, sha256, imported_at) VALUES (lower(hex(randomblob(16))), ?, 'image', 'a', 'jpg', ?, 'h', 0)",
                rusqlite::params![folder, size],
            )
            .unwrap();
            c.last_insert_rowid()
        };
        let a1 = add(Some(1), 10);
        let a2 = add(Some(1), 5);
        let top = add(None, 7);
        assert_eq!(stats(&c), vec![(1, 2, 15)]);
        // Move, trash, restore, change size, delete, move to top level.
        c.execute("UPDATE media SET folder_id = 2 WHERE id = ?", [a2]).unwrap();
        assert_eq!(stats(&c), vec![(1, 1, 10), (2, 1, 5)]);
        c.execute("UPDATE media SET deleted_at = 1 WHERE id = ?", [a1]).unwrap();
        assert_eq!(stats(&c), vec![(2, 1, 5)]);
        c.execute("UPDATE media SET folder_id = 2 WHERE id = ?", [a1]).unwrap(); // moved while in the trash
        assert_eq!(stats(&c), vec![(2, 1, 5)]);
        c.execute("UPDATE media SET deleted_at = NULL WHERE id = ?", [a1]).unwrap();
        assert_eq!(stats(&c), vec![(2, 2, 15)]);
        c.execute("UPDATE media SET size = 100 WHERE id = ?", [a1]).unwrap();
        assert_eq!(stats(&c), vec![(2, 2, 105)]);
        c.execute("UPDATE media SET folder_id = 1, deleted_at = 5, size = 1 WHERE id = ?", [a2]).unwrap();
        assert_eq!(stats(&c), vec![(2, 1, 100)]);
        c.execute("DELETE FROM media WHERE id = ?", [a2]).unwrap();
        c.execute("UPDATE media SET folder_id = 1 WHERE id = ?", [top]).unwrap();
        assert_eq!(stats(&c), vec![(1, 1, 7), (2, 1, 100)]);
        c.execute("UPDATE media SET folder_id = NULL WHERE id = ?", [a1]).unwrap();
        c.execute("UPDATE media SET original_name = 'b', favourite = 1", []).unwrap(); // not counted
        assert_eq!(stats(&c), vec![(1, 1, 7)]);
        assert!(check_folder_stats(&c).unwrap());
        // Deleting a folder forever forgets its row; a wrong count is put right.
        c.execute("DELETE FROM media WHERE folder_id = 1", []).unwrap();
        c.execute("DELETE FROM folders WHERE id = 1", []).unwrap();
        assert_eq!(c.query_row("SELECT COUNT(*) FROM folder_stats WHERE folder_id = 1", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        add(Some(2), 3);
        c.execute("UPDATE folder_stats SET items = 9", []).unwrap();
        assert!(!check_folder_stats(&c).unwrap());
        assert_eq!(stats(&c), vec![(2, 1, 3)]);
        // Survives saving and loading.
        let c2 = deserialize(&serialize(&c).unwrap()).unwrap();
        c2.execute("INSERT INTO media(object_id, folder_id, kind, original_name, ext, size, sha256, imported_at) VALUES ('x', 2, 'image', 'a', 'jpg', 4, 'h', 0)", []).unwrap();
        assert_eq!(stats(&c2), vec![(2, 2, 7)]);
    }

    #[test]
    fn v13_upgrade_counts_folders_and_what_smart_search_left_goes_with_v23() {
        let c = create_empty().unwrap();
        c.execute("INSERT INTO folders(id, name, created_at) VALUES (1, 'A', 0)", []).unwrap();
        for (i, deleted) in [(1, None), (2, Some(5)), (3, None)] {
            c.execute(
                "INSERT INTO media(id, object_id, folder_id, kind, original_name, ext, size, sha256, imported_at, deleted_at) VALUES (?1, ?1, 1, 'image', 'a', 'jpg', 10, 'h', 0, ?2)",
                rusqlite::params![i, deleted],
            )
            .unwrap();
        }
        // Back to how a v12 library looked, then upgrade again.
        c.execute_batch(
            "DROP TRIGGER folder_stats_add; DROP TRIGGER folder_stats_remove; DROP TRIGGER folder_stats_change; DROP TRIGGER folder_stats_gone; \
             DROP TABLE folder_stats; DROP TABLE face_graph; ALTER TABLE clip DROP COLUMN f16; PRAGMA user_version = 12;",
        )
        .unwrap();
        c.execute_batch("INSERT INTO clip(media_id, vec) VALUES (1, zeroblob(2048)); UPDATE media SET clip_state = 1 WHERE id = 1;").unwrap();
        migrate(&c).unwrap();
        assert_eq!(stats(&c), vec![(1, 2, 20)]);
        assert!(has_column(&c, "clip", "f16").unwrap());
        let left: i64 = c.query_row("SELECT (SELECT COUNT(*) FROM clip) + (SELECT COUNT(*) FROM media WHERE clip_state <> 0)", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0);
        let ver: i64 = c.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(ver, SCHEMA_VERSION);
        // Running it again changes nothing.
        c.execute_batch("PRAGMA user_version = 12;").unwrap();
        migrate(&c).unwrap();
        assert_eq!(stats(&c), vec![(1, 2, 20)]);
    }

    #[test]
    fn v14_adds_thumbnail_pages_and_can_run_again() {
        let c = create_empty().unwrap();
        c.execute(
            "INSERT INTO thumb_bundles(object_id, folder_id, size, items, bytes, members, made_at) VALUES ('p', NULL, 0, 1, 10, x'00', 0)",
            [],
        )
        .unwrap();
        // A v12 library (no pages yet) upgrades.
        c.execute_batch("DROP TABLE thumb_bundles; PRAGMA user_version = 12;").unwrap();
        migrate(&c).unwrap();
        let v: i64 = c.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        let n: i64 = c.query_row("SELECT COUNT(*) FROM thumb_bundles", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
        // Pages already there (or run again from 13) are kept.
        c.execute(
            "INSERT INTO thumb_bundles(object_id, folder_id, size, items, bytes, members, made_at) VALUES ('p', 3, 1, 1, 10, x'00', 0)",
            [],
        )
        .unwrap();
        c.execute_batch("PRAGMA user_version = 13;").unwrap();
        migrate(&c).unwrap();
        let n: i64 = c.query_row("SELECT COUNT(*) FROM thumb_bundles", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn v15_adds_folder_banners() {
        let c = create_empty().unwrap();
        // (A fresh library comes up through every step, so it got them just now.)
        c.execute("INSERT INTO folders(name, created_at, note) VALUES ('Trips', 0, 'Summer')", []).unwrap();
        c.execute_batch("ALTER TABLE folders DROP COLUMN banner_y; PRAGMA user_version = 12;").unwrap();
        migrate(&c).unwrap();
        let (b, y, n): (Option<i64>, Option<f64>, String) =
            c.query_row("SELECT banner_media_id, banner_y, note FROM folders", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!((b, y, n.as_str()), (None, None, "Summer"));
        let v: i64 = c.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        // Again, and with a column missing at the current version: fine.
        c.execute_batch("ALTER TABLE folders DROP COLUMN banner_y;").unwrap();
        migrate(&c).unwrap();
        assert!(has_column(&c, "folders", "banner_y").unwrap());
        c.execute_batch("PRAGMA user_version = 12;").unwrap();
        migrate(&c).unwrap();
        // Deleting the banner's item for good clears it.
        c.execute("INSERT INTO media(object_id, kind, original_name, ext, size, sha256, imported_at) VALUES ('o', 'image', 'a', 'jpg', 1, 'h', 0)", [])
            .unwrap();
        c.execute("UPDATE folders SET banner_media_id = 1, banner_y = 0.4", []).unwrap();
        c.execute("DELETE FROM media", []).unwrap();
        let b: Option<i64> = c.query_row("SELECT banner_media_id FROM folders", [], |r| r.get(0)).unwrap();
        assert_eq!(b, None);
    }

    #[test]
    fn v16_adds_cover_framing() {
        let c = create_empty().unwrap();
        c.execute("INSERT INTO folders(name, created_at, note) VALUES ('Alex', 0, 'Friend')", []).unwrap();
        c.execute_batch("ALTER TABLE folders DROP COLUMN cover_zoom; ALTER TABLE folders DROP COLUMN cover_x; PRAGMA user_version = 15;").unwrap();
        migrate(&c).unwrap();
        let (x, y, z, n): (Option<f64>, Option<f64>, Option<f64>, String) =
            c.query_row("SELECT cover_x, cover_y, cover_zoom, note FROM folders", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap();
        assert_eq!((x, y, z, n.as_str()), (None, None, None, "Friend"));
        let v: i64 = c.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        // A framing that is there survives running it again (from 15, or with a column missing).
        c.execute("UPDATE folders SET cover_x = 0.25, cover_y = 0.75, cover_zoom = 2.0", []).unwrap();
        c.execute_batch("PRAGMA user_version = 15;").unwrap();
        migrate(&c).unwrap();
        c.execute_batch("ALTER TABLE folders DROP COLUMN cover_zoom;").unwrap();
        migrate(&c).unwrap();
        assert!(has_column(&c, "folders", "cover_zoom").unwrap());
        let (x, y): (f64, f64) = c.query_row("SELECT cover_x, cover_y FROM folders", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((x, y), (0.25, 0.75));
        let v: i64 = c.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(v, SCHEMA_VERSION);
    }

    // ---- poor faces tests (begin) ----
    #[test]
    fn v17_adds_poor_face_measures_and_can_run_again() {
        let c = create_empty().unwrap();
        c.execute("INSERT INTO media(object_id, kind, original_name, ext, size, sha256, imported_at, height) VALUES ('o', 'image', 'a', 'jpg', 1, 'h', 0, 1000)", []).unwrap();
        c.execute("INSERT INTO media(object_id, kind, original_name, ext, size, sha256, imported_at) VALUES ('p', 'image', 'b', 'jpg', 1, 'h', 0)", []).unwrap();
        c.execute("INSERT INTO faces(media_id, x, y, w, h, score, descriptor) VALUES (1, 0, 0, 0.1, 0.05, 1, x'00')", []).unwrap();
        c.execute("INSERT INTO faces(media_id, x, y, w, h, score, descriptor) VALUES (2, 0, 0, 0.1, 0.5, 1, x'00')", []).unwrap();
        // Back to how a v15 library looked (no v16 either), then upgrade.
        c.execute_batch("DROP INDEX faces_unmeasured; ALTER TABLE faces DROP COLUMN px; ALTER TABLE faces DROP COLUMN sharp; ALTER TABLE faces DROP COLUMN turn; PRAGMA user_version = 15;").unwrap();
        migrate(&c).unwrap();
        let v: i64 = c.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        let rows: Vec<(Option<f64>, Option<f64>, Option<f64>)> = c
            .prepare("SELECT px, sharp, turn FROM faces ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(rows, vec![(Some(50.0), None, None), (None, None, None)], "height filled in where the item's size is known");
        // Measured values survive running it again: from v15 or v16, with a column missing, or as it is.
        c.execute("UPDATE faces SET sharp = 12.5, turn = 30 WHERE id = 1", []).unwrap();
        for back in ["PRAGMA user_version = 15;", "PRAGMA user_version = 16;", "ALTER TABLE faces DROP COLUMN turn;", ""] {
            c.execute_batch(back).unwrap();
            migrate(&c).unwrap();
            assert!(has_column(&c, "faces", "turn").unwrap());
            let s: Option<f64> = c.query_row("SELECT sharp FROM faces WHERE id = 1", [], |r| r.get(0)).unwrap();
            assert_eq!(s, Some(12.5));
            let v: i64 = c.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
            assert_eq!(v, SCHEMA_VERSION);
        }
    }
    // ---- poor faces tests (end) ----

    #[test]
    fn v18_adds_saved_depth_maps_that_go_with_their_item() {
        let c = create_empty().unwrap();
        c.execute("INSERT INTO media(object_id, kind, original_name, ext, size, sha256, imported_at) VALUES ('o', 'image', 'a', 'jpg', 1, 'h', 0)", []).unwrap();
        // Back to how a v17 library looked, then upgrade.
        c.execute_batch("DROP TABLE derived; PRAGMA user_version = 17;").unwrap();
        assert!(!has_table(&c, "derived").unwrap());
        migrate(&c).unwrap();
        let v: i64 = c.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        let put = |kind: &str, model: &str, obj: &str| {
            c.execute(
                "INSERT INTO derived(media_id, kind, model, object_id, source, bytes, made_at) VALUES (1, ?1, ?2, ?3, 'o', 10, 0)",
                rusqlite::params![kind, model, obj],
            )
        };
        put("depth", "v2-small", "d1").unwrap();
        put("outline", "birefnet", "o1").unwrap();
        put("depth", "da3-mono-large", "d2").unwrap();
        assert!(put("depth", "v2-small", "d3").is_err(), "one per item, kind and model");
        assert!(put("height", "x", "d4").is_err(), "only the kinds it knows");
        // Rows survive running it again (from 17, or as it is) and saving.
        for back in ["PRAGMA user_version = 17;", ""] {
            c.execute_batch(back).unwrap();
            migrate(&c).unwrap();
            assert_eq!(c.query_row("SELECT COUNT(*) FROM derived", [], |r| r.get::<_, i64>(0)).unwrap(), 3);
        }
        let c = deserialize(&serialize(&c).unwrap()).unwrap();
        assert_eq!(c.query_row("SELECT COUNT(*) FROM derived", [], |r| r.get::<_, i64>(0)).unwrap(), 3);
        // Deleting the item for good takes its rows.
        c.execute("DELETE FROM media", []).unwrap();
        assert_eq!(c.query_row("SELECT COUNT(*) FROM derived", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    }

    #[test]
    fn v21_takes_layers_and_tracks_and_keeps_the_old_rows() {
        let c = create_empty().unwrap();
        c.execute("INSERT INTO media(object_id, kind, original_name, ext, size, sha256, imported_at) VALUES ('o', 'video', 'a', 'mp4', 1, 'h', 0)", []).unwrap();
        // Back to how a v20 library looked (the v18 table: depth and outline only), with a row in it.
        c.execute_batch(
            "DROP TABLE derived; PRAGMA user_version = 20;
             CREATE TABLE derived (
               media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
               kind TEXT NOT NULL CHECK (kind IN ('depth', 'outline')),
               model TEXT NOT NULL, object_id TEXT NOT NULL, source TEXT NOT NULL,
               bytes INTEGER NOT NULL, made_at INTEGER NOT NULL,
               PRIMARY KEY (media_id, kind, model)) WITHOUT ROWID;
             INSERT INTO derived VALUES (1, 'depth', 'v2-small', 'd1', 'o', 10, 5);",
        )
        .unwrap();
        let put = |kind: &str, model: &str| {
            c.execute(
                "INSERT INTO derived(media_id, kind, model, object_id, source, bytes, made_at) VALUES (1, ?1, ?2, 'x', 'o', 10, 0)",
                rusqlite::params![kind, model],
            )
        };
        assert!(put("track", "t.s0").is_err(), "the old table refuses it");
        assert!(!derived_takes_tracks(&c).unwrap());
        migrate(&c).unwrap();
        let v: i64 = c.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        assert!(derived_takes_tracks(&c).unwrap());
        // The old row is still there, and every kind is taken now.
        let old: (String, i64) = c.query_row("SELECT object_id, made_at FROM derived WHERE kind = 'depth'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(old, ("d1".to_string(), 5));
        for (k, m) in [("plate", "p"), ("fore", "f"), ("track", "t.i"), ("track", "t.s0")] {
            put(k, m).unwrap();
        }
        assert!(put("height", "x").is_err());
        // Its indexes are back; running it again changes nothing; deleting the item takes the rows.
        let idx: i64 = c.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name IN ('derived_kind', 'derived_object')", [], |r| r.get(0)).unwrap();
        assert_eq!(idx, 2);
        migrate(&c).unwrap();
        assert_eq!(c.query_row("SELECT COUNT(*) FROM derived", [], |r| r.get::<_, i64>(0)).unwrap(), 5);
        let c = deserialize(&serialize(&c).unwrap()).unwrap();
        c.execute("DELETE FROM media", []).unwrap();
        assert_eq!(c.query_row("SELECT COUNT(*) FROM derived", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    }

    #[test]
    fn v22_takes_music_and_any_file_and_keeps_everything() {
        let c = create_empty().unwrap();
        c.execute("INSERT INTO folders(id, name, created_at) VALUES (7, 'Trip', 0)", []).unwrap();
        c.execute(
            "INSERT INTO media(id, object_id, folder_id, kind, original_name, ext, size, sha256, imported_at, favourite, note, weight) \
             VALUES (1, 'o1', 7, 'image', 'a.jpg', 'jpg', 10, 'h1', 5, 1, 'hi', 3)",
            [],
        )
        .unwrap();
        c.execute("INSERT INTO media(id, object_id, folder_id, kind, original_name, ext, size, sha256, imported_at) VALUES (2, 'o2', 7, 'pdf', 'b.pdf', 'pdf', 20, 'h2', 6)", []).unwrap();
        c.execute("UPDATE folders SET cover_media_id = 1 WHERE id = 7", []).unwrap();
        c.execute("INSERT INTO tags(id, name) VALUES (1, 'sun')", []).unwrap();
        c.execute("INSERT INTO media_tags VALUES (1, 1)", []).unwrap();
        c.execute("INSERT INTO bookmarks(media_id, position_ms, created_at) VALUES (2, 5, 0)", []).unwrap();
        // Back to how a v21 library looked: five kinds only.
        rebuild_media_with_kinds(&c, "'image', 'gif', 'video', 'text', 'pdf'").unwrap();
        c.execute_batch("PRAGMA user_version = 21;").unwrap();
        let put = |c: &Connection, id: i64, kind: &str| {
            c.execute(
                "INSERT INTO media(id, object_id, folder_id, kind, original_name, ext, size, sha256, imported_at) VALUES (?1, ?2, 7, ?3, 'x', 'x', 1, 'h', 0)",
                rusqlite::params![id, format!("n{id}"), kind],
            )
        };
        assert!(put(&c, 3, "audio").is_err(), "the old table refuses music");
        assert!(!media_takes_files(&c).unwrap());
        let count_parts = |c: &Connection| -> i64 {
            c.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type IN ('index', 'trigger') AND tbl_name = 'media'", [], |r| r.get(0)).unwrap()
        };
        let parts_before = count_parts(&c);
        assert!(parts_before >= 8, "{parts_before}");
        let c = deserialize(&serialize(&c).unwrap()).unwrap();
        let v: i64 = c.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        assert!(media_takes_files(&c).unwrap());
        // Every row and column kept.
        let row: (String, i64, String, f64, i64) = c
            .query_row("SELECT original_name, favourite, note, weight, folder_id FROM media WHERE id = 1", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .unwrap();
        assert_eq!(row, ("a.jpg".to_string(), 1, "hi".to_string(), 3.0, 7));
        // Indexes and triggers are back.
        assert_eq!(count_parts(&c), parts_before);
        put(&c, 3, "audio").unwrap();
        put(&c, 4, "file").unwrap();
        assert!(put(&c, 5, "spreadsheet").is_err());
        // The folder counts follow (the triggers work).
        let n: i64 = c.query_row("SELECT items FROM folder_stats WHERE folder_id = 7", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 4);
        assert!(check_folder_stats(&c).unwrap());
        // References from other tables still work: deleting items takes their tags and marks.
        c.execute("DELETE FROM media WHERE id IN (1, 2)", []).unwrap();
        assert_eq!(c.query_row("SELECT COUNT(*) FROM media_tags", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        assert_eq!(c.query_row("SELECT COUNT(*) FROM bookmarks", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        let cover: Option<i64> = c.query_row("SELECT cover_media_id FROM folders WHERE id = 7", [], |r| r.get(0)).unwrap();
        assert_eq!(cover, None);
        // Running it again changes nothing.
        migrate(&c).unwrap();
        assert_eq!(c.query_row("SELECT COUNT(*) FROM media", [], |r| r.get::<_, i64>(0)).unwrap(), 2);
        assert_eq!(count_parts(&c), parts_before);
    }

    #[test]
    fn v20_adds_where_ordinary_files_are() {
        let c = create_empty().unwrap();
        c.execute("INSERT INTO plain_files(object_id, path) VALUES ('00112233445566778899aabbccddeeff', 'Trip/a.jpg')", []).unwrap();
        c.execute_batch("PRAGMA user_version = 19;").unwrap();
        migrate(&c).unwrap();
        let l = load_plain_files(&c).unwrap();
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].1.path, "Trip/a.jpg");
        c.execute_batch("DROP TABLE plain_files; PRAGMA user_version = 19;").unwrap();
        migrate(&c).unwrap();
        let v: i64 = c.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        assert!(load_plain_files(&c).unwrap().is_empty());
    }

    #[test]
    fn v19_not_the_same_person_goes_with_the_person_folder() {
        let c = create_empty().unwrap();
        for (id, name) in [(1, "Ann"), (2, "Bo"), (3, "Cy")] {
            c.execute("INSERT INTO folders(id, name, created_at, person) VALUES (?, ?, 0, 1)", rusqlite::params![id, name]).unwrap();
        }
        c.execute("INSERT INTO media(object_id, kind, original_name, ext, size, sha256, imported_at) VALUES ('o', 'image', 'a', 'jpg', 1, 'h', 0)", []).unwrap();
        c.execute("INSERT INTO media(object_id, kind, original_name, ext, size, sha256, imported_at) VALUES ('p', 'image', 'b', 'jpg', 1, 'h', 0)", []).unwrap();
        for m in [1, 1, 2] {
            c.execute("INSERT INTO faces(media_id, x, y, w, h, score, descriptor) VALUES (?, 0, 0, 1, 1, 1, x'00')", [m]).unwrap();
        }
        // A library written by an older build: the trigger tied to faces, and
        // a pair left behind by a person folder already gone (9).
        c.execute_batch(
            "DROP TRIGGER face_not_same_folder_gone; \
             CREATE TRIGGER face_not_same_gone AFTER DELETE ON faces BEGIN DELETE FROM face_not_same WHERE a = OLD.id OR b = OLD.id; END; \
             PRAGMA user_version = 18;",
        )
        .unwrap();
        c.execute_batch("INSERT INTO face_not_same VALUES (1, 3), (2, 3), (1, 9);").unwrap();
        migrate(&c).unwrap();
        let v: i64 = c.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        assert!(!has_trigger(&c, "face_not_same_gone").unwrap(), "the face trigger is removed");
        let n = |c: &Connection| c.query_row("SELECT COUNT(*) FROM face_not_same", [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(n(&c), 2, "the pair with a missing person went");
        // Faces come and go (same numbers as the people): the answers stay.
        let c = deserialize(&serialize(&c).unwrap()).unwrap();
        c.execute("DELETE FROM media WHERE id = 2", []).unwrap();
        c.execute("DELETE FROM faces", []).unwrap();
        assert_eq!(n(&c), 2);
        // Deleting a person folder for good takes its pairs.
        c.execute("DELETE FROM folders WHERE id = 3", []).unwrap();
        assert_eq!(n(&c), 0);
        migrate(&c).unwrap();
    }
    #[test]
    fn free_layouts_are_made_at_every_opening_without_a_new_format() {
        let c = create_empty().unwrap();
        c.execute_batch("DROP TABLE free_layouts;").unwrap();
        let c = deserialize(&serialize(&c).unwrap()).unwrap();
        let v: i64 = c.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(v, SCHEMA_VERSION, "the format number stays");
        c.execute("INSERT INTO free_layouts(name, settings_json) VALUES ('Tall + squares', '{}')", []).unwrap();
        let c = deserialize(&serialize(&c).unwrap()).unwrap();
        let n: i64 = c.query_row("SELECT COUNT(*) FROM free_layouts", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1, "kept across openings");
    }

    /// How SQLite would run a query (the "detail" column of EXPLAIN QUERY PLAN).
    pub(crate) fn plan(c: &Connection, sql: &str) -> String {
        let mut st = c.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let rows = st.query_map([], |r| r.get::<_, String>(3)).unwrap();
        rows.collect::<rusqlite::Result<Vec<_>>>().unwrap().join(" | ")
    }

    #[test]
    fn speed_indexes_are_made_at_every_opening_without_a_new_format() {
        let c = create_empty().unwrap();
        // An older library (made before them): they appear when it is opened.
        c.execute_batch("DROP INDEX media_need_thumb; DROP INDEX folders_parent; DROP INDEX face_rejects_folder;").unwrap();
        let c = deserialize(&serialize(&c).unwrap()).unwrap();
        let v: i64 = c.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(v, SCHEMA_VERSION, "the format number stays");
        for i in ["media_need_thumb", "folders_parent", "face_rejects_folder", "media_folder_items"] {
            let n: i64 = c.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = ?", [i], |r| r.get(0)).unwrap();
            assert_eq!(n, 1, "{i}");
        }
        // The background queues read only the items still waiting.
        let uses = |sql: &str, index: &str| {
            let p = plan(&c, sql);
            assert!(p.contains(index), "{sql}: {p}");
        };
        uses("SELECT id, kind FROM media WHERE thumb_object_id IS NULL ORDER BY id LIMIT 5", "media_need_thumb");
        uses(
            "SELECT DISTINCT thumb_object_id FROM media WHERE sketch IS NULL AND thumb_object_id IS NOT NULL AND thumb_object_id <> '' LIMIT 40",
            "media_need_sketch",
        );
        uses("SELECT id, object_id, ext, file_mtime FROM media WHERE taken_at IS NULL ORDER BY id LIMIT 40", "media_need_taken");
        uses("SELECT id FROM media WHERE faces_state = 2 AND deleted_at IS NULL ORDER BY id LIMIT 5", "media_faces_queued");
        uses(
            "SELECT id FROM media WHERE kind = 'video' AND (preview_object_id IS NULL OR tiny_object_id IS NULL) \
             AND deleted_at IS NULL AND thumb_object_id IS NOT NULL AND thumb_object_id <> '' ORDER BY id DESC LIMIT 5",
            "media_need_previews",
        );
        uses(
            "SELECT id FROM media WHERE kind = 'gif' AND tiny_object_id IS NULL AND NOT (size <= 9 AND IFNULL(width * height, 99) <= 9) \
             AND deleted_at IS NULL AND thumb_object_id IS NOT NULL AND thumb_object_id <> '' ORDER BY id DESC LIMIT 5",
            "media_need_gif_clips",
        );
        uses(
            "SELECT id FROM media WHERE kind = 'video' AND preview_object_id IS NOT NULL AND (tiny_object_id > '' AND MAX(IFNULL(width, 9999), \
             IFNULL(height, 9999)) > 480 AND NOT EXISTS (SELECT 1 FROM clips_sharp c WHERE c.object_id = media.tiny_object_id)) \
             AND deleted_at IS NULL AND thumb_object_id IS NOT NULL AND thumb_object_id <> '' ORDER BY id DESC LIMIT 5",
            "media_clips",
        );
        uses("SELECT id FROM folders WHERE parent_id = 3", "folders_parent");
        uses("SELECT id FROM folders WHERE cover_media_id = 3", "folders_cover");
        uses("SELECT face_id FROM face_rejects WHERE folder_id = 3", "face_rejects_folder");
        uses(
            "SELECT MAX(COALESCE(NULLIF(taken_at, 0), NULLIF(file_mtime, 0), imported_at)) FROM media WHERE folder_id = 3 AND deleted_at IS NULL",
            "media_folder_newest",
        );
        uses("SELECT id FROM media WHERE folder_id = 3 ORDER BY imported_at, id", "media_folder_items");
        // An item's free copies and the named faces are looked up too.
        uses("SELECT id FROM media m WHERE EXISTS(SELECT 1 FROM media c WHERE c.copy_of = m.id AND c.deleted_at IS NULL)", "media_copy_of");
        uses("SELECT COUNT(*), SUM(auto), SUM(hidden) FROM faces WHERE person_id IS NOT NULL", "COVERING INDEX faces_named");
        uses("SELECT media_id FROM faces WHERE sharp IS NULL AND frame_ms = 0", "INDEX faces_unmeasured");
    }

    #[test]
    fn questions_about_the_whole_library_read_it_straight_through() {
        let c = create_empty().unwrap();
        // As an older build leaves it: the index that misled them.
        c.execute_batch(
            "CREATE INDEX media_folder_dates ON media(folder_id, COALESCE(NULLIF(taken_at, 0), NULLIF(file_mtime, 0), imported_at)) WHERE deleted_at IS NULL;",
        )
        .unwrap();
        let sql = "SELECT m.id, m.original_name FROM media m WHERE m.deleted_at IS NULL ORDER BY m.imported_at DESC, m.id DESC";
        assert!(plan(&c, sql).contains("media_folder_dates"), "{}", plan(&c, sql));
        let c = deserialize(&serialize(&c).unwrap()).unwrap();
        let p = plan(&c, sql);
        assert!(p.contains("SCAN m") && !p.contains("INDEX"), "{p}");
        for sql in [
            "SELECT kind, COUNT(*), SUM(size) FROM media WHERE deleted_at IS NULL GROUP BY kind",
            "SELECT id, object_id FROM media WHERE deleted_at IS NULL",
        ] {
            let p = plan(&c, sql);
            assert!(p.contains("SCAN media") && !p.contains("INDEX"), "{sql}: {p}");
        }
    }

    #[test]
    fn the_library_may_grow_to_just_under_2_gb() {
        let c = deserialize(&serialize(&create_empty().unwrap()).unwrap()).unwrap();
        assert_eq!(size_limit(&c, -1), Some(MAX_LIBRARY_BYTES));
        for c in [c, create_empty().unwrap()] {
            let pages: i64 = c.query_row("PRAGMA max_page_count", [], |r| r.get(0)).unwrap();
            assert_eq!(pages, MAX_LIBRARY_BYTES / 4096);
        }
    }

    /// A question whose sort doesn't fit SQLite's own memory, read half way
    /// (while a temp file would be open). Returns the temp files open then.
    #[cfg(target_os = "linux")]
    fn temp_files_while_sorting(c: &Connection) -> Vec<String> {
        let mut st = c.prepare("SELECT name FROM notes ORDER BY name || id").unwrap();
        let mut rows = st.query([]).unwrap();
        for _ in 0..10 {
            rows.next().unwrap().unwrap();
        }
        std::fs::read_dir("/proc/self/fd")
            .unwrap()
            .flatten()
            .filter_map(|e| std::fs::read_link(e.path()).ok())
            .map(|p| p.to_string_lossy().into_owned())
            .filter(|p| p.contains("etilqs_"))
            .collect()
    }

    /// SQLite's temp files (unencrypted parts of the library) are never made.
    #[test]
    #[cfg(target_os = "linux")]
    fn big_sorts_never_write_a_temp_file() {
        let fill = |c: &Connection| {
            c.execute_batch(
                "CREATE TABLE notes(id INTEGER PRIMARY KEY, name TEXT); \
                 WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 40000) \
                 INSERT INTO notes SELECT i, printf('%05d some private name ', (i * 7919) % 40000) || hex(zeroblob(120)) FROM n;",
            )
            .unwrap();
        };
        for c in [create_empty().unwrap(), deserialize(&serialize(&create_empty().unwrap()).unwrap()).unwrap()] {
            fill(&c);
            assert_eq!(temp_files_while_sorting(&c), Vec::<String>::new());
        }
        // The check itself works: without the setting there is one.
        let plain = Connection::open_in_memory().unwrap();
        plain.execute_batch("PRAGMA temp_store = FILE;").unwrap();
        fill(&plain);
        assert!(!temp_files_while_sorting(&plain).is_empty());
    }

    #[test]
    fn temp_data_stays_in_memory() {
        for c in [create_empty().unwrap(), deserialize(&serialize(&create_empty().unwrap()).unwrap()).unwrap()] {
            let t: i64 = c.query_row("PRAGMA temp_store", [], |r| r.get(0)).unwrap();
            assert_eq!(t, 2, "2 = memory");
        }
    }

    #[test]
    fn tags_are_found_whatever_their_case_turkish_letters_too() {
        let c = create_empty().unwrap();
        c.execute("INSERT INTO folders(id, name, created_at) VALUES (1, 'A', 0)", []).unwrap();
        c.execute("INSERT INTO folders(id, name, created_at, parent_id) VALUES (2, 'B', 0, 1)", []).unwrap();
        for (m, f) in [(1, 1), (2, 2), (3, 2), (4, 2)] {
            c.execute(
                "INSERT INTO media(id, object_id, folder_id, kind, original_name, ext, size, sha256, imported_at) VALUES (?1, ?1, ?2, 'image', 'a', 'jpg', 1, 'h', 0)",
                [m, f],
            )
            .unwrap();
        }
        let tag = |name: &str, media: &[i64], folder: Option<i64>| {
            c.execute("INSERT OR IGNORE INTO tags(name) VALUES (?)", [name]).unwrap();
            let t: i64 = c.query_row("SELECT id FROM tags WHERE name = ?", [name], |r| r.get(0)).unwrap();
            for m in media {
                c.execute("INSERT INTO media_tags VALUES (?, ?)", [*m, t]).unwrap();
            }
            if let Some(f) = folder {
                c.execute("INSERT INTO folder_tags VALUES (?, ?)", [f, t]).unwrap();
            }
        };
        for (k, name) in ["Özlem", "İstanbul", "Şile", "ÇİÇEK", "Ğ Ü", "Isparta", "Beach"].into_iter().enumerate() {
            tag(name, &[k as i64 % 2 + 1], None);
        }
        for (asked, name, id) in [
            ("Özlem", "Özlem", 1), ("özlem", "Özlem", 1), ("İstanbul", "İstanbul", 2), ("istanbul", "İstanbul", 2), ("ISTANBUL", "İstanbul", 2),
            ("şile", "Şile", 1), ("çiçek", "ÇİÇEK", 2), (" ğ ü ", "Ğ Ü", 1), ("ısparta", "Isparta", 2), ("BEACH", "Beach", 1),
        ] {
            assert_eq!(search_by_tags(&c, &[asked]).unwrap(), vec![id], "{asked} finds {name}");
        }
        assert!(search_by_tags(&c, &["ankara"]).unwrap().is_empty());
        // Two tags that only differ in case are one word; every word must be there, from a folder too.
        tag("özlem", &[3], None);
        assert_eq!(search_by_tags(&c, &["ÖZLEM"]).unwrap(), vec![1, 3]);
        tag("Gezi", &[], Some(1));
        assert_eq!(search_by_tags(&c, &["gezi"]).unwrap(), vec![1, 2, 3, 4]);
        assert_eq!(search_by_tags(&c, &["GEZİ", "özlem", "Özlem"]).unwrap(), vec![1, 3]);
        assert!(search_by_tags(&c, &["gezi", "ankara"]).unwrap().is_empty());
        assert!(search_by_tags(&c, &["", "  "]).unwrap().is_empty());
    }
}
