//! Small helpers shared by many modules.

use std::sync::{Condvar, Mutex};
use std::time::Duration;

/// A library error as the window shows it.
pub fn sql_err(err: rusqlite::Error) -> String {
    // SQLite calls this "database or disk is full", but it is held in memory: not the drive's fault.
    if err.sqlite_error_code() == Some(rusqlite::ErrorCode::DiskFull) {
        return "Library error: the library has grown to its largest size (2 GB), so nothing can be added. \
                Deleting face data (Settings, Storage) makes room."
            .into();
    }
    format!("Library error: {err}")
}

/// Seconds since 1970 (UTC).
pub fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Milliseconds since 1970 (UTC).
pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// "?,?,?": `n` placeholders for an SQL list.
pub fn placeholders(n: usize) -> String {
    vec!["?"; n].join(",")
}

/// A background loop's rest that something can cut short ("there is new
/// work"): `sleep` waits up to the time given or until `wake`, whichever
/// comes first; a wake while it wasn't sleeping cuts the next rest short.
pub struct Wake {
    woken: Mutex<bool>,
    cv: Condvar,
}

impl Wake {
    pub const fn new() -> Self {
        Self { woken: Mutex::new(false), cv: Condvar::new() }
    }

    pub fn wake(&self) {
        *self.woken.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.cv.notify_all();
    }

    pub fn sleep(&self, ms: u64) {
        let g = self.woken.lock().unwrap_or_else(|e| e.into_inner());
        let (mut g, _) = self.cv.wait_timeout_while(g, Duration::from_millis(ms), |woken| !*woken).unwrap_or_else(|e| e.into_inner());
        *g = false;
    }
}

/// Numbers for an SQL list: "1, 2, 3" (only numbers go into the SQL text).
pub fn id_list(ids: &[i64]) -> String {
    ids.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(", ")
}

/// A number for this database connection, different for every connection
/// the app ever opens (kept in a temporary table, which only this connection
/// sees and which is never saved). Work remembered for one library can then
/// never be mistaken for another's.
pub fn conn_token(conn: &rusqlite::Connection) -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    if let Ok(v) = conn.query_row("SELECT v FROM temp.mv_conn_token", [], |r| r.get::<_, i64>(0)) {
        return v as u64;
    }
    let v = NEXT.fetch_add(1, Ordering::SeqCst);
    let _ = conn.execute_batch(&format!("CREATE TEMP TABLE IF NOT EXISTS mv_conn_token(v INTEGER); DELETE FROM temp.mv_conn_token; INSERT INTO temp.mv_conn_token VALUES ({v});"));
    v
}

/// Identifies the library's contents as they are now: changes whenever
/// anything is written through this connection (every insert, update and
/// delete, including those made by triggers), except for [`quietly`] made
/// changes.
pub fn conn_state(conn: &rusqlite::Connection) -> (u64, u64) {
    let token = conn_token(conn);
    let quiet = QUIET.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(t, _)| *t == token).map_or(0, |(_, n)| *n);
    (token, conn.total_changes().saturating_sub(quiet))
}

/// Per connection (`conn_token`): how many of its changes were quiet ones.
static QUIET: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());

/// Run a small write that can't change a folder card or anybody's face name
/// (a view count, where a video was left off, a remembered view, a duel, a
/// fingerprint): `conn_state` stays as it was, so the folder cards kept in
/// memory stay good. Only for such writes: a change that does show on a
/// folder card, made in here, would leave the old card on screen.
pub fn quietly<T>(conn: &rusqlite::Connection, f: impl FnOnce(&rusqlite::Connection) -> T) -> T {
    let token = conn_token(conn);
    let counted = |q: &Vec<(u64, u64)>| q.iter().find(|(t, _)| *t == token).map_or(0, |(_, n)| *n);
    let before = conn.total_changes();
    let inside = counted(&QUIET.lock().unwrap_or_else(|e| e.into_inner()));
    let out = f(conn);
    let made = conn.total_changes().saturating_sub(before);
    let mut q = QUIET.lock().unwrap_or_else(|e| e.into_inner());
    // (One quiet write inside another has counted its own rows already.)
    let made = made.saturating_sub(counted(&q).saturating_sub(inside));
    if made > 0 {
        match q.iter_mut().find(|(t, _)| *t == token) {
            Some((_, n)) => *n += made,
            None => {
                // One library is open at a time (tests use a few more).
                if q.len() >= 64 {
                    q.remove(0);
                }
                q.push((token, made));
            }
        }
    }
    out
}

/// Several changes that happen together or not at all. Works inside another
/// one too (SQLite's own BEGIN doesn't): then it is a savepoint of the outer
/// one. Nothing stays unless `commit` is called.
pub struct Step<'c> {
    conn: &'c rusqlite::Connection,
    inner: bool,
    open: bool,
}

impl<'c> Step<'c> {
    pub fn begin(conn: &'c rusqlite::Connection) -> rusqlite::Result<Self> {
        let inner = !conn.is_autocommit();
        conn.execute_batch(if inner { "SAVEPOINT mv_step" } else { "BEGIN" })?;
        Ok(Step { conn, inner, open: true })
    }

    pub fn commit(mut self) -> rusqlite::Result<()> {
        self.conn.execute_batch(if self.inner { "RELEASE mv_step" } else { "COMMIT" })?;
        self.open = false;
        Ok(())
    }
}

impl std::ops::Deref for Step<'_> {
    type Target = rusqlite::Connection;
    fn deref(&self) -> &rusqlite::Connection {
        self.conn
    }
}

