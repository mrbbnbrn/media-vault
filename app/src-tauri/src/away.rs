//! What the vault does for itself while nobody is at the PC (no key, no mouse
//! for two minutes, no film running), and stops when someone is back:
//!
//! - space is given back from packs with only a little of it unused (storage.rs);
//! - the vault is checked for damage a few GB at a time, all of it about once
//!   a month. A damaged original is put right from the second copy when there
//!   is one; what is left is said once, when someone is there to read it;
//! - the second copy is read back in the same way, when its drive is there.

use std::cell::Cell;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::integrity::{self, LastCheck, Limits, Report};
use crate::session::Session;
use crate::{Shared, closing, diaglog, second, storage, userbusy, util};

const LOOK_EVERY: Duration = Duration::from_secs(20);
/// Between two parts of the check.
const REST: Duration = Duration::from_secs(4 * 3600);
/// After something went wrong (a drive that doesn't answer).
const REST_AFTER_TROUBLE: Duration = Duration::from_secs(12 * 3600);
/// One part of the check: this much, or a twentieth of a big vault.
const PART: u64 = 3_000_000_000;
const PARTS: u64 = 20;
const DAY_MS: i64 = 86_400_000;
/// The whole vault is looked at again after this long.
const CHECK_EVERY: i64 = 30 * DAY_MS;

/// When space was last given back like this (milliseconds since 1970).
const DEEP_KEY: &str = "reclaim:away_at";
const FOUND_KEY: &str = "check:found";

/// How much of a vault (or its copy) of this size one part is.
pub fn part_of(size: u64) -> u64 {
    PART.max(size / PARTS)
}

/// What the checks nobody asked for found.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Found {
    /// Items to tell about, and what is wrong with them.
    new: Vec<(i64, String)>,
    told: Vec<i64>,
    /// Put right from the second copy, not told yet.
    repaired: usize,
}

fn get<T: serde::de::DeserializeOwned>(c: &Connection, key: &str) -> Option<T> {
    let v: Option<String> = c.query_row("SELECT value FROM settings WHERE key = ?", [key], |r| r.get(0)).ok();
    serde_json::from_str(&v?).ok()
}

fn put<T: Serialize>(s: &Session, key: &str, value: &T) {
    let Ok(json) = serde_json::to_string(value) else { return };
    util::quietly(&s.db(), |c| {
        let _ = c.execute("INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", [key, &json]);
    });
    s.mark_dirty_soft();
}

/// Is there something to check? The rest of a check that was begun, or all of it once a month.
fn check_due(last: Option<&LastCheck>, begun: bool, now: i64) -> bool {
    // (A date in the future: the clock was wrong then.)
    begun || last.is_none_or(|l| !l.whole || now - l.at >= CHECK_EVERY || l.at > now + DAY_MS)
}

/// Once a day is enough.
fn deep_due(at: Option<i64>, now: i64) -> bool {
    at.is_none_or(|t| now - t >= DAY_MS || t > now + DAY_MS)
}

/// Someone pressed "Check now" and read what was found: not said again by itself.
pub fn seen(s: &Session, report: &Report) {
    let mut f: Found = get(&s.db(), FOUND_KEY).unwrap_or_default();
    f.new.clear();
    f.told.extend(report.damaged.iter().map(|d| d.id));
    f.told.sort_unstable();
    f.told.dedup();
    put(s, FOUND_KEY, &f);
}

/// One part of the check, while `go` holds. `repair`: put these items right from
/// the second copy (returns those that are good now). False: the drive doesn't answer.
fn check_part(s: &Session, most: u64, go: &dyn Fn() -> bool, repair: &dyn Fn(&[i64]) -> Vec<i64>) -> Result<bool, String> {
    let left = AtomicBool::new(false);
    let r = integrity::run_part(s, &left, &Limits { most, go })?;
    if s.is_closed() {
        return Ok(true);
    }
    let mut f: Found = get(&s.db(), FOUND_KEY).unwrap_or_default();
    let news: Vec<(i64, String)> =
        r.damaged.iter().filter(|d| !d.in_trash && !f.told.contains(&d.id) && !f.new.iter().any(|n| n.0 == d.id)).map(|d| (d.id, d.problem.clone())).collect();
    // (Also those found before, while the copy's drive wasn't there.)
    let ask: Vec<i64> = r.damaged.iter().map(|d| d.id).collect();
    let good = if ask.is_empty() { Vec::new() } else { repair(&ask) };
    if !good.is_empty() {
        diaglog::note(&format!("check by itself: {} damaged items put right from the second copy", good.len()));
        integrity::repaired(s, good.len());
    }
    let before = f.clone();
    f.new.extend(news);
    f.new.retain(|n| !good.contains(&n.0));
    f.repaired += good.len();
    if !r.cancelled && r.drive.is_none() {
        // The whole vault was looked at: what isn't damaged now can be news again later.
        f.told.retain(|id| r.damaged.iter().any(|d| d.id == *id));
    }
    f.told.retain(|id| !good.contains(id));
    if f != before {
        put(s, FOUND_KEY, &f);
    }
    Ok(r.drive.is_none())
}

