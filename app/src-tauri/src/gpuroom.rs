//! The 3D models (depth, subject outlines, background fill) and the upscaler
//! share the graphics card with each other, the analysis pass and the window.
//!
//! - **One at a time.** Only one of them runs at once (`turn`): two big models
//!   running together need twice the graphics memory at their peak, and fight
//!   the window for the card. The face scan gets its share in between (cardturn.rs).
//! - **Make room before giving up on the card.** A model that fails on the
//!   graphics card (usually: not enough graphics memory with the others loaded)
//!   first frees the other kinds' models and tries the card again; only then
//!   does it run on the processor.
//! - **Back to the card.** A model that had to run on the processor tries the
//!   card again after a while, instead of staying slow until it is freed.
//! - **Keep what fits.** Nothing fails when the card's memory is full: Windows
//!   quietly moves part of it to the computer's memory, and every model (and
//!   the window, which draws on the same card) slows down 5–25×. So before a
//!   model loads, the others are freed — the least recently used first — until
//!   it fits (`fit`, from the card's own numbers: `card_memory`); after a run,
//!   if the card is full or the run took far longer than it does here at best,
//!   the others are freed too (`after`).
//!   What a model needs is measured here: its peak while it runs, and the
//!   (smaller) part it keeps between runs, because the big models run without
//!   DirectML's memory pool (upscale.rs `Pool`).
//! - **A model too big for the card** slows all the others down 5–25× for as
//!   long as it is loaded. It goes before anything runs for the picture on
//!   screen, and a few seconds after its last run when no more work for it
//!   comes (`watch_big`). Other work in the background doesn't free it in the
//!   middle of its own pictures (loading it again takes longer), until the
//!   runs it slows down have lost more time than loading it takes (`Squeeze`).
//! - **After the card hung** (Windows reset its driver) the biggest models stay
//!   off it until the app is started again (`trouble`, `kept_off`).
//! - **A log** of the last runs (device, waiting, loading and running times) for
//!   the timing panel (`models_log`), and one line in diagnostics.log per load,
//!   failure, fall-back and slow run (model names and sizes only).

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::cardturn::{Desk, FaceRun, Rank, Turn};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Depth,
    Subject,
    Fill,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Depth => "depth",
            Kind::Subject => "outline",
            Kind::Fill => "fill",
        }
    }
}

static DESK: Desk = Desk::new();

thread_local! {
    /// What this thread's turns are for (`ranked`).
    static RANK: std::cell::Cell<Rank> = const { std::cell::Cell::new(Rank::Screen) };
}

/// Wait for this model's turn on the graphics card (held while it loads and runs).
pub fn turn() -> Turn<'static> {
    DESK.turn(RANK.get())
}

/// The same for work that can be called off while it waits (None: `gone` said so).
pub fn turn_unless(gone: &dyn Fn() -> bool) -> Option<Turn<'static>> {
    DESK.turn_unless(RANK.get(), gone)
}

/// How many runs of each kind wait for their turn.
static WANTED: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

/// A run of this kind waits for its turn, until this is dropped.
pub struct Wanted(Kind);

pub fn wanted(k: Kind) -> Wanted {
    WANTED[idx(k)].fetch_add(1, Ordering::SeqCst);
    Wanted(k)
}

impl Drop for Wanted {
    fn drop(&mut self) {
        WANTED[idx(self.0)].fetch_sub(1, Ordering::SeqCst);
    }
}

/// Do this with turns of that rank: the picture on screen goes before what is asked for ahead (cardturn.rs).
pub fn ranked<T>(rank: Rank, f: impl FnOnce() -> T) -> T {
    struct Back(Rank);
    impl Drop for Back {
        fn drop(&mut self) {
            RANK.set(self.0);
        }
    }
    let _back = Back(RANK.replace(rank));
    f()
}

/// The same for one run of the face scan's small models (cardturn.rs).
pub fn face_run() -> FaceRun<'static> {
    DESK.face_run()
}

/// The face scan waits for 3D or the upscaler, now or a moment ago (for its progress line).
pub fn faces_held_up() -> bool {
    DESK.faces_held_up()
}

/// Free the other kinds' models (and the upscaler's), unless they are running right now.
pub fn make_room(keep: Kind) {
    if keep != Kind::Depth {
        crate::depth::unload();
    }
    if keep != Kind::Subject {
        crate::subject::unload();
    }
    if keep != Kind::Fill {
        crate::inpaint::unload();
    }
    crate::upscale::unload_if_idle();
}

// ---- keeping what fits on the graphics card ----------------------------------------------------

/// This app's use of the graphics card's memory and what Windows lets it use
/// (bytes), on the card it uses most. None where it can't be asked.
#[cfg(windows)]
pub fn card_memory() -> Option<(u64, u64)> {
    use windows::core::Interface;
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, IDXGIAdapter3, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO,
    };
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut best: Option<(u64, u64)> = None;
        for i in 0..8 {
            let Ok(adapter) = factory.EnumAdapters1(i) else { break };
            let Ok(desc) = adapter.GetDesc1() else { continue };
            if desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
                continue;
            }
            let Ok(a3) = adapter.cast::<IDXGIAdapter3>() else { continue };
            let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
            if a3.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info).is_err() || info.Budget == 0 {
                continue;
            }
            if best.is_none_or(|(used, _)| info.CurrentUsage > used) {
                best = Some((info.CurrentUsage, info.Budget));
            }
        }
        best
    }
}

#[cfg(not(windows))]
pub fn card_memory() -> Option<(u64, u64)> {
    None
}

/// Room a model needs that hasn't been measured yet (bytes).
const UNMEASURED_NEED: u64 = 2 << 30;
/// Use at most this share of what Windows lets the app use.
const FULL: f64 = 0.95;
/// What each model needs on the card and how long it takes, kept on this PC
/// (`gpu-fit.json` next to the settings: model names, sizes and times only) so
/// the 3D settings can say so before the first run.
static SIZES: Mutex<BTreeMap<String, Size>> = Mutex::new(BTreeMap::new());
/// What Windows lets the app use on the card.
static BUDGET: Mutex<Budget> = Mutex::new(Budget { now: 0, usual: 0, top: 0, low_since: None });

/// What Windows lets the app use of the card (bytes). It gives less while another program
/// needs the card: that is what fits now, but no reason to call a model too big for this card.
#[derive(Debug, Clone, Copy)]
struct Budget {
    now: u64,
    usual: u64,
    /// The most seen since it is lower than usual, and since when.
    top: u64,
    low_since: Option<Instant>,
}

/// Lower for this long: that is the usual now (a smaller card, a program that always runs).
const NEW_USUAL: Duration = Duration::from_secs(3600);

impl Budget {
    fn note(&mut self, b: u64, at: Instant) {
        self.now = b;
        if b as f64 >= self.usual as f64 * 0.95 {
            self.usual = self.usual.max(b);
            (self.top, self.low_since) = (0, None);
            return;
        }
        self.top = self.top.max(b);
        if at.saturating_duration_since(*self.low_since.get_or_insert(at)) >= NEW_USUAL {
            self.usual = self.top;
            (self.top, self.low_since) = (0, None);
        }
    }
}
static STORE: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);
/// The model each kind ran last (what is loaded when the kind is loaded).
static LAST_MODEL: Mutex<[Option<String>; 3]> = Mutex::new([None, None, None]);

/// One model's numbers on this PC.
#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Size {
    /// The most it took on the card while it ran (MB; 0 = not measured)…
    peak_mb: u64,
    /// …and what it keeps between runs.
    held_mb: u64,
    /// Its usual time per picture on the card and on the processor (ms; 0 = not measured).
    ms: f64,
    cpu_ms: f64,
}

/// The sizes are measured again when the way the models run changes (2: big
/// models without DirectML's memory pool; before, the pool made them up to
/// twice as big and only the size after a run was kept).
const STORE_VERSION: u32 = 2;

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    version: u32,
    budget_mb: u64,
    models: BTreeMap<String, Size>,
}

