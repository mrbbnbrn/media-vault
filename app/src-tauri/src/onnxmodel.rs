//! What the 3D photo, subject outline and background fill models (depth.rs,
//! subject.rs, inpaint.rs) share: running one with its turn on the graphics
//! card, loading it on the best device that works (the graphics card, the
//! graphics card again after making room, then the processor), noting how it
//! went (gpuroom.rs) and remembering a model that can't start at all.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::gpuroom::{self, Device, Kind};
use crate::modelslot::ModelSlot;

/// Whether a model with this ONNX Runtime folder can try the graphics card
/// (Windows with DirectML.dll next to the runtime).
pub fn can_use_gpu(runtime: Option<&Path>) -> bool {
    cfg!(windows) && runtime.is_some_and(|r| r.join("DirectML.dll").is_file())
}

/// Settings' "graphics card" or "processor" before a model has run: a guess.
pub fn device_guess(runtime: &Path) -> &'static str {
    if can_use_gpu(Some(runtime)) { "gpu" } else { "cpu" }
}

/// The dimensions of a model's first input (-1 or 0 = any size).
pub fn input_dims(session: &ort::session::Session) -> Vec<i64> {
    session
        .inputs()
        .first()
        .and_then(|i| i.dtype().tensor_shape())
        .map(|s| s.iter().copied().collect())
        .unwrap_or_default()
}

/// The model's own input size (height, width) when it is fixed; `want` otherwise.
pub fn session_side(session: &ort::session::Session, want: usize) -> (usize, usize) {
    let dims = input_dims(session);
    let pick = |v: Option<&i64>| v.copied().filter(|&d| d > 0).map(|d| d as usize).unwrap_or(want);
    if dims.len() == 4 { (pick(dims.get(2)), pick(dims.get(3))) } else { (want, want) }
}

/// A loaded model: which one it is (another loads afresh) and where it runs.
pub trait LoadedModel {
    type Key: PartialEq;
    fn key(&self) -> &Self::Key;
    fn gpu(&self) -> bool;
}

/// Which device each model of one kind ran on last (graphics card = true).
pub struct Devices(Mutex<BTreeMap<String, bool>>);

impl Devices {
    pub const fn new() -> Self {
        Self(Mutex::new(BTreeMap::new()))
    }
    pub fn of(&self, id: &str) -> Option<bool> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).get(id).copied()
    }
    pub fn note(&self, id: &str, gpu: bool) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_string(), gpu);
    }
}

/// How long a model that couldn't start is left alone before it is tried again
/// (a full memory or graphics card passes; a damaged file just fails again).
pub const TRY_AGAIN_AFTER: Duration = Duration::from_secs(300);

/// Models of one kind whose runtime or file couldn't start, and why.
pub struct Broken(Mutex<BTreeMap<String, (String, Instant)>>);

impl Broken {
    pub const fn new() -> Self {
        Self(Mutex::new(BTreeMap::new()))
    }
    pub fn note(&self, id: &str, why: &str) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_string(), (why.to_string(), Instant::now()));
    }
    /// It works after all.
    pub fn clear(&self, id: &str) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
    }
    /// The ones to leave alone now (id, why); the older ones are tried again.
    pub fn now(&self) -> BTreeMap<String, String> {
        let mut m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        m.retain(|_, (_, at)| at.elapsed() < TRY_AGAIN_AFTER);
        m.iter().map(|(k, (why, _))| (k.clone(), why.clone())).collect()
    }
}

/// Each kind of model's own records, shown in Settings.
pub struct Records {
    /// Graphics card (true) or processor, per model, once it has run.
    pub last_device: &'static Devices,
    /// Models whose runtime or file couldn't start, per model.
    pub broken: &'static Broken,
}

/// One run of a model, as the module asks for it.
pub struct Run<'a, K> {
    pub kind: Kind,
    /// The model's id (records and the graphics card's notes go by it).
    pub id: &'a str,
    /// Which model (and size): the one in the slot is used only if it matches.
    pub key: &'a K,
    /// What gpuroom.rs measures this model under (None: not measured).
    pub measured_as: Option<&'a str>,
    /// Pictures (or frames) in this run.
    pub count: usize,
    pub try_gpu: bool,
    /// Only on the graphics card (never the processor): how to say it couldn't (and note it).
    pub gpu_only: Option<&'a dyn Fn(&str) -> String>,
    /// Said when nothing worked and nothing more is known.
    pub failed: &'a str,
}

