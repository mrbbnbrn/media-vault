//! "Real 3D (SHARP)", an experiment: one picture into a scene of about a million
//! little coloured blobs (3D Gaussians) that the window draws from the side too
//! (components/Splat3D.tsx), instead of the picture bent by a depth map.
//!
//! The model is Apple's SHARP (ml-sharp), as an ONNX file made by others
//! (huggingface.co/pearsonkyle/Sharp-onnx). Its licence only allows
//! non-commercial research, so it is never part of our releases: whoever wants
//! to try it puts `sharp_fp16.onnx` in `tools/sharp` themselves.
//!
//! It takes a 1536 x 1536 picture and needs about 8 GB while it runs (measured on
//! an 8 GB card without DirectML's memory pool: 13 s a picture; with the pool 14 GB
//! and 35 s). So it waits until nothing else wants the card, every other model
//! makes way, it is freed straight after each run, never runs on the processor
//! (many minutes), and the window saves what it made in the vault (encrypted,
//! derived.rs kind "plate"). Left the picture meanwhile: it doesn't start any
//! more, or the run is asked to end (`stop`; ONNX Runtime looks between two
//! steps of the model; loading the file is always finished first).
//!
//! What the window gets ("MVG1", little-endian), the farthest blob first (the
//! order it is drawn in; the camera hardly moves, so it stays right):
//!   0 "MVG1" · 4 count u32 · 8 ln z of 0 and of 65535, f32 each · 16 the
//!   disparity (1/z) taken as far and as near, f32 each · 24 the depth that
//!   stays still (0-1 between those) f32 · 28 zero u32; then 20 bytes per blob:
//!   x/z and y/z u16 each (-1.6 to 1.6; the picture is -1 to 1), ln z u16,
//!   ln of the three sizes u16 each (-12 to 0), rotation 4 x i8 (w x y z),
//!   red green blue (sRGB) and how solid u8 each.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::cardturn::Rank;
use crate::{gpuroom, onnxmodel, upscale};

pub const FILE: &str = "sharp_fp16.onnx";
/// The square size the model takes.
pub const SIDE: usize = 1536;
/// Bytes per blob, and before the first one.
const BLOB: usize = 20;
const HEAD: usize = 32;
/// Blobs fainter than this are left out.
const FAINT: f32 = 0.02;
/// So are those nobody could see: hardly there (less solid than this)…
const HAZE: f32 = 0.1;
/// …and at their longest less than a sixth of a pixel in a picture 2560 pixels wide (it is 2 wide here).
const SPECK: f32 = 0.000_12;
/// How far beside the picture (-1 to 1) a blob may lie.
const REACH: f32 = 1.6;
const SIZE_LO: f32 = -12.0;

fn folder() -> Option<PathBuf> {
    std::env::var_os("MV_SHARP").map(PathBuf::from).or_else(|| Some(std::env::current_exe().ok()?.parent()?.join("tools").join("sharp")))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SharpInfo {
    pub available: bool,
    /// Its file is there (it may still not be usable: `problem`).
    pub installed: bool,
    pub problem: Option<String>,
    pub folder: Option<String>,
    pub side: usize,
}

const HUNG: &str = "SHARP is off until the app is started again: the graphics card stopped responding.";

pub fn info() -> SharpInfo {
    let dir = folder();
    let shown = dir.as_ref().map(|d| d.display().to_string());
    let file = dir.as_ref().is_some_and(|d| d.join(FILE).is_file());
    let problem = if !file {
        Some("SHARP isn't installed.".to_string())
    } else {
        let rt = dir.as_ref().and_then(|d| upscale::runtime_for(d, std::iter::empty::<&PathBuf>()));
        match rt {
            None => Some(upscale::NO_RUNTIME.to_string()),
            Some(rt) if !onnxmodel::can_use_gpu(Some(&rt)) => Some("SHARP needs a graphics card that works with DirectML.".to_string()),
            Some(_) if gpuroom::hung() => Some(HUNG.to_string()),
            Some(_) => None,
        }
    };
    SharpInfo { available: problem.is_none(), installed: file, problem, folder: shown, side: SIDE }
}

/// The model's answer for all blobs, flat: position (x·z, y·z, z), sizes, rotation, colour (linear), how solid.
struct Raw<'a> {
    pos: &'a [f32],
    size: &'a [f32],
    rot: &'a [f32],
    col: &'a [f32],
    solid: &'a [f32],
}