/// What a `gpu-fit.json` says. One written by an older version (or damaged)
/// gives its budget only: the sizes are measured again.
fn read_store(json: &[u8]) -> Stored {
    if let Ok(st) = serde_json::from_slice::<Stored>(json)
        && st.version == STORE_VERSION
    {
        return st;
    }
    let budget_mb = serde_json::from_slice::<serde_json::Value>(json).ok().and_then(|v| v.get("budgetMb")?.as_u64()).unwrap_or(0);
    Stored { version: STORE_VERSION, budget_mb, models: BTreeMap::new() }
}

/// At start: where the sizes are kept, and the ones measured before.
pub fn load_store(config_dir: &std::path::Path) {
    let path = config_dir.join("gpu-fit.json");
    if let Ok(b) = std::fs::read(&path) {
        let st = read_store(&b);
        *SIZES.lock().unwrap_or_else(|e| e.into_inner()) = st.models;
        let b = st.budget_mb << 20;
        *budget() = Budget { now: b, usual: b, top: 0, low_since: None };
    }
    *STORE.lock().unwrap_or_else(|e| e.into_inner()) = Some(path);
}

fn save_store() {
    let Some(path) = STORE.lock().unwrap_or_else(|e| e.into_inner()).clone() else { return };
    let st = Stored {
        version: STORE_VERSION,
        budget_mb: budget().usual >> 20,
        models: SIZES.lock().unwrap_or_else(|e| e.into_inner()).clone(),
    };
    if let Ok(b) = serde_json::to_vec_pretty(&st) {
        let _ = std::fs::write(path, b);
    }
}

fn budget() -> std::sync::MutexGuard<'static, Budget> {
    BUDGET.lock().unwrap_or_else(|e| e.into_inner())
}

fn budget_now() -> Option<u64> {
    let b = budget().now;
    (b > 0).then_some(b)
}

fn budget_usual() -> Option<u64> {
    let b = budget().usual;
    (b > 0).then_some(b)
}

fn note_budget(card: Option<(u64, u64)>) {
    if let Some((_, b)) = card {
        let mut all = budget();
        let was = all.usual;
        all.note(b, Instant::now());
        let changed = (was >> 26) != (all.usual >> 26); // (saved again when it moves by 64 MB or more)
        drop(all);
        if changed {
            save_store();
        }
    }
}

fn size_of(model: &str) -> Option<Size> {
    SIZES.lock().unwrap_or_else(|e| e.into_inner()).get(model).copied()
}

/// A model was just loaded and ran once: the most it took meanwhile, and what it keeps (bytes).
/// (Measured while others spilled over it can come out small: the largest peak is kept.)
fn note_size(model: &str, peak: u64, held: u64) {
    let mut all = SIZES.lock().unwrap_or_else(|e| e.into_inner());
    let s = all.entry(model.to_string()).or_default();
    let (peak_mb, held_mb) = (peak >> 20, held >> 20);
    let next = Size { peak_mb: s.peak_mb.max(peak_mb), held_mb: held_mb.min(s.peak_mb.max(peak_mb)), ..*s };
    let far = |a: u64, b: u64| a.abs_diff(b) > 64;
    let changed = s.peak_mb == 0 || far(s.peak_mb, next.peak_mb) || far(s.held_mb, next.held_mb);
    if changed {
        *s = next;
        drop(all);
        save_store();
    }
}

/// How often the times are written down at most (the first one of a model at once).
const SAVE_TIMES_EVERY: Duration = Duration::from_secs(120);
static TIMES_SAVED: Mutex<Option<Instant>> = Mutex::new(None);

/// A usual run (not the first after loading): its time per picture joins the model's average.
fn note_time(model: &str, gpu: bool, ms: f64) {
    if !ms.is_finite() || ms <= 0.0 {
        return;
    }
    let first = {
        let mut all = SIZES.lock().unwrap_or_else(|e| e.into_inner());
        let s = all.entry(model.to_string()).or_default();
        let t = if gpu { &mut s.ms } else { &mut s.cpu_ms };
        let first = *t <= 0.0;
        // (One far slower than usual, with another program on the card, hardly counts.)
        let part = if far_slower(ms, *t) { 0.02 } else { 0.2 };
        *t = if first { ms } else { *t * (1.0 - part) + ms * part };
        first
    };
    let mut saved = TIMES_SAVED.lock().unwrap_or_else(|e| e.into_inner());
    if first || saved.is_none_or(|t| t.elapsed() >= SAVE_TIMES_EVERY) {
        *saved = Some(Instant::now());
        drop(saved);
        save_store();
    }
}

/// This model needs more of the card than Windows lets the app use, even on its own:
/// it runs anyway (slower).
pub fn too_big(model: &str) -> bool {
    over(size_of(model), budget_usual())
}

/// The same for what Windows lets the app use right now: it isn't freed for the others or they for it
/// (reloading costs more; but see `Squeeze`).
fn too_big_now(model: &str) -> bool {
    over(size_of(model), budget_now())
}

fn over(size: Option<Size>, budget: Option<u64>) -> bool {
    size.zip(budget).is_some_and(|(s, b)| s.peak_mb > 0 && !fits(0, s.peak_mb << 20, b))
}

/// Room a model still needs on the card for a run (bytes): all of it when it
/// has to load first, else what running takes on top of what it keeps.
fn still_needs(size: Option<Size>, is_loaded: bool) -> u64 {
    match size.filter(|s| s.peak_mb > 0) {
        Some(s) if is_loaded => s.peak_mb.saturating_sub(s.held_mb) << 20,
        Some(s) => s.peak_mb << 20,
        None if is_loaded => 0,
        None => UNMEASURED_NEED,
    }
}

fn idx(k: Kind) -> usize {
    match k {
        Kind::Depth => 0,
        Kind::Subject => 1,
        Kind::Fill => 2,
    }
}

/// A model of this kind ran (it is what's loaded for the kind now).
fn ran(k: Kind, model: &str) {
    LAST_MODEL.lock().unwrap_or_else(|e| e.into_inner())[idx(k)] = Some(model.to_string());
}

fn loaded_too_big(k: Kind) -> bool {
    LAST_MODEL.lock().unwrap_or_else(|e| e.into_inner())[idx(k)].clone().is_some_and(|m| too_big_now(&m))
}

/// What the other kinds' loaded models that don't fit on their own keep on the card (bytes).
/// They aren't freed for another model: loading one again takes longer than it helps.
fn kept_by_big_ones(keep: Kind) -> u64 {
    let last = LAST_MODEL.lock().unwrap_or_else(|e| e.into_inner()).clone();
    KINDS
        .into_iter()
        .filter(|&k| k != keep && loaded(k) && loaded_too_big(k))
        .filter_map(|k| last[idx(k)].as_deref().and_then(size_of))
        .map(|s| s.held_mb << 20)
        .sum()
}

/// A model too big for the card is loaded and keeps so much that this one
/// wouldn't fit even with every other model freed.
fn no_room_beside(kept_by_big: u64, need: u64, budget: u64) -> bool {
    kept_by_big > 0 && !fits(kept_by_big, need, budget)
}

/// One model's room on the card and its times, for the 3D settings and the time estimates.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Fit {
    pub model: String,
    /// The most it takes on the card while it runs (MB; 0 = not measured yet).
    pub need_mb: u64,
    /// What it keeps there between runs (MB).
    pub held_mb: u64,
    /// What Windows lets the app use on the card (MB; 0 = not known).
    pub card_mb: u64,
    pub fits: bool,
    /// Its usual time per picture on the card and on the processor here (ms; None = not measured yet).
    pub ms: Option<f64>,
    pub cpu_ms: Option<f64>,
}

