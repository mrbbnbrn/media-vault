//! Imports that a lock, sleep or a closed app cut short.
//!
//! Each import is written down inside the encrypted library when it starts
//! (what, where to, how far it is) and taken out when it ends or is stopped by
//! hand. What is still there after an unlock was cut short: the window offers
//! once to go on (resumeimport.ts). An archive's password is never kept.

use std::sync::Mutex;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::import::Job;
use crate::library::{self, R};
use crate::session::Session;
use crate::util::{now_ms, now_secs, quietly, sql_err as e, whole};
use crate::{Shared, blocking, sess};

/// Settings keys: what was asked for, and how far it is ("1240/5000"; apart, as it changes all the time).
const WHAT: &str = "import:rest:";
const FAR: &str = "import:far:";

/// The ones running now (they aren't left over).
static RUNNING: Mutex<Vec<i64>> = Mutex::new(Vec::new());

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Unfinished {
    pub id: i64,
    pub paths: Vec<String>,
    pub target: Option<i64>,
    pub archive_folder: bool,
    pub keep_archives: bool,
    /// It was given an archive password (asked for again).
    pub password: bool,
    /// When it began (seconds since 1970).
    pub since: i64,
    #[serde(default)]
    pub done: usize,
    #[serde(default)]
    pub total: usize,
}

fn put(conn: &Connection, key: &str, id: i64, value: &str) -> rusqlite::Result<usize> {
    conn.execute(
        "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![format!("{key}{id}"), value],
    )
}

fn all(conn: &Connection) -> R<Vec<Unfinished>> {
    let rows: Vec<(String, String)> = conn
        .prepare("SELECT key, value FROM settings WHERE key LIKE 'import:rest:%'")
        .map_err(e)?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    let mut out = Vec::new();
    for (_, v) in rows {
        let Ok(mut u) = serde_json::from_str::<Unfinished>(&v) else { continue };
        let far: Option<String> = conn.query_row("SELECT value FROM settings WHERE key = ?", [format!("{FAR}{}", u.id)], |r| r.get(0)).optional().map_err(e)?;
        if let Some((d, t)) = far.as_deref().and_then(|f| f.split_once('/')) {
            (u.done, u.total) = (d.parse().unwrap_or(0), t.parse().unwrap_or(0));
        }
        out.push(u);
    }
    out.sort_by_key(|u| u.id);
    Ok(out)
}

/// Write an import down before it starts. `before`: it goes on with this one
/// (whose note goes). Returns its number.
pub fn begin(s: &Session, job: &Job, before: Option<&Unfinished>) -> R<i64> {
    let db = s.db();
    let id = whole(&db, |c| {
        let id = now_ms().max(all(c)?.last().map_or(0, |u| u.id + 1));
        let u = Unfinished {
            id,
            paths: job.paths.clone(),
            target: job.target,
            archive_folder: job.archive_folder,
            keep_archives: job.keep_archives,
            password: job.password.is_some(),
            since: before.map_or_else(now_secs, |b| b.since),
            done: 0,
            total: 0,
        };
        put(c, WHAT, id, &serde_json::to_string(&u).map_err(|x| x.to_string())?).map_err(e)?;
        if let Some(b) = before {
            put(c, FAR, id, &format!("{}/{}", b.done, b.total)).map_err(e)?;
            end(c, b.id)?;
        }
        Ok(id)
    })?;
    drop(db);
    RUNNING.lock().unwrap_or_else(|x| x.into_inner()).push(id);
    s.mark_dirty();
    Ok(id)
}

/// How far it is (called a few times a second; the import itself sees to saving).
pub fn far(conn: &Connection, id: i64, done: usize, total: usize) {
    let _ = quietly(conn, |c| put(c, FAR, id, &format!("{done}/{total}")));
}

/// It ended: nothing to go on with.
pub fn end(conn: &Connection, id: i64) -> R<()> {
    conn.execute("DELETE FROM settings WHERE key IN (?1, ?2)", params![format!("{WHAT}{id}"), format!("{FAR}{id}")]).map_err(e)?;
    Ok(())
}

/// It isn't running any more (ended or cut short).
pub fn stopped(id: i64) {
    RUNNING.lock().unwrap_or_else(|x| x.into_inner()).retain(|x| *x != id);
}

/// Those cut short, the oldest first. One whose folder was deleted since isn't offered.
pub fn left(conn: &Connection) -> R<Vec<Unfinished>> {
    let running = RUNNING.lock().unwrap_or_else(|x| x.into_inner()).clone();
    let mut out = Vec::new();
    for u in all(conn)? {
        if !running.contains(&u.id) && u.target.map_or(Ok(true), |f| library::folder_exists(conn, f))? {
            out.push(u);
        }
    }
    Ok(out)
}

pub fn find(conn: &Connection, id: i64) -> Option<Unfinished> {
    left(conn).ok()?.into_iter().find(|u| u.id == id)
}

/// The imports a lock or a closed app cut short.
#[tauri::command]
pub(crate) async fn imports_unfinished(state: State<'_, Shared>) -> Result<Vec<Unfinished>, String> {
    crate::read_db(state.inner(), left).await
}

/// They were offered once: not again.
#[tauri::command]
pub(crate) async fn imports_forget(state: State<'_, Shared>, ids: Vec<i64>) -> Result<(), String> {
    let s = sess(state.inner())?;
    blocking(move || {
        {
            let db = s.db();
            let running = RUNNING.lock().unwrap_or_else(|x| x.into_inner()).clone();
            for id in ids.iter().filter(|id| !running.contains(id)) {
                end(&db, *id)?;
            }
        }
        s.mark_dirty();
        Ok(())
    })
    .await
}
