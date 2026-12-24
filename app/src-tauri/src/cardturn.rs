//! Whose turn it is on the graphics card. One model at a time: two together
//! need twice the memory, and every time measured (gpuroom.rs) would be wrong.
//!
//! - **3D models and the upscaler** take a turn for a whole call (a picture, or
//!   some frames of a video): up to several seconds.
//! - **The face scan** runs thousands of tiny models (some 15 ms each). If it
//!   got one run between two long calls, a scan beside "Prepare 3D" would take
//!   hours. So it gets a share: after others had the card while it waited, it
//!   may go on for a third of that time, at most a second, before the next of
//!   them. With nobody waiting it just goes on, and whoever comes then waits
//!   for one tiny run only.
//! - **The upscaler** lends the card between two tiles (`Turn::lend`), so one
//!   large picture doesn't hold up the scan either.
//! - **Who goes first** when several wait: the depth of the picture on screen
//!   (it moves with that alone), then what else is for it, then what was asked
//!   for ahead or in the background, and last what needs the whole card for
//!   long (Real 3D, sharp.rs) (`Rank`).
//! - A model that runs on the **processor** keeps its turn (two of those would
//!   fight for the processor) but leaves the card to the faces (`Turn::off_card`).

use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The faces may go on for this part of the time they waited…
const SHARE: u32 = 3;
/// …but never longer than this at a time while somebody waits.
const MAX_SHARE: Duration = Duration::from_secs(1);
/// Their share is over when no face run came for this long (nothing left to scan, or slow pictures).
const GAP: Duration = Duration::from_millis(200);
/// When several others want the card one after the other, the faces come before the next one after waiting this long.
const PATIENCE: Duration = Duration::from_secs(2);
/// A long turn lends the card to faces that have waited this long.
const LEND_AFTER: Duration = Duration::from_secs(1);
/// Waiting longer than this is said in the progress line…
const HELD_UP: Duration = Duration::from_millis(300);
/// …for this long after the last time.
const SAID_FOR: Duration = Duration::from_secs(10);

/// What a turn is for: the smaller goes first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rank {
    /// The depth of the picture on screen: it can move as soon as that is there.
    Moves = 0,
    /// Anything else somebody waits for.
    Screen = 1,
    /// Pictures worked out ahead, and preparing in the background.
    Behind = 2,
    /// Real 3D (SHARP): every other model has to leave the card for it, so all of them go first.
    Last = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Card {
    /// Nobody has a turn.
    Free,
    /// Somebody has, and runs on the card.
    Taken,
    /// Whoever has the turn stands back while the faces have their share.
    Lent,
    /// Whoever has the turn runs on the processor.
    Unused,
}

/// The rules, without any waiting (tested with made-up times).
#[derive(Debug)]
struct State {
    card: Card,
    /// Since when it is `Taken`.
    since: Option<Instant>,
    /// How many wait in `turn`…
    waiting: usize,
    /// …and how many of each rank.
    ranks: [usize; 4],
    /// A face run is on the card.
    face_on: bool,
    /// A face run waits, since then.
    face_waits: Option<Instant>,
    /// How long the faces may go on next time.
    owed: Duration,
    /// Their share now: since when, how long.
    share: Option<(Instant, Duration)>,
    last_face: Option<Instant>,
    /// When a face run last had to wait for long.
    held_up: Option<Instant>,
}

impl State {
    const fn new() -> Self {
        State { card: Card::Free, since: None, waiting: 0, ranks: [0; 4], face_on: false, face_waits: None, owed: Duration::ZERO, share: None, last_face: None, held_up: None }
    }

    /// The faces are in the middle of their share (and have something to do).
    fn share_on(&self, now: Instant) -> bool {
        self.share.is_some_and(|(from, len)| now.duration_since(from) < len)
            && (self.face_on || self.face_waits.is_some() || self.last_face.is_some_and(|t| now.duration_since(t) < GAP))
    }

    fn overdue(&self, now: Instant) -> bool {
        self.face_waits.is_some_and(|t| now.duration_since(t) >= PATIENCE)
    }

