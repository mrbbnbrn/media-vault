//! Putting an unpacked update in the place of the running version: plain
//! functions on the app's folder, by renaming only, tested by stopping them
//! at every single step.
//!
//! What lies in the folder `update-files` next to MediaVault.exe meanwhile:
//!
//! ```text
//! new\…          the unpacked files, under the names they will get
//! old\…          the files they replace, moved aside
//! swap.exe       a copy of the running version: it does the swap once the app has
//!                ended (a running MediaVault.exe, the AI files it loaded and the web
//!                engine can't be replaced), and becomes "MediaVault (previous).exe"
//! plan.json      what is to be swapped, and how far it got
//! lock           held by whoever works here
//! ```
//!
//! The steps, and what is there when the PC stops at that moment:
//!
//! | Step | If it stops here | At the next start of MediaVault.exe |
//! |---|---|---|
//! | 1. unpack into `new`, check sizes and checksums, copy `swap.exe` | nothing was touched | `update-files` is deleted |
//! | 2. plan: "ready"; the vault is saved and locked, the app ends | nothing was touched | `update-files` is deleted, the owner is told |
//! | 3. `swap.exe` writes "swapping", then file by file: the old one into `old`, the new one in its place | the old MediaVault.exe, with some other files new | everything goes back (`undo`) |
//! | 4. **MediaVault.exe, last, replaced in one step** (the system never shows a moment without it) | either the old one (as 3) or the new one (as 5) | |
//! | 5. `swap.exe` becomes "MediaVault (previous).exe", plan: "done" | the new version | the rest of 5 and 6 |
//! | 6. `old` and `new` are deleted, the app starts | the new version | the owner is told, `update-files` goes |
//!
//! MediaVault.exe is there and whole at every moment: it is never renamed
//! away, only replaced, and only by a file that was written out to the disk before.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

pub const APP_EXE: &str = "MediaVault.exe";
pub const PREVIOUS_EXE: &str = "MediaVault (previous).exe";
pub const WORK: &str = "update-files";
pub const HELPER: &str = "swap.exe";
const PLAN: &str = "plan.json";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum State {
    /// Unpacked and checked; nothing swapped yet.
    Ready,
    Swapping,
    Done,
    /// Everything is as it was before.
    Undone,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// A version of the app (with or without other parts).
    App,
    /// Only parts beside it: models, the video tool, the web engine.
    Parts,
    /// Back to the version kept from before.
    Back,
}

/// A version of the app.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Version {
    pub build: Option<u32>,
    /// The newest library format it can open (vault_core's SCHEMA_VERSION).
    pub library: Option<i64>,
}

/// One thing that is swapped as a whole: a file, or a folder (the web engine).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Unit {
    /// From the app's folder, with "/" between folders.
    pub path: String,
    pub dir: bool,
    pub size: u64,
    /// There was one before (known once swapping starts).
    #[serde(default)]
    pub had_old: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Plan {
    pub state: State,
    pub kind: Kind,
    pub units: Vec<Unit>,
    /// What it brings, for people.
    pub what: Vec<String>,
    pub from: Version,
    pub to: Version,
    /// Why it was undone.
    #[serde(default)]
    pub why: Option<String>,
    /// The version from before is now "MediaVault (previous).exe".
    #[serde(default)]
    pub kept: bool,
}

impl Plan {
    pub fn has_app(&self) -> bool {
        self.units.iter().any(|u| u.path == APP_EXE)
    }
}

pub fn work(app: &Path) -> PathBuf {
    app.join(WORK)
}

/// The path of a unit under `base` (the app's folder, `new` or `old`).
fn place(base: &Path, unit: &str) -> PathBuf {
    let mut p = base.to_path_buf();
    p.extend(unit.split('/'));
    p
}

pub fn staged(app: &Path, unit: &str) -> PathBuf {
    place(&work(app).join("new"), unit)
}

fn aside(app: &Path, unit: &str) -> PathBuf {
    place(&work(app).join("old"), unit)
}

fn there(p: &Path) -> bool {
    p.symlink_metadata().is_ok()
}