#[tauri::command]
pub fn models_fit() -> Vec<Fit> {
    let b = budget_usual().unwrap_or(0);
    let known = |v: f64| (v > 0.0).then_some(v);
    SIZES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|(m, s)| Fit {
            model: m.clone(),
            need_mb: s.peak_mb,
            held_mb: s.held_mb,
            card_mb: b >> 20,
            fits: b == 0 || s.peak_mb == 0 || fits(0, s.peak_mb << 20, b),
            ms: known(s.ms),
            cpu_ms: known(s.cpu_ms),
        })
        .collect()
}

/// Each model's quickest run on the card here (ms), by model and size.
static BEST_MS: Mutex<BTreeMap<String, f64>> = Mutex::new(BTreeMap::new());

const KINDS: [Kind; 3] = [Kind::Depth, Kind::Subject, Kind::Fill];

fn loaded(k: Kind) -> bool {
    match k {
        Kind::Depth => crate::depth::loaded(),
        Kind::Subject => crate::subject::loaded(),
        Kind::Fill => crate::inpaint::loaded(),
    }
}

fn last_used(k: Kind) -> Option<Instant> {
    match k {
        Kind::Depth => crate::depth::last_used(),
        Kind::Subject => crate::subject::last_used(),
        Kind::Fill => crate::inpaint::last_used(),
    }
}

fn unload(k: Kind) {
    match k {
        Kind::Depth => crate::depth::unload(),
        Kind::Subject => crate::subject::unload(),
        Kind::Fill => crate::inpaint::unload(),
    }
}

/// The other kinds' loaded models, least recently used first.
fn others_loaded(keep: Kind) -> Vec<Kind> {
    let mut v: Vec<Kind> = KINDS.into_iter().filter(|&k| k != keep && loaded(k) && !loaded_too_big(k)).collect();
    v.sort_by_key(|&k| last_used(k));
    v
}

fn names(ks: &[Kind]) -> String {
    ks.iter().map(|k| k.name()).collect::<Vec<_>>().join(" and ")
}

/// Whether `used + need` fits in what Windows lets the app use.
pub fn fits(used: u64, need: u64, budget: u64) -> bool {
    (used + need) as f64 <= budget as f64 * FULL
}

/// A run is "far slower than at best here": three times as long and 0.4 s more.
pub fn far_slower(ms: f64, best: f64) -> bool {
    ms > best * 3.0 + 400.0
}

// ---- a big model that slows the others down -------------------------------------------------------

/// How long loading a model takes when that wasn't measured (ms), and as it was here, per model.
const LOAD_GUESS_MS: f64 = 8000.0;
static LOAD_MS: Mutex<BTreeMap<String, f64>> = Mutex::new(BTreeMap::new());
/// The runs were as slow after the big one was freed: it is left alone this long.
const NO_USE: Duration = Duration::from_secs(600);

/// Runs of one kind in a row that were far slower than usual here, while a model too big for the card kept
/// most of it. Freeing that one costs loading it again, so it goes only once the runs have lost as much time
/// as that takes: they never lose more than about twice what the best choice would have cost, and a model
/// isn't freed and loaded again for every picture.
#[derive(Debug, Default)]
struct Squeeze {
    kind: Option<Kind>,
    runs: u32,
    lost_ms: f64,
    /// It was freed for these runs just now: did that help?
    freed: bool,
    not_before: Option<Instant>,
}

static SQUEEZE: Mutex<Squeeze> = Mutex::new(Squeeze { kind: None, runs: 0, lost_ms: 0.0, freed: false, not_before: None });

impl Squeeze {
    /// A run of this kind ended, `lost` ms slower than usual (None: an ordinary one, or the first after
    /// loading). `beside`: a big model leaves it no room, and takes `reload` ms to load. True: free that one now.
    fn ran(&mut self, kind: Kind, lost: Option<f64>, beside: bool, reload: f64, at: Instant) -> bool {
        if self.kind != Some(kind) {
            *self = Squeeze { kind: Some(kind), not_before: self.not_before, ..Default::default() };
        }
        let freed = std::mem::take(&mut self.freed);
        let Some(lost) = lost else {
            (self.runs, self.lost_ms) = (0, 0.0);
            return false;
        };
        if freed {
            // Without it they are as slow (another program has the card): it wasn't the reason.
            self.not_before = Some(at + NO_USE);
        }
        if !beside || self.not_before.is_some_and(|t| at < t) {
            return false;
        }
        self.runs += 1;
        self.lost_ms += lost;
        let go = self.runs >= 2 && self.lost_ms >= reload;
        if go {
            (self.runs, self.lost_ms, self.freed) = (0, 0.0, true);
        }
        go
    }
}

/// A run was far slower than usual here: since then something else may need the card.
static SLOWED: Mutex<Option<Instant>> = Mutex::new(None);
/// Work nobody asked for stays off the card this long after that.
const STAY_OFF: Duration = Duration::from_secs(180);

/// Another program needs the card now: Windows lets the app use much less of it than usual, or a model
/// was far slower than usual a moment ago.
pub fn card_wanted() -> bool {
    let slowed = SLOWED.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|t| t.elapsed() < STAY_OFF);
    slowed || card_memory().zip(budget_usual()).is_some_and(|((_, b), usual)| much_less(b, usual))
}

fn much_less(now: u64, usual: u64) -> bool {
    (now as f64) < usual as f64 * 0.8
}

// ---- a model too big for the card goes as soon as it can ------------------------------------------

/// When each kind last finished a run.
static ENDED: Mutex<[Option<Instant>; 3]> = Mutex::new([None; 3]);

/// How long nobody has used this kind (None: never used, or freed since).
fn unused_for(k: Kind) -> Option<Duration> {
    // (`last_used` is when a run began: a long one has just ended.)
    let ended = ENDED.lock().unwrap_or_else(|e| e.into_inner())[idx(k)];
    last_used(k).max(ended).map(|t| t.elapsed())
}

/// Its next picture comes within this time while there is work for it (reading and decoding it included).
const BIG_REST: Duration = Duration::from_secs(4);

/// A model too big for the card may go: nothing waits for it, and nothing came for a while.
fn big_may_go(waiting: usize, unused: Option<Duration>) -> bool {
    waiting == 0 && unused.is_none_or(|d| d >= BIG_REST)
}

/// A model too big for the card ran: free it once no more work for it comes.
fn watch_big(k: Kind) {
    static WATCHED: [AtomicBool; 3] = [const { AtomicBool::new(false) }; 3];
    if WATCHED[idx(k)].swap(true, Ordering::SeqCst) {
        return;
    }
    let watch = std::thread::Builder::new().name("big-model".into()).spawn(move || {
        loop {
            std::thread::sleep(Duration::from_secs(1));
            if !loaded(k) || !loaded_too_big(k) {
                break;
            }
            if big_may_go(WANTED[idx(k)].load(Ordering::SeqCst), unused_for(k)) {
                unload(k); // (not while it runs)
                if !loaded(k) {
                    say(&format!("model: {} freed: too big for the graphics card, and nothing more to do for it", k.name()));
                    break;
                }
            }
        }
        WATCHED[idx(k)].store(false, Ordering::SeqCst);
    });
    if watch.is_err() {
        WATCHED[idx(k)].store(false, Ordering::SeqCst); // (its idle time frees it)
    }
}

/// Runs of this rank have somebody waiting at the screen: they don't share the card with one that is too big for it.
fn for_the_screen(rank: Rank) -> bool {
    rank <= Rank::Screen
}

// ---- the card hung ---------------------------------------------------------------------------------

/// The graphics card stopped responding and Windows reset its driver, since the app started.
static HUNG: AtomicBool = AtomicBool::new(false);
/// The models that are too much for a card that hung once (SHARP asks `hung` itself).
const HEAVY: [&str; 2] = ["birefnet", "birefnet-fp16"];

/// An error that means the card's driver hung or was reset (not just: no memory left).
fn is_hang(e: &str) -> bool {
    let e = e.to_ascii_lowercase();
    ["887a0005", "887a0006", "887a0007", "887a0020", "dxgi_error_device", "device removed", "device hung"].iter().any(|s| e.contains(s))
}