    fn may_take(&self, now: Instant) -> bool {
        self.card == Card::Free && !self.face_on && !self.share_on(now) && !self.overdue(now)
    }

    /// Nobody who goes before this rank waits.
    fn is_next(&self, rank: Rank) -> bool {
        self.ranks[..rank as usize].iter().all(|n| *n == 0)
    }

    fn may_face(&self, now: Instant) -> bool {
        !self.face_on
            && match self.card {
                Card::Free => self.waiting == 0 || self.share_on(now) || self.overdue(now),
                Card::Taken => false,
                Card::Lent => self.share.is_none() || self.share_on(now),
                Card::Unused => true,
            }
    }

    fn take(&mut self, now: Instant) {
        (self.card, self.since, self.share) = (Card::Taken, Some(now), None);
    }

    /// The time the faces waited for this turn counts for their next share.
    fn owe(&mut self, now: Instant) {
        if let (Card::Taken, Some(a), Some(b)) = (self.card, self.since, self.face_waits) {
            self.owed = (self.owed + now.duration_since(a.max(b)) / SHARE).min(MAX_SHARE);
        }
    }

    fn give_back(&mut self, now: Instant) {
        self.owe(now);
        (self.card, self.since) = (Card::Free, None);
    }

    fn off_card(&mut self, now: Instant) {
        self.owe(now);
        (self.card, self.since) = (Card::Unused, None);
    }

    /// Lend the card, if faces have waited long enough for it.
    fn lend(&mut self, now: Instant) -> bool {
        let due = self.card == Card::Taken
            && self.since.zip(self.face_waits).is_some_and(|(a, b)| now.duration_since(a.max(b)) >= LEND_AFTER);
        if due {
            self.owe(now);
            (self.card, self.since, self.share) = (Card::Lent, None, None);
        }
        due
    }

    fn lent_over(&self, now: Instant) -> bool {
        !self.face_on && self.share.is_some() && !self.share_on(now)
    }

    fn face_takes(&mut self, now: Instant) {
        self.face_on = true;
        if self.face_waits.take().is_some_and(|t| now.duration_since(t) >= HELD_UP) {
            self.held_up = Some(now);
        }
        if self.share.is_none() {
            self.share = Some((now, std::mem::take(&mut self.owed)));
        }
    }

    fn face_done(&mut self, now: Instant) {
        (self.face_on, self.last_face) = (false, Some(now));
    }

    fn faces_held_up(&self, now: Instant) -> bool {
        self.face_waits.is_some_and(|t| now.duration_since(t) >= HELD_UP) || self.held_up.is_some_and(|t| now.duration_since(t) < SAID_FOR)
    }
}

pub struct Desk {
    state: Mutex<State>,
    changed: Condvar,
}

impl Desk {
    pub const fn new() -> Self {
        Desk { state: Mutex::new(State::new()), changed: Condvar::new() }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn wait<'a>(&'a self, g: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        // (The end of a share isn't announced: looked for often while there is one.)
        let look = if matches!(g.card, Card::Free | Card::Lent) { 10 } else { 250 };
        self.changed.wait_timeout(g, Duration::from_millis(look)).unwrap_or_else(|e| e.into_inner()).0
    }

    /// Wait for a turn (a 3D model, the upscaler) and keep it until this is dropped.
    pub fn turn(&self, rank: Rank) -> Turn<'_> {
        self.turn_unless(rank, &|| false).expect("nothing stops this wait")
    }

    /// The same, but it stops waiting (None) once `gone` says that nobody wants it any more
    /// (looked at every quarter of a second, and once more when its turn comes).
    pub fn turn_unless(&self, rank: Rank, gone: &dyn Fn() -> bool) -> Option<Turn<'_>> {
        let mut s = self.lock();
        s.waiting += 1;
        s.ranks[rank as usize] += 1;
        let mut left = gone();
        while !left && !(s.may_take(Instant::now()) && s.is_next(rank)) {
            s = self.wait(s);
            left = gone();
        }
        s.waiting -= 1;
        s.ranks[rank as usize] -= 1;
        if left {
            drop(s);
            // (Whoever waited behind it may be next now.)
            self.changed.notify_all();
            return None;
        }
        s.take(Instant::now());
        Some(Turn { desk: self })
    }

    /// Wait until a face run may go ahead (one at a time), until this is dropped.
    pub fn face_run(&self) -> FaceRun<'_> {
        let mut s = self.lock();
        s.face_waits.get_or_insert(Instant::now());
        while !s.may_face(Instant::now()) {
            s = self.wait(s);
            s.face_waits.get_or_insert(Instant::now());
        }
        s.face_takes(Instant::now());
        FaceRun { desk: self }
    }

    /// The face scan waits for other models now, or did a moment ago.
    pub fn faces_held_up(&self) -> bool {
        self.lock().faces_held_up(Instant::now())
    }
}

