//! A small diagnostics log on this PC (`diagnostics.log` next to the settings:
//! the `data` folder next to the app, or %APPDATA%\MediaVault). It holds steps
//! and sizes only — never file names, folder names or anything from inside the
//! vault — and is written straight to disk line by line, so it is still there
//! when the window dies and the app has to be closed. Kept under 512 KB.
//!
//! Every line: the PC's date and time, seconds since the app started, the
//! text. A line is put together first and written in one go behind one lock,
//! so two threads never mix theirs.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, TryLockError};
use std::time::{Duration, Instant};

const MAX: u64 = 512 * 1024;

struct Log {
    path: PathBuf,
    /// Kept open (made again when writing fails, e.g. the folder came back).
    file: Option<Arc<File>>,
    start: Instant,
    /// Bytes in the file, to keep it small in a long session too.
    size: u64,
    minute: Minute,
}

static LOG: Mutex<Option<Log>> = Mutex::new(None);

/// The build this is ("117"; "dev" when it wasn't made by the release workflow).
pub fn build() -> &'static str {
    option_env!("MV_BUILD").filter(|b| !b.is_empty()).unwrap_or("dev")
}

/// The newest half of a log that grew too big (whole lines), or None when it is small enough.
fn trimmed(all: &[u8]) -> Option<&[u8]> {
    if all.len() as u64 <= MAX {
        return None;
    }
    let keep = &all[all.len() - (MAX as usize / 2)..];
    let from = keep.iter().position(|&b| b == b'\n').map(|i| i + 1).unwrap_or(0);
    Some(&keep[from..])
}

impl Log {
    fn open(path: PathBuf) -> Log {
        let mut l = Log { path, file: None, start: Instant::now(), size: 0, minute: Minute::default() };
        l.size = std::fs::metadata(&l.path).map(|m| m.len()).unwrap_or(0);
        l.trim();
        l
    }

    fn trim(&mut self) {
        if self.size <= MAX {
            return;
        }
        self.file = None;
        if let Ok(all) = std::fs::read(&self.path)
            && let Some(keep) = trimmed(&all)
        {
            let _ = std::fs::write(&self.path, keep);
        }
        self.size = std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
    }

    /// One whole line, in one write. The file is handed back for `sync_data` (done without the lock).
    fn write(&mut self, text: &str) -> Option<Arc<File>> {
        let t = self.start.elapsed().as_secs_f64();
        let one: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).take(1200).collect();
        let line = format!("{} {t:>10.3}s  {one}\n", local_time());
        if self.size > MAX + MAX / 2 {
            self.trim();
        }
        for _ in 0..2 {
            if self.file.is_none() {
                self.file = std::fs::OpenOptions::new().create(true).append(true).open(&self.path).ok().map(Arc::new);
            }
            let f = self.file.clone()?;
            if (&*f).write_all(line.as_bytes()).is_ok() {
                self.size += line.len() as u64;
                return Some(f);
            }
            self.file = None;
        }
        None
    }

    fn note(&mut self, text: &str) -> Option<Arc<File>> {
        // What was left out of the slow lines in a minute that is over.
        if let Some(sum) = self.minute.over(Instant::now()) {
            self.write(&sum);
        }
        self.write(text)
    }
}

/// The PC's own date and time ("2026-12-17 06:15:03.120"; UTC where it can't be asked).
fn local_time() -> String {
    #[cfg(windows)]
    {
        // SAFETY: fills in the plain struct it is given.
        let t = unsafe {
            let mut t = std::mem::zeroed::<windows_sys::Win32::Foundation::SYSTEMTIME>();
            windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t);
            t
        };
        format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds)
    }
    #[cfg(not(windows))]
    {
        let ms = crate::util::now_ms();
        let s = ms.div_euclid(1000).rem_euclid(86_400);
        format!("{} {:02}:{:02}:{:02}.{:03}", crate::exporter::chrono_like_today(), s / 3600, s / 60 % 60, s % 60, ms.rem_euclid(1000))
    }
}