/// Run `f` with the model loaded (by `load(on the graphics card?)`), one
/// model on the graphics card at a time. `loaded_ms`: time spent loading.
pub fn with_model<L, T>(
    slot: &'static ModelSlot<L>,
    records: &Records,
    run: &Run<'_, L::Key>,
    load: &mut dyn FnMut(bool) -> Result<L, String>,
    loaded_ms: &mut f64,
    f: &mut dyn FnMut(&mut L) -> Result<T, String>,
) -> Result<T, String>
where
    L: LoadedModel + Send + 'static,
{
    let (kind, id, try_gpu) = (run.kind, run.id, run.try_gpu);
    // One model on the graphics card at a time (gpuroom.rs).
    let waited = Instant::now();
    let queued = gpuroom::wanted(kind);
    let turn = gpuroom::turn();
    drop(queued);
    let wait = waited.elapsed();
    let mut guard = slot.lock();
    if guard.as_ref().is_some_and(|l| l.key() != run.key) {
        *guard = None; // a different model (or size): free the old one first (they're big)
    }
    // Not on the card any more (gpuroom.rs `kept_off`).
    if !try_gpu && guard.as_ref().is_some_and(|l| l.gpu()) {
        *guard = None;
    }
    // On the processor since a fall-back: the graphics card again now and then.
    if try_gpu && guard.as_ref().is_some_and(|l| !l.gpu()) && gpuroom::retry_gpu_due(id) {
        *guard = None;
    }
    *loaded_ms = 0.0;
    // Keep what fits on the graphics card: free the others first if this one wouldn't.
    let (mut before, fit_note) = if try_gpu { gpuroom::fit(kind, id, guard.is_some()) } else { (None, String::new()) };
    let on_cpu = guard.as_ref().is_some_and(|l| !l.gpu());
    let order: &[Device] = if on_cpu { &[Device::Cpu] } else { gpuroom::attempts(try_gpu) };
    let mut note = fit_note;
    let mut last_err = run.failed.to_string();
    let mut load_failed = false;
    // The card's reason for refusing (said when it runs on the processor instead).
    let mut card_said: Option<String> = None;
    for &dev in order {
        if run.gpu_only.is_some() && !dev.gpu() {
            break;
        }
        if dev.gpu() && gpuroom::kept_off(id) {
            // (Asked again here: the card may have hung a moment ago, in this very run or while this one waited.)
            *guard = None;
            continue;
        }
        if !dev.gpu() {
            turn.off_card(); // the face scan may use it meanwhile
        }
        if dev == Device::GpuAfterRoom {
            // Not enough room on the graphics card with the other models loaded: free them, try again.
            gpuroom::make_room(kind);
            before = gpuroom::card_memory().map(|c| c.0);
            note = if note.is_empty() { "made room on the graphics card".into() } else { format!("{note}; made room on the graphics card") };
        }
        // Loading and the first run: how much room it needs meanwhile.
        let watch = (guard.is_none() && dev.gpu()).then(gpuroom::Watch::start).flatten();
        if guard.is_none() {
            let start = Instant::now();
            match load(dev.gpu()) {
                Ok(l) => {
                    *loaded_ms += start.elapsed().as_secs_f64() * 1000.0;
                    *guard = Some(l);
                }
                Err(e) => {
                    if dev.gpu() {
                        gpuroom::trouble(&e);
                        card_said = Some(e.clone());
                    }
                    last_err = e;
                    load_failed = true;
                    continue;
                }
            }
        }
        load_failed = false;
        let loaded = guard.as_mut().expect("loaded above");
        let gpu = loaded.gpu();
        let started = Instant::now();
        match f(loaded) {
            Ok(v) => {
                let took = started.elapsed();
                let peak = watch.map(gpuroom::Watch::end);
                let fresh = *loaded_ms > 0.0;
                records.last_device.note(id, gpu);
                let mut card = None;
                let mut also = String::new();
                if gpu {
                    if gpuroom::on_gpu(id) {
                        also = "back on the graphics card".into();
                    }
                    let (n, c) = gpuroom::after(&gpuroom::Ran { kind, model: id, size_key: run.measured_as, fresh, before, peak, took, count: run.count });
                    card = c;
                    if !n.is_empty() {
                        also = if also.is_empty() { n } else { format!("{also}; {n}") };
                    }
                } else {
                    gpuroom::ran_on_processor(id, fresh, took, run.count);
                    if try_gpu {
                        gpuroom::fell_back(id);
                        // (Once, when it falls back: not again for every picture after that.)
                        if let Some(e) = &card_said {
                            also = format!("the graphics card failed ({e})");
                        }
                    }
                }
                if !also.is_empty() {
                    note = if note.is_empty() { also } else { format!("{note}; {also}") };
                }
                gpuroom::log(kind, id, gpu, wait, *loaded_ms, took, run.count, &note, card);
                return Ok(v);
            }
            Err(e) => {
                *guard = None;
                if gpu {
                    gpuroom::trouble(&e);
                    card_said = Some(e.clone());
                }
                last_err = e;
            }
        }
    }
    gpuroom::log(kind, id, run.gpu_only.is_some(), wait, *loaded_ms, Duration::ZERO, run.count, &format!("didn't run: {last_err}"), gpuroom::card_memory());
    if let Some(no_gpu) = run.gpu_only {
        return Err(no_gpu(&last_err));
    }
    if load_failed {
        records.broken.note(id, &last_err);
    }
    Err(last_err)
}