/// A model failed on the graphics card with this error: after a hang the big ones stay off it.
pub fn trouble(e: &str) {
    if is_hang(e) && !HUNG.swap(true, Ordering::SeqCst) {
        crate::diaglog::note("model: the graphics card stopped responding: SHARP and the biggest outline model stay off it until the app is started again");
    }
}

pub fn hung() -> bool {
    HUNG.load(Ordering::SeqCst)
}

/// This model isn't run on the graphics card any more (it hung, and this one needs nearly all of it).
pub fn kept_off(model: &str) -> bool {
    kept_off_after(hung(), model)
}

fn kept_off_after(hung: bool, model: &str) -> bool {
    hung && (HEAVY.contains(&model) || too_big(model))
}

/// The big ones that keep most of the card, freed for this kind; their names for the log.
fn free_big_ones(keep: Kind) -> String {
    let big: Vec<Kind> = KINDS.into_iter().filter(|&k| k != keep && loaded(k) && loaded_too_big(k)).collect();
    big.iter().for_each(|&k| unload(k));
    names(&big)
}

/// How long the big ones beside this kind take to load (ms).
fn reload_ms(keep: Kind) -> f64 {
    let last = LAST_MODEL.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let known = LOAD_MS.lock().unwrap_or_else(|e| e.into_inner());
    KINDS
        .into_iter()
        .filter(|&k| k != keep && loaded(k) && loaded_too_big(k))
        .map(|k| last[idx(k)].as_ref().and_then(|m| known.get(m)).copied().unwrap_or(LOAD_GUESS_MS))
        .sum()
}

/// Before a model runs (holding its turn): if what it still needs wouldn't fit
/// beside the others, free them, the least recently used first, until it does.
/// Returns the card's memory before loading and a note for the log.
pub fn fit(keep: Kind, model: &str, is_loaded: bool) -> (Option<u64>, String) {
    let mut card = card_memory();
    note_budget(card);
    // For the screen: another kind's model that is too big for the card goes first, whatever it leaves free.
    let big = if for_the_screen(RANK.get()) { free_big_ones(keep) } else { String::new() };
    if !big.is_empty() {
        card = card_memory().or(card);
    }
    let big = if big.is_empty() { big } else { format!("freed {big} (too big for the graphics card) for the picture on screen") };
    let Some((mut used, budget)) = card else { return (None, big) };
    let need = still_needs(size_of(model), is_loaded);
    // Too big even on its own, or no room beside a model that is: freeing the
    // small ones would only make them load again.
    if too_big_now(model) || no_room_beside(kept_by_big_ones(keep), need, budget) {
        return (Some(used), big);
    }
    let mut freed = Vec::new();
    for k in others_loaded(keep) {
        if fits(used, need, budget) {
            break;
        }
        unload(k);
        freed.push(k);
        used = card_memory().map(|m| m.0).unwrap_or(used);
    }
    let note = if freed.is_empty() { String::new() } else { format!("freed {} to fit", names(&freed)) };
    let note = if big.is_empty() || note.is_empty() { big + &note } else { format!("{big}; {note}") };
    (Some(used), note)
}

/// Looks at the card's memory while a model loads and runs for the first time
/// (what it needs meanwhile is given back before the run ends).
pub struct Watch {
    stop: Arc<AtomicBool>,
    top: Arc<AtomicU64>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Watch {
    /// None where the card can't be asked.
    pub fn start() -> Option<Watch> {
        let (now, _) = card_memory()?;
        let (stop, top) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(now)));
        let (s2, t2) = (stop.clone(), top.clone());
        let thread = std::thread::Builder::new()
            .name("card-memory".into())
            .spawn(move || {
                while !s2.load(Ordering::SeqCst) {
                    if let Some((used, _)) = card_memory() {
                        t2.fetch_max(used, Ordering::SeqCst);
                    }
                    std::thread::sleep(Duration::from_millis(15));
                }
            })
            .ok()?;
        Some(Watch { stop, top, thread: Some(thread) })
    }

    /// The most the app used on the card since it started looking.
    pub fn end(mut self) -> u64 {
        self.finish();
        self.top.load(Ordering::SeqCst)
    }

    fn finish(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.finish();
    }
}

/// One finished run on the graphics card.
pub struct Ran<'a> {
    pub kind: Kind,
    pub model: &'a str,
    /// The model and its input size (None when the size changes from run to run).
    pub size_key: Option<&'a str>,
    /// It was loaded just before (the first run is slow: not counted as usual).
    pub fresh: bool,
    /// The card's memory before it was loaded, and the most used since (`Watch`).
    pub before: Option<u64>,
    pub peak: Option<u64>,
    pub took: Duration,
    /// Pictures (or frames) in this run.
    pub count: usize,
}

/// After a run on the graphics card: note how much room the model took (when
/// it was just loaded) and its time per picture; if the card is full now, or the
/// run took far longer than it does here at best (the card's memory spilled
/// over), free the other models. Returns a note and the card's memory for the log.
pub fn after(r: &Ran) -> (String, Option<(u64, u64)>) {
    let (keep, model) = (r.kind, r.model);
    ran(keep, model);
    ENDED.lock().unwrap_or_else(|e| e.into_inner())[idx(keep)] = Some(Instant::now());
    let mut card = card_memory();
    note_budget(card);
    if let (true, Some(b), Some((u, _))) = (r.fresh, r.before, card) {
        let top = r.peak.unwrap_or(u).max(u);
        if top > b {
            note_size(model, top - b, u.saturating_sub(b));
        }
    }
    if too_big_now(model) {
        watch_big(keep);
    }
    let ms = r.took.as_secs_f64() * 1000.0 / r.count.max(1) as f64;
    // Its usual time here, before this run joins it: the quickest since the vault was opened, or as kept.
    let best = r.size_key.and_then(|k| BEST_MS.lock().unwrap_or_else(|e| e.into_inner()).get(k).copied());
    let kept = size_of(model).map(|s| s.ms).filter(|t| *t > 0.0);
    let usual = best.into_iter().chain(kept).reduce(f64::min);
    let lost = usual.filter(|u| !r.fresh && far_slower(ms, *u)).map(|u| (ms - u) * r.count.max(1) as f64);
    if lost.is_some() {
        *SLOWED.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    }
    if !r.fresh {
        note_time(model, true, ms);
    }
    let mut slow = false;
    if let Some(k) = r.size_key {
        let mut best = BEST_MS.lock().unwrap_or_else(|e| e.into_inner());
        match best.get(k).copied() {
            Some(b) if far_slower(ms, b) => slow = !r.fresh,
            Some(b) if ms >= b => {}
            // (The first run after loading is slow on the card: not counted.)
            _ if !r.fresh => {
                best.insert(k.to_string(), ms);
            }
            _ => {}
        }
    }
    let full = card.is_some_and(|(u, b)| !fits(u, 0, b));
    let big = kept_by_big_ones(keep);
    let beside = big > 0 && !too_big_now(model) && (full || card.is_some_and(|(_, b)| no_room_beside(big, still_needs(size_of(model), false), b)));
    let reload = if beside { reload_ms(keep) } else { 0.0 };
    if SQUEEZE.lock().unwrap_or_else(|e| e.into_inner()).ran(keep, lost, beside, reload, Instant::now()) {
        let freed = free_big_ones(keep);
        return (format!("slow for a while beside a model too big for the graphics card: freed {freed}"), card_memory().or(card));
    }
    // (Only when it was: a big model or a full card alone doesn't say why this one took so long.)
    let than = lost.and(usual).map(|u| format!("slower than usual here (usually {:.1} s)", u / 1000.0));
    if !(full || slow) {
        return (than.unwrap_or_default(), card);
    }
    if too_big(model) {
        let big = "too big for the graphics card on its own";
        return (than.map_or_else(|| format!("{big}: runs slower"), |t| format!("{big}, and {t}")), card);
    }
    if too_big_now(model) {
        return ("less of the graphics card than usual (another program uses it): runs slower".into(), card);
    }
    if card.is_some_and(|(_, b)| no_room_beside(kept_by_big_ones(keep), still_needs(size_of(model), false), b)) {
        return ("slower: a model too big for the graphics card is loaded".into(), card);
    }
    let others = others_loaded(keep);
    if others.is_empty() {
        return (if full { "the graphics card is full".into() } else { than.unwrap_or_default() }, card);
    }
    others.iter().for_each(|&k| unload(k));
    card = card_memory().or(card);
    let why = if full { "the graphics card was full" } else { "ran slowly with the others loaded" };
    (format!("{why}: freed {}", names(&others)), card)
}