pub fn init(config_dir: &Path) {
    let mut log = Log::open(config_dir.join("diagnostics.log"));
    let f = log.write(&format!("=== app started · build {} · version {}", build(), env!("CARGO_PKG_VERSION")));
    *LOG.lock().unwrap_or_else(|e| e.into_inner()) = Some(log);
    if let Some(f) = f {
        let _ = f.sync_data();
    }
}

/// One line: date and time, seconds since the app started, then the text (one line, at most 1200 characters).
pub fn note(text: &str) {
    let f = LOG.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|l| l.note(text));
    // Onto the disk at once, without holding up the next line.
    if let Some(f) = f {
        let _ = f.sync_data();
    }
}

/// `text` without anything in quotes: messages can quote a name or a piece of text from the vault.
/// (Code in backticks, like `Result::unwrap()`, stays.)
pub fn no_names(text: &str) -> String {
    let code = |q: &str| q.contains("::") || matches!(q, "Err" | "None" | "Ok" | "Some");
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(['"', '`', '“', '«']) {
        let open = rest[at..].chars().next().unwrap_or('"');
        let close = match open {
            '“' => '”',
            '«' => '»',
            c => c,
        };
        let from = at + open.len_utf8();
        out.push_str(&rest[..from]);
        // (No end: everything after it goes.)
        let (inside, after) = match rest[from..].find(close) {
            Some(end) => (&rest[from..from + end], &rest[from + end..]),
            None => (&rest[from..], ""),
        };
        if open == '`' && code(inside) && inside.chars().all(|c| c.is_ascii_alphanumeric() || "_:()<>&' ,".contains(c)) {
            out.push_str(inside);
        } else if !inside.is_empty() {
            out.push('…');
        }
        match after.chars().next() {
            Some(c) => {
                out.push(c);
                rest = &after[c.len_utf8()..];
            }
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// The app's own crashes (a Rust panic in any thread) go into the log with
/// their place in the code; before, they left no trace at all.
pub fn watch_panics() {
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let at = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file().rsplit(['/', '\\']).next().unwrap_or("?"), l.line(), l.column()))
            .unwrap_or_else(|| "?".into());
        let what = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "no message".into());
        let thread = std::thread::current().name().unwrap_or("unnamed").to_string();
        let line = format!("CRASH in the app at {at} (thread {thread}): {}", no_names(&what).chars().take(400).collect::<String>());
        // Never waits for the lock for good: the crash may have happened while this thread held it.
        for _ in 0..50 {
            match LOG.try_lock() {
                Ok(mut g) => {
                    if let Some(f) = g.as_mut().and_then(|l| l.note(&line)) {
                        let _ = f.sync_data();
                    }
                    break;
                }
                Err(TryLockError::Poisoned(p)) => {
                    let _ = p.into_inner().as_mut().and_then(|l| l.note(&line));
                    break;
                }
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(2)),
            }
        }
        before(info);
    }));
}

// ---- things that can come by the hundred ------------------------------------------------------

/// `what` → (since, written this minute, left out).
static FEW: Mutex<BTreeMap<&'static str, (Instant, u32, u32)>> = Mutex::new(BTreeMap::new());

/// Like [`note`], but at most `per_minute` lines of the same `kind` a minute
/// (failed thumbnails, small video-tool runs); the next line says how many were left out.
pub fn note_few(kind: &'static str, per_minute: u32, text: &str) {
    if let Some(line) = few(&mut FEW.lock().unwrap_or_else(|e| e.into_inner()), kind, per_minute, text, Instant::now()) {
        note(&line);
    }
}

fn few(map: &mut BTreeMap<&'static str, (Instant, u32, u32)>, kind: &'static str, per_minute: u32, text: &str, now: Instant) -> Option<String> {
    let e = map.entry(kind).or_insert((now, 0, 0));
    let mut before = String::new();
    if now.duration_since(e.0) >= Duration::from_secs(60) {
        if e.2 > 0 {
            before = format!(" ({} more before this one)", e.2);
        }
        *e = (now, 0, 0);
    }
    e.1 += 1;
    if e.1 > per_minute {
        e.2 += 1;
        return None;
    }
    Some(format!("{text}{before}"))
}

// ---- commands that waited for the library ---------------------------------------------------