/// Every change on the disk goes through here: a rename that fails because
/// another program still has the file open (the web engine closing, a virus
/// scanner) is tried again for a while, and tests can stop or fail any step.
pub struct Disk<'a> {
    /// How long renaming is tried again, in all.
    pub patience: Duration,
    pub before: &'a mut dyn FnMut(&str) -> io::Result<()>,
}

impl Disk<'_> {
    fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        loop {
            let t = Instant::now();
            let r = (self.before)("rename").and_then(|()| fs::rename(from, to));
            let Err(e) = r else { return Ok(()) };
            // Only "someone has it open" can change by itself (Windows: 5, 32, 33).
            let busy = e.kind() == io::ErrorKind::PermissionDenied || matches!(e.raw_os_error(), Some(32 | 33));
            if !busy || self.patience.is_zero() {
                return Err(e);
            }
            std::thread::sleep(Duration::from_millis(200).min(self.patience));
            self.patience = self.patience.saturating_sub(t.elapsed());
        }
    }

    fn make_parent(&mut self, p: &Path) -> io::Result<()> {
        match p.parent() {
            Some(d) if !d.is_dir() => {
                (self.before)("make folder")?;
                fs::create_dir_all(d)
            }
            _ => Ok(()),
        }
    }

    /// Delete a file or a folder with everything in it, if it is there.
    fn delete(&mut self, p: &Path) -> io::Result<()> {
        if !there(p) {
            return Ok(());
        }
        (self.before)("delete")?;
        if p.symlink_metadata()?.is_dir() { fs::remove_dir_all(p) } else { fs::remove_file(p) }
    }

    /// The plan is always whole: written beside, flushed, then renamed over the last one.
    pub fn write_plan(&mut self, app: &Path, plan: &Plan) -> io::Result<()> {
        (self.before)("write plan")?;
        let tmp = work(app).join("plan.tmp");
        let mut f = fs::File::create(&tmp)?;
        f.write_all(&serde_json::to_vec(plan).map_err(io::Error::other)?)?;
        f.sync_all()?;
        drop(f);
        self.rename(&tmp, &work(app).join(PLAN))
    }
}

pub fn read_plan(app: &Path) -> Option<Plan> {
    serde_json::from_slice(&fs::read(work(app).join(PLAN)).ok()?).ok()
}

/// Everything unpacked is (still) there, in full.
fn check_staged(app: &Path, plan: &Plan) -> Result<(), String> {
    for u in &plan.units {
        let ok = match fs::metadata(staged(app, &u.path)) {
            Ok(m) => m.is_dir() == u.dir && (u.dir || m.len() == u.size),
            Err(_) => false,
        };
        if !ok {
            return Err(format!("“{}” went missing after unpacking (a virus scanner?).", u.path));
        }
    }
    Ok(())
}

/// The new files are all in their places (MediaVault.exe goes last, so it decides).
fn complete(app: &Path, plan: &Plan) -> bool {
    let placed = |u: &Unit| !there(&staged(app, &u.path)) && fs::metadata(place(app, &u.path)).is_ok_and(|m| m.is_dir() == u.dir && (u.dir || m.len() == u.size));
    plan.state == State::Done || (plan.state == State::Swapping && plan.units.iter().all(placed))
}

fn put(app: &Path, u: &Unit, d: &mut Disk) -> io::Result<()> {
    let (new, to) = (staged(app, &u.path), place(app, &u.path));
    if u.path == APP_EXE {
        return d.rename(&new, &to); // replaces the old one in one step
    }
    if u.had_old {
        let old = aside(app, &u.path);
        d.make_parent(&old)?;
        d.rename(&to, &old)?;
    } else {
        d.make_parent(&to)?;
    }
    d.rename(&new, &to)
}

