//! Background work steps aside. The window says five things apart
//! (bgpace.ts): your hands are on it (moving the mouse, scrolling, pressing
//! keys), a video plays, something that keeps the computer busy is showing
//! (the river, the museum), previews play in the library's grid, and "Pause
//! background work".
//!
//! - **On screen**: a picture you are looking at needs its thumbnail: never waits.
//! - **Paused**: everything else waits for as long as it stays paused.
//! - **Hands**: waits until you rest, but never longer than 20 s at a time
//!   (the window may have missed saying "calm"); work you asked for 1 s.
//! - **A video, the river, the museum, previews**: a short breather after each item.

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// What the window says about how it is being used.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Using {
    pub hands: bool,
    pub video: bool,
    pub showing: bool,
    /// Videos or GIFs play in the library's grid, and somebody may be watching (the window
    /// ends this itself once it wasn't touched for half an hour).
    pub previews: bool,
    pub paused: bool,
}

/// Who waits for a piece of background work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Work {
    /// It is for something on screen now.
    OnScreen,
    /// You asked for it (a face scan of a folder).
    Asked,
    /// Nobody.
    Quiet,
}

static USING: Mutex<Using> = Mutex::new(Using { hands: false, video: false, showing: false, previews: false, paused: false });

/// Longest wait for your hands to rest, for work nobody waits for and for work you asked for.
const MAX_WAIT: Duration = Duration::from_secs(20);
const MAX_WAIT_ASKED: Duration = Duration::from_secs(1);
/// The rest after an item while a video plays.
const BREATHER: Duration = Duration::from_millis(250);

pub fn set(u: Using) {
    *USING.lock().unwrap_or_else(|e| e.into_inner()) = u;
}

pub fn now() -> Using {
    *USING.lock().unwrap_or_else(|e| e.into_inner())
}

/// Being used: saving your changes waits a little longer (it holds the library for a moment).
pub fn busy() -> bool {
    let u = now();
    u.hands || u.watched()
}

/// What a piece of work does next.
#[derive(Debug, PartialEq)]
enum Next {
    Wait,
    Go,
    /// Go after this rest.
    After(Duration),
}

impl Using {
    /// Something moving is being watched.
    pub fn watched(self) -> bool {
        self.video || self.showing || self.previews
    }

    /// `waited`: how long it has waited for your hands already.
    fn next(self, work: Work, waited: Duration) -> Next {
        let most = match work {
            Work::OnScreen => return Next::Go,
            Work::Asked => MAX_WAIT_ASKED,
            Work::Quiet => MAX_WAIT,
        };
        if self.paused || (self.hands && waited < most) {
            Next::Wait
        } else if self.watched() {
            Next::After(BREATHER)
        } else {
            Next::Go
        }
    }

    /// Why background work nobody asked for waits or goes slowly now (for the progress line).
    pub fn why(self) -> Option<&'static str> {
        if self.paused {
            Some("pausedAll")
        } else if self.video || self.previews {
            Some("video")
        } else if self.showing {
            Some("showing")
        } else if self.hands {
            Some("hands")
        } else {
            None
        }
    }

    /// How many of `all` threads background work may use.
    pub fn workers(self, work: Work, all: usize) -> usize {
        match work {
            Work::Quiet if self.watched() => 1,
            Work::Asked if self.watched() => all.div_ceil(2),
            _ => all,
        }
    }
}

/// Between two items of background work nobody waits for: wait while the
/// window is being used (or until `stop`), with a short rest while a video plays.
pub fn give_way(stop: &dyn Fn() -> bool) {
    give_way_for(Work::Quiet, stop);
}

