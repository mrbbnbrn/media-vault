//! The open library, behind one lock, and who holds it: a hold (or a wait)
//! that takes long is written to diagnostics.log with the place in the code,
//! so "the window froze for a second" can be traced to what did it.
//!
//! Whoever holds it (or waits for it) runs at the ordinary priority: a polite
//! background thread (analyse.rs) hardly gets the processor while that is busy,
//! and everything else would wait for the library until it does.

use std::ops::{Deref, DerefMut};
use std::panic::Location;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use vault_core::db::Connection;

use crate::analyse::{FullSpeed, full_speed};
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
        let speed = full_speed();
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
        // (Written down once it is let go: nobody should wait for the log file.)
        let wait = (waited >= LONG).then(|| {
            let by = blocked_by.map(|(p, _)| place(p)).unwrap_or_else(|| "someone".into());
            format!("library: {} waited {} ms for it (first behind {by})", place(at), waited.as_millis())
        });
        DbGuard { guard: Some(guard), watched: Some((&self.holder, at, since)), wait, _speed: Some(speed) }
    }

    /// The library if nothing else holds it right now.
    #[track_caller]
    pub fn try_lock(&self) -> Option<DbGuard<'_>> {
        let at = Location::caller();
        let speed = full_speed();
        let guard = match self.db.try_lock() {
            Ok(g) => g,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return None,
        };
        let since = Instant::now();
        *self.holder.lock().unwrap_or_else(|e| e.into_inner()) = Some((at, since));
        Some(DbGuard { guard: Some(guard), watched: Some((&self.holder, at, since)), wait: None, _speed: Some(speed) })
    }
}

/// "cmd_faces.rs:120"
fn place(p: Place) -> String {
    let file = p.file().rsplit(['/', '\\']).next().unwrap_or(p.file());
    format!("{file}:{}", p.line())
}

/// The library, held until this is dropped.
pub struct DbGuard<'a> {
    /// Always there until it is dropped.
    guard: Option<MutexGuard<'a, Connection>>,
    watched: Option<(&'a Holder, Place, Instant)>,
    /// The line about waiting long for it.
    wait: Option<String>,
    /// Last: a polite thread is only slow again once the library is let go.
    _speed: Option<FullSpeed>,
}

impl DbGuard<'_> {
    /// Let the library go. Returns what there is to write down about it.
    fn release(&mut self) -> Vec<String> {
        let mut lines: Vec<String> = self.wait.take().into_iter().collect();
        if let Some((holder, at, since)) = self.watched.take() {
            *holder.lock().unwrap_or_else(|e| e.into_inner()) = None;
            let held = since.elapsed();
            if held >= LONG {
                lines.push(format!("library: {} held it for {} ms", place(at), held.as_millis()));
            }
        }
        self.guard = None;
        lines
    }
}

impl<'a> From<MutexGuard<'a, Connection>> for DbGuard<'a> {
    /// A bare library (tests): nothing is watched.
    fn from(guard: MutexGuard<'a, Connection>) -> Self {
        Self { guard: Some(guard), watched: None, wait: None, _speed: None }
    }
}

impl Deref for DbGuard<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.guard.as_ref().expect("held until it is dropped")
    }
}

impl DerefMut for DbGuard<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        self.guard.as_mut().expect("held until it is dropped")
    }
}

impl Drop for DbGuard<'_> {
    fn drop(&mut self) {
        for line in self.release() {
            if LINES.allow(Instant::now()) {
                diaglog::note(&line);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_about_a_long_hold_comes_after_letting_go() {
        let lib = Library::new(Connection::open_in_memory().unwrap());
        let mut g = lib.lock();
        assert!(g.wait.is_none());
        g.wait = Some("waited".into());
        let (holder, at, since) = g.watched.unwrap();
        g.watched = Some((holder, at, since - LONG));
        let lines = g.release();
        // The guard is still here, the library is free already.
        assert!(lib.try_lock().is_some());
        assert!(lines.len() == 2 && lines[0] == "waited" && lines[1].contains("held it for"), "{lines:?}");
        assert!(g.release().is_empty(), "said once");
        drop(g);
        assert!(lib.lock().release().is_empty(), "an ordinary hold: nothing to say");
    }

    #[test]
    fn a_polite_thread_holds_the_library_at_the_ordinary_priority() {
        std::thread::spawn(|| {
            let slow = || crate::analyse::BACKGROUND.get();
            let lib = Library::new(Connection::open_in_memory().unwrap());
            crate::analyse::polite_thread();
            assert!(slow());
            // Made in one place, let go in another.
            let g = {
                let g = lib.lock();
                assert!(!slow());
                g
            };
            assert!(!slow());
            std::thread::scope(|s| {
                s.spawn(|| {
                    crate::analyse::polite_thread();
                    assert!(lib.try_lock().is_none());
                    assert!(slow(), "it didn't get it: polite again");
                });
            });
            // The first one kept while something else wants the ordinary priority as well.
            let fast = crate::analyse::full_speed();
            drop(g);
            assert!(!slow());
            drop(fast);
            assert!(slow());
            drop(lib.try_lock().unwrap());
            assert!(slow());
            let mut g = lib.lock();
            g.release();
            assert!(!slow(), "only after the library is let go");
            drop(g);
            assert!(slow());
        })
        .join()
        .unwrap();
    }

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