/// Put everything back as it was. Can be stopped and done again at any time.
fn undo(app: &Path, plan: &Plan, d: &mut Disk) -> io::Result<()> {
    for u in plan.units.iter().rev() {
        if u.path == APP_EXE {
            continue; // the last step: it wasn't replaced
        }
        let (new, to, old) = (staged(app, &u.path), place(app, &u.path), aside(app, &u.path));
        let ours = if u.had_old { there(&old) } else { !there(&new) };
        if ours && there(&to) {
            d.make_parent(&new)?;
            d.rename(&to, &new)?;
        }
        if u.had_old && there(&old) {
            d.rename(&old, &to)?;
        }
        if !u.had_old {
            // Folders made for it, when nothing else is in them.
            let mut dir = to.parent();
            while let Some(p) = dir.filter(|p| *p != app && p.starts_with(app)) {
                match fs::remove_dir(p) {
                    Err(e) if e.kind() != io::ErrorKind::NotFound => break,
                    _ => dir = p.parent(),
                }
            }
        }
    }
    Ok(())
}

/// After the new files are in: the version from before gets its name, and
/// the replaced files go. Can be stopped and done again at any time; nothing
/// here can make the new version unusable, so failures are left for later.
fn finish(app: &Path, plan: &mut Plan, d: &mut Disk) {
    let helper = work(app).join(HELPER);
    if plan.has_app() && there(&helper) {
        let _ = d.rename(&helper, &app.join(PREVIOUS_EXE));
    }
    plan.kept = plan.has_app() && !there(&helper);
    plan.state = State::Done;
    let _ = d.write_plan(app, plan);
    let _ = d.delete(&work(app).join("old"));
    let _ = d.delete(&work(app).join("new"));
}

fn undone(app: &Path, plan: &mut Plan, why: String, d: &mut Disk) {
    plan.state = State::Undone;
    plan.why = Some(why);
    let _ = d.write_plan(app, plan);
}

/// Swap a "ready" update in (the app has ended). Either all of it is in
/// afterwards ("done"), or nothing ("undone", with the reason), or, when even
/// putting things back failed, "swapping": the next start carries on with that.
pub fn swap(app: &Path, plan: &mut Plan, d: &mut Disk) {
    if plan.state != State::Ready {
        return;
    }
    if let Err(why) = check_staged(app, plan) {
        return undone(app, plan, why, d);
    }
    plan.units.sort_by_key(|u| u.path == APP_EXE);
    for u in &mut plan.units {
        u.had_old = there(&place(app, &u.path));
    }
    plan.state = State::Swapping;
    if let Err(e) = d.write_plan(app, plan) {
        return undone(app, plan, format!("Couldn't write into the app's folder: {e}"), d);
    }
    for u in plan.units.clone() {
        if let Err(e) = put(app, &u, d) {
            let why = format!("“{}” couldn't be replaced. Is another Media Vault window open? ({e})", u.path);
            plan.why = Some(why.clone());
            if undo(app, plan, d).is_ok() {
                undone(app, plan, why, d);
            }
            return;
        }
    }
    finish(app, plan, d);
}

/// What an update left for the start of the app to say (and to do).
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Installed(Plan),
    /// Everything is as it was.
    Undone(Plan),
    /// Some files couldn't be put back yet: the next start tries again.
    Stuck(Plan),
}

/// At the start of the app, holding the lock: finish or take back an update
/// that was interrupted, and clean up.
pub fn settle(app: &Path, d: &mut Disk) -> Option<Outcome> {
    let Some(mut plan) = read_plan(app) else {
        // It stopped while unpacking. Files set aside are only there with a plan: if
        // there are any all the same, they aren't ours to delete.
        if !there(&work(app).join("old")) {
            discard(app, d);
        }
        return None;
    };
    let outcome = if complete(app, &plan) {
        finish(app, &mut plan, d);
        Outcome::Installed(plan)
    } else {
        if plan.state == State::Swapping && undo(app, &plan, d).is_err() {
            return Some(Outcome::Stuck(plan));
        }
        if plan.state != State::Undone {
            let why = plan.why.take().unwrap_or_else(|| "It was interrupted.".into());
            (plan.state, plan.why) = (State::Undone, Some(why));
            // Written down before anything is deleted: a "swapping" whose new files are gone would look finished.
            if d.write_plan(app, &plan).is_err() {
                return Some(Outcome::Undone(plan));
            }
        }
        Outcome::Undone(plan)
    };
    discard(app, d);
    Some(outcome)
}