fn srgb(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let s = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0).round() as u8
}

/// The blobs as the window draws them (see the top of this file).
fn pack(r: &Raw) -> Result<Vec<u8>, String> {
    let odd = || "SHARP gave something unexpected back.".to_string();
    let n = r.solid.len();
    if n == 0 || r.pos.len() != 3 * n || r.size.len() != 3 * n || r.rot.len() != 4 * n || r.col.len() != 3 * n {
        return Err(odd());
    }
    let fine = |i: usize| {
        let z = r.pos[3 * i + 2];
        let long = r.size[3 * i..3 * i + 3].iter().fold(0.0f32, |a, &v| a.max(v));
        r.solid[i] >= FAINT
            && z.is_finite()
            && z > 1e-4
            && (r.solid[i] >= HAZE || long / z >= SPECK)
            && (r.pos[3 * i] / z).abs() < REACH
            && (r.pos[3 * i + 1] / z).abs() < REACH
            && r.size[3 * i..3 * i + 3].iter().chain(&r.rot[4 * i..4 * i + 4]).chain(&r.col[3 * i..3 * i + 3]).all(|v| v.is_finite())
    };
    let mut order: Vec<u32> = (0..n as u32).filter(|&i| fine(i as usize)).collect();
    if order.is_empty() {
        return Err(odd());
    }
    let z = |i: u32| r.pos[3 * i as usize + 2];
    order.sort_by(|&a, &b| z(b).total_cmp(&z(a)));
    let (far, near) = (z(order[0]), z(order[order.len() - 1]));
    let (lo, hi) = (near.ln(), far.ln().max(near.ln() + 1e-3));
    // As the depth maps are stretched: a few odd blobs don't count.
    let at = |share: f64| 1.0 / z(order[((order.len() - 1) as f64 * share) as usize]);
    let (d_far, d_near) = (at(0.02), at(0.98).max(at(0.02) + 1e-4));
    // The middle of the picture stays still (depth.ts pivotOf).
    let (mut sum, mut count) = (0.0f64, 0u32);
    for &i in &order {
        let (k, zi) = (i as usize, z(i));
        if r.solid[k] > 0.5 && (r.pos[3 * k] / zi).abs() < 0.5 && (r.pos[3 * k + 1] / zi).abs() < 0.5 {
            sum += f64::from(((1.0 / zi - d_far) / (d_near - d_far)).clamp(0.0, 1.0));
            count += 1;
        }
    }
    let pivot = if count == 0 { 0.5 } else { (sum / f64::from(count)) as f32 }.clamp(0.25, 0.85);

    let mut out = Vec::with_capacity(HEAD + order.len() * BLOB);
    out.extend_from_slice(b"MVG1");
    out.extend_from_slice(&(order.len() as u32).to_le_bytes());
    for v in [lo, hi, d_far, d_near, pivot] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&[0; 4]);
    let u16_of = |v: f32, a: f32, b: f32| (((v - a) / (b - a)).clamp(0.0, 1.0) * 65535.0).round() as u16;
    for &i in &order {
        let (k, zi) = (i as usize, z(i));
        out.extend_from_slice(&u16_of(r.pos[3 * k] / zi, -REACH, REACH).to_le_bytes());
        out.extend_from_slice(&u16_of(r.pos[3 * k + 1] / zi, -REACH, REACH).to_le_bytes());
        out.extend_from_slice(&u16_of(zi.ln(), lo, hi).to_le_bytes());
        for c in 0..3 {
            out.extend_from_slice(&u16_of(r.size[3 * k + c].max(1e-9).ln(), SIZE_LO, 0.0).to_le_bytes());
        }
        let q = &r.rot[4 * k..4 * k + 4];
        let len = q.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-9);
        for v in q {
            out.push((v / len * 127.0).round() as i8 as u8);
        }
        for c in 0..3 {
            out.push(srgb(r.col[3 * k + c]));
        }
        out.push((r.solid[k].clamp(0.0, 1.0) * 255.0).round() as u8);
    }
    Ok(out)
}

// ---- calling a run off -----------------------------------------------------------------------

/// The answer for a run that was called off (the window expects it and says nothing).
const STOPPED: &str = "SHARP was stopped.";
/// This many jobs called off are remembered (one may be called off before it is here).
const KEEP_STOPS: usize = 32;

struct Stops {
    asked: VecDeque<u64>,
    /// The model running now, and how to ask it to end.
    running: Option<(u64, Arc<ort::session::RunOptions>)>,
}