/// What there is to say, once (None: nothing).
fn news(s: &Session) -> Option<Report> {
    let mut f: Found = get(&s.db(), FOUND_KEY)?;
    if f.new.is_empty() && f.repaired == 0 {
        return None;
    }
    let mut damaged = integrity::items_with(s, &f.new).ok()?;
    damaged.retain(|d| !d.in_trash);
    let report = Report { damaged, by_itself: true, repaired: f.repaired, ..Report::default() };
    f.told.extend(f.new.drain(..).map(|n| n.0));
    f.repaired = 0;
    put(s, FOUND_KEY, &f);
    (!report.damaged.is_empty() || report.repaired > 0).then_some(report)
}

pub fn start(inner: Shared, s: Arc<Session>) {
    if crate::selftest::enabled() {
        return;
    }
    std::thread::spawn(move || {
        crate::analyse::polite_thread();
        let mut rests = Rests::default();
        loop {
            let next = Instant::now() + LOOK_EVERY;
            while Instant::now() < next {
                std::thread::sleep(Duration::from_millis(500));
                if s.is_closed() {
                    return;
                }
            }
            look_after(&inner, &s, &mut rests);
        }
    });
}

/// Not again before these.
#[derive(Default)]
struct Rests {
    vault: Option<Instant>,
    copy: Option<Instant>,
    /// The copy's drive wasn't there (see `second::check_by_itself`).
    looked: Option<(u32, Instant)>,
}

fn resting(until: Option<Instant>) -> bool {
    until.is_some_and(|t| Instant::now() < t)
}