/// Delete what is left in `update-files`, the plan last (as long as it is
/// there, the next start knows what to do).
pub fn discard(app: &Path, d: &mut Disk) {
    let w = work(app);
    for name in ["new", "old", "plan.tmp", "back.exe", HELPER, "lock", PLAN] {
        if d.delete(&w.join(name)).is_err() && matches!(name, "new" | "old") {
            return;
        }
    }
    let _ = fs::remove_dir(&w);
}

/// The new MediaVault.exe can't be started: the version from before takes its place again.
pub fn bring_back(app: &Path, plan: &mut Plan, why: String, d: &mut Disk) -> io::Result<()> {
    fs::create_dir_all(work(app))?;
    let copy = work(app).join("back.exe");
    // The version before is the copy that did the swap: under its new name, or still its own
    // (then "previous" is an even older one).
    let helper = work(app).join(HELPER);
    copy_whole(&if there(&helper) { helper } else { app.join(PREVIOUS_EXE) }, &copy)?;
    d.rename(&copy, &app.join(APP_EXE))?;
    plan.units.clear();
    undone(app, plan, why, d);
    Ok(())
}

/// A copy that is really on the disk when this returns.
pub fn copy_whole(from: &Path, to: &Path) -> io::Result<u64> {
    // (Not `fs::copy`: a "read-only" or "from the internet" mark would come along.)
    let mut f = fs::File::create(to)?;
    let n = io::copy(&mut fs::File::open(from)?, &mut f)?;
    f.sync_all()?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// All files under `dir` with their contents, without `update-files`.
    fn tree(dir: &Path) -> BTreeMap<String, String> {
        fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
            for e in fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                let name = p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/");
                if name == WORK {
                    continue;
                }
                if p.is_dir() {
                    out.insert(format!("{name}/"), String::new());
                    walk(base, &p, out);
                } else {
                    out.insert(name, fs::read_to_string(&p).unwrap());
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(dir, dir, &mut out);
        out
    }

    fn write(p: &Path, text: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    /// The app's folder with version 1, settings and a model pack.
    fn app_folder(app: &Path) {
        for (p, t) in [
            ("MediaVault.exe", "app 1"),
            ("vault-export.exe", "export 1"),
            ("README.txt", "readme 1"),
            ("WebView2/msedgewebview2.exe", "engine 1"),
            ("WebView2/only-in-1.dll", "x"),
            ("tools/ffmpeg.exe", "ffmpeg 1"),
            ("tools/faces/model.onnx", "faces"),
            ("data/config.json", "settings"),
        ] {
            write(&app.join(p), t);
        }
    }

    const NEW: [(&str, &str); 6] = [
        ("MediaVault.exe", "app 2"),
        ("vault-export.exe", "export 2"),
        ("build.txt", "build 2"),
        ("tools/ffmpeg.exe", "ffmpeg 2"),
        ("tools/depth-x/a/model.onnx", "depth"),
        ("WebView2", ""),
    ];

    /// An unpacked update, ready to be swapped in: files replaced, new ones, a new folder, the engine.
    fn prepare(app: &Path, with_app: bool) -> Plan {
        let mut units = Vec::new();
        for (p, t) in NEW {
            if p == APP_EXE && !with_app {
                continue;
            }
            if p == "WebView2" {
                write(&staged(app, p).join("msedgewebview2.exe"), "engine 2");
                write(&staged(app, p).join("locales/en.pak"), "en");
            } else {
                write(&staged(app, p), t);
            }
            units.push(Unit { path: p.into(), dir: p == "WebView2", size: t.len() as u64, had_old: false });
        }
        write(&work(app).join(HELPER), "app 1");
        let v = |build| Version { build: Some(build), library: Some(22) };
        let plan = Plan { state: State::Ready, kind: if with_app { Kind::App } else { Kind::Parts }, units, what: vec![], from: v(1), to: v(2), why: None, kept: false };
        disk(|d| d.write_plan(app, &plan).unwrap());
        plan
    }

    fn disk<T>(f: impl FnOnce(&mut Disk) -> T) -> T {
        f(&mut Disk { patience: Duration::ZERO, before: &mut |_| Ok(()) })
    }

    /// What the folder must look like once the update is in.
    fn updated(before: &BTreeMap<String, String>, with_app: bool) -> BTreeMap<String, String> {
        let mut t = before.clone();
        t.remove("WebView2/only-in-1.dll");
        for (p, c) in NEW.iter().filter(|(p, _)| *p != "WebView2" && (with_app || *p != APP_EXE)) {
            t.insert((*p).into(), (*c).into());
        }
        for (p, c) in [("WebView2/msedgewebview2.exe", "engine 2"), ("WebView2/locales/", ""), ("WebView2/locales/en.pak", "en"), ("tools/depth-x/", ""), ("tools/depth-x/a/", "")] {
            t.insert(p.into(), c.into());
        }
        if with_app {
            t.insert(PREVIOUS_EXE.into(), "app 1".into());
        }
        t
    }

    #[test]
    fn swaps_everything_in_and_keeps_the_version_before() {
        for with_app in [true, false] {
            let t = tempfile::tempdir().unwrap();
            let app = t.path();
            app_folder(app);
            let before = tree(app);
            let mut plan = prepare(app, with_app);
            disk(|d| swap(app, &mut plan, d));
            assert_eq!((plan.state, &plan.why), (State::Done, &None));
            assert_eq!(tree(app), updated(&before, with_app));
            assert!(!work(app).join("old").exists() && !work(app).join("new").exists());
            // The start after it: told once, and nothing is left.
            let said = disk(|d| settle(app, d));
            assert!(matches!(said, Some(Outcome::Installed(p)) if p.kept == with_app && p.from.build == Some(1) && p.to.build == Some(2)));
            assert!(!work(app).exists());
            assert_eq!(disk(|d| settle(app, d)), None);
            assert_eq!(tree(app), updated(&before, with_app));
        }
    }

    /// The PC stops at step `n` (nothing after it happens any more), for every
    /// n; then the app starts, and that start may be cut off at every step too.
    #[test]
    fn stopped_at_any_step_the_app_still_starts_and_nothing_is_mixed() {
        for with_app in [true, false] {
            let mut stops = 0;
            for n in 0.. {
                let t = tempfile::tempdir().unwrap();
                let app = t.path();
                app_folder(app);
                let before = tree(app);
                let after = updated(&before, with_app);
                let mut plan = prepare(app, with_app);
                let mut i = 0;
                let mut stopped = false;
                swap(
                    app,
                    &mut plan,
                    &mut Disk {
                        patience: Duration::ZERO,
                        before: &mut |_| {
                            i += 1;
                            if i > n {
                                stopped = true;
                                return Err(io::Error::other("the PC stopped"));
                            }
                            Ok(())
                        },
                    },
                );
                // MediaVault.exe is there and whole, whatever happened.
                let exe = fs::read_to_string(app.join(APP_EXE)).unwrap();
                assert!(exe == "app 1" || (with_app && exe == "app 2"), "step {n}");
                // Every way the next start can be cut off, and then a start that isn't.
                for m in 0..40 {
                    let mut i = 0;
                    settle(
                        app,
                        &mut Disk {
                            patience: Duration::ZERO,
                            before: &mut |_| {
                                i += 1;
                                if i > m { Err(io::Error::other("stopped again")) } else { Ok(()) }
                            },
                        },
                    );
                    assert_eq!(fs::read_to_string(app.join(APP_EXE)).unwrap(), exe, "step {n}, then {m}");
                }
                let now = tree(app);
                if with_app {
                    // All old or all new, as MediaVault.exe is.
                    assert_eq!(now, if exe == "app 1" { before } else { after }, "step {n}");
                } else {
                    assert!(now == before || now == after, "step {n}: {now:#?}");
                }
                assert!(!work(app).exists(), "step {n}");
                if !stopped {
                    break;
                }
                stops += 1;
            }
            assert!(stops > 12, "{stops} steps were tried");
        }
    }

    #[test]
    fn a_file_that_cannot_be_replaced_puts_everything_back_at_once() {
        for with_app in [true, false] {
            for n in 1.. {
                let t = tempfile::tempdir().unwrap();
                let app = t.path();
                app_folder(app);
                let before = tree(app);
                let mut plan = prepare(app, with_app);
                let (mut i, mut failed) = (0, false);
                // Only the n-th rename fails.
                let mut before_each = |what: &str| {
                    if what == "rename" {
                        i += 1;
                        if i == n {
                            failed = true;
                            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
                        }
                    }
                    Ok(())
                };
                swap(app, &mut plan, &mut Disk { patience: Duration::ZERO, before: &mut before_each });
                if !failed {
                    break;
                }
                let said = disk(|d| settle(app, d));
                if fs::read_to_string(app.join(APP_EXE)).unwrap() == "app 2" || tree(app) == updated(&before, with_app) {
                    // It failed after the last new file was in (the name for the old version, the plan).
                    assert!(matches!(said, Some(Outcome::Installed(_))), "rename {n}");
                } else {
                    assert_eq!(tree(app), before, "rename {n}");
                    assert!(matches!(said, Some(Outcome::Undone(p)) if p.why.is_some()), "rename {n}");
                }
                assert!(!work(app).exists());
            }
        }
    }

    #[test]
    fn a_file_in_use_is_waited_for() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (t.path().join("a"), t.path().join("b"));
        write(&a, "x");
        let mut left = 3;
        let mut before = |_: &str| {
            left -= 1;
            if left > 0 { Err(io::Error::from(io::ErrorKind::PermissionDenied)) } else { Ok(()) }
        };
        let mut d = Disk { patience: Duration::from_secs(20), before: &mut before };
        d.rename(&a, &b).unwrap();
        assert!(b.exists());
        // Something that isn't there won't come by waiting.
        let t0 = Instant::now();
        assert!(disk(|d| {
            d.patience = Duration::from_secs(20);
            d.rename(&a, &b)
        })
        .is_err());
        assert!(t0.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn files_that_went_missing_stop_it_before_anything_is_touched() {
        let t = tempfile::tempdir().unwrap();
        let app = t.path();
        app_folder(app);
        let before = tree(app);
        let mut plan = prepare(app, true);
        fs::write(staged(app, "vault-export.exe"), "exp").unwrap();
        disk(|d| swap(app, &mut plan, d));
        assert_eq!(plan.state, State::Undone);
        assert!(plan.why.as_deref().unwrap().contains("vault-export.exe"));
        assert_eq!(tree(app), before);
    }

    #[test]
    fn interrupted_before_the_swap_everything_stays() {
        let t = tempfile::tempdir().unwrap();
        let app = t.path();
        app_folder(app);
        let before = tree(app);
        // While unpacking: there is no plan yet.
        write(&staged(app, "MediaVault.exe"), "half of it");
        assert_eq!(disk(|d| settle(app, d)), None);
        assert!(!work(app).exists());
        // Ready, but swap.exe never ran.
        prepare(app, true);
        assert!(matches!(disk(|d| settle(app, d)), Some(Outcome::Undone(_))));
        assert_eq!(tree(app), before);
        assert!(!work(app).exists());
        // Files set aside without a plan (it was deleted by hand?) are kept.
        write(&work(app).join("old/README.txt"), "readme 0");
        assert_eq!(disk(|d| settle(app, d)), None);
        assert!(work(app).join("old/README.txt").exists());
    }

    #[test]
    fn a_version_that_does_not_start_gives_way_to_the_one_before() {
        let t = tempfile::tempdir().unwrap();
        let app = t.path();
        app_folder(app);
        let mut plan = prepare(app, true);
        disk(|d| swap(app, &mut plan, d));
        disk(|d| bring_back(app, &mut plan, "It didn't start.".into(), d)).unwrap();
        assert_eq!(fs::read_to_string(app.join(APP_EXE)).unwrap(), "app 1");
        let said = disk(|d| settle(app, d));
        assert!(matches!(said, Some(Outcome::Undone(p)) if p.why.as_deref() == Some("It didn't start.")));
        assert!(!work(app).exists());
    }
}