/// A run on the processor (not the first after loading): its time per picture.
pub fn ran_on_processor(model: &str, fresh: bool, took: Duration, count: usize) {
    if !fresh {
        note_time(model, false, took.as_secs_f64() * 1000.0 / count.max(1) as f64);
    }
}

// ---- the viewer closed ---------------------------------------------------------------------------

/// After the viewer closed, a model nobody used for this long is freed: the
/// library's previews and other programs want the card.
const REST_AFTER: Duration = Duration::from_secs(8);
/// Something was still at work then: looked at again this often.
const REST_LOOK: Duration = Duration::from_secs(2);
/// Counts openings and closings, so a viewer opened again in time keeps its models.
static RESTS: AtomicU64 = AtomicU64::new(0);

/// One look after the viewer closed: frees what hasn't been used for a while. False: nothing is loaded any more.
/// (What goes on without a viewer, preparing 3D say, uses its model again and again: that one stays until it is done.)
fn rest_look(loaded: &dyn Fn(Kind) -> bool, unused: &dyn Fn(Kind) -> Option<Duration>, free: &mut dyn FnMut(Kind)) -> bool {
    for k in KINDS {
        if loaded(k) && unused(k).is_none_or(|d| d >= REST_AFTER) {
            free(k);
        }
    }
    KINDS.into_iter().any(loaded)
}

/// The viewer closed (`rest`) or opened: the models don't stay on the card
/// for their whole idle time when nobody is looking at pictures.
#[tauri::command]
pub fn models_rest(rest: bool) {
    let mine = RESTS.fetch_add(1, Ordering::SeqCst) + 1;
    if !rest {
        return;
    }
    std::thread::spawn(move || {
        std::thread::sleep(REST_AFTER);
        while RESTS.load(Ordering::SeqCst) == mine && rest_look(&loaded, &unused_for, &mut unload) {
            std::thread::sleep(REST_LOOK);
        }
    });
}

/// How long a model stays on the processor before trying the graphics card
/// again: twice as long each time the card refuses again, up to ten minutes.
const RETRY_GPU: Duration = Duration::from_secs(45);
const RETRY_GPU_MAX: Duration = Duration::from_secs(600);
/// Per model: since when, and how long it rests.
static ON_CPU_SINCE: Mutex<BTreeMap<String, (Instant, Duration)>> = Mutex::new(BTreeMap::new());

fn longer(wait: Duration) -> Duration {
    (wait * 2).min(RETRY_GPU_MAX)
}

/// This model had to run on the processor (from now).
pub fn fell_back(model: &str) {
    ON_CPU_SINCE.lock().unwrap_or_else(|e| e.into_inner()).entry(model.to_string()).or_insert_with(|| (Instant::now(), RETRY_GPU));
}

/// This model runs on the graphics card again. True when it had been on the processor.
pub fn on_gpu(model: &str) -> bool {
    ON_CPU_SINCE.lock().unwrap_or_else(|e| e.into_inner()).remove(model).is_some()
}

/// The card refused this model a moment ago: it waits before trying it again.
pub fn resting(model: &str) -> bool {
    ON_CPU_SINCE.lock().unwrap_or_else(|e| e.into_inner()).get(model).is_some_and(|(t, wait)| t.elapsed() < *wait)
}

/// A model loaded on the processor after a fall-back: time to try the graphics card again?
pub fn retry_gpu_due(model: &str) -> bool {
    let mut m = ON_CPU_SINCE.lock().unwrap_or_else(|e| e.into_inner());
    match m.get_mut(model) {
        Some((t, wait)) if t.elapsed() >= *wait => {
            // (Counted again from now, and longer, if the card still fails.)
            *t = Instant::now();
            *wait = longer(*wait);
            true
        }
        _ => false,
    }
}

/// Where a model run is tried, in order.
pub fn attempts(try_gpu: bool) -> &'static [Device] {
    if try_gpu { &[Device::Gpu, Device::GpuAfterRoom, Device::Cpu] } else { &[Device::Cpu] }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Device {
    /// The graphics card, as things are.
    Gpu,
    /// The graphics card, after freeing the other models.
    GpuAfterRoom,
    Cpu,
}

impl Device {
    pub fn gpu(self) -> bool {
        self != Device::Cpu
    }
}

/// Free every 3D model (and the upscaler) that isn't running right now.
pub fn free_idle() {
    for k in KINDS {
        unload(k);
    }
    crate::upscale::unload_if_idle();
}

/// Before the upscaler loads (holding its turn): the 3D models make way, the
/// least recently used first, until it fits.
pub fn room_for_upscaler(need: u64) {
    let mut ks: Vec<Kind> = KINDS.into_iter().filter(|&k| loaded(k)).collect();
    ks.sort_by_key(|&k| last_used(k));
    for k in ks {
        match card_memory() {
            Some((used, budget)) if !fits(used, need, budget) => unload(k),
            _ => return,
        }
    }
}

/// Face recognition loads its models on the card too (they are small).
/// Before they load: if they wouldn't fit beside the 3D models, free the 3D
/// models that aren't running (they load again when wanted).
pub fn room_for_other(need: u64) {
    let Some((used, budget)) = card_memory() else { return };
    if !fits(used, need, budget) {
        free_idle();
    }
}

/// The window's own processes ended (crashguard.rs): into the log, with the card's memory.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn note_window(what: &str, why: &str) {
    let card = card_memory();
    let note = if why.is_empty() { "the window was loaded again".to_string() } else { format!("{why}; the window was loaded again") };
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let mut l = LOG.lock().unwrap_or_else(|e| e.into_inner());
    l.push_back(Run {
        kind: "window",
        model: what.to_string(),
        device: "gpu",
        wait_ms: 0.0,
        load_ms: 0.0,
        run_ms: 0.0,
        note,
        at,
        card_used_mb: card.map(|c| c.0 >> 20),
        card_budget_mb: card.map(|c| c.1 >> 20),
    });
}

// ---- the log (timing panel) -----------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub kind: &'static str,
    pub model: String,
    /// "gpu" or "cpu".
    pub device: &'static str,
    /// Waiting for another model to finish (ms).
    pub wait_ms: f64,
    /// Loading the model (ms; 0 when it was loaded).
    pub load_ms: f64,
    /// Running it (ms).
    pub run_ms: f64,
    /// It needed room made on the graphics card first, or fell back to the processor.
    pub note: String,
    /// When it finished (ms since the Unix epoch).
    pub at: u64,
    /// The app's use of the graphics card's memory after it, and what Windows lets it use (MB).
    pub card_used_mb: Option<u64>,
    pub card_budget_mb: Option<u64>,
}

static LOG: Mutex<VecDeque<Run>> = Mutex::new(VecDeque::new());

/// A run per picture slower than this is written down.
const SLOW_RUN_MS: f64 = 3000.0;
/// At most this many lines about models in ten minutes.
const LINES_PER_TEN_MIN: u32 = 40;
static LINES: Mutex<Option<(Instant, u32)>> = Mutex::new(None);

/// What helps to tell why a run was slow (MB).
#[derive(Debug, Default, Clone, Copy)]
struct Around {
    /// The most the model takes while it runs (what is in use afterwards is much less).
    peak_mb: Option<u64>,
    /// What all programs together have in use on the card.
    whole_mb: Option<u64>,
    /// Asked for ahead or in the background, not for the picture on screen.
    behind: bool,
}