fn look_after(inner: &Shared, s: &Arc<Session>, rests: &mut Rests) {
    let cfg = || {
        let c = inner.config.lock().unwrap_or_else(|e| e.into_inner());
        (c.auto_reclaim, c.self_check)
    };
    if !userbusy::away() {
        // (Not in the middle of a check you asked for: that says it itself.)
        if let Some(_turn) = integrity::turn(false)
            && let Some(report) = news(s)
        {
            closing::tell("check-done", Ok::<Report, String>(report));
        }
        if let Some(said) = second::news(s) {
            closing::tell("second-done", said);
        }
        return;
    }
    // Asked before each job, and not while one runs: these look at the vault.
    let ready = || !s.in_trouble() && !s.waits_for_yes();
    let importing = || storage::someone_first() || !inner.imports.lock().unwrap_or_else(|e| e.into_inner()).is_empty();
    // Asked for every few megabytes (looked at a little less often), also in the
    // middle of a copy, while the pack is held that is written to. So nothing here
    // may wait for the vault: whoever has it may be waiting for that pack.
    let (last, still) = (Cell::new(Instant::now()), Cell::new(true));
    let go = || {
        if last.get().elapsed() >= Duration::from_millis(250) {
            last.set(Instant::now());
            still.set(userbusy::away() && !userbusy::now().paused && !s.is_closed() && !s.is_converting());
        }
        still.get()
    };
    if userbusy::now().paused || s.is_converting() || importing() || !ready() {
        return;
    }
    let now = util::now_ms();
    if cfg().0 && deep_due(get(&s.db(), DEEP_KEY), now) {
        match storage::reclaim_away(s, &inner.import_gate, &importing, &go) {
            // (Interrupted: the rest the next time nobody is there.)
            Ok(_) if go() => put(s, DEEP_KEY, &now),
            Ok(_) => return,
            Err(_) => put(s, DEEP_KEY, &now), // (in the log; tried again tomorrow)
        }
    }
    let wanted = || go() && cfg().1;
    // Interrupted by you: it goes on the next time you are away.
    let rest = |ok: bool| match ok {
        true if !wanted() => None,
        true => Some(Instant::now() + REST),
        false => Some(Instant::now() + REST_AFTER_TROUBLE),
    };
    if !wanted() || importing() || !ready() {
        return;
    }
    if !resting(rests.vault)
        && integrity::check_is_due(s, |last, begun| check_due(last, begun, now))
        && let Some(_turn) = integrity::turn(false)
    {
        let size: u64 = s.vault().pack_usage().map(|p| p.iter().map(|u| u.size).sum()).unwrap_or(0);
        // (A repair makes way for an import as well: it has the imports' turn.)
        let repair = |ids: &[i64]| second::repair_by_itself(inner, s, ids, &|| go() && !importing());
        rests.vault = rest(check_part(s, part_of(size), &wanted, &repair).unwrap_or(false));
    }
    if !wanted() || importing() || !ready() || resting(rests.copy) {
        return;
    }
    // (It may put files into a pack of the vault first: so `go`, as above.)
    if let Some(ok) = second::check_by_itself(inner, s, &mut rests.looked, &|| go() && !importing()) {
        rests.copy = rest(ok);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{import, session};
    use vault_core::{ObjectId, ObjectKind};

    fn vault(t: &std::path::Path, items: u8) -> Session {
        let (s, _) = session::create(t.to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        for i in 0..items {
            import::add_bytes(&s, None, &format!("{i}.jpg"), &vec![i; 9000]).unwrap();
        }
        s.save().unwrap();
        s
    }

    fn damage(s: &Session, name: &str) -> i64 {
        let (id, obj): (i64, String) = s.db().query_row("SELECT id, object_id FROM media WHERE original_name = ?", [name], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        let (path, off, len) = s.vault().object_location(ObjectKind::Media, &ObjectId::from_hex(&obj).unwrap()).unwrap();
        let mut raw = std::fs::read(&path).unwrap();
        raw[(off + len / 2) as usize] ^= 1;
        std::fs::write(path, raw).unwrap();
        id
    }

    fn due(s: &Session) -> bool {
        integrity::check_is_due(s, |last, begun| check_due(last, begun, util::now_ms()))
    }

    #[test]
    fn a_month_after_the_last_whole_check_and_until_one_that_was_begun_is_done() {
        let last = |at, whole| LastCheck { at, items: 1, damaged: 0, whole };
        let now = 1000 * DAY_MS;
        assert!(check_due(None, false, now));
        assert!(!check_due(Some(&last(now - 29 * DAY_MS, true)), false, now));
        assert!(check_due(Some(&last(now - 29 * DAY_MS, true)), true, now));
        assert!(check_due(Some(&last(now - 30 * DAY_MS, true)), false, now));
        assert!(check_due(Some(&last(now - DAY_MS, false)), false, now), "the drive stopped answering then");
        assert!(check_due(Some(&last(now + 400 * DAY_MS, true)), false, now), "a clock that was wrong");
        assert!(deep_due(None, now) && deep_due(Some(now - DAY_MS), now) && !deep_due(Some(now - DAY_MS + 1), now));
    }

    #[test]
    fn the_vault_is_checked_bit_by_bit_and_damage_is_told_once() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path(), 5);
        let none = |_: &[i64]| Vec::new();
        assert!(due(&s));
        // Nobody is away: nothing is read, nothing is lost.
        assert!(check_part(&s, 1, &|| false, &none).unwrap());
        // One item at a time (each is more than was asked for).
        for _ in 0..2 {
            assert!(check_part(&s, 1, &|| true, &none).unwrap());
        }
        assert!(due(&s) && news(&s).is_none(), "all is well: not a word");
        let bad = damage(&s, "3.jpg");
        for _ in 0..3 {
            assert!(check_part(&s, 1, &|| true, &none).unwrap());
        }
        assert!(!due(&s), "all of it was looked at");
        let said = news(&s).unwrap();
        assert_eq!((said.by_itself, said.damaged.len(), said.damaged[0].id), (true, 1, bad));
        assert!(news(&s).is_none(), "once");
        // The next month it is still damaged: known already.
        check_part(&s, u64::MAX, &|| true, &none).unwrap();
        assert!(news(&s).is_none());
        // Another one is news.
        damage(&s, "0.jpg");
        check_part(&s, u64::MAX, &|| true, &none).unwrap();
        assert_eq!(news(&s).unwrap().damaged.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["0.jpg"]);
    }

    #[test]
    fn a_damaged_file_is_put_right_from_the_second_copy() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path(), 3);
        let (a, b) = (damage(&s, "1.jpg"), damage(&s, "2.jpg"));
        let asked = std::cell::RefCell::new(Vec::new());
        check_part(&s, u64::MAX, &|| true, &|ids| {
            asked.borrow_mut().extend_from_slice(ids);
            vec![a]
        })
        .unwrap();
        assert_eq!(*asked.borrow(), [a, b]);
        let said = news(&s).unwrap();
        assert_eq!((said.repaired, said.damaged.iter().map(|d| d.id).collect::<Vec<_>>()), (1, vec![b]));
        assert!(news(&s).is_none());
        let last: LastCheck = get(&s.db(), "check:last").unwrap();
        assert_eq!((last.damaged, last.whole), (1, true));
    }

    #[test]
    fn what_a_check_of_yours_showed_is_not_said_again() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(t.path(), 2);
        damage(&s, "1.jpg");
        let r = integrity::run(&s, false, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        seen(&s, &r);
        check_part(&s, u64::MAX, &|| true, &|_| Vec::new()).unwrap();
        assert!(news(&s).is_none());
    }
}