static STOPS: Mutex<Stops> = Mutex::new(Stops { asked: VecDeque::new(), running: None });
/// Goes up when the vault locks: what was asked for before is called off.
static VAULTS: AtomicU64 = AtomicU64::new(0);

fn stops() -> MutexGuard<'static, Stops> {
    STOPS.lock().unwrap_or_else(|e| e.into_inner())
}

/// One scene asked for (`id`: the window's name for it).
struct Job {
    id: u64,
    vault: u64,
}

impl Job {
    fn new(id: u64) -> Self {
        Job { id, vault: VAULTS.load(Ordering::SeqCst) }
    }

    fn locked(&self) -> bool {
        self.vault != VAULTS.load(Ordering::SeqCst)
    }

    fn off(&self) -> bool {
        self.locked() || stops().asked.contains(&self.id)
    }

    fn check(&self) -> Result<(), String> {
        if self.off() { Err(STOPPED.into()) } else { Ok(()) }
    }
}

/// While the model runs: `stop` can ask it to end.
struct Running;

impl Running {
    fn new(job: &Job, options: &Arc<ort::session::RunOptions>) -> Self {
        stops().running = Some((job.id, options.clone()));
        Running
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        stops().running = None;
    }
}

/// The picture this was for isn't on screen any more: not started if it still waits, else asked to end.
pub fn stop(id: u64) {
    let mut s = stops();
    if !s.asked.contains(&id) {
        s.asked.push_back(id);
    }
    while s.asked.len() > KEEP_STOPS {
        s.asked.pop_front();
    }
    if let Some((_, options)) = s.running.as_ref().filter(|(r, _)| *r == id) {
        let _ = options.terminate(); // (else it just ends by itself)
    }
}

/// The vault locked: nobody waits for any of them.
pub fn stop_all() {
    VAULTS.fetch_add(1, Ordering::SeqCst);
    if let Some((_, options)) = stops().running.as_ref() {
        let _ = options.terminate();
    }
}

// ---- a run -------------------------------------------------------------------------------------

/// The model's answer, taken out of ONNX Runtime so the card is free again at once.
struct Answer {
    parts: Vec<Vec<f32>>,
    load_s: f64,
    run_s: f64,
}

/// Loads the model, runs it once and frees it (holding the turn on the card).
fn run_model(dir: &Path, rt: &Path, planar: Vec<f32>, job: &Job) -> Result<Answer, String> {
    let fail = |e: &dyn std::fmt::Display| format!("SHARP couldn't run ({e}).");
    let started = Instant::now();
    let env = upscale::start_runtime(rt)?;
    let mut session = upscale::open_session(env, &dir.join(FILE), true, upscale::Pool::GiveBack).map_err(|e| fail(&e))?;
    let load_s = started.elapsed().as_secs_f64();
    let image = ort::value::Tensor::from_array(([1usize, 3, SIDE, SIDE], planar)).map_err(|e| fail(&e))?;
    // The focal length as a share of the picture's width: not known here, an ordinary lens.
    let lens = ort::value::Tensor::from_array(([1usize], vec![1.0f32])).map_err(|e| fail(&e))?;
    let options = Arc::new(ort::session::RunOptions::new().map_err(|e| fail(&e))?);
    let _running = Running::new(job, &options);
    // (Called off while it loaded, or just before `stop` could reach the run.)
    job.check()?;
    let out = session.run_with_options(ort::inputs!["image" => image, "disparity_factor" => lens], options.as_ref()).map_err(|e| fail(&e))?;
    if out.len() < 5 {
        return Err("SHARP gave something unexpected back.".into());
    }
    let parts = (0..5).map(|k| out[k].try_extract_tensor::<f32>().map(|(_, v)| v.to_vec()).map_err(|e| fail(&e))).collect::<Result<Vec<_>, _>>()?;
    Ok(Answer { parts, load_s, run_s: started.elapsed().as_secs_f64() - load_s })
}

/// How a run that didn't work out is written down: the reason and the card's memory, never a picture or a folder.
fn failure_line(e: &str, dir: &Path, took_s: f64, card: Option<(u64, u64)>) -> String {
    let e = e.replace(&dir.display().to_string(), "…");
    let card = card.map(|(u, b)| format!(" · card {} of {} MB", u >> 20, b >> 20)).unwrap_or_default();
    format!("SHARP: didn't run: {e} · after {took_s:.1} s{card}")
}