/// A run with something to say in diagnostics.log.
fn worth_a_line(r: &Run, count: usize) -> bool {
    r.load_ms > 0.0 || !r.note.is_empty() || r.run_ms / count.max(1) as f64 >= SLOW_RUN_MS
}

/// The line about a run for diagnostics.log.
fn line_of(r: &Run, count: usize, around: Around) -> String {
    let per = r.run_ms / count.max(1) as f64;
    let mut s = format!("model: {} {} on the {}", r.kind, r.model, if r.device == "gpu" { "graphics card" } else { "processor" });
    if r.load_ms > 0.0 {
        s.push_str(&format!(" · loaded in {:.1} s", r.load_ms / 1000.0));
    }
    if r.run_ms > 0.0 {
        s.push_str(&format!(" · {per:.0} ms per picture"));
    }
    if r.wait_ms > 1000.0 {
        s.push_str(&format!(" · waited {:.1} s", r.wait_ms / 1000.0));
    }
    s.push_str(if around.behind { " · in the background" } else { " · for the screen" });
    if let Some(p) = around.peak_mb {
        s.push_str(&format!(" · needs {p} MB while it runs"));
    }
    if let (Some(u), Some(b)) = (r.card_used_mb, r.card_budget_mb) {
        s.push_str(&format!(" · card after it {u} of {b} MB"));
    }
    if let Some(w) = around.whole_mb {
        s.push_str(&format!(" · all programs {w} MB"));
    }
    if !r.note.is_empty() {
        s.push_str(&format!(" · {}", r.note));
    }
    s
}

/// What all programs together have in use on the graphics card (MB; the card with the most in use), from
/// Windows' own counters, as Task Manager shows it. None where that can't be asked.
#[cfg(windows)]
fn whole_card_mb() -> Option<u64> {
    use windows_sys::Win32::System::Performance::{
        PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_LARGE, PDH_MORE_DATA, PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
        PdhOpenQueryW,
    };
    let path: Vec<u16> = "\\GPU Adapter Memory(*)\\Dedicated Usage\0".encode_utf16().collect();
    // SAFETY: the query is closed before leaving; the answer goes into a buffer of the size Windows
    // asked for (8-byte aligned, as its items need), and only the items it says it wrote are read.
    unsafe {
        let mut query = std::mem::zeroed();
        if PdhOpenQueryW(std::ptr::null(), 0, &mut query) != 0 {
            return None;
        }
        let most = (|| {
            let mut counter = std::mem::zeroed();
            if PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut counter) != 0 || PdhCollectQueryData(query) != 0 {
                return None;
            }
            let (mut bytes, mut n) = (0u32, 0u32);
            if PdhGetFormattedCounterArrayW(counter, PDH_FMT_LARGE, &mut bytes, &mut n, std::ptr::null_mut()) != PDH_MORE_DATA {
                return None;
            }
            let mut buf = vec![0u64; (bytes as usize).div_ceil(8)];
            let items = buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            if PdhGetFormattedCounterArrayW(counter, PDH_FMT_LARGE, &mut bytes, &mut n, items) != 0 {
                return None;
            }
            (0..n as usize).map(|i| &(*items.add(i)).FmtValue).filter(|v| v.CStatus == 0 || v.CStatus == 1).map(|v| v.Anonymous.largeValue.max(0) as u64 >> 20).max()
        })();
        PdhCloseQuery(query);
        most
    }
}

#[cfg(not(windows))]
fn whole_card_mb() -> Option<u64> {
    None
}

/// One line about a model in diagnostics.log (model names, sizes, times and errors only), not too many.
pub fn say(text: &str) {
    let mut g = LINES.lock().unwrap_or_else(|e| e.into_inner());
    let n = match g.as_mut() {
        Some((since, n)) if since.elapsed() < Duration::from_secs(600) => {
            *n += 1;
            *n
        }
        _ => {
            *g = Some((Instant::now(), 1));
            1
        }
    };
    drop(g);
    if n < LINES_PER_TEN_MIN {
        crate::diaglog::note(text);
    } else if n == LINES_PER_TEN_MIN {
        crate::diaglog::note("model: many lines in a short time; the next ones are left out for a while");
    }
}

/// Write the line about a run down. For the graphics card Windows is asked how full it is, which can take a
/// while: on a thread of its own, as the picture on screen waits for whoever calls this. (One at a time: while
/// Windows is still thinking about the last one, the next line goes without.)
fn write_line(entry: Run, count: usize, around: Around) {
    static ASKING: AtomicBool = AtomicBool::new(false);
    if entry.device != "gpu" || ASKING.swap(true, Ordering::SeqCst) {
        return say(&line_of(&entry, count, around));
    }
    let plain = line_of(&entry, count, around);
    let asked = std::thread::Builder::new().name("card-line".into()).spawn(move || {
        let whole_mb = whole_card_mb();
        ASKING.store(false, Ordering::SeqCst);
        say(&line_of(&entry, count, Around { whole_mb, ..around }));
    });
    if asked.is_err() {
        ASKING.store(false, Ordering::SeqCst);
        say(&plain);
    }
}

/// `count`: pictures (frames) in this run.
#[allow(clippy::too_many_arguments)]
pub fn log(kind: Kind, model: &str, gpu: bool, wait: Duration, load_ms: f64, run: Duration, count: usize, note: &str, card: Option<(u64, u64)>) {
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let entry = Run {
        kind: kind.name(),
        model: model.to_string(),
        device: if gpu { "gpu" } else { "cpu" },
        wait_ms: wait.as_secs_f64() * 1000.0,
        load_ms,
        run_ms: run.as_secs_f64() * 1000.0,
        note: note.to_string(),
        at,
        card_used_mb: card.map(|c| c.0 >> 20),
        card_budget_mb: card.map(|c| c.1 >> 20),
    };
    if gpu && load_ms > 0.0 {
        LOAD_MS.lock().unwrap_or_else(|e| e.into_inner()).insert(model.to_string(), load_ms);
    }
    if worth_a_line(&entry, count) {
        let peak_mb = size_of(model).map(|s| s.peak_mb).filter(|p| gpu && *p > 0);
        write_line(entry.clone(), count, Around { peak_mb, whole_mb: None, behind: !for_the_screen(RANK.get()) });
    }
    let mut l = LOG.lock().unwrap_or_else(|e| e.into_inner());
    l.push_back(entry);
    while l.len() > 100 {
        l.pop_front();
    }
}

#[tauri::command]
pub fn models_log() -> Vec<Run> {
    LOG.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect()
}

