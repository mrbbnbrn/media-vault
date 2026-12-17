//! The open library, behind one lock, and who holds it: a hold (or a wait)
//! that takes long is written to diagnostics.log with the place in the code,
//! so "the window froze for a second" can be traced to what did it.

use std::ops::{Deref, DerefMut};
use std::panic::Location;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use vault_core::db::Connection;

use crate::diaglog::{self, Few};

/// Holding the library (or waiting for it) longer than this is noted.
const LONG: Duration = Duration::from_millis(400);
static LINES: Few = Few::per_minute(10);

type Place = &'static Location<'static>;
/// Who holds the library now, and since when.
type Holder = Mutex<Option<(Place, Instant)>>;

pub struct Library {
    db: Mutex<Connection>,
    holder: Holder,
}

impl Library {
    pub fn new(db: Connection) -> Self {
        Self { db: Mutex::new(db), holder: Mutex::new(None) }
    }

    /// Wait for the library and hold it until the guard is dropped.
    #[track_caller]
    pub fn lock(&self) -> DbGuard<'_> {
        let at = Location::caller();
        let t0 = Instant::now();
        let (guard, blocked_by) = match self.db.try_lock() {
            Ok(g) => (g, None),
            Err(std::sync::TryLockError::Poisoned(e)) => (e.into_inner(), None),
            Err(std::sync::TryLockError::WouldBlock) => {
                let by = *self.holder.lock().unwrap_or_else(|e| e.into_inner());
                (self.db.lock().unwrap_or_else(|e| e.into_inner()), by)
            }
        };
        let since = Instant::now();
        *self.holder.lock().unwrap_or_else(|e| e.into_inner()) = Some((at, since));
        let waited = since.duration_since(t0);
        if waited >= LONG && LINES.allow(since) {
            let by = blocked_by.map(|(p, _)| place(p)).unwrap_or_else(|| "someone".into());
            diaglog::note(&format!("library: {} waited {} ms for it (first behind {by})", place(at), waited.as_millis()));
        }
        DbGuard { guard, watched: Some((&self.holder, at, since)) }
    }

    /// The library if nothing else holds it right now.
    #[track_caller]
    pub fn try_lock(&self) -> Option<DbGuard<'_>> {
        let at = Location::caller();
        let guard = match self.db.try_lock() {
            Ok(g) => g,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return None,
        };
        let since = Instant::now();
        *self.holder.lock().unwrap_or_else(|e| e.into_inner()) = Some((at, since));
        Some(DbGuard { guard, watched: Some((&self.holder, at, since)) })
    }
}

/// "cmd_faces.rs:120"
fn place(p: Place) -> String {
    let file = p.file().rsplit(['/', '\\']).next().unwrap_or(p.file());
    format!("{file}:{}", p.line())
}

/// The library, held until this is dropped.
pub struct DbGuard<'a> {
    guard: MutexGuard<'a, Connection>,
    watched: Option<(&'a Holder, Place, Instant)>,
}

impl<'a> From<MutexGuard<'a, Connection>> for DbGuard<'a> {
    /// A bare library (tests): nothing is watched.
    fn from(guard: MutexGuard<'a, Connection>) -> Self {
        Self { guard, watched: None }
    }
}

impl Deref for DbGuard<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        &self.guard
    }
}

impl DerefMut for DbGuard<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        &mut self.guard
    }
}

impl Drop for DbGuard<'_> {
    fn drop(&mut self) {
        let Some((holder, at, since)) = self.watched else { return };
        *holder.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let held = since.elapsed();
        if held >= LONG && LINES.allow(Instant::now()) {
            diaglog::note(&format!("library: {} held it for {} ms", place(at), held.as_millis()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_who_holds_the_library() {
        let lib = Library::new(Connection::open_in_memory().unwrap());
        {
            let mut g = lib.lock();
            let line = line!() - 1;
            let (p, _) = lib.holder.lock().unwrap().unwrap();
            assert_eq!(place(p), format!("dbguard.rs:{line}"), "the caller's place, not this file's lock()");
            g.execute_batch("CREATE TABLE t(x)").unwrap();
            let tx = g.transaction().unwrap();
            tx.execute("INSERT INTO t VALUES (1)", []).unwrap();
            tx.commit().unwrap();
        }
        assert!(lib.holder.lock().unwrap().is_none(), "let go");
        std::thread::scope(|s| {
            let g = lib.lock();
            assert!(lib.try_lock().is_none(), "held: not waited for");
            let other = s.spawn(|| lib.lock().query_row("SELECT COUNT(*) FROM t", [], |r| r.get::<_, i64>(0)).unwrap());
            std::thread::sleep(Duration::from_millis(30));
            drop(g);
            assert_eq!(other.join().unwrap(), 1);
            assert!(lib.try_lock().is_some());
        });
    }
}