/// The scene of an RGBA picture of `SIDE` x `SIDE`. `id`: what `stop` calls it off by.
pub fn estimate(rgba: &[u8], id: u64) -> Result<Vec<u8>, String> {
    let job = Job::new(id);
    if rgba.len() != SIDE * SIDE * 4 {
        return Err("The picture didn't arrive whole.".into());
    }
    let i = info();
    if let Some(p) = i.problem {
        return Err(p);
    }
    let dir = folder().ok_or("SHARP isn't installed.")?;
    let rt = upscale::runtime_for(&dir, std::iter::empty::<&PathBuf>()).ok_or(upscale::NO_RUNTIME)?;
    job.check()?;
    // One model on the card at a time, and this one needs all of it: every other one goes first (Rank::Last).
    let turn = gpuroom::turn_unless(&|| job.off()).ok_or(STOPPED)?;
    // (The card may have hung while this one waited.)
    if gpuroom::hung() {
        return Err(HUNG.into());
    }
    let n = SIDE * SIDE;
    let mut planar = vec![0.0f32; 3 * n];
    for (k, p) in rgba.chunks_exact(4).enumerate() {
        for c in 0..3 {
            planar[c * n + k] = f32::from(p[c]) / 255.0;
        }
    }
    gpuroom::free_idle();
    let started = Instant::now();
    let ran = run_model(&dir, &rt, planar, &job);
    let took = started.elapsed().as_secs_f64();
    // (Asked before the turn goes to somebody else. The model itself is freed already.)
    let card = if ran.is_err() { gpuroom::card_memory() } else { None };
    // (Said before the next one gets its turn.)
    if let Err(e) = &ran {
        gpuroom::trouble(e);
    }
    drop(turn);
    // (Left, but the run came to its end all the same: worth keeping, the window saves it.)
    if job.locked() || (ran.is_err() && job.off()) {
        crate::diaglog::note(&format!("SHARP: stopped after {took:.1} s (the picture was left)"));
        return Err(STOPPED.into());
    }
    let a = ran.inspect_err(|e| crate::diaglog::note(&failure_line(e, &dir, took, card)))?;
    let made = pack(&Raw { pos: &a.parts[0], size: &a.parts[1], rot: &a.parts[2], col: &a.parts[3], solid: &a.parts[4] })
        .inspect_err(|e| crate::diaglog::note(&failure_line(e, &dir, took, None)))?;
    crate::diaglog::note(&format!("SHARP: loaded in {:.1} s, ran in {:.1} s, {} MB made", a.load_s, a.run_s, made.len() >> 20));
    Ok(made)
}

// ---- commands -------------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharpRequest {
    /// The window's name for this job (`sharp_cancel`).
    #[serde(default)]
    job: u64,
}

/// Whether SHARP is there and can run here.
#[tauri::command]
pub async fn sharp_info() -> Result<SharpInfo, String> {
    tauri::async_runtime::spawn_blocking(info).await.map_err(|e| e.to_string())
}

/// The scene of the picture the window sends (`SIDE` x `SIDE`, RGBA).
#[tauri::command]
pub async fn sharp_estimate(request: tauri::ipc::Request<'_>) -> Result<tauri::ipc::Response, String> {
    let (req, rgba): (SharpRequest, &[u8]) = crate::binbody::request(&request)?;
    let rgba = Zeroizing::new(rgba.to_vec());
    let made = tauri::async_runtime::spawn_blocking(move || gpuroom::ranked(Rank::Last, || estimate(&rgba, req.job))).await.map_err(|e| e.to_string())??;
    Ok(tauri::ipc::Response::new(made))
}