pub struct Turn<'a> {
    desk: &'a Desk,
}

impl Turn<'_> {
    /// It runs on the processor: the faces may have the card meanwhile.
    pub fn off_card(&self) {
        self.desk.lock().off_card(Instant::now());
        self.desk.changed.notify_all();
    }

    /// Between two parts of a long turn: faces that have waited a while get their share first.
    pub fn lend(&self) {
        let mut s = self.desk.lock();
        if !s.lend(Instant::now()) {
            return;
        }
        self.desk.changed.notify_all();
        while !s.lent_over(Instant::now()) {
            s = self.desk.wait(s);
        }
        s.take(Instant::now());
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.desk.lock().give_back(Instant::now());
        self.desk.changed.notify_all();
    }
}

pub struct FaceRun<'a> {
    desk: &'a Desk,
}

impl Drop for FaceRun<'_> {
    fn drop(&mut self) {
        self.desk.lock().face_done(Instant::now());
        self.desk.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const FACE_MS: u64 = 15;

    /// Other models run back to back (`call` ms each, asked for again `pause`
    /// ms after the last one ended), `callers` of them, beside a scan that
    /// always has a picture ready. Returns face runs per minute and the longest
    /// a caller waited for the faces alone.
    fn beside(call: u64, pause: u64, callers: usize) -> (u64, u64) {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut s = State::new();
        // Each caller: when it asks (again).
        let mut asks = vec![0u64; callers];
        let mut asked = vec![false; callers];
        let (mut held, mut face_until, mut runs, mut longest, mut free_since) = (None::<(usize, u64)>, None::<u64>, 0u64, 0u64, 0u64);
        for ms in 0..60_000u64 {
            let now = at(ms);
            if let Some((who, until)) = held
                && ms >= until
            {
                s.give_back(now);
                held = None;
                free_since = ms;
                (asks[who], asked[who]) = (ms + pause, false);
            }
            if face_until.is_some_and(|u| ms >= u) {
                s.face_done(now);
                face_until = None;
            }
            for i in 0..callers {
                if !asked[i] && asks[i] <= ms && held.is_none_or(|h| h.0 != i) {
                    asked[i] = true;
                    s.waiting += 1;
                }
            }
            if face_until.is_none() {
                s.face_waits.get_or_insert(now);
                if s.may_face(now) {
                    s.face_takes(now);
                    face_until = Some(ms + FACE_MS);
                    runs += 1;
                }
            }
            if s.may_take(now)
                && let Some(i) = (0..callers).filter(|&i| asked[i]).min_by_key(|&i| asks[i])
            {
                s.waiting -= 1;
                s.take(now);
                longest = longest.max(ms - asks[i].max(free_since));
                asked[i] = false;
                asks[i] = u64::MAX;
                held = Some((i, ms + call));
            }
        }
        (runs, longest)
    }

    #[test]
    fn a_scan_beside_3d_gets_a_share_not_one_run_per_call() {
        // (One run between two calls would be 60 a minute here, and 15 with calls of four seconds.)
        let (runs, wait) = beside(1000, 20, 1);
        assert!(runs > 800, "{runs} face runs in a minute beside calls of a second");
        assert!(wait <= 1000 / 3 + FACE_MS + 5, "the next call waited {wait} ms");
        let (runs, wait) = beside(4000, 20, 1);
        assert!(runs > 700, "{runs} beside calls of four seconds");
        assert!(wait <= 1000 + FACE_MS + 5, "{wait} ms");
        // Two that ask in turns, so somebody always waits: the faces still come in between.
        let (runs, wait) = beside(1000, 20, 2);
        assert!(runs > 400, "{runs} beside two others");
        assert!(wait <= 1000 + FACE_MS + 5, "{wait} ms");
    }

    #[test]
    fn a_picture_on_screen_hardly_waits_for_the_scan() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut s = State::new();
        // Scanning for a while, nobody else there: whoever comes waits for this run only.
        s.face_waits = Some(at(0));
        s.face_takes(at(0));
        s.waiting = 1;
        assert!(!s.may_take(at(10)), "one at a time");
        s.face_done(at(15));
        s.face_waits = Some(at(16));
        assert!(s.may_take(at(16)) && !s.may_face(at(16)));
        // Its quick model ran 300 ms: the faces get 100 ms, then it is the next one's turn.
        s.waiting = 0;
        s.take(at(16));
        s.give_back(at(316));
        assert!(s.may_face(at(316)));
        s.face_takes(at(316));
        s.face_done(at(331));
        s.waiting = 1;
        s.face_waits = Some(at(332));
        assert!(!s.may_take(at(332)) && s.may_face(at(332)));
        assert!(s.may_take(at(420)) && !s.may_face(at(420)));
        // Nothing more to scan: the rest of a share isn't waited for.
        let mut s = State::new();
        s.take(at(0));
        s.face_waits = Some(at(0));
        s.give_back(at(6000));
        s.face_takes(at(6000));
        s.face_done(at(6015));
        s.waiting = 1;
        assert!(!s.may_take(at(6100)));
        assert!(s.may_take(at(6015) + GAP));
    }

    #[test]
    fn the_wait_is_said() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut s = State::new();
        s.take(at(0));
        s.face_waits = Some(at(0));
        assert!(!s.faces_held_up(at(100)));
        assert!(s.faces_held_up(at(400)), "waiting now");
        s.give_back(at(2000));
        s.face_takes(at(2000));
        s.face_done(at(2015));
        assert!(s.faces_held_up(at(5000)), "said steadily, not flickering between two runs");
        assert!(!s.faces_held_up(at(2000) + SAID_FOR));
    }

    /// Runs at most `n` face runs on a thread; how many are done is in the counter.
    fn scan(desk: &Arc<Desk>, n: usize) -> (Arc<Mutex<usize>>, std::thread::JoinHandle<()>) {
        let (done, d) = (Arc::new(Mutex::new(0)), desk.clone());
        let out = done.clone();
        (out, std::thread::spawn(move || {
            for _ in 0..n {
                let _run = d.face_run();
                *done.lock().unwrap() += 1;
            }
        }))
    }

    #[test]
    fn a_turn_on_the_processor_leaves_the_card_to_the_faces() {
        let desk = Arc::new(Desk::new());
        let turn = desk.turn(Rank::Screen);
        let (done, h) = scan(&desk, 20);
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(*done.lock().unwrap(), 0, "the card is taken");
        turn.off_card();
        h.join().unwrap();
        assert_eq!(*done.lock().unwrap(), 20);
        // Others still wait for this turn.
        let d = desk.clone();
        let other = std::thread::spawn(move || drop(d.turn(Rank::Screen)));
        std::thread::sleep(Duration::from_millis(60));
        assert!(!other.is_finished());
        drop(turn);
        other.join().unwrap();
    }

    #[test]
    fn a_long_turn_lends_the_card_between_its_parts() {
        let desk = Arc::new(Desk::new());
        let turn = desk.turn(Rank::Screen);
        turn.lend(); // nobody waits: nothing happens
        let (done, h) = scan(&desk, 20);
        std::thread::sleep(Duration::from_millis(60));
        turn.lend();
        assert_eq!(*done.lock().unwrap(), 0, "too early");
        std::thread::sleep(LEND_AFTER);
        let start = Instant::now();
        turn.lend();
        assert!(*done.lock().unwrap() > 0);
        assert!(start.elapsed() < MAX_SHARE + Duration::from_secs(3), "and gets it back");
        // It has the turn again: nobody else runs.
        assert_eq!(desk.lock().card, Card::Taken);
        drop(turn);
        h.join().unwrap();
    }

    #[test]
    fn background_work_lets_the_picture_on_screen_go_first() {
        let desk = Arc::new(Desk::new());
        let order = Arc::new(Mutex::new(Vec::new()));
        let held = desk.turn(Rank::Screen);
        let spawn = |name: &'static str, faces: bool| {
            let (order, desk) = (order.clone(), desk.clone());
            std::thread::spawn(move || {
                if faces {
                    let _t = desk.face_run();
                    order.lock().unwrap().push(name);
                } else {
                    let _t = desk.turn(Rank::Screen);
                    order.lock().unwrap().push(name);
                }
            })
        };
        let screen = spawn("screen", false);
        std::thread::sleep(Duration::from_millis(60));
        let scan = spawn("scan", true);
        std::thread::sleep(Duration::from_millis(60));
        drop(held);
        screen.join().unwrap();
        scan.join().unwrap();
        assert_eq!(*order.lock().unwrap(), vec!["screen", "scan"]);
    }

    #[test]
    fn the_picture_on_screen_goes_before_what_is_worked_out_ahead() {
        let desk = Arc::new(Desk::new());
        let order = Arc::new(Mutex::new(Vec::new()));
        let held = desk.turn(Rank::Behind);
        // Asked for in the worst order: the neighbours first, the depth on screen last.
        let all: Vec<_> = [("next", Rank::Behind), ("previous", Rank::Behind), ("outline", Rank::Screen), ("depth", Rank::Moves)]
            .into_iter()
            .map(|(name, rank)| {
                let (d, o) = (desk.clone(), order.clone());
                let t = std::thread::spawn(move || {
                    let _t = d.turn(rank);
                    o.lock().unwrap().push(name);
                    std::thread::sleep(Duration::from_millis(5));
                });
                std::thread::sleep(Duration::from_millis(30));
                t
            })
            .collect();
        drop(held);
        all.into_iter().for_each(|t| t.join().unwrap());
        let order = order.lock().unwrap();
        assert_eq!(order[..2], ["depth", "outline"], "{order:?}");
        let s = desk.lock();
        assert_eq!((order.len(), s.waiting, s.ranks), (4, 0, [0; 4]));
    }

    #[test]
    fn real_3d_comes_after_everything_else_and_can_leave_the_queue() {
        let desk = Arc::new(Desk::new());
        let order = Arc::new(Mutex::new(Vec::new()));
        let held = desk.turn(Rank::Screen);
        let all: Vec<_> = [("sharp", Rank::Last), ("next", Rank::Behind), ("depth", Rank::Moves)]
            .into_iter()
            .map(|(name, rank)| {
                let (d, o) = (desk.clone(), order.clone());
                let t = std::thread::spawn(move || {
                    let _t = d.turn(rank);
                    o.lock().unwrap().push(name);
                });
                std::thread::sleep(Duration::from_millis(30));
                t
            })
            .collect();
        // One whose picture was left while it waited: it goes without a turn, and is no longer counted.
        let left = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (d, l) = (desk.clone(), left.clone());
        let gone = std::thread::spawn(move || d.turn_unless(Rank::Last, &|| l.load(std::sync::atomic::Ordering::SeqCst)).is_none());
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(desk.lock().ranks, [1, 0, 1, 2]);
        left.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(gone.join().unwrap());
        assert_eq!(desk.lock().ranks, [1, 0, 1, 1]);
        drop(held);
        all.into_iter().for_each(|t| t.join().unwrap());
        assert_eq!(*order.lock().unwrap(), ["depth", "next", "sharp"]);
        assert!(desk.turn_unless(Rank::Last, &|| false).is_some());
    }

    #[test]
    fn one_at_a_time() {
        let desk = Arc::new(Desk::new());
        let a = desk.turn(Rank::Screen);
        let started = Instant::now();
        let d = desk.clone();
        let t = std::thread::spawn(move || {
            let _b = d.turn(Rank::Screen);
            started.elapsed()
        });
        std::thread::sleep(Duration::from_millis(80));
        drop(a);
        assert!(t.join().unwrap() >= Duration::from_millis(70));
    }
}