impl Drop for Step<'_> {
    fn drop(&mut self) {
        if self.open {
            let _ = self.conn.execute_batch(if self.inner { "ROLLBACK TO mv_step; RELEASE mv_step" } else { "ROLLBACK" });
        }
    }
}

/// Run `f` as one [`Step`]: if it fails, everything it changed is undone.
pub fn whole<T>(conn: &rusqlite::Connection, f: impl FnOnce(&rusqlite::Connection) -> Result<T, String>) -> Result<T, String> {
    let step = Step::begin(conn).map_err(sql_err)?;
    let out = f(&step)?;
    step.commit().map_err(sql_err)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_state_follows_every_change() {
        let a = rusqlite::Connection::open_in_memory().unwrap();
        let b = rusqlite::Connection::open_in_memory().unwrap();
        a.execute_batch("CREATE TABLE t(x)").unwrap();
        let s1 = conn_state(&a);
        assert_eq!(conn_state(&a), s1, "reading changes nothing");
        assert_ne!(conn_token(&a), conn_token(&b));
        a.execute("INSERT INTO t VALUES (1)", []).unwrap();
        assert_ne!(conn_state(&a), s1);
        // A quiet write leaves it as it is; the next ordinary one doesn't.
        let s2 = conn_state(&a);
        quietly(&a, |c| c.execute("UPDATE t SET x = 2", []).unwrap());
        assert_eq!(conn_state(&a), s2);
        a.execute("UPDATE t SET x = 3", []).unwrap();
        assert_ne!(conn_state(&a), s2);
        // A temporary table never reaches the saved library.
        let names: i64 = a.query_row("SELECT COUNT(*) FROM main.sqlite_master WHERE name = 'mv_conn_token'", [], |r| r.get(0)).unwrap();
        assert_eq!(names, 0);
    }

    #[test]
    fn quiet_changes_dont_count() {
        let a = rusqlite::Connection::open_in_memory().unwrap();
        a.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1), (2)").unwrap();
        let s = conn_state(&a);
        let n = quietly(&a, |c| c.execute("UPDATE t SET x = x + 1", []).unwrap());
        assert_eq!((n, conn_state(&a)), (2, s));
        // A quiet change doesn't hide a later one, nor one of another library.
        a.execute("INSERT INTO t VALUES (9)", []).unwrap();
        let later = conn_state(&a);
        assert_ne!(later, s);
        let b = rusqlite::Connection::open_in_memory().unwrap();
        b.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1)").unwrap();
        let sb = conn_state(&b);
        quietly(&a, |c| c.execute("DELETE FROM t", []).unwrap());
        assert_eq!((conn_state(&a), conn_state(&b)), (later, sb));
        // One inside another counts once: the next ordinary change still shows.
        a.execute("INSERT INTO t VALUES (5)", []).unwrap();
        let now = conn_state(&a);
        quietly(&a, |c| {
            quietly(c, |c| c.execute("UPDATE t SET x = 6", []).unwrap());
            c.execute("UPDATE t SET x = 7", []).unwrap()
        });
        assert_eq!(conn_state(&a), now);
        a.execute("INSERT INTO t VALUES (8)", []).unwrap();
        assert_ne!(conn_state(&a), now);
        b.execute("DELETE FROM t", []).unwrap();
        assert_ne!(conn_state(&b), sb);
    }

    #[test]
    fn a_step_is_undone_as_a_whole_also_inside_another() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE t(x)").unwrap();
        let all = || -> Vec<i64> { c.prepare("SELECT x FROM t ORDER BY x").unwrap().query_map([], |r| r.get(0)).unwrap().flatten().collect() };
        let add = |c: &rusqlite::Connection, x: i64| c.execute("INSERT INTO t VALUES (?)", [x]).unwrap();
        // The last of several parts fails: the first ones go too.
        let r: Result<(), String> = whole(&c, |c| {
            whole(c, |c| Ok(add(c, 1)))?;
            add(c, 2);
            whole(c, |c| {
                add(c, 3);
                Err("no".into())
            })
        });
        assert_eq!((r, all(), c.is_autocommit()), (Err("no".to_string()), vec![], true));
        // An inner part that fails and is put up with: only that one goes.
        whole(&c, |c| {
            add(c, 1);
            let _ = whole(c, |c| -> Result<(), String> {
                add(c, 2);
                Err("no".into())
            });
            whole(c, |c| Ok(add(c, 3)))?;
            Ok(())
        })
        .unwrap();
        assert_eq!((all(), c.is_autocommit()), (vec![1, 3], true));
        // Left without commit: undone.
        {
            let s = Step::begin(&c).unwrap();
            add(&s, 4);
        }
        assert_eq!((all(), c.is_autocommit()), (vec![1, 3], true));
    }

    #[test]
    fn a_wake_cuts_the_rest_short() {
        static W: Wake = Wake::new();
        let t = std::time::Instant::now();
        W.wake();
        W.sleep(10_000);
        assert!(t.elapsed() < Duration::from_secs(5), "woken before it slept");
        let t = std::time::Instant::now();
        W.sleep(30);
        assert!(t.elapsed() >= Duration::from_millis(25), "not woken: the whole rest");
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(50));
            W.wake();
        });
        let t = std::time::Instant::now();
        W.sleep(10_000);
        assert!(t.elapsed() < Duration::from_secs(5));
        assert_eq!(placeholders(3), "?,?,?");
        assert!(now_ms() / 1000 - now_secs() <= 1);
    }

    #[test]
    fn lists_of_numbers() {
        assert_eq!(id_list(&[]), "");
        assert_eq!(id_list(&[3, -1, 20]), "3, -1, 20");
    }
}