/// The vault locked: forget the log and the fall-backs.
pub fn reset() {
    LOG.lock().unwrap_or_else(|e| e.into_inner()).clear();
    *LAST_MODEL.lock().unwrap_or_else(|e| e.into_inner()) = [None, None, None];
    BEST_MS.lock().unwrap_or_else(|e| e.into_inner()).clear();
    ON_CPU_SINCE.lock().unwrap_or_else(|e| e.into_inner()).clear();
    *SQUEEZE.lock().unwrap_or_else(|e| e.into_inner()) = Squeeze::default();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn falls_back_and_tries_the_card_again_later() {
        assert_eq!(attempts(true), &[Device::Gpu, Device::GpuAfterRoom, Device::Cpu]);
        assert_eq!(attempts(false), &[Device::Cpu]);
        fell_back("m-test");
        assert!(!retry_gpu_due("m-test"), "not straight away");
        ON_CPU_SINCE.lock().unwrap().insert("m-test".into(), (Instant::now() - RETRY_GPU - Duration::from_secs(1), RETRY_GPU));
        assert!(retry_gpu_due("m-test"));
        assert!(!retry_gpu_due("m-test"), "counted again from now");
        on_gpu("m-test");
        assert!(!retry_gpu_due("m-test"));
        log(Kind::Depth, "m-test", true, Duration::from_millis(5), 0.0, Duration::from_millis(300), 1, "", Some((1 << 30, 8 << 30)));
        assert!(models_log().iter().any(|r| r.model == "m-test" && r.device == "gpu"));
    }

    #[test]
    fn a_card_that_keeps_refusing_is_asked_less_and_less_often() {
        let waits: Vec<u64> = std::iter::successors(Some(RETRY_GPU), |w| Some(longer(*w))).take(6).map(|w| w.as_secs()).collect();
        assert_eq!(waits, vec![45, 90, 180, 360, 600, 600]);
        fell_back("m-rest");
        assert!(resting("m-rest"));
        ON_CPU_SINCE.lock().unwrap().insert("m-rest".into(), (Instant::now() - RETRY_GPU, RETRY_GPU));
        assert!(!resting("m-rest") && retry_gpu_due("m-rest"));
        fell_back("m-rest"); // refused again: the longer rest stays
        assert!(resting("m-rest") && !retry_gpu_due("m-rest"));
        assert_eq!(ON_CPU_SINCE.lock().unwrap()["m-rest"].1, longer(RETRY_GPU));
        assert!(on_gpu("m-rest"), "back on the card: said once");
        assert!(!on_gpu("m-rest") && !resting("m-rest"));
    }

    #[test]
    fn what_fits_and_what_is_slow() {
        let gb = 1u64 << 30;
        assert!(fits(5 * gb, 2 * gb, 8 * gb));
        assert!(!fits(6 * gb, 2 * gb, 8 * gb), "over 95 %");
        assert!(!far_slower(900.0, 330.0));
        assert!(far_slower(2600.0, 330.0), "depth at 2.6 s where it ran 0.33 s");
        assert!(!far_slower(500.0, 84.0), "small times wobble");
        // The first run after loading never counts as the best (or as slow).
        let run = |fresh: bool, ms: u64, count: usize| {
            after(&Ran { kind: Kind::Fill, model: "t-model", size_key: Some("t-model@1"), fresh, before: None, peak: None, took: Duration::from_millis(ms), count }).0
        };
        let best = || BEST_MS.lock().unwrap().get("t-model@1").copied();
        assert!(run(true, 50, 1).is_empty());
        assert!(best().is_none());
        run(false, 300, 1);
        assert_eq!(best(), Some(300.0));
        // Eight frames in one run: the time per frame counts.
        run(false, 1600, 8);
        assert_eq!(best(), Some(200.0));
        run(false, 5000, 1);
        assert_eq!(best(), Some(200.0), "a slow run isn't the best");
    }

    #[test]
    fn the_big_models_stay_loaded_together_without_the_memory_pool() {
        // Measured on an 8 GB card (MB): most while running, kept between runs.
        let budget = 6893u64 << 20;
        let sizes = [(1985u64, 1432u64), (4452, 1786), (878, 525)].map(|(peak_mb, held_mb)| Size { peak_mb, held_mb, ..Default::default() });
        let held: u64 = sizes.iter().map(|s| s.held_mb << 20).sum();
        for s in sizes {
            // All three loaded, any one of them runs: nothing has to go.
            assert!(fits(held, still_needs(Some(s), true), budget), "{s:?}");
            // Loading it beside the two others fits too.
            assert!(fits(held - (s.held_mb << 20), still_needs(Some(s), false), budget), "{s:?}");
        }
        // With the pool (what it took was kept) they didn't fit.
        assert!(!fits((2458 + 5756) << 20, 0, budget));
        assert_eq!(still_needs(None, false), UNMEASURED_NEED);
        assert_eq!(still_needs(None, true), 0);
        // Beside a model that is too big on its own: only what it keeps counts.
        assert!(!no_room_beside(0, 9 << 30, budget), "no such model loaded");
        assert!(!no_room_beside(3292 << 20, 1985 << 20, budget));
        assert!(no_room_beside(5000 << 20, 1985 << 20, budget));
    }

    #[test]
    fn old_sizes_are_measured_again_once() {
        // Builds up to 116 kept one number per model, measured with the memory pool.
        let old = read_store(br#"{"budgetMb": 6893, "models": {"birefnet": 10657, "v2-small": 596}}"#);
        assert_eq!((old.budget_mb, old.models.len(), old.version), (6893, 0, STORE_VERSION));
        assert_eq!(read_store(b"not json").models.len(), 0);
        let mut st = Stored { version: STORE_VERSION, budget_mb: 7000, models: BTreeMap::new() };
        st.models.insert("birefnet".into(), Size { peak_mb: 8059, held_mb: 3292, ms: 7400.0, cpu_ms: 0.0 });
        let back = read_store(&serde_json::to_vec(&st).unwrap());
        assert_eq!((back.budget_mb, back.models["birefnet"]), (7000, st.models["birefnet"]));
        // An older build reading this file finds nothing it can use and doesn't fail.
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Before {
            #[allow(dead_code)]
            models: BTreeMap<String, u64>,
        }
        assert!(serde_json::from_slice::<Before>(&serde_json::to_vec(&st).unwrap()).is_err());
    }

    #[test]
    fn sizes_and_times_are_remembered() {
        let mb = 1u64 << 20;
        note_size("t-size", 4000 * mb, 1500 * mb);
        note_size("t-size", 2000 * mb, 1400 * mb); // measured small (the card was full): the peak stays
        let s = size_of("t-size").unwrap();
        assert_eq!((s.peak_mb, s.held_mb), (4000, 1400));
        note_time("t-size", true, 1000.0);
        note_time("t-size", true, 2000.0);
        note_time("t-size", false, 9000.0);
        note_time("t-size", true, f64::NAN);
        let s = size_of("t-size").unwrap();
        assert!((s.ms - 1200.0).abs() < 1e-6 && s.cpu_ms == 9000.0, "{s:?}");
        let f = models_fit().into_iter().find(|f| f.model == "t-size").unwrap();
        assert_eq!((f.need_mb, f.held_mb, f.cpu_ms), (4000, 1400, Some(9000.0)));
    }

    #[test]
    fn only_loads_failures_and_slow_runs_are_written_down() {
        let r = |load_ms: f64, run_ms: f64, note: &str| Run {
            kind: "outline", model: "m".into(), device: "gpu", wait_ms: 0.0, load_ms, run_ms, note: note.into(), at: 0, card_used_mb: Some(5), card_budget_mb: Some(9),
        };
        assert!(!worth_a_line(&r(0.0, 700.0, ""), 1), "an ordinary run");
        assert!(!worth_a_line(&r(0.0, 8000.0, ""), 8), "eight pictures of a second each");
        for (x, says) in [(r(0.0, 8000.0, ""), "8000 ms per picture"), (r(4200.0, 700.0, ""), "loaded in 4.2 s"), (r(0.0, 0.0, "didn't run: no"), "card after it 5 of 9 MB · didn't run: no")] {
            assert!(worth_a_line(&x, 1));
            let line = line_of(&x, 1, Around::default());
            assert!(line.contains(says) && line.contains("for the screen"), "{line}");
        }
        let line = line_of(&r(0.0, 8000.0, ""), 1, Around { peak_mb: Some(8057), whole_mb: Some(7900), behind: true });
        assert!(line.contains("in the background · needs 8057 MB while it runs · card after it 5 of 9 MB · all programs 7900 MB"), "{line}");
    }

    #[test]
    fn a_slow_run_without_a_known_reason_says_what_is_usual() {
        let run = |ms: u64| {
            after(&Ran { kind: Kind::Fill, model: "t-why", size_key: None, fresh: false, before: None, peak: None, took: Duration::from_millis(ms), count: 1 }).0
        };
        assert_eq!(run(3000), "", "nothing known yet");
        assert_eq!(run(3100), "");
        assert!(run(19_000).starts_with("slower than usual here (usually 3.0 s)"));
        // (Asking Windows about the whole card never fails loudly, whatever this computer has.)
        let _ = whole_card_mb();
    }

    #[test]
    fn too_big_on_its_own() {
        let gb = 1u64 << 30;
        // (Set, not noted: another test may have asked this computer's own, bigger card.)
        *budget() = Budget { now: 7 * gb, usual: 7 * gb, top: 0, low_since: None };
        note_size("t-huge", 10 * gb + gb / 2, 4 * gb);
        note_size("t-small", gb, gb / 2);
        assert!(too_big("t-huge"));
        assert!(!too_big("t-small"));
        assert!(!too_big("t-unknown"));
        let f = models_fit();
        assert!(f.iter().any(|x| x.model == "t-huge" && !x.fits && x.need_mb == 10752 && x.card_mb == 7168));
        ran(Kind::Subject, "t-huge");
        assert!(loaded_too_big(Kind::Subject));
        ran(Kind::Subject, "t-small");
        assert!(!loaded_too_big(Kind::Subject));
        // The card hung: this one and the full BiRefNet stay off it.
        assert!(kept_off_after(true, "t-huge") && kept_off_after(true, "birefnet"));
        assert!(!kept_off_after(true, "t-small") && !kept_off_after(true, "birefnet-lite") && !kept_off_after(false, "birefnet"));
    }

    #[test]
    fn a_model_too_big_for_the_card_goes_when_its_work_is_done_not_between_two_pictures() {
        let s = |n: u64| Some(Duration::from_secs(n));
        assert!(!big_may_go(0, s(1)), "its next picture is being read");
        assert!(!big_may_go(1, s(60)), "it waits for its turn");
        assert!(big_may_go(0, Some(BIG_REST)) && big_may_go(0, None));
        // For the screen it goes at once; work in the background (its own pictures between others) leaves it.
        assert!(for_the_screen(Rank::Moves) && for_the_screen(Rank::Screen));
        assert!(!for_the_screen(Rank::Behind) && !for_the_screen(Rank::Last));
        // Who waits is counted, and no longer once the turn is there.
        let before = WANTED[idx(Kind::Subject)].load(Ordering::SeqCst);
        let (a, b) = (wanted(Kind::Subject), wanted(Kind::Subject));
        drop(a);
        assert_eq!(WANTED[idx(Kind::Subject)].load(Ordering::SeqCst), before + 1);
        drop(b);
        assert_eq!(WANTED[idx(Kind::Subject)].load(Ordering::SeqCst), before);
    }

    #[test]
    fn after_the_viewer_closed_every_model_goes_once_its_work_is_done() {
        let secs = |n: u64| Some(Duration::from_secs(n));
        let mut there = vec![Kind::Depth, Kind::Subject, Kind::Fill];
        // The small ones rest already; the outline left over from the viewer is still being worked out.
        let look = |there: &mut Vec<Kind>, subject: Option<Duration>| {
            let now = there.clone();
            let mut gone = Vec::new();
            rest_look(&|k| now.contains(&k), &|k| if k == Kind::Subject { subject } else { secs(9) }, &mut |k| gone.push(k));
            there.retain(|k| !gone.contains(k));
            !there.is_empty()
        };
        assert!(look(&mut there, secs(1)), "looked at again");
        assert_eq!(there, vec![Kind::Subject]);
        assert!(look(&mut there, secs(3)));
        assert!(!look(&mut there, secs(8)), "done: that was the last one");
    }

    #[test]
    fn a_hang_is_told_from_a_full_card() {
        for e in [
            "Non-zero status code returned while running DmlFusedNode. 887A0006 The GPU will not respond to more commands",
            "HRESULT: 887a0005",
            "DXGI_ERROR_DEVICE_REMOVED",
        ] {
            assert!(is_hang(e), "{e}");
        }
        assert!(!is_hang("8007000E Not enough memory resources are available"));
        assert!(!is_hang("wrong shape"));
    }

    #[test]
    fn a_short_dip_of_the_budget_makes_no_model_too_big() {
        let (gb, t0) = (1u64 << 30, Instant::now());
        let at = |min: u64| t0 + Duration::from_secs(60 * min);
        let half = Some(Size { peak_mb: 4400, held_mb: 1700, ..Default::default() });
        let mut b = Budget { now: 0, usual: 0, top: 0, low_since: None };
        b.note(7 * gb, at(0));
        // A game takes most of the card.
        b.note(3 * gb, at(1));
        assert_eq!((b.now, b.usual), (3 * gb, 7 * gb));
        assert!(!over(half, Some(b.usual)) && over(half, Some(b.now)), "it doesn't fit now, but it suits this card");
        assert!(much_less(b.now, b.usual));
        b.note(4 * gb, at(59));
        assert_eq!(b.usual, 7 * gb);
        // The game ended, and another began much later: counted anew.
        b.note(7 * gb, at(60));
        b.note(4 * gb, at(200));
        assert_eq!(b.usual, 7 * gb);
        // Never more than that again for an hour: that is what there is now.
        b.note(3 * gb, at(261));
        assert_eq!(b.usual, 4 * gb);
        b.note(8 * gb, at(262));
        assert_eq!(b.usual, 8 * gb, "more at once");
        assert!(!much_less(7 * gb, 8 * gb));
    }

    #[test]
    fn a_big_model_goes_once_the_others_lost_as_much_time_as_loading_it_takes() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        // Depth at 3 to 9 s instead of 0.35 s beside an outline model that loads in 8 s.
        let mut q = Squeeze::default();
        assert!(!q.ran(Kind::Depth, Some(4000.0), true, 8000.0, at(0)));
        assert!(q.ran(Kind::Depth, Some(5000.0), true, 8000.0, at(5)), "9 s lost");
        // Quick now: nothing more to do.
        assert!(!q.ran(Kind::Depth, None, false, 0.0, at(6)));
        // One very slow run alone frees nothing, nor do slow ones with room for them, nor ordinary ones between.
        let mut q = Squeeze::default();
        assert!(!q.ran(Kind::Depth, Some(20_000.0), true, 8000.0, at(0)));
        assert!(!q.ran(Kind::Depth, None, true, 8000.0, at(1)));
        assert!(!q.ran(Kind::Depth, Some(7000.0), true, 8000.0, at(2)));
        assert!(!q.ran(Kind::Depth, Some(9000.0), false, 0.0, at(3)));
        // Browsing: depth and outline in turns. Freeing it for each picture would load it for each picture.
        let mut q = Squeeze::default();
        for s in 0..50 {
            assert!(!q.ran(Kind::Depth, Some(9000.0), true, 8000.0, at(s * 2)));
            assert!(!q.ran(Kind::Subject, None, false, 0.0, at(s * 2 + 1)));
        }
    }

    #[test]
    fn freeing_it_is_not_tried_again_soon_when_it_did_not_help() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut q = Squeeze::default();
        let mut go = |s: u64| q.ran(Kind::Depth, Some(9000.0), true, 8000.0, at(s));
        assert!(!go(0) && go(1));
        // As slow without it: another program has the card.
        assert!((2..600).all(|s| !go(s)));
        assert!(!go(700) && go(701), "ten minutes later once more");
    }

    #[test]
    fn a_slow_spell_hardly_moves_the_usual_time() {
        (0..5).for_each(|_| note_time("t-spell", true, 350.0));
        (0..8).for_each(|_| note_time("t-spell", true, 4000.0));
        assert!(size_of("t-spell").unwrap().ms < 900.0, "{:?}", size_of("t-spell"));
    }

    #[test]
    fn a_turn_keeps_the_rank_it_was_asked_with() {
        assert_eq!(RANK.get(), Rank::Screen);
        ranked(Rank::Behind, || {
            assert_eq!(RANK.get(), Rank::Behind);
            assert_eq!(ranked(Rank::Moves, || RANK.get()), Rank::Moves);
            assert_eq!(RANK.get(), Rank::Behind);
        });
        assert_eq!(RANK.get(), Rank::Screen);
    }
}