/// The same for work somebody may wait for. False when `stop` ended a wait:
/// this isn't the time for it.
pub fn give_way_for(work: Work, stop: &dyn Fn() -> bool) -> bool {
    let start = Instant::now();
    loop {
        match now().next(work, start.elapsed()) {
            Next::Go => return true,
            Next::After(_) if stop() => return true,
            Next::After(d) => {
                std::thread::sleep(d);
                return true;
            }
            Next::Wait if stop() => return false,
            Next::Wait => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// The vault locked or closed: nobody is using it any more. (Paused stays:
/// the window's button still says so.)
pub fn reset() {
    let paused = now().paused;
    set(Using { paused, ..Default::default() });
}

// ---- nobody at the computer ------------------------------------------------------------------

/// Nobody touched the keyboard or the mouse of this computer for this long: they are away.
pub const AWAY_AFTER: Duration = Duration::from_secs(120);

/// Nobody is at the computer (and no film or slideshow runs in the window).
pub fn away() -> bool {
    is_away(now(), idle_for())
}

fn is_away(u: Using, idle: Duration) -> bool {
    !u.hands && !u.watched() && idle >= AWAY_AFTER
}

/// How long nobody used the keyboard or the mouse, in any program (None: Windows doesn't say).
#[cfg(windows)]
pub fn pc_idle() -> Option<Duration> {
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut i = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: plain reads of the system's clock and the time of the last input, into our own struct.
    let (ok, tick) = unsafe { (GetLastInputInfo(&mut i).as_bool(), GetTickCount()) };
    ok.then(|| Duration::from_millis(tick.wrapping_sub(i.dwTime) as u64))
}

/// Only Windows is asked.
#[cfg(not(windows))]
pub fn pc_idle() -> Option<Duration> {
    None
}

#[cfg(windows)]
fn idle_for() -> Duration {
    pc_idle().unwrap_or(Duration::ZERO)
}

/// Elsewhere only the window's own word is known: since your hands last rested.
#[cfg(not(windows))]
fn idle_for() -> Duration {
    static RESTED: Mutex<Option<Instant>> = Mutex::new(None);
    let mut r = RESTED.lock().unwrap_or_else(|e| e.into_inner());
    if now().hands {
        *r = None;
        return Duration::ZERO;
    }
    r.get_or_insert_with(Instant::now).elapsed()
}

/// 3D preparing nobody asked for may use the graphics card now: nobody uses this computer, or our
/// window is in front (the window itself knows whether it is being used), and no other program
/// needs the card.
#[tauri::command]
pub async fn may_prepare_quietly() -> bool {
    tauri::async_runtime::spawn_blocking(|| {
        let (in_front, full_screen) = others();
        may_prepare(in_front, full_screen, idle_for()) && !crate::gpuroom::card_wanted()
    })
    .await
    .unwrap_or(false)
}

fn may_prepare(in_front: bool, full_screen: bool, idle: Duration) -> bool {
    in_front || (!full_screen && idle >= AWAY_AFTER)
}

/// Whether one of our windows is in front, and whether a game, a film or a presentation fills the screen.
/// (A game played with a controller counts as no input at all.)
#[cfg(windows)]
fn others() -> (bool, bool) {
    use windows::Win32::UI::Shell::{QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut pid = 0u32;
    // SAFETY: plain questions to the system; the window may be gone by then (the number then stays 0).
    let state = unsafe {
        GetWindowThreadProcessId(GetForegroundWindow(), &mut pid);
        SHQueryUserNotificationState()
    };
    let full = state.is_ok_and(|s| s == QUNS_BUSY || s == QUNS_RUNNING_D3D_FULL_SCREEN || s == QUNS_PRESENTATION_MODE);
    (pid == std::process::id(), full)
}

#[cfg(not(windows))]
fn others() -> (bool, bool) {
    (true, false)
}

// ---- keeping the computer awake --------------------------------------------------------------

/// A long job you started runs (keepopen.ts says so, and when it ended): the computer doesn't go to
/// sleep by itself meanwhile. The screen may still turn off, and sleep you choose yourself still works.
#[tauri::command]
pub fn keep_awake(on: bool) {
    let mut a = AWAKE.lock().unwrap_or_else(|e| e.into_inner());
    match (on, a.is_some()) {
        (true, false) => *a = stay_awake(),
        (false, true) => *a = None,
        _ => {}
    }
}

/// Dropping the sender ends the thread that asked for it.
static AWAKE: Mutex<Option<std::sync::mpsc::Sender<()>>> = Mutex::new(None);

/// Windows ties the request to the thread that makes it: one of its own, which waits until it is over.
fn stay_awake() -> Option<std::sync::mpsc::Sender<()>> {
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    std::thread::Builder::new()
        .name("stay-awake".into())
        .spawn(move || {
            say_awake(true);
            let _ = rx.recv();
            say_awake(false);
        })
        .ok()?;
    Some(tx)
}

#[cfg(windows)]
fn say_awake(on: bool) {
    use windows_sys::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
    // SAFETY: sets this thread's own request; nothing is passed by address.
    unsafe {
        SetThreadExecutionState(if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS });
    }
}

#[cfg(not(windows))]
fn say_awake(_on: bool) {}

/// `paused`, `showing` and `previews` are new (2026-12): an older page leaves them out.
#[tauri::command]
pub fn set_user_busy(busy: bool, video: bool, paused: Option<bool>, showing: Option<bool>, previews: Option<bool>) {
    let before = now();
    let paused = paused.unwrap_or(false);
    set(Using { hands: busy, video, showing: showing.unwrap_or(false), previews: previews.unwrap_or(false), paused });
    if before.paused && !paused {
        crate::analyse::kick(); // look again now, not in a few seconds
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Using = Using { hands: false, video: false, showing: false, previews: false, paused: false };

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn a_pause_has_no_end_and_hands_hold_work_for_a_while() {
        let paused = Using { paused: true, ..NONE };
        let hands = Using { hands: true, ..NONE };
        for work in [Work::Asked, Work::Quiet] {
            assert_eq!(paused.next(work, secs(100_000)), Next::Wait, "paused means paused");
            assert_eq!(hands.next(work, secs(0)), Next::Wait);
        }
        assert_eq!(hands.next(Work::Quiet, secs(19)), Next::Wait);
        assert_eq!(hands.next(Work::Quiet, secs(20)), Next::Go);
        assert_eq!(hands.next(Work::Asked, secs(1)), Next::Go, "what you asked for waits a second at most");
        // A picture on screen gets its thumbnail whatever happens.
        let all = Using { hands: true, video: true, showing: true, previews: true, paused: true };
        assert_eq!(all.next(Work::OnScreen, secs(0)), Next::Go);
    }

    #[test]
    fn a_video_slows_work_down_but_does_not_stop_it() {
        for u in [Using { video: true, ..NONE }, Using { showing: true, ..NONE }, Using { previews: true, ..NONE }] {
            assert_eq!(u.next(Work::Quiet, secs(0)), Next::After(BREATHER));
            assert_eq!(u.workers(Work::Quiet, 6), 1);
            assert_eq!(u.workers(Work::Asked, 6), 3);
            assert_eq!(u.workers(Work::Asked, 1), 1);
            assert_eq!(u.workers(Work::OnScreen, 6), 6);
        }
        assert_eq!(NONE.next(Work::Quiet, secs(0)), Next::Go);
        assert_eq!(NONE.workers(Work::Quiet, 6), 6);
        assert_eq!(Using { hands: true, video: true, ..NONE }.why(), Some("video"));
        assert_eq!(Using { hands: true, paused: true, ..NONE }.why(), Some("pausedAll"));
        assert_eq!(NONE.why(), None);
    }

    #[test]
    fn away_needs_two_quiet_minutes_and_no_film() {
        assert!(is_away(NONE, secs(120)));
        assert!(!is_away(NONE, secs(119)));
        assert!(!is_away(Using { video: true, ..NONE }, secs(900)), "watching a film");
        assert!(!is_away(Using { showing: true, ..NONE }, secs(900)), "the museum is open");
        assert!(!is_away(Using { previews: true, ..NONE }, secs(900)), "previews play in the grid");
        assert!(is_away(Using { paused: true, ..NONE }, secs(900)));
    }

    #[test]
    fn quiet_preparing_leaves_the_computer_to_whoever_uses_it() {
        assert!(may_prepare(true, true, secs(0)), "our own window, full screen or not");
        assert!(!may_prepare(false, false, secs(30)), "working in another program");
        assert!(may_prepare(false, false, secs(120)), "nobody there");
        assert!(!may_prepare(false, true, secs(900)), "a film, or a game with a controller");
    }

    #[test]
    fn the_request_to_stay_awake_ends() {
        keep_awake(true);
        keep_awake(true);
        assert!(AWAKE.lock().unwrap().is_some());
        keep_awake(false);
        assert!(AWAKE.lock().unwrap().is_none());
        let tx = stay_awake().unwrap();
        assert!(tx.send(()).is_ok(), "the thread waits");
    }

    #[test]
    fn waits_while_busy_and_goes_on_when_calm_or_stopped() {
        let _turn = crate::facescan::TEST_TURN.lock().unwrap_or_else(|e| e.into_inner());
        set(Using { hands: true, ..NONE });
        let t = Instant::now();
        std::thread::scope(|sc| {
            sc.spawn(|| {
                std::thread::sleep(Duration::from_millis(250));
                set(NONE);
            });
            give_way(&|| false);
        });
        assert!(t.elapsed() >= Duration::from_millis(200), "waited for calm");
        assert!(!busy());
        // Stopping ends the wait at once.
        set(Using { hands: true, ..NONE });
        let t = Instant::now();
        give_way(&|| true);
        assert!(t.elapsed() < Duration::from_millis(150));
        reset();
        assert!(!now().hands);
    }
}