/// Waiting for or running a library query longer than this is noted.
const SLOW: Duration = Duration::from_millis(50);
/// At most this many such lines per minute (a busy minute shouldn't fill the log)…
const SLOW_PER_MINUTE: u32 = 4;
/// …but one that is this long, and twice as long as any written that minute, always is:
/// in a pile-up the one everybody waited for comes last.
const VERY_SLOW: Duration = Duration::from_millis(500);

/// Lets only so many lines of one kind through per minute.
pub struct Few {
    most: u32,
    state: Mutex<Option<(Instant, u32)>>,
}

impl Few {
    pub const fn per_minute(most: u32) -> Self {
        Self { most, state: Mutex::new(None) }
    }

    /// Whether a line may be written now (and count it).
    pub fn allow(&self, now: Instant) -> bool {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match g.as_mut() {
            Some((since, n)) if now.duration_since(*since) < Duration::from_secs(60) => {
                *n += 1;
                *n <= self.most
            }
            _ => {
                *g = Some((now, 1));
                true
            }
        }
    }
}

/// A size for the log: "287.4 MB".
pub fn mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_000_000.0)
}

/// The command a closure belongs to, from its type name
/// ("media_vault_app::library_page::{{closure}}" → "library_page").
pub fn command_name<F>() -> &'static str {
    let full = std::any::type_name::<F>();
    full.split("::").filter(|p| !p.starts_with('{') && !p.is_empty()).last().unwrap_or(full)
}

/// The slow library calls of the last minute.
#[derive(Default)]
struct Minute {
    since: Option<Instant>,
    written: u32,
    /// The longest one written.
    longest: Duration,
    left_out: u32,
    /// The longest one left out.
    worst: Option<(Duration, String)>,
}

impl Minute {
    /// A slow call of length `took`: whether it is written now (else it is counted).
    fn add(&mut self, now: Instant, took: Duration, line: &str) -> bool {
        if self.since.is_none() {
            self.since = Some(now);
        }
        if self.written < SLOW_PER_MINUTE || (took >= VERY_SLOW && took >= self.longest * 2) {
            self.written += 1;
            self.longest = self.longest.max(took);
            return true;
        }
        self.left_out += 1;
        if self.worst.as_ref().is_none_or(|w| took > w.0) {
            self.worst = Some((took, line.to_string()));
        }
        false
    }

    /// The minute is over: starts a new one; what was left out, with the longest of it.
    fn over(&mut self, now: Instant) -> Option<String> {
        if now.duration_since(self.since?) < Duration::from_secs(60) {
            return None;
        }
        let m = std::mem::take(self);
        m.worst.map(|(_, line)| format!("{line} (the longest of {} more slow calls in that minute)", m.left_out))
    }
}

/// A command waited for the library (held by a save, an import, background
/// work) or ran long: noted when either took over 50 ms (no names from the vault).
pub fn library_time(command: &str, waited: Duration, ran: Duration) {
    if waited < SLOW && ran < SLOW {
        return;
    }
    let line = format!("library: {command} waited {} ms for the library, then took {} ms", waited.as_millis(), ran.as_millis());
    let now = Instant::now();
    let f = {
        let mut g = LOG.lock().unwrap_or_else(|e| e.into_inner());
        let Some(l) = g.as_mut() else { return };
        if let Some(sum) = l.minute.over(now) {
            l.write(&sum);
        }
        if l.minute.add(now, waited.max(ran), &line) { l.write(&line) } else { None }
    };
    if let Some(f) = f {
        let _ = f.sync_data();
    }
}