/// The picture of this job was left (`stop`).
#[tauri::command]
pub fn sharp_cancel(job: u64) {
    stop(job);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blobs_are_packed_farthest_first_and_faint_or_broken_ones_left_out() {
        // Four blobs: near, far, a faint one and one that isn't a number.
        let pos = [0.5, 0.0, 1.0, -1.0, 1.0, 2.0, 0.0, 0.0, 1.5, f32::NAN, 0.0, f32::NAN];
        let size = [0.01f32; 12];
        let rot = [2.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];
        let col = [1.0, 0.0, 0.214, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];
        let b = pack(&Raw { pos: &pos, size: &size, rot: &rot, col: &col, solid: &[1.0, 0.5, 0.001, 1.0] }).unwrap();
        assert_eq!(&b[..4], b"MVG1");
        assert_eq!(u32::from_le_bytes(b[4..8].try_into().unwrap()), 2);
        assert_eq!(b.len(), HEAD + 2 * BLOB);
        let u = |o: usize| f32::from(u16::from_le_bytes([b[o], b[o + 1]])) / 65535.0;
        let f = |o: usize| f32::from_le_bytes(b[o..o + 4].try_into().unwrap());
        let z = |o: usize| (f(8) + (f(12) - f(8)) * u(o)).exp();
        // The far one first, where it was (x/z = -0.5, y/z = 0.5), green, half solid, its rotation kept.
        assert!((z(HEAD + 4) - 2.0).abs() < 1e-3);
        assert!((u(HEAD) * 2.0 * REACH - REACH + 0.5).abs() < 1e-3 && (u(HEAD + 2) * 2.0 * REACH - REACH - 0.5).abs() < 1e-3);
        assert_eq!(&b[HEAD + 12..HEAD + 20], &[0, (-127i8) as u8, 0, 0, 0, 255, 0, 128]);
        // Then the near one, with its colours for the screen and its rotation at length one.
        let o = HEAD + BLOB;
        assert!((z(o + 4) - 1.0).abs() < 1e-3);
        assert_eq!(&b[o + 12..o + 20], &[127, 0, 0, 0, 255, 0, 127, 255]);
        assert!((0.25..=0.85).contains(&f(24)) && f(20) > f(16));
    }

    #[test]
    fn hazy_specks_are_left_out_but_solid_or_larger_ones_stay() {
        // At the same place: a hazy speck, a solid speck, a hazy one of a pixel.
        let pos = [0.0, 0.0, 2.0, 0.0, 0.0, 2.0, 0.0, 0.0, 2.0];
        let size = [1e-4, 1e-4, 1e-4, 1e-4, 1e-4, 1e-4, 1e-4, 2e-3, 1e-4];
        let rot = [1.0, 0.0, 0.0, 0.0].repeat(3);
        let b = pack(&Raw { pos: &pos, size: &size, rot: &rot, col: &[0.5; 9], solid: &[0.05, 1.0, 0.05] }).unwrap();
        assert_eq!(u32::from_le_bytes(b[4..8].try_into().unwrap()), 2);
        assert_eq!((b[HEAD + 19], b[HEAD + BLOB + 19]), (255, 13));
    }

    #[test]
    fn a_job_is_called_off_before_it_is_here_while_it_waits_and_when_the_vault_locks() {
        let (a, b) = (Job::new(7_001), Job::new(7_002));
        assert!(!a.off() && !b.off());
        stop(7_001);
        assert!(a.off() && !b.off());
        assert_eq!(a.check(), Err(STOPPED.to_string()));
        stop(7_003); // before its picture has arrived
        assert!(Job::new(7_003).off());
        // Many later ones don't bring it back too soon, and the list stays short.
        (0..10).for_each(|i| stop(8_000 + i));
        assert!(a.off() && stops().asked.len() <= KEEP_STOPS);
        stop_all();
        assert!(b.off());
        assert!(!Job::new(7_004).off(), "asked for after the next unlock");
    }

    #[test]
    fn a_failure_is_written_down_without_folders() {
        let dir = Path::new("some").join("tools").join("sharp");
        let e = format!("Load model from {} failed", dir.join(FILE).display());
        let line = failure_line(&e, &dir, 2.04, Some((6000 << 20, 7000 << 20)));
        assert!(line.starts_with("SHARP: didn't run: Load model from …") && line.ends_with("· after 2.0 s · card 6000 of 7000 MB"), "{line}");
        assert!(!line.contains("tools"), "{line}");
    }

    #[test]
    fn odd_answers_are_refused() {
        let r = |pos: &'static [f32], solid: &'static [f32]| pack(&Raw { pos, size: &[0.1; 3], rot: &[1.0, 0.0, 0.0, 0.0], col: &[0.5; 3], solid });
        assert!(r(&[0.0, 0.0, 1.0], &[1.0]).is_ok());
        assert!(r(&[0.0, 0.0], &[1.0]).is_err(), "too short");
        assert!(r(&[0.0, 0.0, 1.0], &[0.0]).is_err(), "nothing to see");
        assert!(r(&[0.0, 0.0, -1.0], &[1.0]).is_err(), "behind the camera");
        assert!(estimate(&[0; 16], 1).is_err());
    }
}