#[cfg(test)]
mod tests {
    use super::*;

    static SLOT: ModelSlot<Fake> = ModelSlot::new(Duration::from_secs(60));
    static DEVICES: Devices = Devices::new();
    static BROKEN: Broken = Broken::new();

    struct Fake {
        key: String,
        gpu: bool,
    }
    impl LoadedModel for Fake {
        type Key = String;
        fn key(&self) -> &String {
            &self.key
        }
        fn gpu(&self) -> bool {
            self.gpu
        }
    }

    /// A card that refuses to run: the processor does it, at once and for the next pictures too.
    #[test]
    fn a_refusing_card_means_the_processor_and_is_remembered() {
        let key = "t-fake".to_string();
        let run = Run { kind: Kind::Fill, id: &key, key: &key, measured_as: None, count: 1, try_gpu: true, gpu_only: None, failed: "no" };
        let records = Records { last_device: &DEVICES, broken: &BROKEN };
        let mut loads = Vec::new();
        let mut ms = 0.0;
        for _ in 0..3 {
            let got = with_model(&SLOT, &records, &run, &mut |gpu| { loads.push(gpu); Ok(Fake { key: "t-fake".into(), gpu }) }, &mut ms, &mut |m| if m.gpu { Err("wrong shape".into()) } else { Ok(7) });
            assert_eq!(got, Ok(7));
        }
        // Twice on the card (as it is, then with room made), once on the processor; then it stays there.
        assert_eq!(loads, vec![true, true, false]);
        assert_eq!(DEVICES.of("t-fake"), Some(false));
        assert!(gpuroom::resting("t-fake"));
        let log: Vec<String> = gpuroom::models_log().into_iter().filter(|r| r.model == "t-fake").map(|r| r.note).collect();
        assert!(log[0].contains("the graphics card failed (wrong shape)"), "{log:?}");
        assert!(log[1].is_empty() && log[2].is_empty(), "said once: {log:?}");
        SLOT.unload();
    }

    #[test]
    fn a_model_that_could_not_start_is_tried_again_later() {
        let b = Broken::new();
        b.note("a", "no memory");
        assert_eq!(b.now().get("a").map(String::as_str), Some("no memory"));
        b.0.lock().unwrap().get_mut("a").unwrap().1 = Instant::now() - TRY_AGAIN_AFTER;
        assert!(b.now().is_empty());
    }
}