/// The window's steps (the picture editor's saving, the window loading).
#[tauri::command]
pub fn diag_note(text: String) {
    note(&format!("window: {text}"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_named_after_their_function() {
        let f = |_: i64| 1;
        fn takes<F>(_: &F) -> &'static str {
            command_name::<F>()
        }
        assert_eq!(takes(&f), "commands_are_named_after_their_function");
        assert_eq!(command_name::<fn()>(), "fn()");
    }

    #[test]
    fn a_busy_minute_is_short_but_its_longest_call_is_always_there() {
        let ms = Duration::from_millis;
        let t = Instant::now();
        let mut m = Minute::default();
        let written = (0..10).filter(|i| m.add(t, ms(60 + i), "small")).count();
        assert_eq!(written, SLOW_PER_MINUTE as usize);
        // The one that held everything up comes last, and is written all the same.
        assert!(m.add(t, ms(26_000), "the culprit"));
        // Those that only waited for it aren't (about as long).
        assert!(!m.add(t, ms(24_000), "waited 24 s"));
        assert!(!m.add(t, ms(25_000), "waited 25 s"));
        assert_eq!(m.over(t + ms(59_000)), None, "the minute isn't over");
        let sum = m.over(t + ms(61_000)).unwrap();
        assert!(sum.starts_with("waited 25 s") && sum.contains("8 more"), "{sum}");
        // A new minute: written again, nothing left to say.
        assert!(m.add(t + ms(61_000), ms(60), "small"));
        assert_eq!(m.over(t + ms(130_000)), None);
    }

    #[test]
    fn the_same_kind_of_line_is_written_a_few_times_a_minute() {
        let mut map = BTreeMap::new();
        let t = Instant::now();
        let n = (0..10).filter(|_| few(&mut map, "thumbs", 3, "x", t).is_some()).count();
        assert_eq!(n, 3);
        assert_eq!(few(&mut map, "other", 3, "y", t).as_deref(), Some("y"), "each kind counts on its own");
        assert_eq!(few(&mut map, "thumbs", 3, "x", t + Duration::from_secs(61)).as_deref(), Some("x (7 more before this one)"));
    }

    #[test]
    fn only_so_many_lines_a_minute() {
        let t = Instant::now() + Duration::from_secs(3600);
        let few = Few::per_minute(4);
        assert_eq!((0..10).filter(|_| few.allow(t)).count(), 4);
        assert!(few.allow(t + Duration::from_secs(61)), "a new minute");
    }

    #[test]
    fn writes_one_line_each_and_stays_small() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("diagnostics.log");
        std::fs::write(&path, vec![b'x'; MAX as usize + 50_000]).unwrap();
        let log = Mutex::new(Log::open(path.clone()));
        log.lock().unwrap().note("hello\nworld");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.len() < MAX as usize * 3 / 4);
        assert!(text.lines().any(|l| l.ends_with("hello world")));
        // Many threads at once: every line whole, none lost.
        std::thread::scope(|s| {
            for t in 0..8 {
                let log = &log;
                s.spawn(move || {
                    for i in 0..200 {
                        log.lock().unwrap().note(&format!("line {t}-{i} end"));
                    }
                });
            }
        });
        let text = std::fs::read_to_string(&path).unwrap();
        let whole = text.lines().filter(|l| l.contains("s  line ") && l.ends_with(" end") && l.matches("line ").count() == 1).count();
        assert_eq!(whole, 1600);
        // A long session: cut back while running.
        let big = "y".repeat(1000);
        for _ in 0..1200 {
            log.lock().unwrap().note(&big);
        }
        assert!(std::fs::metadata(&path).unwrap().len() < MAX * 2);
    }

    #[test]
    fn lines_carry_the_date_and_time() {
        let t = local_time();
        assert_eq!(t.len(), "2026-12-17 06:15:03.120".len(), "{t}");
        let d: Vec<u32> = t[..10].split('-').map(|x| x.parse().unwrap()).collect();
        assert!(d[0] >= 2026 && (1..=12).contains(&d[1]) && (1..=31).contains(&d[2]), "{t}");
        assert!(!build().is_empty());
    }

    #[test]
    fn quoted_names_never_reach_the_log() {
        assert_eq!(
            no_names("byte index 5 is not a char boundary; it is inside 'ü' (bytes 4..6) of `Holiday Üsküdar.jpg`"),
            "byte index 5 is not a char boundary; it is inside 'ü' (bytes 4..6) of `…`"
        );
        assert_eq!(
            no_names("called `Result::unwrap()` on an `Err` value: Os { code: 2, message: \"C:\\x\\Anna.mp4\" }"),
            "called `Result::unwrap()` on an `Err` value: Os { code: 2, message: \"…\" }"
        );
        assert_eq!(no_names("“Anna” couldn't be read"), "“…” couldn't be read");
        assert_eq!(no_names("no end \"Anna and more"), "no end \"…");
        assert_eq!(no_names("plain"), "plain");
    }
}
