//! The video tool: converting items (to MP4, WebM, GIF or a picture format)
//! and making an animation (GIF or MP4) from pictures, with ffmpeg.
//!
//! Nothing decrypted ever touches the disk. ffmpeg reads the items from a
//! tiny web server inside the app (127.0.0.1 only, a random port and a
//! random secret path, with Range support so MP4s with their index at the
//! end work) and writes its result to stdout, which is read into memory and
//! stored encrypted. Small text (a filter script) goes through stdin. A run
//! with two results (a preview clip and its frame strip) sends the second
//! one back to the same little server.
//!
//! H.264 is encoded by the graphics card (NVENC) when a one-frame test of it
//! works, else by the processor. MP4s come out of the pipe in many pieces;
//! they get an index before they are stored (mp4box.rs), so they open at once.
//!
//! The tool is `tools/ffmpeg(.exe)` next to the app, or the file named by
//! the MV_FFMPEG environment variable.

use std::collections::{BTreeMap, HashMap};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use vault_core::{ObjectId, ObjectKind};
use zeroize::Zeroizing;

use crate::diaglog;
use crate::import;
use crate::mp4box;
use crate::session::Session;
use crate::takeplace;

/// Most pictures one animation can be made from.
pub const MAX_ANIMATION_PICTURES: usize = 300;
/// Biggest result kept in memory (it is then stored encrypted).
const MAX_OUTPUT: usize = 4 << 30;

// ---- finding the tool -----------------------------------------------------------------

/// Where ffmpeg is: MV_FFMPEG, or `tools/ffmpeg(.exe)` next to the app.
pub fn tool_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("MV_FFMPEG") {
        let p = PathBuf::from(p);
        return p.is_file().then_some(p);
    }
    let exe = std::env::current_exe().ok()?;
    let name = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    let p = exe.parent()?.join("tools").join(name);
    p.is_file().then_some(p)
}

pub fn tool_available() -> bool {
    tool_path().is_some()
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolInfo {
    pub available: bool,
    /// e.g. "8.1" or "N-121234-g0123abcd"
    pub version: Option<String>,
}

pub fn info() -> ToolInfo {
    if !tool_available() {
        return ToolInfo { available: false, version: None };
    }
    match tool_path().and_then(|p| Tool::probe(&p).ok()) {
        Some(t) => ToolInfo { available: true, version: Some(t.version.clone()) },
        None => ToolInfo { available: false, version: None },
    }
}

/// A command for the tool that never opens a console window on Windows.
fn command(path: &Path) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

/// What this copy of ffmpeg can do.
pub struct Tool {
    path: PathBuf,
    version: String,
    encoders: Vec<String>,
    /// ffmpeg 7 and newer read option values from files with "-/option".
    new_options: bool,
    /// Whether the graphics card encodes H.264 here (tried once, with one frame).
    card: OnceLock<bool>,
}

/// The tools asked so far, by path, with their file's size and date (a new file is asked again).
type Known = BTreeMap<PathBuf, (Option<(u64, SystemTime)>, Arc<Tool>)>;
static KNOWN: Mutex<Known> = Mutex::new(BTreeMap::new());

impl Tool {
    /// What the tool at `path` is and can do. Asked once (it takes two starts of it).
    pub fn probe(path: &Path) -> Result<Arc<Tool>, String> {
        let stamp = std::fs::metadata(path).ok().and_then(|m| Some((m.len(), m.modified().ok()?)));
        if let Some((known, tool)) = KNOWN.lock().unwrap_or_else(|e| e.into_inner()).get(path)
            && *known == stamp
        {
            return Ok(tool.clone());
        }
        let tool = Arc::new(Tool::ask(path)?);
        KNOWN.lock().unwrap_or_else(|e| e.into_inner()).insert(path.to_path_buf(), (stamp, tool.clone()));
        Ok(tool)
    }

    fn ask(path: &Path) -> Result<Tool, String> {
        let out = |args: &[&str]| -> Result<String, String> {
            let o = command(path)
                .args(args)
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .map_err(|e| format!("The video tool couldn't be started ({e})."))?;
            Ok(String::from_utf8_lossy(&o.stdout).into_owned())
        };
        let v = out(&["-hide_banner", "-version"])?;
        let version = v
            .lines()
            .next()
            .and_then(|l| l.strip_prefix("ffmpeg version "))
            .and_then(|l| l.split_whitespace().next())
            .ok_or("The video tool isn't working (it didn't say its version).")?
            .to_string();
        let encoders = out(&["-hide_banner", "-encoders"])?
            .lines()
            .filter_map(|l| {
                let mut w = l.split_whitespace();
                let flags = w.next()?;
                let name = w.next()?;
                (flags.len() == 6 && flags != "------" && name != "=").then(|| name.to_string())
            })
            .collect();
        Ok(Tool { path: path.to_path_buf(), new_options: version_is_7_or_newer(&version), version, encoders, card: OnceLock::new() })
    }

    /// The graphics card encodes H.264: the tool has NVENC and one black frame came out of it.
    fn card(&self) -> bool {
        *self.card.get_or_init(|| {
            if !self.has("h264_nvenc") {
                return false;
            }
            let mut a: Vec<String> = ["-f", "lavfi", "-i", "color=c=black:s=320x240:r=25", "-frames:v", "1"].map(String::from).to_vec();
            a.extend(h264_args(self, true, 20, 1_000_000));
            a.extend(["-pix_fmt", "yuv420p", "-f", "h264", "pipe:1"].map(String::from));
            let start = Instant::now();
            let r = run(self, Run::small("graphics card test"), &a, None, &|| start.elapsed() > Duration::from_secs(20), &mut |_| {});
            diaglog::note(&match &r {
                Ok(_) => "video tool: the graphics card encodes H.264".to_string(),
                Err(e) => format!("video tool: the processor encodes H.264, the graphics card can't: {}", diaglog::no_names(e)),
            });
            r.is_ok()
        })
    }

    fn has(&self, encoder: &str) -> bool {
        self.encoders.iter().any(|e| e == encoder)
    }
}

/// "6.1.1-3ubuntu5" → false, "7.1" / "n8.0.1" / "N-121234-g…" (master) → true.
fn version_is_7_or_newer(v: &str) -> bool {
    if v.starts_with('N') || v.starts_with("git") {
        return true;
    }
    let digits: String = v.trim_start_matches('n').chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<u32>().map(|m| m >= 7).unwrap_or(true)
}

// ---- the tiny local web server --------------------------------------------------------

#[derive(Clone)]
pub enum Source {
    /// An encrypted item, decrypted while it is read.
    Object(Arc<Session>, ObjectId),
    /// Bytes already in memory (tests).
    #[cfg(test)]
    Bytes(Arc<Zeroizing<Vec<u8>>>),
    /// The other way round: ffmpeg sends a second result here.
    Sink(Arc<Sink>),
}

/// Takes one result sent to the server (at most [`SINK_MAX`] bytes).
#[derive(Default)]
pub struct Sink {
    got: Mutex<Option<Zeroizing<Vec<u8>>>>,
    done: Condvar,
}

const SINK_MAX: usize = 64 << 20;

impl Sink {
    fn put(&self, bytes: Zeroizing<Vec<u8>>) {
        *self.got.lock().unwrap_or_else(|e| e.into_inner()) = Some(bytes);
        self.done.notify_all();
    }

    /// What was sent; waits a moment for the last of it.
    fn take(&self, wait: Duration) -> Option<Zeroizing<Vec<u8>>> {
        let g = self.got.lock().unwrap_or_else(|e| e.into_inner());
        self.done.wait_timeout_while(g, wait, |g| g.is_none()).unwrap_or_else(|e| e.into_inner()).0.take()
    }
}

/// Serves items to ffmpeg on 127.0.0.1 under a random secret path. Stops
/// when dropped.
pub struct Server {
    addr: SocketAddr,
    secret: String,
    files: Arc<Mutex<HashMap<String, Source>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    pub fn start() -> io::Result<Server> {
        Server::with_patience(Some(Duration::from_secs(60)))
    }

    /// `patience`: how long ffmpeg may leave what it is sent unread before the connection
    /// is closed (None: for ever). Closing it looks to ffmpeg like the end of the video.
    fn with_patience(patience: Option<Duration>) -> io::Result<Server> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let addr = listener.local_addr()?;
        let secret = hex::encode(vault_core::crypto::random_bytes::<16>());
        let files: Arc<Mutex<HashMap<String, Source>>> = Default::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (f2, s2, sec2) = (files.clone(), stop.clone(), secret.clone());
        let thread = std::thread::spawn(move || {
            for conn in listener.incoming() {
                if s2.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(conn) = conn else { continue };
                let (f3, sec3) = (f2.clone(), sec2.clone());
                std::thread::spawn(move || {
                    let _ = handle(conn, &sec3, &f3, patience);
                });
            }
        });
        Ok(Server { addr, secret, files, stop, thread: Some(thread) })
    }

    /// Offer something under `name` (letters, digits, dot); returns its URL.
    pub fn add(&self, name: &str, src: Source) -> String {
        self.files.lock().unwrap().insert(name.to_string(), src);
        format!("http://{}/{}/{}", self.addr, self.secret, name)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.files.lock().unwrap().clear();
        // Wake the accept loop.
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_secs(1));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn handle(conn: TcpStream, secret: &str, files: &Mutex<HashMap<String, Source>>, patience: Option<Duration>) -> io::Result<()> {
    conn.set_read_timeout(Some(Duration::from_secs(20)))?;
    conn.set_write_timeout(patience)?;
    let mut rd = BufReader::new(conn.try_clone()?);
    let mut w = conn;
    let mut first = String::new();
    rd.read_line(&mut first)?;
    let mut range = None;
    let mut head_bytes = first.len();
    loop {
        let mut line = String::new();
        if rd.read_line(&mut line)? == 0 {
            break;
        }
        head_bytes += line.len();
        if head_bytes > 16 * 1024 {
            return reply(&mut w, "431 Request Header Fields Too Large", &[]);
        }
        let l = line.trim_end();
        if l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':')
            && k.trim().eq_ignore_ascii_case("range")
        {
            range = Some(v.trim().to_string());
        }
    }
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");
    let sends = matches!(method, "POST" | "PUT");
    if !sends && method != "GET" && method != "HEAD" {
        return reply(&mut w, "405 Method Not Allowed", &[]);
    }
    let src = path
        .strip_prefix('/')
        .and_then(|p| p.strip_prefix(secret))
        .and_then(|p| p.strip_prefix('/'))
        .and_then(|name| files.lock().unwrap().get(name).cloned());
    let Some(src) = src else {
        return reply(&mut w, "404 Not Found", &[]);
    };
    if let Source::Sink(sink) = &src
        && sends
    {
        // A result made from everything that went in: ready when the whole run is (no time limit here;
        // ffmpeg ending closes the connection).
        w.set_read_timeout(None)?;
        let bytes = read_chunked(&mut rd)?;
        sink.put(bytes);
        return reply(&mut w, "200 OK", &[]);
    }
    if sends || matches!(src, Source::Sink(_)) {
        return reply(&mut w, "405 Method Not Allowed", &[]);
    }
    let head_only = method == "HEAD";
    match src {
        Source::Sink(_) => Ok(()), // (answered above)
        Source::Object(s, oid) => {
            if s.is_closed() {
                return reply(&mut w, "403 Forbidden", &[]);
            }
            let r = s.vault().open_object(ObjectKind::Media, &oid);
            match r {
                Ok(r) => {
                    let len = r.len();
                    send(&mut w, r, len, range.as_deref(), head_only)
                }
                Err(_) => reply(&mut w, "500 Internal Server Error", &[]),
            }
        }
        #[cfg(test)]
        Source::Bytes(b) => send(&mut w, std::io::Cursor::new(&b[..]), b.len() as u64, range.as_deref(), head_only),
    }
}

fn reply(w: &mut TcpStream, status: &str, extra: &[String]) -> io::Result<()> {
    let mut h = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n");
    for x in extra {
        h.push_str(x);
        h.push_str("\r\n");
    }
    h.push_str("\r\n");
    w.write_all(h.as_bytes())
}

/// A request body in HTTP chunks (how ffmpeg sends a result whose size it doesn't know yet), whole or not at all.
fn read_chunked(r: &mut impl BufRead) -> io::Result<Zeroizing<Vec<u8>>> {
    let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_string());
    let mut out = Zeroizing::new(Vec::new());
    loop {
        let mut line = String::new();
        r.read_line(&mut line)?;
        let size = usize::from_str_radix(line.trim().split(';').next().unwrap_or(""), 16).map_err(|_| bad("not a chunk"))?;
        if size == 0 {
            return Ok(out);
        }
        if size > SINK_MAX - out.len() {
            return Err(bad("too big"));
        }
        let at = out.len();
        out.resize(at + size, 0);
        r.read_exact(&mut out[at..])?;
        let mut end = [0u8; 2];
        r.read_exact(&mut end)?;
        if end != *b"\r\n" {
            return Err(bad("not a chunk's end"));
        }
    }
}

/// "bytes=a-b", "bytes=a-" or "bytes=-n" → inclusive (start, end).
fn parse_range(h: &str, len: u64) -> Option<(u64, u64)> {
    let spec = h.trim().strip_prefix("bytes=")?.split(',').next()?.trim();
    let (a, b) = spec.split_once('-')?;
    if len == 0 {
        return None;
    }
    if a.is_empty() {
        let n: u64 = b.parse().ok()?;
        if n == 0 {
            return None;
        }
        return Some((len - n.min(len), len - 1));
    }
    let start: u64 = a.parse().ok()?;
    if start >= len {
        return None;
    }
    let end = if b.is_empty() { len - 1 } else { b.parse::<u64>().ok()?.min(len - 1) };
    (end >= start).then_some((start, end))
}

fn send<R: Read + Seek>(w: &mut TcpStream, mut r: R, len: u64, range: Option<&str>, head_only: bool) -> io::Result<()> {
    let (status, start, end) = match range {
        Some(h) => match parse_range(h, len) {
            Some((a, b)) => ("206 Partial Content", a, b),
            None => return reply(w, "416 Range Not Satisfiable", &[format!("Content-Range: bytes */{len}")]),
        },
        None => ("200 OK", 0, len.saturating_sub(1)),
    };
    let count = if len == 0 { 0 } else { end - start + 1 };
    let mut h = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/octet-stream\r\nContent-Length: {count}\r\nAccept-Ranges: bytes\r\nCache-Control: no-store\r\nConnection: close\r\n"
    );
    if range.is_some() {
        h.push_str(&format!("Content-Range: bytes {start}-{end}/{len}\r\n"));
    }
    h.push_str("\r\n");
    w.write_all(h.as_bytes())?;
    if head_only || count == 0 {
        return Ok(());
    }
    r.seek(SeekFrom::Start(start))?;
    let mut left = count;
    let mut buf = Zeroizing::new(vec![0u8; 256 * 1024]);
    while left > 0 {
        let want = left.min(buf.len() as u64) as usize;
        let n = r.read(&mut buf[..want])?;
        if n == 0 {
            break;
        }
        w.write_all(&buf[..n])?;
        left -= n as u64;
    }
    w.flush()
}

// ---- running ffmpeg -------------------------------------------------------------------

/// What a run is for: its name in diagnostics.log, and whether it is a small
/// background job (previews, thumbnails): those run at a lower priority, are
/// given up sooner when ffmpeg gets stuck on a broken file, and are only in
/// the log when they failed or took long.
#[derive(Clone, Copy)]
struct Run {
    what: &'static str,
    small: bool,
}

impl Run {
    const fn big(what: &'static str) -> Run {
        Run { what, small: false }
    }
    const fn small(what: &'static str) -> Run {
        Run { what, small: true }
    }
    /// No new output for this long: stuck. (The big ones can be stopped by hand, and some
    /// read a whole film before anything comes out.)
    fn stall(self) -> Duration {
        if self.small { Duration::from_secs(180) } else { Duration::MAX }
    }
}

/// Run ffmpeg with `args`; its output (stdout) comes back in memory.
/// `on_time` gets the seconds of output made so far.
fn run(
    tool: &Tool,
    job: Run,
    args: &[String],
    stdin: Option<Vec<u8>>,
    stop: &dyn Fn() -> bool,
    on_time: &mut dyn FnMut(f64),
) -> Result<Zeroizing<Vec<u8>>, String> {
    let start = Instant::now();
    let r = run_quietly(tool, job, args, stdin, stop, on_time);
    let secs = start.elapsed().as_secs_f64();
    let (what, card) = (job.what, if args.iter().any(|a| a == "h264_nvenc") { " on the graphics card" } else { "" });
    match &r {
        Err(e) if e == STOPPED => {}
        Ok(o) if !job.small || secs > 30.0 => diaglog::note(&format!("video tool: {what}{card} took {secs:.1} s, {} KB", o.len() >> 10)),
        Ok(_) => {}
        Err(e) => diaglog::note_few("video tool", 12, &format!("video tool: {what}{card} failed after {secs:.1} s: {}", diaglog::no_names(e))),
    }
    r
}

/// A run that encodes H.264: by the graphics card when it can, and by the
/// processor when that fails (too small or too big a picture, no free encoder,
/// an old driver). `args` makes the arguments for either.
fn run_h264(
    tool: &Tool,
    job: Run,
    args: &dyn Fn(bool) -> Vec<String>,
    stdin: Option<Vec<u8>>,
    stop: &dyn Fn() -> bool,
    on_time: &mut dyn FnMut(f64),
) -> Result<Zeroizing<Vec<u8>>, String> {
    if tool.card() {
        match run(tool, job, &args(true), stdin.clone(), stop, on_time) {
            Err(e) if e != STOPPED => {}
            done => return done,
        }
    }
    run(tool, job, &args(false), stdin, stop, on_time)
}

fn run_quietly(
    tool: &Tool,
    job: Run,
    args: &[String],
    stdin: Option<Vec<u8>>,
    stop: &dyn Fn() -> bool,
    on_time: &mut dyn FnMut(f64),
) -> Result<Zeroizing<Vec<u8>>, String> {
    let mut cmd = command(&tool.path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        if job.small {
            // CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS
            cmd.creation_flags(0x0800_0000 | 0x0000_4000);
        }
    }
    let mut child = cmd
        .args(["-hide_banner", "-nostdin", "-loglevel", "error", "-progress", "pipe:2", "-nostats"])
        .args(args)
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("The video tool couldn't be started ({e})."))?;

    let feeder = match (stdin, child.stdin.take()) {
        (Some(data), Some(mut pipe)) => Some(std::thread::spawn(move || {
            let _ = pipe.write_all(&data);
        })),
        _ => None,
    };
    let too_big = Arc::new(AtomicBool::new(false));
    let mut out_pipe = child.stdout.take().ok_or("no output")?;
    let tb = too_big.clone();
    let made = Arc::new(AtomicU64::new(0));
    let m2 = made.clone();
    let reader = std::thread::spawn(move || {
        let mut out = Zeroizing::new(Vec::new());
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            match out_pipe.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if out.len() + n > MAX_OUTPUT {
                        tb.store(true, Ordering::SeqCst);
                        break;
                    }
                    out.extend_from_slice(&buf[..n]);
                    m2.fetch_add(n as u64, Ordering::Relaxed);
                }
            }
        }
        out
    });
    let time_us = Arc::new(AtomicU64::new(0));
    let err_pipe = child.stderr.take().ok_or("no messages")?;
    let t2 = time_us.clone();
    let messages = std::thread::spawn(move || {
        let mut errors = Vec::new();
        for line in BufReader::new(err_pipe).lines() {
            let Ok(line) = line else { break };
            let l = line.trim();
            match l.split_once('=') {
                Some(("out_time_us", v)) | Some(("out_time_ms", v)) => {
                    if let Ok(us) = v.trim().parse::<u64>() {
                        t2.store(us, Ordering::Relaxed);
                    }
                }
                Some((k, _)) if !k.contains(' ') && !k.is_empty() => {}
                _ if !l.is_empty() && errors.len() < 20 => {
                    // Never show the local server's secret addresses.
                    let clean: Vec<&str> = l
                        .split_whitespace()
                        .map(|w| if w.contains("://127.0.0.1") { "(the item)" } else { w })
                        .collect();
                    errors.push(clean.join(" "));
                }
                _ => {}
            }
        }
        errors
    });

    let mut stopped = false;
    let mut stuck = false;
    let mut last = ((0, 0), Instant::now());
    let status = loop {
        let now = (made.load(Ordering::Relaxed), time_us.load(Ordering::Relaxed));
        if now != last.0 {
            last = (now, Instant::now());
        }
        stuck = stuck || last.1.elapsed() > job.stall();
        if stop() || stuck || too_big.load(Ordering::SeqCst) {
            let _ = child.kill();
            stopped = !stuck;
        }
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {}
            Err(_) => break None,
        }
        on_time(time_us.load(Ordering::Relaxed) as f64 / 1e6);
        std::thread::sleep(Duration::from_millis(100));
    };
    if let Some(f) = feeder {
        let _ = f.join();
    }
    let out = reader.join().unwrap_or_default();
    let errors = messages.join().unwrap_or_default();
    if too_big.load(Ordering::SeqCst) {
        return Err("the result would be too big (over 4 GB)".into());
    }
    if stuck {
        return Err("the video tool got stuck on it".into());
    }
    if stopped {
        return Err(STOPPED.into());
    }
    match status {
        Some(st) if st.success() && !out.is_empty() => Ok(out),
        _ => {
            let why = errors
                .iter()
                .rev()
                .find(|l| !l.starts_with("Conversion failed"))
                .or(errors.last())
                .map(|l| {
                    let l: String = l.chars().take(160).collect();
                    format!(" ({l})")
                })
                .unwrap_or_default();
            Err(format!("the video tool couldn't do it{why}"))
        }
    }
}

const STOPPED: &str = "stopped";

/// ffmpeg's description of an input (its streams, size, length, rotation); empty when there is none.
fn describe(tool: &Tool, url: &str) -> String {
    let child = command(&tool.path)
        .args(["-hide_banner", "-nostdin", "-i", url])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn();
    let Ok(mut child) = child else { return String::new() };
    let pipe = child.stderr.take();
    let text = std::thread::spawn(move || {
        let mut out = Vec::new();
        if let Some(p) = pipe {
            let _ = p.take(1 << 20).read_to_end(&mut out);
        }
        String::from_utf8_lossy(&out).into_owned()
    });
    // A broken file can keep it busy for ever.
    let start = Instant::now();
    while matches!(child.try_wait(), Ok(None)) {
        if start.elapsed() > Duration::from_secs(60) {
            let _ = child.kill();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    text.join().unwrap_or_default()
}

/// Size of the first video stream, from ffmpeg's description of the input.
fn probe_size(tool: &Tool, url: &str) -> Option<(u32, u32)> {
    size_in(&describe(tool, url))
}

fn size_in(text: &str) -> Option<(u32, u32)> {
    let line = text.lines().find(|l| l.contains("Stream #") && l.contains("Video:"))?;
    line.split([',', ' ', '[', ']', '(', ')']).find_map(|tok| {
        let (w, h) = tok.split_once('x')?;
        let (w, h) = (w.parse::<u32>().ok()?, h.parse::<u32>().ok()?);
        (w > 0 && h > 0 && !tok.starts_with('0')).then_some((w, h))
    })
}

// ---- items ----------------------------------------------------------------------------

struct Row {
    id: i64,
    object: String,
    folder: Option<i64>,
    kind: String,
    name: String,
    ext: String,
    width: Option<i64>,
    height: Option<i64>,
    duration_ms: Option<i64>,
}

fn load_row(s: &Session, id: i64) -> Result<Row, String> {
    s.db()
        .query_row(
            "SELECT id, object_id, folder_id, kind, original_name, ext, width, height, duration_ms \
             FROM media WHERE id = ? AND deleted_at IS NULL",
            [id],
            |r| {
                Ok(Row {
                    id: r.get(0)?,
                    object: r.get(1)?,
                    folder: r.get(2)?,
                    kind: r.get(3)?,
                    name: r.get(4)?,
                    ext: r.get::<_, String>(5)?.to_ascii_lowercase(),
                    width: r.get(6)?,
                    height: r.get(7)?,
                    duration_ms: r.get(8)?,
                })
            },
        )
        .optional()
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "it's no longer in the library".to_string())
}

fn serve_row(server: &Server, s: &Arc<Session>, row: &Row, n: usize) -> Result<String, String> {
    let oid = ObjectId::from_hex(&row.object).map_err(|e| e.to_string())?;
    let ext: String = row.ext.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    Ok(server.add(&format!("{n}.{ext}"), Source::Object(s.clone(), oid)))
}

/// Store a result as a new item next to `from`. An identical item already
/// in that folder is reused instead of adding a duplicate.
fn save_result(
    s: &Session,
    folder: Option<i64>,
    name: &str,
    bytes: &[u8],
    from: Option<i64>,
    size: Option<(u32, u32)>,
    duration_ms: Option<i64>,
) -> Result<i64, String> {
    let id = import::add_bytes(s, folder, name, bytes)?;
    let db = s.db();
    let (object, sha): (String, String) = db
        .query_row("SELECT object_id, sha256 FROM media WHERE id = ?", [id], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|e| e.to_string())?;
    let same: Option<i64> = db
        .query_row(
            "SELECT id FROM media WHERE sha256 = ?1 AND IFNULL(folder_id, 0) = IFNULL(?2, 0) \
             AND deleted_at IS NULL AND id <> ?3 LIMIT 1",
            params![sha, folder, id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if let Some(existing) = same {
        db.execute("DELETE FROM media WHERE id = ?", [id]).map_err(|e| e.to_string())?;
        drop(db);
        if let Ok(oid) = ObjectId::from_hex(&object) {
            let _ = s.vault().delete_object(ObjectKind::Media, &oid);
        }
        return Ok(existing);
    }
    if let Some((w, h)) = size {
        db.execute("UPDATE media SET width = ?1, height = ?2 WHERE id = ?3", params![w, h, id])
            .map_err(|e| e.to_string())?;
    }
    if let Some(d) = duration_ms {
        db.execute("UPDATE media SET duration_ms = ?1 WHERE id = ?2", params![d, id])
            .map_err(|e| e.to_string())?;
    }
    if let Some(orig) = from {
        // Same date taken and the same tags as the original.
        db.execute(
            "UPDATE media SET taken_at = (SELECT taken_at FROM media WHERE id = ?1), \
             file_mtime = (SELECT file_mtime FROM media WHERE id = ?1) WHERE id = ?2",
            params![orig, id],
        )
        .map_err(|e| e.to_string())?;
        db.execute(
            "INSERT OR IGNORE INTO media_tags(media_id, tag_id) SELECT ?1, tag_id FROM media_tags WHERE media_id = ?2",
            params![id, orig],
        )
        .map_err(|e| e.to_string())?;
    }
    drop(db);
    s.mark_dirty();
    Ok(id)
}

/// Save something made from item `from` in the window (an edited copy of a
/// picture) next to it, with its date taken and tags. Returns the new item and
/// whether an identical item already there was used instead (nothing to undo then).
pub fn save_copy(s: &Session, from: i64, name: &str, bytes: &[u8], size: Option<(u32, u32)>) -> Result<(i64, bool), String> {
    let row = load_row(s, from)?;
    let before: i64 = s.db().query_row("SELECT IFNULL(MAX(id), 0) FROM media", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    let id = save_result(s, row.folder, name, bytes, Some(row.id), size, None)?;
    Ok((id, id <= before))
}

// ---- progress -------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolProgress {
    pub task: &'static str,
    /// Items finished.
    pub done: usize,
    pub total: usize,
    /// The item being worked on.
    pub name: String,
    /// Everything together, 0…1.
    pub fraction: f64,
}

// ---- convert --------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Target {
    Mp4,
    Webm,
    Gif,
    Jpg,
    Png,
    Webp,
}

impl Target {
    pub fn ext(self) -> &'static str {
        match self {
            Target::Mp4 => "mp4",
            Target::Webm => "webm",
            Target::Gif => "gif",
            Target::Jpg => "jpg",
            Target::Png => "png",
            Target::Webp => "webp",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Target::Mp4 => "an MP4 video",
            Target::Webm => "a WebM video",
            Target::Gif => "a GIF",
            Target::Jpg => "a JPG picture",
            Target::Png => "a PNG picture",
            Target::Webp => "a WebP picture",
        }
    }
    fn is_picture(self) -> bool {
        matches!(self, Target::Jpg | Target::Png | Target::Webp)
    }
}

/// Which targets make sense for an item kind ("image", "gif", "video").
pub fn targets_for(kind: &str) -> &'static [Target] {
    match kind {
        "video" => &[Target::Mp4, Target::Webm, Target::Gif],
        "gif" => &[Target::Mp4, Target::Webm, Target::Gif, Target::Jpg, Target::Png, Target::Webp],
        "image" => &[Target::Jpg, Target::Png, Target::Webp],
        _ => &[],
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConvertRequest {
    pub ids: Vec<i64>,
    pub target: Target,
    /// Put the original in the trash once the new item is saved.
    #[serde(default)]
    pub replace: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConvertDone {
    pub converted: usize,
    /// The new items.
    pub created: Vec<i64>,
    /// Those of them that are new and replaced nothing (an identical one that was there already isn't): for Ctrl+Z.
    pub made: Vec<i64>,
    /// Originals moved to the trash.
    pub replaced: usize,
    /// What took whose place (takeplace.rs): for Ctrl+Z.
    pub swaps: Vec<takeplace::Swap>,
    /// (name, what went wrong)
    pub failed: Vec<(String, String)>,
    pub cancelled: bool,
    pub error: Option<String>,
}

fn even_scale() -> &'static str {
    "scale=trunc(iw/2)*2:trunc(ih/2)*2"
}

/// H.264 settings: for the graphics card (`card`, see [`run_h264`]), else for the
/// encoders this ffmpeg has (best first). `crf` is for libx264, and the card's
/// constant quality is one step from it; the others get a bitrate for about the same look.
fn h264_args(tool: &Tool, card: bool, crf: u32, bitrate: u64) -> Vec<String> {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    if card {
        let mut a = s(&["-c:v", "h264_nvenc", "-preset", "p5", "-rc", "vbr", "-b:v", "0", "-cq"]);
        a.push((crf + 1).to_string());
        // Never much bigger than the others make it (grain and noise would otherwise cost any number of bits).
        a.extend(["-maxrate".to_string(), (bitrate * 3 / 2).to_string(), "-bufsize".to_string(), (bitrate * 3).to_string()]);
        a.extend(s(&["-profile:v", "high"]));
        // No B-frames (their delay can't be written to a pipe, see `cut_args`), and a
        // keyframe every two seconds or so: its own default is one every 250 frames.
        a.extend(s(&["-bf", "0", "-g", "60"]));
        a
    } else if tool.has("libx264") {
        let mut a = s(&["-c:v", "libx264", "-preset", "medium", "-crf"]);
        a.push(crf.to_string());
        a.extend(s(&["-profile:v", "high"]));
        a
    } else if tool.has("libopenh264") {
        let mut a = s(&["-c:v", "libopenh264", "-b:v"]);
        a.push(bitrate.to_string());
        a
    } else if tool.has("h264_mf") {
        let mut a = s(&["-c:v", "h264_mf", "-rate_control", "quality", "-b:v"]);
        a.push(bitrate.to_string());
        a
    } else {
        s(&["-c:v", "mpeg4", "-q:v", "3"])
    }
}

/// A sensible H.264 bitrate for a size and frame rate when CRF isn't available.
fn bitrate_for(w: Option<i64>, h: Option<i64>, fps: f64, bits_per_pixel: f64) -> u64 {
    let (w, h) = (w.unwrap_or(1280).max(16) as f64, h.unwrap_or(720).max(16) as f64);
    ((w * h * fps * bits_per_pixel) as u64).clamp(300_000, 20_000_000)
}

const FRAG_MP4: &str = "frag_keyframe+empty_moov+default_base_moof";

fn convert_args(tool: &Tool, row: &Row, target: Target, url: &str, card: bool) -> Result<Vec<String>, String> {
    if !targets_for(&row.kind).contains(&target) {
        return Err(match row.kind.as_str() {
            "image" => format!("a picture can't become {}", target.label()),
            "video" => format!("a video can't become {} here (use Save frame in the player)", target.label()),
            _ => "only pictures, GIFs and videos can be converted".to_string(),
        });
    }
    let same = match target {
        Target::Jpg => matches!(row.ext.as_str(), "jpg" | "jpeg"),
        Target::Mp4 => false, // re-making an MP4 fixes videos that won't play
        t => row.ext == t.ext(),
    };
    if same {
        return Err(format!("it's already {}", target.label()));
    }
    let mut a: Vec<String> = vec!["-i".into(), url.into()];
    let push = |a: &mut Vec<String>, v: &[&str]| a.extend(v.iter().map(|x| x.to_string()));
    match target {
        Target::Mp4 => {
            push(&mut a, &["-map", "0:v:0", "-map", "0:a:0?", "-sn", "-dn"]);
            push(&mut a, &["-vf", &format!("{},format=yuv420p", even_scale())]);
            a.extend(h264_args(tool, card, 20, bitrate_for(row.width, row.height, 30.0, 0.12)));
            push(&mut a, &["-c:a", "aac", "-b:a", "160k", "-movflags", FRAG_MP4, "-f", "mp4", "pipe:1"]);
        }
        Target::Webm => {
            push(&mut a, &["-map", "0:v:0", "-map", "0:a:0?", "-sn", "-dn"]);
            push(&mut a, &["-vf", &format!("{},format=yuv420p", even_scale())]);
            if tool.has("libvpx-vp9") {
                push(&mut a, &["-c:v", "libvpx-vp9", "-b:v", "0", "-crf", "32", "-deadline", "good", "-cpu-used", "4", "-row-mt", "1"]);
            } else if tool.has("libvpx") {
                push(&mut a, &["-c:v", "libvpx", "-b:v", "3M", "-crf", "10", "-deadline", "good", "-cpu-used", "4"]);
            } else {
                return Err("this copy of the video tool can't make WebM videos".into());
            }
            if tool.has("libopus") {
                push(&mut a, &["-c:a", "libopus", "-b:a", "128k"]);
            } else {
                push(&mut a, &["-c:a", "libvorbis", "-q:a", "5"]);
            }
            push(&mut a, &["-f", "webm", "pipe:1"]);
        }
        Target::Gif => {
            push(&mut a, &[
                "-filter_complex",
                "[0:v:0]fps=15,scale='min(640,iw)':-2:flags=lanczos,split[a][b];[a]palettegen=stats_mode=diff[p];[b][p]paletteuse=dither=bayer:bayer_scale=5:diff_mode=rectangle[out]",
                "-map", "[out]", "-loop", "0", "-f", "gif", "pipe:1",
            ]);
        }
        // HEIC / HEIF / AVIF photos are a grid of tiles (ffmpeg 7.1+ puts them
        // together itself): no "-map 0:v:0", which would take the first tile only.
        Target::Jpg if is_tiled_picture(&row.ext) => {
            push(&mut a, &["-frames:v", "1", "-c:v", "mjpeg", "-q:v", "2", "-pix_fmt", "yuvj420p", "-f", "image2pipe", "pipe:1"])
        }
        Target::Jpg => push(&mut a, &["-map", "0:v:0", "-frames:v", "1", "-c:v", "mjpeg", "-q:v", "2", "-pix_fmt", "yuvj420p", "-f", "image2pipe", "pipe:1"]),
        Target::Png => push(&mut a, &["-map", "0:v:0", "-frames:v", "1", "-c:v", "png", "-f", "image2pipe", "pipe:1"]),
        Target::Webp => {
            if !tool.has("libwebp") {
                return Err("this copy of the video tool can't make WebP pictures".into());
            }
            push(&mut a, &["-map", "0:v:0", "-frames:v", "1", "-c:v", "libwebp", "-quality", "90", "-f", "webp", "pipe:1"]);
        }
    }
    Ok(a)
}

/// Phone photo formats whose picture may be split into tiles.
fn is_tiled_picture(ext: &str) -> bool {
    matches!(ext, "heic" | "heif" | "hif" | "avif")
}

/// A picture's size, read from its first bytes.
fn picture_size(bytes: &[u8]) -> Option<(u32, u32)> {
    image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?.into_dimensions().ok()
}

pub(crate) fn new_name(name: &str, ext: &str) -> String {
    let stem = Path::new(name)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Converted".into());
    format!("{stem}.{ext}")
}

pub fn run_convert(
    s: &Arc<Session>,
    tool_path: &Path,
    req: &ConvertRequest,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&ToolProgress),
) -> ConvertDone {
    let mut done = convert_unsaved(s, tool_path, req, cancel, progress);
    if s.is_closed() {
        // Nothing for "Show them" or Ctrl+Z: another vault may be open by now.
        (done.created, done.made, done.swaps) = Default::default();
    } else if s.is_dirty() {
        let _ = s.save();
    }
    done
}

/// `run_convert` without saving the library at the end (the changes are
/// marked, so it is saved soon): for many small conversions, one call each.
/// With `replace` each new item is saved before its original goes to the trash.
pub fn convert_unsaved(
    s: &Arc<Session>,
    tool_path: &Path,
    req: &ConvertRequest,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&ToolProgress),
) -> ConvertDone {
    let mut done = ConvertDone::default();
    let tool = match Tool::probe(tool_path) {
        Ok(t) => t,
        Err(e) => {
            done.error = Some(e);
            return done;
        }
    };
    let server = match Server::start() {
        Ok(sv) => sv,
        Err(e) => {
            done.error = Some(format!("The video tool couldn't be prepared ({e})."));
            return done;
        }
    };
    let stop = || cancel.load(Ordering::SeqCst) || s.is_closed();
    let total = req.ids.len();
    for (i, &id) in req.ids.iter().enumerate() {
        if stop() {
            done.cancelled = true;
            break;
        }
        let row = match load_row(s, id) {
            Ok(r) => r,
            Err(e) => {
                done.failed.push((format!("Item {id}"), e));
                continue;
            }
        };
        progress(&ToolProgress { task: "convert", done: i, total, name: row.name.clone(), fraction: i as f64 / total.max(1) as f64 });
        type Made = (i64, bool, Option<(u32, u32)>); // (the item, new?, its size)
        let res = (|| -> Result<Made, String> {
            let url = serve_row(&server, s, &row, i)?;
            let args = convert_args(&tool, &row, req.target, &url, false)?;
            let dur = row.duration_ms.filter(|d| *d > 0).map(|d| d as f64 / 1000.0);
            let mut on_time = |t: f64| {
                if let Some(d) = dur {
                    let f = (t / d).clamp(0.0, 1.0);
                    progress(&ToolProgress { task: "convert", done: i, total, name: row.name.clone(), fraction: (i as f64 + f) / total.max(1) as f64 });
                }
            };
            let job = Run::big("converting");
            let out = if req.target == Target::Mp4 {
                let with = |card: bool| if card { convert_args(&tool, &row, req.target, &url, true).unwrap_or_else(|_| args.clone()) } else { args.clone() };
                mp4box::add_index(run_h264(&tool, job, &with, None, &stop, &mut on_time)?)
            } else {
                run(&tool, job, &args, None, &stop, &mut on_time)?
            };
            let name = new_name(&row.name, req.target.ext());
            let duration = (!req.target.is_picture()).then_some(row.duration_ms).flatten();
            let before: i64 = s.db().query_row("SELECT IFNULL(MAX(id), 0) FROM media", [], |r| r.get(0)).map_err(|e| e.to_string())?;
            let new_id = save_result(s, row.folder, &name, &out, Some(row.id), None, duration)?;
            // Saved (encrypted) before anything else happens to the original.
            if req.replace {
                s.save()?;
            }
            Ok((new_id, new_id > before, req.target.is_picture().then(|| picture_size(&out)).flatten()))
        })();
        match res {
            Ok((new_id, made, shape)) => {
                done.converted += 1;
                if !done.created.contains(&new_id) {
                    done.created.push(new_id);
                }
                // (Locked just now: both stay. The next save would come too late.)
                if req.replace && new_id != row.id && !s.is_closed() {
                    let taken = takeplace::take(&s.db(), row.id, new_id, made, shape);
                    match taken {
                        Ok(swap) => {
                            done.replaced += 1;
                            done.swaps.push(swap);
                            s.mark_dirty();
                        }
                        Err(e) => {
                            done.made.extend(made.then_some(new_id));
                            done.failed.push((row.name.clone(), format!("the new one was saved, but the original couldn't be replaced ({e})")));
                        }
                    }
                } else if made {
                    done.made.push(new_id);
                }
            }
            Err(e) if e == STOPPED => {
                done.cancelled = true;
                break;
            }
            Err(e) => done.failed.push((row.name.clone(), e)),
        }
        progress(&ToolProgress { task: "convert", done: i + 1, total, name: row.name.clone(), fraction: (i + 1) as f64 / total.max(1) as f64 });
    }
    drop(server);
    done
}

// ---- animation from pictures ----------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AnimFormat {
    Gif,
    Mp4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Fit {
    /// The whole picture, with black bars.
    Bars,
    /// Fill the frame, cutting off the edges.
    Crop,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnimationRequest {
    /// In the order they appear.
    pub ids: Vec<i64>,
    pub format: AnimFormat,
    pub seconds_per_image: f64,
    /// 0 = the first picture's own width.
    pub width: u32,
    pub quality: Quality,
    /// GIF only (a video's looping is up to the player).
    #[serde(default = "yes")]
    pub loop_forever: bool,
    pub fit: Fit,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnimationDone {
    pub id: Option<i64>,
    pub name: String,
    /// Selected items that were left out: (name, why)
    pub skipped: Vec<(String, String)>,
    pub cancelled: bool,
    pub error: Option<String>,
}

fn even(x: f64) -> u32 {
    ((x / 2.0).round() as u32 * 2).max(2)
}

/// The filter graph: every picture scaled to one size and shown for the
/// same time, joined, and (GIF) given one good palette.
#[allow(clippy::too_many_arguments)]
fn animation_graph(n: usize, w: u32, h: u32, fit: Fit, gif: bool, frames_each: u32, rate: (u32, u32), q: Quality) -> String {
    let fmt = if gif { "rgb24" } else { "yuv420p" };
    let fit = match fit {
        Fit::Bars => format!("scale={w}:{h}:force_original_aspect_ratio=decrease:flags=lanczos,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=black"),
        Fit::Crop => format!("scale={w}:{h}:force_original_aspect_ratio=increase:flags=lanczos,crop={w}:{h}"),
    };
    let mut g = String::new();
    for i in 0..n {
        g.push_str(&format!(
            "[{i}:v:0]trim=end_frame=1,{fit},setsar=1,format={fmt},loop=loop={}:size=1:start=0[v{i}];\n",
            frames_each - 1
        ));
    }
    for i in 0..n {
        g.push_str(&format!("[v{i}]"));
    }
    let (num, den) = rate;
    g.push_str(&format!("concat=n={n}:v=1:a=0,setpts=N*{den}/{num}/TB,fps={num}/{den}"));
    if gif {
        let (colors, dither) = match q {
            Quality::Low => (64, "bayer:bayer_scale=3"),
            Quality::Medium => (128, "bayer:bayer_scale=2"),
            Quality::High => (256, "sierra2_4a"),
        };
        g.push_str(&format!(",split[a][b];[a]palettegen=max_colors={colors}[p];[b][p]paletteuse=dither={dither}[out]\n"));
    } else {
        g.push_str("[out]\n");
    }
    g
}

pub fn run_animation(
    s: &Arc<Session>,
    tool_path: &Path,
    req: &AnimationRequest,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&ToolProgress),
) -> AnimationDone {
    let mut done = AnimationDone::default();
    let fail = |mut d: AnimationDone, e: String| {
        d.error = Some(e);
        d
    };
    let tool = match Tool::probe(tool_path) {
        Ok(t) => t,
        Err(e) => return fail(done, e),
    };
    let mut rows = Vec::new();
    for &id in &req.ids {
        match load_row(s, id) {
            Ok(r) if r.kind == "image" || r.kind == "gif" => rows.push(r),
            Ok(r) => done.skipped.push((r.name, "only pictures can be used".into())),
            Err(e) => done.skipped.push((format!("Item {id}"), e)),
        }
    }
    if rows.len() < 2 {
        return fail(done, "Pick at least two pictures.".into());
    }
    if rows.len() > MAX_ANIMATION_PICTURES {
        return fail(done, format!("That's too many pictures; an animation can have up to {MAX_ANIMATION_PICTURES}."));
    }
    let server = match Server::start() {
        Ok(sv) => sv,
        Err(e) => return fail(done, format!("The video tool couldn't be prepared ({e}).")),
    };
    let mut urls = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        match serve_row(&server, s, r, i) {
            Ok(u) => urls.push(u),
            Err(e) => return fail(done, e),
        }
    }
    let first = &rows[0];
    let size = match (first.width, first.height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => Some((w as u32, h as u32)),
        _ => probe_size(&tool, &urls[0]),
    };
    let Some((w0, h0)) = size else {
        return fail(done, format!("“{}” couldn't be read as a picture.", first.name));
    };
    let w = even(if req.width == 0 { w0 as f64 } else { req.width as f64 }.min(4096.0));
    let h = even((w as f64 * h0 as f64 / w0 as f64).min(4096.0));

    let spp_ms = (req.seconds_per_image.clamp(0.05, 60.0) * 1000.0).round() as u32;
    let gif = req.format == AnimFormat::Gif;
    // A GIF shows each picture once for the whole time; a video repeats it
    // to keep at least 10 frames a second, which every player handles well.
    let frames_each = if gif { 1 } else { (spp_ms * 10).div_ceil(1000).max(1) };
    let rate = (frames_each * 1000, spp_ms);
    let graph = animation_graph(rows.len(), w, h, req.fit, gif, frames_each, rate, req.quality);

    let mut args: Vec<String> = Vec::new();
    for u in &urls {
        args.push("-i".into());
        args.push(u.clone());
    }
    args.push(if tool.new_options { "-/filter_complex".into() } else { "-filter_complex_script".into() });
    args.push("pipe:0".into());
    args.extend(["-map".to_string(), "[out]".to_string()]);
    let for_mp4 = |card: bool| {
        let mut args = args.clone();
        let crf = match req.quality {
            Quality::Low => 28,
            Quality::Medium => 23,
            Quality::High => 18,
        };
        let bpp = match req.quality {
            Quality::Low => 0.04,
            Quality::Medium => 0.08,
            Quality::High => 0.15,
        };
        let fps = rate.0 as f64 / rate.1 as f64;
        args.extend(h264_args(&tool, card, crf, bitrate_for(Some(w as i64), Some(h as i64), fps, bpp)));
        args.extend(["-pix_fmt", "yuv420p", "-movflags", FRAG_MP4, "-f", "mp4", "pipe:1"].map(String::from));
        args
    };

    let total_s = rows.len() as f64 * spp_ms as f64 / 1000.0;
    let label = format!("{} pictures", rows.len());
    progress(&ToolProgress { task: "animation", done: 0, total: 1, name: label.clone(), fraction: 0.0 });
    let stop = || cancel.load(Ordering::SeqCst) || s.is_closed();
    let mut on_time = |t: f64| {
        progress(&ToolProgress { task: "animation", done: 0, total: 1, name: label.clone(), fraction: (t / total_s).clamp(0.0, 0.99) });
    };
    let (job, graph) = (Run::big("animation"), Some(graph.into_bytes()));
    let out = if gif {
        let mut a = args.clone();
        a.extend(["-loop", if req.loop_forever { "0" } else { "-1" }, "-f", "gif", "pipe:1"].map(String::from));
        run(&tool, job, &a, graph, &stop, &mut on_time)
    } else {
        run_h264(&tool, job, &for_mp4, graph, &stop, &mut on_time).map(mp4box::add_index)
    };
    drop(server);
    let out = match out {
        Ok(o) => o,
        Err(e) if e == STOPPED => {
            done.cancelled = true;
            return done;
        }
        Err(e) => return fail(done, format!("The animation couldn't be made: {e}.")),
    };
    let ext = if gif { "gif" } else { "mp4" };
    let name = format!("Animation {}.{ext}", crate::exporter::chrono_like_today());
    let duration = (rows.len() as u64 * spp_ms as u64) as i64;
    match save_result(s, first.folder, &name, &out, None, Some((w, h)), Some(duration)).and_then(|id| s.save().map(|_| id)) {
        Ok(id) => {
            done.id = Some(id);
            done.name = name;
            progress(&ToolProgress { task: "animation", done: 1, total: 1, name: label, fraction: 1.0 });
        }
        Err(e) => done.error = Some(format!("The animation was made but couldn't be saved ({e}).")),
    }
    done
}

// ---- saving a video's rotation ----------------------------------------------------------

/// The rotation ffmpeg reports for the first video stream, in degrees
/// counter-clockwise ("displaymatrix: rotation of -90.00 degrees"); 0 if none.
fn rotation_in(probe: &str) -> f64 {
    let mut in_video = false;
    for l in probe.lines() {
        let t = l.trim();
        if t.starts_with("Stream #") {
            if in_video {
                break;
            }
            in_video = t.contains("Video:");
            continue;
        }
        if in_video
            && let Some(rest) = t.split("rotation of ").nth(1)
            && let Some(v) = rest.split_whitespace().next().and_then(|v| v.parse::<f64>().ok())
        {
            return v;
        }
    }
    0.0
}

/// The counter-clockwise angle to store after turning a further `quarter`
/// clockwise quarter turns, in (-180, 180].
fn rotated_angle(current_ccw: f64, quarter: u8) -> i64 {
    let a = ((current_ccw / 90.0).round() as i64 * 90 - 90 * (quarter % 4) as i64).rem_euclid(360);
    if a > 180 { a - 360 } else { a }
}

/// ffmpeg arguments that copy every frame and sound as they are and only set
/// the rotation (the result streams to stdout as a fragmented MP4).
fn rotate_args(url: &str, ccw: i64, subtitles: bool) -> Vec<String> {
    let mut a: Vec<String> = vec!["-display_rotation:v:0".into(), ccw.to_string(), "-i".into(), url.into()];
    let push = |a: &mut Vec<String>, v: &[&str]| a.extend(v.iter().map(|x| x.to_string()));
    push(&mut a, &["-map", "0:v:0", "-map", "0:a?"]);
    if subtitles {
        push(&mut a, &["-map", "0:s?"]);
    }
    push(&mut a, &["-dn", "-c", "copy", "-movflags", FRAG_MP4, "-f", "mp4", "pipe:1"]);
    a
}

/// Video types whose rotation can be saved (MP4 holds it; WebM written to a
/// stream would lose its index, so it isn't offered).
pub fn can_rotate(ext: &str) -> bool {
    matches!(ext, "mp4" | "m4v")
}

/// The rotation changed inside the file (mp4box.rs): the same file but for 36
/// bytes of its header, so nothing can get lost and it takes no video tool.
/// None: an unusual file, for which the tool is needed.
fn rotate_in_place(s: &Session, row: &Row, quarter: u8) -> Result<Option<crate::rotate::Turned>, String> {
    let oid = ObjectId::from_hex(&row.object).map_err(|e| e.to_string())?;
    let mut r = s.vault().open_object(ObjectKind::Media, &oid).map_err(|e| e.to_string())?;
    let Some(patch) = mp4box::turn(&mut r, quarter) else { return Ok(None) };
    let turned = mp4box::Patched::new(r, patch).map_err(|e| e.to_string())?;
    crate::rotate::replace_from(s, row.id, turned, quarter, true).map(Some)
}

/// Save a video turned `quarter` clockwise quarter turns: only the rotation in
/// the file changes, nothing is re-encoded.
pub fn rotate_video(s: &Arc<Session>, tool_path: Option<&Path>, item: i64, quarter: u8) -> Result<crate::rotate::Turned, String> {
    let row = load_row(s, item).map_err(|e| format!("It can't be rotated: {e}."))?;
    if row.kind != "video" {
        return Err("Only videos are rotated this way.".into());
    }
    if !can_rotate(&row.ext) {
        return Err(format!("Saving the rotation works for MP4 videos; this one is {}.", row.ext.to_uppercase()));
    }
    if let Some(t) = rotate_in_place(s, &row, quarter)? {
        return Ok(t);
    }
    let tool = Tool::probe(tool_path.ok_or(
        "This video is put together in an unusual way: saving its rotation needs the video tool, which isn't installed. It comes with the full Media Vault package (tools\\ffmpeg.exe next to the app).",
    )?)?;
    let server = Server::start().map_err(|e| format!("The video tool couldn't be prepared ({e})."))?;
    let url = serve_row(&server, s, &row, 0)?;
    let ccw = rotated_angle(rotation_in(&describe(&tool, &url)), quarter);
    let stop = || s.is_closed();
    let job = Run::big("rotation");
    let out = match run(&tool, job, &rotate_args(&url, ccw, true), None, &stop, &mut |_| {}) {
        Ok(o) => o,
        // Subtitles MP4 can't hold: without them.
        Err(e) if e != STOPPED => run(&tool, job, &rotate_args(&url, ccw, false), None, &stop, &mut |_| {}).map_err(|_| format!("Couldn't save the rotation: {e}."))?,
        Err(e) => return Err(e),
    };
    drop(server);
    // Only the first picture track, the sound and (if it can) the subtitles were
    // copied: the file from before goes to the trash, not away.
    crate::rotate::replace(s, item, &mp4box::add_index(out), quarter, false)
}

// ---- cutting a part of a video out as an MP4 (with its sound) ----------------------------

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CutRequest {
    pub item: i64,
    /// Seconds into the video.
    pub start: f64,
    pub end: f64,
    /// true = re-encoded, starting and ending on the exact frame; false = copied
    /// as it is (no quality loss; the start moves back to the keyframe before).
    pub exact: bool,
    /// The new item's name (".mp4" is added when missing).
    pub name: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CutDone {
    pub id: Option<i64>,
    pub name: String,
    /// An identical item was already in the folder: that one is used (nothing new to undo).
    pub reused: bool,
    pub cancelled: bool,
    pub error: Option<String>,
}

/// How the part is made: `Copy` keeps every frame and the sound as they are
/// (`audio_aac` re-encodes only the sound, for sound MP4 can't hold).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CutWay {
    Exact,
    Copy { audio_aac: bool },
}

/// ffmpeg arguments for the part `start`–`start + len` of the video at `url`,
/// as a fragmented MP4 on stdout (an MP4 written to a pipe can't go back to put
/// its index at the front, so it is written in self-contained pieces that start
/// playing straight away). Seeking before `-i`: jumps straight there; when
/// re-encoding, ffmpeg still starts on the exact frame; when copying it starts
/// at the keyframe before. A video without sound simply gets none ("0:a:0?").
fn cut_args(tool: &Tool, url: &str, start: f64, len: f64, way: CutWay, size: (Option<i64>, Option<i64>), card: bool) -> Vec<String> {
    let mut a: Vec<String> = vec!["-ss".into(), format!("{start:.3}"), "-t".into(), format!("{len:.3}"), "-i".into(), url.into()];
    let push = |a: &mut Vec<String>, v: &[&str]| a.extend(v.iter().map(|x| x.to_string()));
    push(&mut a, &["-map", "0:v:0", "-map", "0:a:0?", "-sn", "-dn", "-map_chapters", "-1"]);
    match way {
        CutWay::Exact => {
            push(&mut a, &["-vf", &format!("{},format=yuv420p", even_scale())]);
            a.extend(h264_args(tool, card, 18, bitrate_for(size.0, size.1, 30.0, 0.2)));
            // No B-frames: a stream can't carry the edit list that would hide their delay, so
            // the picture would start a few frames after the sound.
            push(&mut a, &["-bf", "0", "-c:a", "aac", "-b:a", "192k"]);
        }
        CutWay::Copy { audio_aac } => {
            push(&mut a, &["-c:v", "copy"]);
            if audio_aac {
                push(&mut a, &["-c:a", "aac", "-b:a", "192k"]);
            } else {
                push(&mut a, &["-c:a", "copy"]);
            }
            push(&mut a, &["-avoid_negative_ts", "make_zero"]);
        }
    }
    // Copied frames keep their reordering delay: written as negative offsets, so picture and sound start together.
    let flags = if way == CutWay::Exact { FRAG_MP4.to_string() } else { format!("{FRAG_MP4}+negative_cts_offsets") };
    push(&mut a, &["-movflags", &flags, "-f", "mp4", "pipe:1"]);
    a
}

/// The checked part: (start, length) in seconds, inside the video when its length is known.
fn cut_range(start: f64, end: f64, duration_ms: Option<i64>) -> Result<(f64, f64), String> {
    if !start.is_finite() || !end.is_finite() {
        return Err("The start and end must be times in the video.".into());
    }
    let dur = duration_ms.filter(|d| *d > 0).map(|d| d as f64 / 1000.0);
    let s = start.max(0.0);
    let e = match dur {
        Some(d) => end.min(d),
        None => end,
    };
    if e - s < 0.1 {
        return Err("The end must be after the start.".into());
    }
    Ok((s, e - s))
}

/// "x" → "x.mp4"; "x.mp4" stays; never empty.
fn cut_name(name: &str) -> String {
    let n: String = name.trim().chars().filter(|c| !c.is_control() && !matches!(c, '/' | '\\')).collect();
    let n = if n.is_empty() { "Clip".to_string() } else { n };
    if n.to_ascii_lowercase().ends_with(".mp4") { n } else { format!("{n}.mp4") }
}

/// Save the part `start`–`end` of a video as a new MP4 item (with its sound)
/// in the same folder as the video. Through memory, like converting; the
/// original is never changed.
pub fn run_cut(s: &Arc<Session>, tool_path: &Path, req: &CutRequest, cancel: &AtomicBool, progress: &mut dyn FnMut(&ToolProgress)) -> CutDone {
    let mut done = CutDone { name: cut_name(&req.name), ..Default::default() };
    let res = (|| -> Result<(i64, bool), String> {
        let tool = Tool::probe(tool_path)?;
        let row = load_row(s, req.item)?;
        if row.kind != "video" {
            return Err("Only videos can be cut.".into());
        }
        let (start, len) = cut_range(req.start, req.end, row.duration_ms)?;
        let server = Server::start().map_err(|e| format!("The video tool couldn't be prepared ({e})."))?;
        let url = serve_row(&server, s, &row, 0)?;
        let stop = || cancel.load(Ordering::SeqCst) || s.is_closed();
        let mut on_time = |t: f64| {
            progress(&ToolProgress { task: "cut", done: 0, total: 1, name: row.name.clone(), fraction: (t / len).clamp(0.0, 1.0) });
        };
        let size = (row.width, row.height);
        let job = Run::big("cutting");
        let out = if req.exact {
            run_h264(&tool, job, &|card| cut_args(&tool, &url, start, len, CutWay::Exact, size, card), None, &stop, &mut on_time)?
        } else {
            match run(&tool, job, &cut_args(&tool, &url, start, len, CutWay::Copy { audio_aac: false }, size, false), None, &stop, &mut on_time) {
                Ok(o) => o,
                Err(e) if e == STOPPED => return Err(e),
                // Sound an MP4 can't hold (e.g. Vorbis from a WebM): only the sound is made again.
                Err(_) => run(&tool, job, &cut_args(&tool, &url, start, len, CutWay::Copy { audio_aac: true }, size, false), None, &stop, &mut on_time)
                    .map_err(|e| if e == STOPPED { e } else { format!("“Fast” doesn't work for this video's format ({e}). Try “Exact”.") })?,
            }
        };
        drop(server);
        let out = mp4box::add_index(out);
        let dims = match (row.width, row.height) {
            (Some(w), Some(h)) if w > 0 && h > 0 && !req.exact => Some((w as u32, h as u32)),
            (Some(w), Some(h)) if w > 0 && h > 0 => Some((even(w as f64), even(h as f64))),
            _ => None,
        };
        let before: i64 = s.db().query_row("SELECT IFNULL(MAX(id), 0) FROM media", [], |r| r.get(0)).map_err(|e| e.to_string())?;
        let id = save_result(s, row.folder, &done.name, &out, Some(row.id), dims, Some((len * 1000.0).round() as i64))?;
        s.save()?;
        Ok((id, id <= before))
    })();
    match res {
        Ok((id, reused)) => {
            done.id = Some(id);
            done.reused = reused;
            progress(&ToolProgress { task: "cut", done: 1, total: 1, name: done.name.clone(), fraction: 1.0 });
        }
        Err(e) if e == STOPPED => done.cancelled = true,
        Err(e) => done.error = Some(e),
    }
    done
}

// ---- tiny preview clips -----------------------------------------------------------------

/// Long side of a preview clip, in pixels (previews.ts CLIP_LONG_SIDE). Up to December 2026 it
/// was 426: those are made again (cmd_media.rs `OLD_CLIP`).
pub const TINY_LONG_SIDE: u32 = 960;
/// About what a clip may take (bits per second).
const TINY_BITRATE: u64 = 1_500_000;
/// Decoders and encoders of a small background run use this many threads: it isn't slower than all of
/// them on a busy PC (four pieces are read at once), and everything else stays smooth.
const FEW_THREADS: &str = "2";
/// A clip of a GIF: at most this much of it, and short ones go round until it is this long (ms), so
/// the player starts over less often.
const GIF_CLIP_MOST: u64 = 15_000;
const GIF_CLIP_LEAST: u64 = 4_000;
/// What shows through a GIF's see-through parts: the colour of a tile.
const TILE_COLOUR: &str = "0x1a1d22";

/// Cells of a frame strip, and the long side of one (previews.ts, tinyclip.ts).
const STRIP: (usize, usize) = (8, 6);
const STRIP_CELL: u32 = 240;

/// What to make of a video for the grid, planned by the window (previews.ts),
/// so both ways (here, or in the window) take the same moments.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewPlan {
    /// Where each piece starts (seconds).
    pub starts: Vec<f64>,
    /// The tiny clip: this much of each piece (seconds).
    pub piece: f64,
    /// The frame strip: `per` frames from each piece, one every `step` seconds.
    pub step: f64,
    pub per: usize,
    /// Which of the two are wanted.
    pub strip: bool,
    pub tiny: bool,
}

impl PreviewPlan {
    fn sane(&self) -> bool {
        let n = self.starts.len();
        (1..=8).contains(&n)
            && self.starts.iter().all(|t| t.is_finite() && *t >= 0.0)
            && (self.strip || self.tiny)
            && (!self.tiny || (0.2..=10.0).contains(&self.piece))
            && (!self.strip || (self.step.is_finite() && self.step > 0.0 && self.step * self.per as f64 <= 20.0 && n * self.per == STRIP.0 * STRIP.1))
    }
}

/// ffmpeg arguments for a video's tiny preview clip and / or its frame strip,
/// in one run: the pieces are decoded once and used for both. The clip (joined
/// pieces, small, silent) goes to stdout: H.264 in a fragmented MP4 when this
/// ffmpeg has an H.264 encoder (the Windows window decodes it in hardware),
/// else VP9 or VP8 in WebM. The strip (one picture of 8 × 6 frames) goes to
/// `sink` when both are made, else to stdout.
fn preview_args(tool: &Tool, url: &str, p: &PreviewPlan, sink: &str, card: bool) -> Result<Vec<String>, String> {
    let mut a: Vec<String> = Vec::new();
    let long = (if p.tiny { p.piece } else { 0.0 }).max(if p.strip { p.step * p.per as f64 } else { 0.0 });
    for s in &p.starts {
        // Input seeking: jumps to the keyframe before, then decodes only from there.
        a.extend(["-threads".into(), FEW_THREADS.into(), "-ss".into(), format!("{s:.3}"), "-t".into(), format!("{long:.3}"), "-i".into(), url.to_string()]);
    }
    // `side` on the long side, even numbers.
    let small = |side: u32| format!("scale=w='if(gte(iw,ih),{side},-2)':h='if(gte(iw,ih),-2,{side})':flags=bicubic,setsar=1");
    let mut graph = String::new();
    for i in 0..p.starts.len() {
        let (clip, strip) = if p.tiny && p.strip {
            graph.push_str(&format!("[{i}:v:0]split[a{i}][b{i}];"));
            (format!("[a{i}]"), format!("[b{i}]"))
        } else {
            (format!("[{i}:v:0]"), format!("[{i}:v:0]"))
        };
        if p.tiny {
            // The video's own frame rate up to 30 a second, every second (third…) frame of a faster one: no
            // uneven steps. Every piece exactly as many frames, also when a frame is missing at its end.
            graph.push_str(&format!(
                "{clip}setpts=PTS-STARTPTS,fps=fps='if(between(source_fps,1,240),source_fps/ceil(source_fps/30.5),30)',\
                 tpad=stop_mode=clone:stop_duration=1,trim=duration={:.3},{},format=yuv420p[v{i}];",
                p.piece,
                clip_scale()
            ));
        }
        if p.strip {
            // The frame that is showing at each moment ("up": never one that comes later), and always `per` of them.
            let (rate, per) = (1.0 / p.step, p.per);
            graph.push_str(&format!(
                "{strip}fps=fps={rate:.6}:start_time=0:round=up,tpad=stop_mode=clone:stop={per},trim=end_frame={per},{},format=yuv420p[s{i}];",
                small(STRIP_CELL)
            ));
        }
    }
    let joined = |l: &str| (0..p.starts.len()).map(|i| format!("[{l}{i}]")).collect::<String>() + &format!("concat=n={}:v=1:a=0", p.starts.len());
    let mut ends = Vec::new();
    if p.tiny {
        ends.push(format!("{}[out]", joined("v")));
    }
    if p.strip {
        ends.push(format!("{},tile={}x{}[strip]", joined("s"), STRIP.0, STRIP.1));
    }
    graph.push_str(&ends.join(";"));
    let push = |a: &mut Vec<String>, v: &[&str]| a.extend(v.iter().map(|x| x.to_string()));
    push(&mut a, &["-filter_complex_threads", "1", "-filter_complex", &graph]);
    if p.tiny {
        // A keyframe at the start of every piece: every `piece` × frame rate frames (n / t is the frame rate).
        a.extend(clip_output(tool, card, &format!("expr:if(n,not(mod(n,ceil({:.3}*n/t-0.001))),1)", p.piece))?);
    }
    if p.strip {
        push(&mut a, &["-map", "[strip]", "-frames:v", "1"]);
        if tool.has("libwebp") {
            push(&mut a, &["-c:v", "libwebp", "-quality", "80", "-f", "webp"]);
        } else {
            push(&mut a, &["-c:v", "mjpeg", "-q:v", "3", "-pix_fmt", "yuvj420p", "-f", "image2pipe"]);
        }
        a.push(if p.tiny { sink.to_string() } else { "pipe:1".into() });
    }
    Ok(a)
}

/// The size of a preview clip: [`TINY_LONG_SIDE`] on the long side, never bigger than the original, even numbers.
fn clip_scale() -> String {
    let side = TINY_LONG_SIDE;
    format!(
        "scale=w='2*trunc(max(2,if(gte(iw,ih),min({side},iw),iw*min({side},ih)/ih))/2+0.01)':\
         h='2*trunc(max(2,if(gte(iw,ih),ih*min({side},iw)/iw,min({side},ih)))/2+0.01)':flags=bicubic,setsar=1"
    )
}

/// The end of the arguments for a preview clip: silent, H.264 (or VP9 / VP8) without B-frames, to stdout.
/// `keys`: where keyframes go (ffmpeg's -force_key_frames).
fn clip_output(tool: &Tool, card: bool, keys: &str) -> Result<Vec<String>, String> {
    let mut a: Vec<String> = Vec::new();
    let push = |a: &mut Vec<String>, v: &[&str]| a.extend(v.iter().map(|x| x.to_string()));
    push(&mut a, &["-map", "[out]", "-an", "-sn", "-dn", "-map_metadata", "-1"]);
    let (most, buffer) = ((TINY_BITRATE * 11 / 10).to_string(), (TINY_BITRATE * 2).to_string());
    let mp4 = card || tool.has("libx264") || tool.has("libopenh264") || tool.has("h264_mf");
    if mp4 {
        a.extend(h264_args(tool, card, 26, TINY_BITRATE));
        if card {
            push(&mut a, &["-forced-idr", "1", "-maxrate", &most, "-bufsize", &buffer]);
        } else if tool.has("libx264") {
            // Quicker for a clip this size.
            for (from, to) in [("medium", "veryfast"), ("high", "main")] {
                if let Some(i) = a.iter().position(|x| x == from) {
                    a[i] = to.into();
                }
            }
            push(&mut a, &["-bf", "0", "-maxrate", &most, "-bufsize", &buffer]);
        }
    } else if tool.has("libvpx-vp9") {
        push(&mut a, &["-c:v", "libvpx-vp9", "-b:v", &TINY_BITRATE.to_string(), "-crf", "34", "-deadline", "realtime", "-cpu-used", "8", "-row-mt", "1"]);
    } else if tool.has("libvpx") {
        push(&mut a, &["-c:v", "libvpx", "-b:v", &TINY_BITRATE.to_string(), "-deadline", "realtime", "-cpu-used", "8"]);
    } else {
        return Err("this copy of the video tool can't make small videos".into());
    }
    push(&mut a, &["-threads", FEW_THREADS, "-g", "300", "-force_key_frames", keys]);
    if mp4 {
        push(&mut a, &["-movflags", FRAG_MP4, "-f", "mp4", "pipe:1"]);
    } else {
        push(&mut a, &["-f", "webm", "pipe:1"]);
    }
    Ok(a)
}

/// A video's small stand-ins for the grid, in memory.
#[derive(Default)]
pub struct Previews {
    /// The frame strip (WebP, or JPEG).
    pub strip: Option<Zeroizing<Vec<u8>>>,
    /// The tiny clip (MP4, or WebM).
    pub tiny: Option<Zeroizing<Vec<u8>>>,
}

/// Make a video's tiny preview clip and / or frame strip with ffmpeg, in memory.
pub fn make_previews(s: &Arc<Session>, tool_path: &Path, item: i64, plan: &PreviewPlan) -> Result<Previews, String> {
    if !plan.sane() {
        return Err("Those pieces don't make a preview clip.".into());
    }
    let tool = Tool::probe(tool_path)?;
    let row = load_row(s, item)?;
    if row.kind != "video" {
        return Err("Only videos get preview clips.".into());
    }
    let server = Server::start().map_err(|e| format!("The video tool couldn't be prepared ({e})."))?;
    let url = serve_row(&server, s, &row, 0)?;
    let sink = Arc::new(Sink::default());
    let to = server.add("strip", Source::Sink(sink.clone()));
    let stop = || s.is_closed();
    let out = if plan.tiny {
        // (Both can be made, or neither: asked before anything runs.)
        preview_args(&tool, &url, plan, &to, false).or_else(|e| if tool.card() { Ok(Vec::new()) } else { Err(e) })?;
        let args = |card: bool| {
            // Tried again without the graphics card: a strip the first try sent isn't taken for this one's.
            let _ = sink.take(Duration::ZERO);
            preview_args(&tool, &url, plan, &to, card).unwrap_or_default()
        };
        run_h264(&tool, Run::small("preview clips"), &args, None, &stop, &mut |_| {})?
    } else {
        run(&tool, Run::small("preview clips"), &preview_args(&tool, &url, plan, &to, false)?, None, &stop, &mut |_| {})?
    };
    let mut made = Previews::default();
    if plan.tiny {
        if plan.strip {
            // (Sent before ffmpeg ended; the last of it may still be on its way in.)
            made.strip = sink.take(Duration::from_secs(10));
        }
        made.tiny = Some(out);
    } else {
        made.strip = Some(out);
    }
    drop(server);
    if made.tiny.as_ref().is_some_and(|b| crate::protocol::tiny_mime(b).is_none()) || made.strip.as_ref().is_some_and(|b| crate::picture::image_mime(b).is_none()) {
        return Err("the video tool made something unexpected".into());
    }
    Ok(made)
}

// ---- preview clips of GIFs -------------------------------------------------------------------

/// How long each frame of a GIF or animated WebP shows (ms), as browsers play it: a frame said to
/// last 10 ms or less gets 100. Reads only the file's structure, and no further than
/// [`GIF_CLIP_MOST`]. A damaged end is left out; anything else than these two gives an empty list.
fn frame_delays(r: &mut dyn Read) -> Vec<u64> {
    fn skip(r: &mut dyn Read, n: u64) -> bool {
        io::copy(&mut r.take(n), &mut io::sink()).is_ok_and(|k| k == n)
    }
    /// A GIF's data blocks, up to the empty one that ends them.
    fn skip_blocks(r: &mut dyn Read) -> bool {
        let mut n = [0u8; 1];
        while r.read_exact(&mut n).is_ok() {
            if n[0] == 0 {
                return true;
            }
            if !skip(r, n[0] as u64) {
                return false;
            }
        }
        false
    }
    let palette = |flags: u8| if flags & 0x80 != 0 { 3u64 << ((flags & 7) + 1) } else { 0 };
    let shown = |ms: u64| if ms <= 10 { 100 } else { ms };
    let mut out: Vec<u64> = Vec::new();
    let mut sum = 0;
    let mut head = [0u8; 12];
    if r.read_exact(&mut head).is_err() {
        return out;
    }
    if head.starts_with(b"RIFF") && head.ends_with(b"WEBP") {
        let mut chunk = [0u8; 8];
        while sum < GIF_CLIP_MOST && r.read_exact(&mut chunk).is_ok() {
            let len = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]) as u64;
            let mut left = len + (len & 1);
            if chunk.starts_with(b"ANMF") && len >= 16 {
                // Place and size (12 bytes), then how long it shows (3 bytes).
                let mut frame = [0u8; 16];
                if r.read_exact(&mut frame).is_err() {
                    break;
                }
                left -= 16;
                let ms = shown(u32::from_le_bytes([frame[12], frame[13], frame[14], 0]) as u64);
                out.push(ms);
                sum += ms;
            }
            if !skip(r, left) {
                break;
            }
        }
        return out;
    }
    // "GIF89a", width, height, flags, background; the shape of pixels (1 byte) is still to come.
    if !head.starts_with(b"GIF8") || !skip(r, 1 + palette(head[10])) {
        return out;
    }
    let mut delay = 0;
    let mut kind = [0u8; 1];
    while sum < GIF_CLIP_MOST && r.read_exact(&mut kind).is_ok() {
        match kind[0] {
            // An extension; the "graphic control" one says how long the next frame shows.
            0x21 => {
                if r.read_exact(&mut kind).is_err() {
                    break;
                }
                if kind[0] == 0xf9 {
                    let mut b = [0u8; 5];
                    if r.read_exact(&mut b).is_err() {
                        break;
                    }
                    delay = u16::from_le_bytes([b[2], b[3]]) as u64 * 10;
                }
                if !skip_blocks(r) {
                    break;
                }
            }
            // A frame: place, size and flags, its own palette, the code size, the data.
            0x2c => {
                let mut b = [0u8; 9];
                if r.read_exact(&mut b).is_err() || !skip(r, palette(b[8]) + 1) || !skip_blocks(r) {
                    break;
                }
                let ms = shown(delay);
                out.push(ms);
                sum += ms;
                delay = 0;
            }
            _ => break,
        }
    }
    out
}

/// How a GIF's clip is timed: one frame every `step` ms, `frames` of them for one time round,
/// and `rounds` times round.
#[derive(Debug, Clone, Copy, PartialEq)]
struct GifTiming {
    step: f64,
    frames: u64,
    rounds: u64,
}

/// None: it doesn't move.
fn gif_timing(delays: &[u64]) -> Option<GifTiming> {
    if delays.len() < 2 {
        return None;
    }
    let sum = delays.iter().sum::<u64>();
    let total = sum.min(GIF_CLIP_MOST);
    // Steps every frame's time is a whole number of: exactly the GIF's own timing. Never more than about 30 a second.
    let gcd = delays.iter().fold(0u64, |a, &b| {
        let (mut a, mut b) = (a, b);
        while b > 0 {
            (a, b) = (b, a % b);
        }
        a
    });
    let same = delays.iter().all(|d| *d == delays[0]);
    let step = if gcd >= 30 {
        // (Not less than 5 a second, for players that wait for the next frame.)
        gcd as f64 / gcd.div_ceil(200) as f64
    } else if same {
        // Faster than that: every second (third) frame.
        (gcd * 30u64.div_ceil(gcd)) as f64
    } else {
        1000.0 / 30.0
    };
    let frames = ((total as f64 / step).round() as u64).max(1);
    let rounds = if sum > GIF_CLIP_MOST { 1 } else { GIF_CLIP_LEAST.div_ceil(total.max(1)).max(1) };
    Some(GifTiming { step, frames, rounds })
}

/// ffmpeg arguments for a GIF's clip: the whole of it, on the colour of a tile.
fn gif_clip_args(tool: &Tool, url: &str, t: GifTiming, card: bool) -> Result<Vec<String>, String> {
    let n = t.frames;
    let again = if t.rounds > 1 { format!("loop=loop={}:size={n}:start=0,", t.rounds - 1) } else { String::new() };
    let graph = format!(
        "[0:v:0]fps=fps={:.6}:start_time=0,tpad=stop_mode=clone:stop={n},trim=end_frame={n},{},format=rgba,split[a][b];\
         [a]drawbox=c={TILE_COLOUR}:t=fill:replace=1[back];[back][b]overlay=format=rgb,\
         scale=out_color_matrix=bt709:out_range=tv,format=yuv420p,{again}setparams=colorspace=bt709:color_primaries=bt709:color_trc=bt709[out]",
        1000.0 / t.step,
        clip_scale()
    );
    let mut a: Vec<String> = ["-threads", FEW_THREADS, "-i", url, "-filter_complex_threads", "1", "-filter_complex", &graph].map(String::from).to_vec();
    a.extend(clip_output(tool, card, "expr:eq(n,0)")?);
    Ok(a)
}

/// A GIF (or animated WebP) as a small silent video for the grid, in memory: one time round from
/// start to end (the first 15 seconds of a long one). None: it is a picture that doesn't move.
pub fn make_gif_clip(s: &Arc<Session>, tool_path: &Path, item: i64) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
    let tool = Tool::probe(tool_path)?;
    let row = load_row(s, item)?;
    if row.kind != "gif" {
        return Err("Only GIFs get this kind of clip.".into());
    }
    let oid = ObjectId::from_hex(&row.object).map_err(|e| e.to_string())?;
    let file = s.vault().open_object(ObjectKind::Media, &oid).map_err(|e| e.to_string())?;
    let delays = frame_delays(&mut BufReader::with_capacity(256 * 1024, file));
    if delays.is_empty() {
        return Err("it isn't a GIF".into());
    }
    let Some(timing) = gif_timing(&delays) else { return Ok(None) };
    let server = Server::start().map_err(|e| format!("The video tool couldn't be prepared ({e})."))?;
    let url = serve_row(&server, s, &row, 0)?;
    gif_clip_args(&tool, &url, timing, false).or_else(|e| if tool.card() { Ok(Vec::new()) } else { Err(e) })?;
    let args = |card: bool| gif_clip_args(&tool, &url, timing, card).unwrap_or_default();
    let out = run_h264(&tool, Run::small("the preview clip of a GIF"), &args, None, &|| s.is_closed(), &mut |_| {})?;
    drop(server);
    if crate::protocol::tiny_mime(&out).is_none() {
        return Err("the video tool made something unexpected".into());
    }
    Ok(Some(out))
}

// ---- one frame, for a thumbnail --------------------------------------------------------------

/// A frame of a video (or a picture) the window couldn't show, with what is known about the file.
pub struct Still {
    pub picture: crate::picture::Rgb,
    /// As it is shown (after its rotation).
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub duration_ms: Option<i64>,
}

/// "Duration: 00:01:02.50" in ffmpeg's description, in milliseconds.
fn duration_in(text: &str) -> Option<i64> {
    let t = text.split("Duration: ").nth(1)?.split([',', ' ']).next()?;
    let mut p = t.split(':');
    let (h, m, s) = (p.next()?.parse::<f64>().ok()?, p.next()?.parse::<f64>().ok()?, p.next()?.parse::<f64>().ok()?);
    let ms = ((h * 3600.0 + m * 60.0 + s) * 1000.0).round() as i64;
    (ms > 0).then_some(ms)
}

/// One frame decoded by ffmpeg (about 10 % in, at most 5 s, as the window takes
/// it), for items the window's own decoders can't read.
pub fn still(s: &Arc<Session>, tool_path: &Path, item: i64) -> Result<Still, String> {
    let tool = Tool::probe(tool_path)?;
    let row = load_row(s, item)?;
    if !matches!(row.kind.as_str(), "video" | "gif" | "image") {
        return Err("Only pictures and videos have a frame to show.".into());
    }
    let server = Server::start().map_err(|e| format!("The video tool couldn't be prepared ({e})."))?;
    let url = serve_row(&server, s, &row, 0)?;
    let about = describe(&tool, &url);
    let duration_ms = if row.kind == "video" { duration_in(&about).or(row.duration_ms) } else { None };
    let at = duration_ms.map_or(0.0, |ms| (ms as f64 / 10_000.0).min(5.0));
    let frame = |at: f64| {
        let mut a: Vec<String> = Vec::new();
        if at > 0.05 {
            a.extend(["-ss".into(), format!("{at:.3}")]);
        }
        a.extend(["-i".into(), url.clone()]);
        if !is_tiled_picture(&row.ext) {
            a.extend(["-map".into(), "0:v:0".into()]);
        }
        a.extend(["-frames:v".into(), "1".into(), "-vf".into()]);
        a.push("scale=w='if(gte(iw,ih),min(640,iw),-1)':h='if(gte(iw,ih),-1,min(640,ih))':flags=lanczos,format=rgb24".into());
        a.extend(["-c:v", "png", "-f", "image2pipe", "pipe:1"].map(String::from));
        run(&tool, Run::small("a frame for a thumbnail"), &a, None, &|| s.is_closed(), &mut |_| {})
    };
    // (Nothing there, e.g. the stated length is wrong: the very first frame.)
    let png = match frame(at) {
        Err(e) if e != STOPPED && at > 0.05 => frame(0.0)?,
        r => r?,
    };
    drop(server);
    let picture = crate::picture::decode(&png)?;
    let quarter = (rotation_in(&about) / 90.0).round() as i64 % 2 != 0;
    let size = size_in(&about).map(|(w, h)| if quarter { (h as i64, w as i64) } else { (w as i64, h as i64) });
    Ok(Still { picture, width: size.map(|x| x.0), height: size.map(|x| x.1), duration_ms })
}

/// Prepared 3D (video3d.rs): ffmpeg decoding a video item's frames as raw RGBA at
/// `w` × `h` to stdout, from `start` seconds on, every frame once (none added or
/// dropped), with each frame's time on stderr (showinfo, "pts_time:"). Times count
/// from the start of the video, as the window's player counts them. The server
/// must be kept until the child is done.
pub(crate) fn spawn_frames(s: &Arc<Session>, tool_path: &Path, item: i64, w: u32, h: u32, start: f64) -> Result<(std::process::Child, Server), String> {
    let tool = Tool::probe(tool_path)?;
    let row = load_row(s, item)?;
    if row.kind != "video" {
        return Err("Only videos are prepared this way.".into());
    }
    // ffmpeg waits while the models work on a block of frames (a minute and more with the big ones): with
    // the usual time limit its input was closed, it took that for the end of the video, and the rest had no 3D.
    let server = Server::with_patience(None).map_err(|e| format!("The video tool couldn't be prepared ({e})."))?;
    let url = serve_row(&server, s, &row, 0)?;
    let mut c = command(&tool.path);
    c.args(["-hide_banner", "-nostdin", "-nostats", "-loglevel", "info"]);
    if start > 0.0 {
        c.args(["-ss".to_string(), format!("{start:.3}")]);
    }
    c.args(["-copyts", "-start_at_zero", "-i", url.as_str(), "-map", "0:v:0", "-an", "-sn", "-dn"]);
    c.args(["-vf".to_string(), format!("scale={w}:{h}:flags=bicubic,format=rgba,showinfo")]);
    if tool.new_options {
        c.args(["-fps_mode", "passthrough"]);
    } else {
        c.args(["-vsync", "passthrough"]);
    }
    c.args(["-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"]);
    let child = c
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("The video tool couldn't be started ({e})."))?;
    Ok((child, server))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{library, session};

    #[test]
    fn frames_for_prepared_3d() {
        let Some(ffmpeg) = test_tool() else {
            eprintln!("ffmpeg not found: skipped");
            return;
        };
        let t = tempfile::tempdir().unwrap();
        let s = vault(&t);
        let video = make(&ffmpeg, &["-f", "lavfi", "-i", "testsrc2=size=320x180:rate=25:duration=2", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-f", "mp4", "-movflags", "frag_keyframe+empty_moov", "pipe:1"]);
        let id = import::add_bytes(&s, None, "clip.mp4", &video).unwrap();
        for (start, want) in [(0.0, 50i64), (1.0, 25)] {
            let (child, server) = spawn_frames(&s, &ffmpeg, id, 64, 36, start).unwrap();
            // Both pipes read at once (one full pipe would stop ffmpeg).
            let o = child.wait_with_output().unwrap();
            drop(server);
            let out = o.stdout;
            let err = String::from_utf8_lossy(&o.stderr).into_owned();
            assert_eq!(out.len() % (64 * 36 * 4), 0);
            let frames = (out.len() / (64 * 36 * 4)) as i64;
            let times: Vec<f64> = err.lines().filter(|l| l.contains("showinfo") && l.contains(" n:")).filter_map(crate::video3d::pts_time).collect();
            assert_eq!(times.len() as i64, frames, "{err}");
            assert!((frames - want).abs() <= 2, "{frames} frames from {start}");
            // Counted from the start of the video, also when starting later.
            assert!((times[0] - start).abs() < 0.05, "{times:?}");
            assert!(times.windows(2).all(|w| w[1] > w[0]));
        }
        assert!(spawn_frames(&s, &ffmpeg, 999_999, 64, 36, 0.0).is_err());
    }

    #[test]
    fn tiny_clips_through_memory() {
        let Some(ffmpeg) = test_tool() else {
            eprintln!("ffmpeg not found: skipped");
            return;
        };
        let t = tempfile::tempdir().unwrap();
        let s = vault(&t);
        let video = make(&ffmpeg, &["-f", "lavfi", "-i", "testsrc2=size=640x360:rate=30:duration=12", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-g", "60", "-f", "mp4", "-movflags", "frag_keyframe+empty_moov", "pipe:1"]);
        let id = import::add_bytes(&s, None, "clip.mp4", &video).unwrap();
        let plan = PreviewPlan { starts: vec![1.0, 4.0, 7.0, 10.0], piece: 1.25, step: 0.125, per: 12, strip: false, tiny: true };
        let made = make_previews(&s, &ffmpeg, id, &plan).unwrap();
        assert!(made.strip.is_none());
        let out = made.tiny.unwrap().to_vec();
        assert_eq!(crate::protocol::tiny_mime(&out), Some("video/mp4"));
        // About 1.5 Mbit/s at most: 5 seconds.
        assert!(out.len() < 1_300_000, "{} bytes", out.len());
        assert!(decodes(&ffmpeg, &out));
        // Never bigger than the video.
        assert_eq!(size_of(&ffmpeg, &out), Some((640, 360)));
        // 30 frames a second, a keyframe at the start of every piece, nothing out of order.
        let f = clip_frames(&ffmpeg, &out);
        assert_eq!(f.len(), 4 * 38);
        assert!([0, 38, 76, 114].iter().all(|i| f[*i].1 == 'I'), "{f:?}");
        assert!(f.iter().all(|f| f.1 != 'B'));
        for bad in [
            PreviewPlan { starts: vec![], ..plan.clone() },
            PreviewPlan { starts: vec![f64::NAN], ..plan.clone() },
            PreviewPlan { strip: true, per: 7, ..plan.clone() },
            PreviewPlan { strip: true, step: 0.0, ..plan.clone() },
            PreviewPlan { tiny: false, ..plan.clone() },
        ] {
            assert!(make_previews(&s, &ffmpeg, id, &bad).is_err(), "{bad:?}");
        }
    }

    fn size_of(ffmpeg: &Path, clip: &[u8]) -> Option<(u32, u32)> {
        let tool = Tool::probe(ffmpeg).unwrap();
        let server = Server::start().unwrap();
        let url = server.add("t.mp4", Source::Bytes(Arc::new(Zeroizing::new(clip.to_vec()))));
        probe_size(&tool, &url)
    }

    /// Each frame of a clip: its time (s) and its type (I, P or B), as ffmpeg's showinfo tells them.
    fn clip_frames(ffmpeg: &Path, clip: &[u8]) -> Vec<(f64, char)> {
        let server = Server::start().unwrap();
        let url = server.add("t.mp4", Source::Bytes(Arc::new(Zeroizing::new(clip.to_vec()))));
        let o = Command::new(ffmpeg).args(["-hide_banner", "-nostdin", "-i", &url, "-vf", "showinfo", "-f", "null", "-"]).stdin(Stdio::null()).output().unwrap();
        String::from_utf8_lossy(&o.stderr)
            .lines()
            .filter(|l| l.contains("showinfo") && l.contains(" n:"))
            .filter_map(|l| Some((crate::video3d::pts_time(l)?, l.split(" type:").nth(1)?.chars().next()?)))
            .collect()
    }

    #[test]
    fn preview_clips_are_960_wide_at_the_videos_own_pace() {
        let Some(ffmpeg) = test_tool() else {
            eprintln!("ffmpeg not found: skipped");
            return;
        };
        let t = tempfile::tempdir().unwrap();
        let s = vault(&t);
        // (size, frames a second) of the video → size and frames a second of the clip.
        for (n, (size, rate, want, fps)) in
            [("1920x1080", "25", (960, 540), 25.0), ("1080x1920", "60", (540, 960), 30.0), ("321x181", "24", (320, 180), 24.0)].into_iter().enumerate()
        {
            let video = make(&ffmpeg, &["-f", "lavfi", "-i", &format!("testsrc2=size={size}:rate={rate}:duration=7"), "-c:v", "mpeg4", "-q:v", "8", "-f", "mp4", "-movflags", "frag_keyframe+empty_moov", "pipe:1"]);
            let id = import::add_bytes(&s, None, &format!("{n}.mp4"), &video).unwrap();
            let plan = PreviewPlan { starts: vec![0.7, 2.3, 3.9, 5.5], piece: 1.5, step: 0.125, per: 12, strip: false, tiny: true };
            let clip = make_previews(&s, &ffmpeg, id, &plan).unwrap().tiny.unwrap();
            assert_eq!(size_of(&ffmpeg, &clip), Some(want), "{size}");
            let f = clip_frames(&ffmpeg, &clip);
            let per = (1.5f64 * fps).ceil() as usize;
            assert_eq!(f.len(), 4 * per, "{size}");
            assert!((f[1].0 - f[0].0 - 1.0 / fps).abs() < 0.002, "{size}: {:?}", &f[..3]);
            let keys: Vec<usize> = f.iter().enumerate().filter(|(_, f)| f.1 == 'I').map(|(i, _)| i).collect();
            for k in 0..4 {
                assert!(keys.contains(&(k * per)), "{size}: keyframes at {keys:?}");
            }
        }
    }

    #[test]
    fn how_long_a_gifs_frames_show() {
        // One pixel, frames of 40 ms, 0 ms (shown for 100) and 250 ms; the second with a palette of its own.
        let mut g = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff".to_vec();
        g.extend(b"\x21\xff\x0bNETSCAPE2.0\x03\x01\x00\x00\x00");
        let frame = |delay: u16, own: bool| {
            let mut f = vec![0x21, 0xf9, 4, 0];
            f.extend(delay.to_le_bytes());
            f.extend([0, 0, 0x2c, 0, 0, 0, 0, 1, 0, 1, 0]);
            f.push(if own { 0x80 } else { 0 });
            f.extend(vec![7u8; if own { 6 } else { 0 }]);
            f.extend([2, 2, 0x44, 1, 0]);
            f
        };
        g.extend(frame(4, false));
        g.extend(frame(0, true));
        g.extend(frame(25, false));
        let whole = [&g[..], &[0x3b]].concat();
        assert_eq!(frame_delays(&mut &whole[..]), [40, 100, 250]);
        // Cut off in its last frame: the ones before it.
        assert_eq!(frame_delays(&mut &g[..g.len() - 2]), [40, 100]);
        assert!(frame_delays(&mut &b"RIFF"[..]).is_empty() && frame_delays(&mut &b"\x89PNG and more of it"[..]).is_empty());
        // An animated WebP.
        let mut w = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\x02\0\0\0\0\0\0\0\0\0".to_vec();
        for ms in [70u8, 30] {
            w.extend(b"ANMF\x13\0\0\0");
            w.extend([0; 12]);
            w.extend([ms, 0, 0, 0, 1, 2, 3, 0]);
        }
        assert_eq!(frame_delays(&mut &w[..]), [70, 30]);
    }

    #[test]
    fn a_gifs_clip_keeps_its_timing() {
        let t = |d: &[u64]| gif_timing(d).unwrap();
        // Its own steps, round and round until it is 4 seconds.
        assert_eq!(t(&[80; 20]), GifTiming { step: 80.0, frames: 20, rounds: 3 });
        assert_eq!(t(&[40, 40, 2000]), GifTiming { step: 40.0, frames: 52, rounds: 2 });
        // 50 a second: every second frame. Uneven quick ones: 30 a second.
        assert_eq!(t(&[20; 300]), GifTiming { step: 40.0, frames: 150, rounds: 1 });
        let odd = t(&[30, 40, 30]);
        assert!((odd.step - 33.33).abs() < 0.01 && odd.frames == 3, "{odd:?}");
        // Slow slides get at least 5 frames a second; a long one its first 15 seconds.
        assert_eq!(t(&[1000, 1000]), GifTiming { step: 200.0, frames: 10, rounds: 2 });
        assert_eq!(t(&[100; 400]), GifTiming { step: 100.0, frames: 150, rounds: 1 });
        assert_eq!(gif_timing(&[100]), None);
    }

    #[test]
    fn gifs_become_small_videos_of_the_whole_loop() {
        let Some(ffmpeg) = test_tool() else {
            eprintln!("ffmpeg not found: skipped");
            return;
        };
        let t = tempfile::tempdir().unwrap();
        let s = vault(&t);
        // 1.6 seconds at 12.5 a second, 1200 wide.
        let gif = make(&ffmpeg, &["-f", "lavfi", "-i", "testsrc2=size=1200x600:rate=25/2:duration=1.6", "-f", "gif", "pipe:1"]);
        let id = import::add_bytes(&s, None, "a.gif", &gif).unwrap();
        let clip = make_gif_clip(&s, &ffmpeg, id).unwrap().unwrap();
        assert_eq!(size_of(&ffmpeg, &clip), Some((960, 480)));
        let f = clip_frames(&ffmpeg, &clip);
        assert_eq!(f.len(), 60, "three times round");
        assert!(f.iter().enumerate().all(|(i, f)| (f.0 - i as f64 * 0.08).abs() < 0.002 && f.1 != 'B'), "{f:?}");
        // A see-through one lies on the colour of a tile.
        let clear = make(&ffmpeg, &[
            "-f", "lavfi", "-i", "color=c=red:s=64x64:r=10:d=0.5,format=rgba,geq=r=255:g=0:b=0:a='if(gt(X,40),255,0)'",
            "-filter_complex", "split[a][b];[a]palettegen=reserve_transparent=1[p];[b][p]paletteuse", "-f", "gif", "pipe:1",
        ]);
        let id = import::add_bytes(&s, None, "b.gif", &clear).unwrap();
        let clip = make_gif_clip(&s, &ffmpeg, id).unwrap().unwrap();
        let server = Server::start().unwrap();
        let url = server.add("c.mp4", Source::Bytes(Arc::new(clip)));
        let px = make(&ffmpeg, &["-i", &url, "-frames:v", "1", "-vf", "crop=2:2:4:4,format=rgb24", "-f", "rawvideo", "pipe:1"]);
        assert!(px[..3].iter().zip([0x1a, 0x1d, 0x22]).all(|(a, b)| a.abs_diff(b) <= 4), "{:?}", &px[..3]);
        // One that doesn't move has no clip; a video isn't one.
        let still = make(&ffmpeg, &["-f", "lavfi", "-i", "testsrc2=size=64x64:rate=5:duration=1", "-frames:v", "1", "-f", "gif", "pipe:1"]);
        let id = import::add_bytes(&s, None, "c.gif", &still).unwrap();
        assert!(make_gif_clip(&s, &ffmpeg, id).unwrap().is_none());
        assert!(make_gif_clip(&s, &ffmpeg, 999_999).is_err());
    }

    /// Grey of the middle of strip cell `k`.
    fn cell_grey(p: &crate::picture::Rgb, k: usize) -> f64 {
        let (cw, ch) = (p.w / STRIP.0, p.h / STRIP.1);
        let (x0, y0) = (k % STRIP.0 * cw + cw / 4, k / STRIP.0 * ch + ch / 4);
        let mut sum = 0.0;
        for y in y0..y0 + ch / 2 {
            for x in x0..x0 + cw / 2 {
                sum += p.px[(y * p.w + x) * 3 + 1] as f64;
            }
        }
        sum / (ch / 2 * (cw / 2)) as f64
    }

    #[test]
    fn strip_and_clip_come_out_of_one_run_at_the_right_moments() {
        let Some(ffmpeg) = test_tool() else {
            eprintln!("ffmpeg not found: skipped");
            return;
        };
        let t = tempfile::tempdir().unwrap();
        let s = vault(&t);
        // A video that gets brighter by the second, so a frame's grey says when it is from.
        let grey = |secs: u32| {
            make(&ffmpeg, &[
                "-f", "lavfi", "-i", &format!("color=c=black:size=320x180:rate=25:duration={secs},geq=lum='16+200*T/{secs}':cb=128:cr=128"),
                "-c:v", "libx264", "-pix_fmt", "yuv420p", "-g", "50", "-f", "mp4", "-movflags", "frag_keyframe+empty_moov", "pipe:1",
            ])
        };
        for (secs, plan) in [
            (20, PreviewPlan { starts: vec![2.0, 6.6, 11.2, 15.8], piece: 1.5, step: 0.125, per: 12, strip: true, tiny: true }),
            (4, PreviewPlan { starts: vec![0.0], piece: 3.95, step: 4.0 / 48.0, per: 48, strip: true, tiny: true }),
        ] {
            let id = import::add_bytes(&s, None, &format!("{secs}.mp4"), &grey(secs)).unwrap();
            let both = make_previews(&s, &ffmpeg, id, &plan).unwrap();
            assert!(decodes(&ffmpeg, &both.tiny.unwrap()));
            let strip = crate::picture::decode(&both.strip.unwrap()).unwrap();
            assert_eq!((strip.w % STRIP.0, strip.h % STRIP.1), (0, 0));
            assert!((strip.w / STRIP.0) as u32 == STRIP_CELL);
            // The grey against that of the first cell: how much later each one is.
            let at = |k: usize| plan.starts[k / plan.per] + (k % plan.per) as f64 * plan.step;
            let per_second = (cell_grey(&strip, 47) - cell_grey(&strip, 0)) / (at(47) - at(0));
            assert!(per_second > 5.0, "{per_second}");
            for k in 0..48 {
                let late = (cell_grey(&strip, k) - cell_grey(&strip, 0)) / per_second - (at(k) - at(0));
                // (A grey step is a tenth of a second in the long one.)
                assert!(late.abs() < if secs > 10 { 0.25 } else { 0.09 }, "cell {k} of {secs} s is {late:.3} s off");
            }
            // The strip alone (the clip is there already): the same moments.
            let only = make_previews(&s, &ffmpeg, id, &PreviewPlan { tiny: false, ..plan.clone() }).unwrap();
            assert!(only.tiny.is_none());
            let again = crate::picture::decode(&only.strip.unwrap()).unwrap();
            assert!((cell_grey(&again, 20) - cell_grey(&strip, 20)).abs() < 2.0);
        }
    }

    #[test]
    fn a_frame_for_videos_the_window_cannot_show() {
        let Some(ffmpeg) = test_tool() else {
            eprintln!("ffmpeg not found: skipped");
            return;
        };
        let t = tempfile::tempdir().unwrap();
        let s = vault(&t);
        let video = make(&ffmpeg, &["-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=25:duration=3", "-c:v", "mpeg4", "-f", "mp4", "-movflags", "frag_keyframe+empty_moov", "pipe:1"]);
        let id = import::add_bytes(&s, None, "clip.mp4", &video).unwrap();
        let f = still(&s, &ffmpeg, id).unwrap();
        assert_eq!((f.picture.w, f.picture.h), (640, 360));
        assert_eq!((f.width, f.height), (Some(1280), Some(720)));
        assert!(f.duration_ms.is_some_and(|ms| (2900..=3200).contains(&ms)), "{:?}", f.duration_ms);
        let broken = import::add_bytes(&s, None, "broken.mp4", b"\0\0\0\x18ftypisom and then nothing").unwrap();
        assert!(still(&s, &ffmpeg, broken).is_err());
        assert_eq!(duration_in("  Duration: 01:02:03.50, start: 0.0"), Some(3_723_500));
        assert_eq!(duration_in("  Duration: N/A, start: 0.0"), None);
    }

    #[test]
    fn results_sent_in_pieces_arrive_whole_or_not_at_all() {
        let read = |b: &[u8]| read_chunked(&mut BufReader::new(b)).map(|v| v.to_vec());
        assert_eq!(read(b"5\r\nhello\r\n1\r\n!\r\n0\r\n\r\n").unwrap(), b"hello!");
        for bad in [&b"5\r\nhel"[..], b"5\r\nhello\r\n", b"zz\r\n", b"5\r\nhelloXX0\r\n", b"", b"ffffffff\r\n"] {
            assert!(read(bad).is_err(), "{}", String::from_utf8_lossy(bad));
        }
        // Only to the place made for it, and nothing can be read from there.
        let sv = Server::start().unwrap();
        let sink = Arc::new(Sink::default());
        let url = sv.add("strip", Source::Sink(sink.clone()));
        let path = url.split_once(&sv.addr.to_string()).unwrap().1.to_string();
        let ask = |head: String, body: &[u8]| {
            let mut c = TcpStream::connect(sv.addr).unwrap();
            c.write_all(head.as_bytes()).unwrap();
            c.write_all(body).unwrap();
            let mut out = Vec::new();
            let _ = c.read_to_end(&mut out);
            String::from_utf8_lossy(&out).into_owned()
        };
        assert!(ask(format!("POST {path}x HTTP/1.1\r\n\r\n"), b"").starts_with("HTTP/1.1 404"));
        assert!(ask(format!("GET {path} HTTP/1.1\r\n\r\n"), b"").starts_with("HTTP/1.1 405"));
        assert!(sink.take(Duration::ZERO).is_none());
        assert!(ask(format!("POST {path} HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n"), b"3\r\nabc\r\n0\r\n\r\n").starts_with("HTTP/1.1 200"));
        assert_eq!(sink.take(Duration::from_secs(5)).unwrap().to_vec(), b"abc");
    }

    #[test]
    fn rotation_is_read_and_turned() {
        let probe = "Input #0, mov,mp4,m4a,3gp,3g2,mj2, from '(the item)':\n  Stream #0:0[0x1](und): Video: h264 (High), yuv420p, 160x90\n      Metadata:\n        handler_name    : VideoHandler\n      Side data:\n        displaymatrix: rotation of -90.00 degrees\n  Stream #0:1[0x2](und): Audio: aac\n";
        assert_eq!(rotation_in(probe), -90.0);
        assert_eq!(rotation_in("  Stream #0:0: Video: vp9\n  Stream #0:1: Audio: opus\n      displaymatrix: rotation of 90.00 degrees\n"), 0.0);
        assert_eq!(rotation_in(""), 0.0);
        // Clockwise quarter turns lower ffmpeg's (counter-clockwise) angle.
        assert_eq!(rotated_angle(0.0, 1), -90);
        assert_eq!(rotated_angle(0.0, 3), 90);
        assert_eq!(rotated_angle(-90.0, 1), 180);
        assert_eq!(rotated_angle(180.0, 1), 90);
        assert_eq!(rotated_angle(-180.0, 2), 0);
        assert_eq!(rotated_angle(89.6, 1), 0);
        let a = rotate_args("http://x/0.mp4", -90, false);
        assert_eq!(&a[..4], &["-display_rotation:v:0", "-90", "-i", "http://x/0.mp4"]);
        assert!(a.windows(2).any(|w| w == ["-c", "copy"]));
        assert!(!a.iter().any(|x| x == "0:s?"));
        assert!(can_rotate("mp4") && can_rotate("m4v") && !can_rotate("webm"));
    }

    #[test]
    fn video_rotation_is_saved_without_re_encoding() {
        let Some(ff) = test_tool() else {
            eprintln!("ffmpeg not found: skipped");
            return;
        };
        let t = tempfile::tempdir().unwrap();
        let s = vault(&t);
        let video_path = t.path().join("clip.mp4");
        make(&ff, &[
            "-f", "lavfi", "-i", "testsrc=size=160x90:rate=10:duration=1", "-f", "lavfi", "-i", "sine=duration=1",
            "-c:v", "mpeg4", "-c:a", "aac", "-shortest", "-y", video_path.to_str().unwrap(),
        ]);
        let video = std::fs::read(&video_path).unwrap();
        let id = import::add_bytes(&s, None, "clip.mp4", &video).unwrap();
        s.db().execute("UPDATE media SET width = 160, height = 90, duration_ms = 1000 WHERE id = ?", [id]).unwrap();
        let probe = |data: &[u8]| -> String {
            let p = t.path().join("probe.mp4");
            std::fs::write(&p, data).unwrap();
            let o = Command::new(&ff).args(["-hide_banner", "-nostdin", "-i", p.to_str().unwrap()]).stdin(Stdio::null()).output().unwrap();
            String::from_utf8_lossy(&o.stderr).into_owned()
        };
        let packets = |data: &[u8]| -> String {
            let p = t.path().join("packets.mp4");
            std::fs::write(&p, data).unwrap();
            let o = Command::new(&ff)
                .args(["-hide_banner", "-nostdin", "-loglevel", "error", "-i", p.to_str().unwrap(), "-map", "0:v", "-c", "copy", "-f", "framemd5", "-"])
                .stdin(Stdio::null())
                .output()
                .unwrap();
            String::from_utf8_lossy(&o.stdout).lines().filter(|l| !l.starts_with('#')).map(|l| l.rsplit(',').next().unwrap_or("").trim().to_string()).collect::<Vec<_>>().join(",")
        };

        // In the file itself: no video tool needed, and nothing but the matrix changes.
        let r = rotate_video(&s, None, id, 1).unwrap();
        assert!(r.lossless && r.kept.is_none());
        assert_eq!((r.width, r.height), (Some(90), Some(160)));
        let (_, _, turned) = object(&s, id);
        assert_eq!(rotation_in(&probe(&turned)), -90.0, "a quarter turn clockwise");
        assert!(decodes(&ff, &turned));
        assert_eq!(packets(&turned), packets(&video), "the frames are copied, not re-encoded");
        assert!(probe(&turned).contains("Audio:"), "the sound stays");
        assert_eq!(turned.len(), video.len());
        assert!(turned.iter().zip(&video).filter(|(a, b)| a != b).count() <= 36);

        // Turning again builds on the stored rotation.
        let r2 = rotate_video(&s, Some(&ff), id, 1).unwrap();
        assert_eq!(rotation_in(&probe(&object(&s, id).2)).abs(), 180.0);
        crate::rotate::undo(&s, &r2).unwrap();
        crate::rotate::undo(&s, &r).unwrap();
        assert_eq!(object(&s, id).2, video, "back to the original file");

        let webm = import::add_bytes(&s, None, "x.webm", &make(&ff, &["-f", "lavfi", "-i", "testsrc=size=32x32:rate=5:duration=1", "-c:v", "libvpx", "-f", "webm", "pipe:1"])).unwrap();
        assert!(rotate_video(&s, Some(&ff), webm, 1).unwrap_err().contains("MP4"));

        // Two pictures in one file: the video tool does it, and without it the file stays as it is.
        let two_path = t.path().join("two.mp4");
        make(&ff, &[
            "-f", "lavfi", "-i", "testsrc=size=160x90:rate=10:duration=1", "-f", "lavfi", "-i", "testsrc2=size=160x90:rate=10:duration=1",
            "-map", "0:v", "-map", "1:v", "-c:v", "mpeg4", "-y", two_path.to_str().unwrap(),
        ]);
        let two = std::fs::read(&two_path).unwrap();
        let id = import::add_bytes(&s, None, "two.mp4", &two).unwrap();
        assert!(rotate_video(&s, None, id, 1).unwrap_err().contains("video tool"));
        assert_eq!(object(&s, id).2, two);
        let r = rotate_video(&s, Some(&ff), id, 1).unwrap();
        assert_eq!(rotation_in(&probe(&object(&s, id).2)), -90.0);
        // The tool leaves the second picture out: the file from before is in the trash, whole.
        assert!(!r.lossless);
        assert_eq!(object(&s, r.kept.unwrap()).2, two);
        assert_eq!(crate::rotate::clean_retired(&s).unwrap(), 0, "nothing goes at the next unlock");
    }

    fn fake_tool(encoders: &[&str]) -> Tool {
        Tool { path: PathBuf::from("ffmpeg"), version: "7.1".into(), encoders: encoders.iter().map(|e| e.to_string()).collect(), new_options: true, card: OnceLock::new() }
    }

    #[test]
    fn tiled_phone_pictures_are_converted_whole() {
        let tool = fake_tool(&["libx264", "aac"]);
        let row = |ext: &str| Row {
            id: 1, object: String::new(), folder: None, kind: "image".into(), name: format!("IMG_0001.{ext}"), ext: ext.into(),
            width: None, height: None, duration_ms: None,
        };
        for ext in ["heic", "heif", "avif"] {
            let a = convert_args(&tool, &row(ext), Target::Jpg, "u", false).unwrap();
            assert!(!a.iter().any(|x| x == "-map"), "{ext}: {a:?}");
            assert!(a.windows(2).any(|w| w == ["-frames:v", "1"]) && a.last().unwrap() == "pipe:1");
        }
        let a = convert_args(&tool, &row("bmp"), Target::Jpg, "u", false).unwrap();
        assert!(a.windows(2).any(|w| w == ["-map", "0:v:0"]));
        assert_eq!(new_name("IMG_0001.HEIC", "jpg"), "IMG_0001.jpg");
    }

    #[test]
    fn cut_arguments() {
        let tool = fake_tool(&["libx264", "aac"]);
        let has = |a: &[String], pair: [&str; 2]| a.windows(2).any(|w| w == pair);
        // Exact: seek before -i (fast and still frame-exact when re-encoding), H.264 CRF 18, AAC.
        let a = cut_args(&tool, "http://x/0.mp4", 12.5, 3.25, CutWay::Exact, (Some(1920), Some(1080)), false);
        assert_eq!(&a[..6], &["-ss", "12.500", "-t", "3.250", "-i", "http://x/0.mp4"]);
        assert!(has(&a, ["-c:v", "libx264"]) && has(&a, ["-crf", "18"]) && has(&a, ["-c:a", "aac"]) && has(&a, ["-bf", "0"]));
        assert!(has(&a, ["-map", "0:a:0?"]), "videos without sound work too");
        assert!(has(&a, ["-movflags", FRAG_MP4]) && a.ends_with(&["-f".into(), "mp4".into(), "pipe:1".into()]));
        assert!(!a.iter().any(|x| x == "copy"));
        // Fast: everything copied, timestamps start at zero.
        let f = cut_args(&tool, "u", 1.0, 2.0, CutWay::Copy { audio_aac: false }, (None, None), false);
        assert_eq!(&f[..6], &["-ss", "1.000", "-t", "2.000", "-i", "u"]);
        assert!(has(&f, ["-c:v", "copy"]) && has(&f, ["-c:a", "copy"]) && has(&f, ["-avoid_negative_ts", "make_zero"]));
        assert!(f.iter().any(|x| x.ends_with("+negative_cts_offsets")));
        assert!(!f.iter().any(|x| x == "-vf" || x == "libx264"));
        let g = cut_args(&tool, "u", 1.0, 2.0, CutWay::Copy { audio_aac: true }, (None, None), false);
        assert!(has(&g, ["-c:v", "copy"]) && has(&g, ["-c:a", "aac"]));
        // Without libx264: another H.264 encoder with a bitrate.
        let o = cut_args(&fake_tool(&["libopenh264"]), "u", 0.0, 1.0, CutWay::Exact, (Some(640), Some(360)), false);
        assert!(has(&o, ["-c:v", "libopenh264"]));
        // The graphics card: constant quality, no B-frames.
        let n = cut_args(&fake_tool(&["libopenh264", "h264_nvenc"]), "u", 0.0, 1.0, CutWay::Exact, (Some(640), Some(360)), true);
        let most = (bitrate_for(Some(640), Some(360), 30.0, 0.2) * 3 / 2).to_string();
        assert!(has(&n, ["-maxrate", &most]), "never much bigger than the processor's");
        assert!(has(&n, ["-c:v", "h264_nvenc"]) && has(&n, ["-cq", "19"]) && has(&n, ["-bf", "0"]) && !n.iter().any(|x| x == "libopenh264"));

        assert_eq!(cut_range(2.0, 5.0, Some(10_000)), Ok((2.0, 3.0)));
        assert_eq!(cut_range(-1.0, 5.0, None), Ok((0.0, 5.0)));
        assert_eq!(cut_range(8.0, 99.0, Some(10_000)), Ok((8.0, 2.0)), "the end stops at the video's end");
        assert!(cut_range(5.0, 5.05, None).is_err());
        assert!(cut_range(f64::NAN, 5.0, None).is_err());
        assert_eq!(cut_name("holiday – clip 0m12s"), "holiday – clip 0m12s.mp4");
        assert_eq!(cut_name("a.MP4"), "a.MP4");
        assert_eq!(cut_name(" / "), "Clip.mp4");
    }

    #[test]
    fn cuts_a_part_of_a_video_through_memory() {
        let Some(ff) = test_tool() else {
            eprintln!("ffmpeg not found: skipped");
            return;
        };
        let tool = Tool::probe(&ff).unwrap();
        if !tool.has("libx264") {
            eprintln!("no libx264: skipped");
            return;
        }
        let t = tempfile::tempdir().unwrap();
        let s = vault(&t);
        let folder = library::create_folder(&s.db(), None, "Clips").unwrap();
        // 6 s at 25 fps with a keyframe every 2 s, with sound; and one without sound.
        let path = t.path().join("src.mp4");
        make(&ff, &[
            "-f", "lavfi", "-i", "testsrc=size=160x90:rate=25:duration=6", "-f", "lavfi", "-i", "sine=duration=6",
            "-c:v", "libx264", "-g", "50", "-keyint_min", "50", "-sc_threshold", "0", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest", "-y", path.to_str().unwrap(),
        ]);
        let video = std::fs::read(&path).unwrap();
        let vid = import::add_bytes(&s, Some(folder), "src.mp4", &video).unwrap();
        s.db().execute("UPDATE media SET width = 160, height = 90, duration_ms = 6000 WHERE id = ?", [vid]).unwrap();
        library::tag_items(&s.db(), &[vid], &["fun".into()]).unwrap();
        let silent = import::add_bytes(&s, Some(folder), "silent.mp4", &make(&ff, &[
            "-f", "lavfi", "-i", "testsrc=size=160x90:rate=25:duration=4", "-c:v", "libx264", "-g", "50", "-pix_fmt", "yuv420p", "-f", "mp4", "-movflags", "frag_keyframe+empty_moov", "pipe:1",
        ])).unwrap();

        // (Seconds of video frames, the first frame's time, whether it has sound.)
        let info = |data: &[u8]| -> (f64, f64, bool) {
            let p = t.path().join("probe.mp4");
            std::fs::write(&p, data).unwrap();
            // Every frame as it is stored (no frames added or dropped to keep a steady rate).
            let o = Command::new(&ff)
                .args(["-hide_banner", "-nostdin", "-loglevel", "error", "-i", p.to_str().unwrap(), "-map", "0:v:0", "-fps_mode", "passthrough", "-f", "framemd5", "-"])
                .stdin(Stdio::null())
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&o.stdout).into_owned();
            let tb = text
                .lines()
                .find_map(|l| l.strip_prefix("#tb 0: "))
                .and_then(|r| r.trim().split_once('/'))
                .map(|(a, b)| a.parse::<f64>().unwrap() / b.parse::<f64>().unwrap())
                .unwrap();
            let rows: Vec<&str> = text.lines().filter(|l| !l.starts_with('#')).collect();
            let first = rows[0].split(',').nth(2).unwrap().trim().parse::<f64>().unwrap() * tb;
            let desc = Command::new(&ff).args(["-hide_banner", "-nostdin", "-i", p.to_str().unwrap()]).stdin(Stdio::null()).output().unwrap();
            (rows.len() as f64 / 25.0, first, String::from_utf8_lossy(&desc.stderr).contains("Audio:"))
        };
        let cut = |item: i64, start: f64, end: f64, exact: bool| {
            let mut seen = 0.0f64;
            let d = run_cut(&s, &ff, &CutRequest { item, start, end, exact, name: format!("cut {start} {exact}") }, &AtomicBool::new(false), &mut |p| seen = seen.max(p.fraction));
            assert!(d.error.is_none() && !d.cancelled, "{d:?}");
            assert_eq!(seen, 1.0);
            d
        };

        // Exact: 2.5 s – 4.0 s, exactly 1.5 s, with sound, next to the original, with its tags.
        let d = cut(vid, 2.5, 4.0, true);
        assert!(!d.reused);
        let (name, kind, data) = object(&s, d.id.unwrap());
        assert_eq!((name.as_str(), kind.as_str()), ("cut 2.5 true.mp4", "video"));
        assert_eq!(&data[4..8], b"ftyp");
        assert!(decodes(&ff, &data));
        let (secs, first, audio) = info(&data);
        assert!((secs - 1.5).abs() < 0.07, "{secs}"); // within a frame or so
        assert!(first.abs() < 0.001, "the picture starts with the sound ({first})");
        assert!(audio, "the sound comes along");
        let (f, dur): (Option<i64>, i64) = s.db().query_row("SELECT folder_id, duration_ms FROM media WHERE id = ?", [d.id.unwrap()], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((f, dur), (Some(folder), 1500));
        assert_eq!(library::item_tags(&s.db(), d.id.unwrap()).unwrap().own, vec!["fun".to_string()]);

        // Fast: copied, so it starts at the keyframe at 2.0 s (0.5 s earlier) and ends at 4.0 s.
        let d = cut(vid, 2.5, 4.0, false);
        let (_, _, fast) = object(&s, d.id.unwrap());
        assert!(decodes(&ff, &fast));
        let (secs, first, audio) = info(&fast);
        assert!((1.95..=2.1).contains(&secs), "{secs}");
        assert!(first.abs() < 0.001, "the picture starts with the sound ({first})");
        assert!(audio);

        // It opens at once: the pieces are listed right after the header (mp4box.rs).
        let whole = cut(vid, 0.0, 6.0, false);
        let (_, _, whole) = object(&s, whole.id.unwrap());
        let place = |k: &[u8; 4]| whole.windows(4).position(|w| w == k).unwrap();
        assert!(place(b"moov") < place(b"sidx") && place(b"sidx") < place(b"moof"));
        assert!(decodes(&ff, &whole));
        assert!((info(&whole).0 - 6.0).abs() < 0.07);

        // No sound: still works, and has none.
        for exact in [true, false] {
            let d = cut(silent, 0.5, 2.5, exact);
            let (_, _, data) = object(&s, d.id.unwrap());
            assert!(decodes(&ff, &data));
            assert!(!info(&data).2);
        }

        // Bad requests and stopping.
        let bad = run_cut(&s, &ff, &CutRequest { item: vid, start: 3.0, end: 3.0, exact: true, name: "x".into() }, &AtomicBool::new(false), &mut |_| {});
        assert!(bad.error.is_some());
        let stopped = run_cut(&s, &ff, &CutRequest { item: vid, start: 0.0, end: 6.0, exact: true, name: "x".into() }, &AtomicBool::new(true), &mut |_| {});
        assert!(stopped.cancelled, "{stopped:?}");
        // The original is untouched.
        assert_eq!(object(&s, vid).2, video);
    }

    #[test]
    fn saves_an_edited_copy_next_to_the_original() {
        let t = tempfile::tempdir().unwrap();
        let s = vault(&t);
        let folder = library::create_folder(&s.db(), None, "Trip").unwrap();
        let png = b"\x89PNG\r\n\x1a\n0000IHDRfake".to_vec();
        let orig = import::add_bytes(&s, Some(folder), "a.png", &png).unwrap();
        library::tag_items(&s.db(), &[orig], &["sea".into()]).unwrap();
        s.db().execute("UPDATE media SET taken_at = 1111, file_mtime = 2222 WHERE id = ?", [orig]).unwrap();
        let mut edited = png.clone();
        edited.extend_from_slice(b"edited");
        let (id, reused) = save_copy(&s, orig, "a (edited).png", &edited, Some((30, 20))).unwrap();
        assert!(!reused && id != orig);
        let (f, w, h): (Option<i64>, i64, i64) = s.db().query_row("SELECT folder_id, width, height FROM media WHERE id = ?", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!((f, w, h), (Some(folder), 30, 20));
        // In the timeline it stands beside the original: the same dates (a saved frame or cut-out, whose size isn't given, too).
        let dates = |id: i64| -> (i64, i64) { s.db().query_row("SELECT taken_at, file_mtime FROM media WHERE id = ?", [id], |r| Ok((r.get(0)?, r.get(1)?))).unwrap() };
        assert_eq!(dates(id), (1111, 2222));
        let (frame, _) = save_copy(&s, orig, "a frame.jpg", b"\xff\xd8\xff\xe0frame", None).unwrap();
        assert_eq!(dates(frame), (1111, 2222));
        assert_eq!(library::item_tags(&s.db(), id).unwrap().own, vec!["sea".to_string()]);
        assert_eq!(object(&s, orig).2, png, "the original is unchanged");
        // Saving the very same picture again uses the one already there.
        assert_eq!(save_copy(&s, orig, "again.png", &edited, None).unwrap(), (id, true));
        assert!(save_copy(&s, 999_999, "x.png", &edited, None).is_err());
    }

    /// ffmpeg for tests: MV_FFMPEG, or the one on PATH. None = skip.
    fn test_tool() -> Option<PathBuf> {
        if let Some(p) = std::env::var_os("MV_FFMPEG") {
            let p = PathBuf::from(p);
            return p.is_file().then_some(p);
        }
        let name = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
        let found = std::env::var_os("PATH").and_then(|paths| std::env::split_paths(&paths).map(|d| d.join(name)).find(|p| p.is_file()));
        // The checks on GitHub install it on Linux: there these tests must run, not pass by being skipped.
        assert!(found.is_some() || !cfg!(target_os = "linux") || std::env::var_os("CI").is_none(), "ffmpeg isn't installed here");
        found
    }

    fn vault(t: &tempfile::TempDir) -> Arc<Session> {
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        Arc::new(s)
    }

    /// Make non-secret test media with ffmpeg straight into memory.
    fn make(ffmpeg: &Path, args: &[&str]) -> Vec<u8> {
        let o = Command::new(ffmpeg)
            .args(["-hide_banner", "-nostdin", "-loglevel", "error"])
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        o.stdout
    }

    /// The bytes decode cleanly (ffmpeg reads them from stdin).
    fn decodes(ffmpeg: &Path, data: &[u8]) -> bool {
        let mut c = Command::new(ffmpeg)
            .args(["-hide_banner", "-nostdin", "-loglevel", "error", "-i", "pipe:0", "-f", "null", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut pipe = c.stdin.take().unwrap();
        let data = data.to_vec();
        let w = std::thread::spawn(move || {
            let _ = pipe.write_all(&data);
        });
        let ok = c.wait().unwrap().success();
        w.join().unwrap();
        ok
    }

    fn object(s: &Session, id: i64) -> (String, String, Vec<u8>) {
        let (oid, name, kind): (String, String, String) = s
            .db()
            .query_row("SELECT object_id, original_name, kind FROM media WHERE id = ?", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        let data = s.vault().read_object(ObjectKind::Media, &ObjectId::from_hex(&oid).unwrap()).unwrap();
        (name, kind, data.to_vec())
    }

    #[test]
    fn ranges() {
        assert_eq!(parse_range("bytes=0-", 10), Some((0, 9)));
        assert_eq!(parse_range("bytes=4-6", 10), Some((4, 6)));
        assert_eq!(parse_range("bytes=-3", 10), Some((7, 9)));
        assert_eq!(parse_range("bytes=10-", 10), None);
        assert_eq!(parse_range("bytes=5-100", 10), Some((5, 9)));
        assert!(version_is_7_or_newer("N-121234-g0123"));
        assert!(version_is_7_or_newer("n8.0.1"));
        assert!(version_is_7_or_newer("7.1"));
        assert!(!version_is_7_or_newer("6.1.1-3ubuntu5"));
        assert_eq!(new_name("holiday clip.MOV.mp4", "webm"), "holiday clip.MOV.webm");
        assert_eq!(even(641.0), 642);
        assert_eq!(targets_for("image"), &[Target::Jpg, Target::Png, Target::Webp]);
    }

    #[test]
    fn server_serves_ranges_and_hides_everything_else() {
        let sv = Server::start().unwrap();
        let data: Vec<u8> = (0..=255u8).cycle().take(100_000).collect();
        let url = sv.add("0.bin", Source::Bytes(Arc::new(Zeroizing::new(data.clone()))));
        let get = |path: &str, range: Option<&str>| -> Vec<u8> {
            let mut c = TcpStream::connect(sv.addr).unwrap();
            let r = range.map(|r| format!("Range: {r}\r\n")).unwrap_or_default();
            write!(c, "GET {path} HTTP/1.1\r\nHost: x\r\n{r}\r\n").unwrap();
            let mut out = Vec::new();
            c.read_to_end(&mut out).unwrap();
            out
        };
        let path = url.split_once(&sv.addr.to_string()).unwrap().1.to_string();
        let full = get(&path, None);
        assert!(full.starts_with(b"HTTP/1.1 200"));
        assert!(full.ends_with(&data[data.len() - 100..]));
        let part = get(&path, Some("bytes=99990-"));
        assert!(part.starts_with(b"HTTP/1.1 206"));
        assert!(String::from_utf8_lossy(&part).contains("Content-Range: bytes 99990-99999/100000"));
        assert!(part.ends_with(&data[99_990..]));
        assert!(get("/0.bin", None).starts_with(b"HTTP/1.1 404"), "the secret path is needed");
        assert!(get(&path.replace("0.bin", "1.bin"), None).starts_with(b"HTTP/1.1 404"));
    }

    #[test]
    fn converts_a_video_to_every_format_through_memory() {
        let Some(ff) = test_tool() else {
            eprintln!("ffmpeg not found: skipped");
            return;
        };
        let t = tempfile::tempdir().unwrap();
        let s = vault(&t);
        // MP4 with the index at the end, so reading it needs Range requests.
        let video_path = t.path().join("test.mp4");
        make(&ff, &[
            "-f", "lavfi", "-i", "testsrc=size=161x121:rate=25:duration=2", "-f", "lavfi", "-i", "sine=duration=2",
            "-c:v", "mpeg4", "-c:a", "aac", "-shortest", "-y", video_path.to_str().unwrap(),
        ]);
        let video = std::fs::read(&video_path).unwrap();
        let folder = library::create_folder(&s.db(), None, "Clips").unwrap();
        let vid = import::add_bytes(&s, Some(folder), "test.mp4", &video).unwrap();
        s.db().execute("UPDATE media SET duration_ms = 2000 WHERE id = ?", [vid]).unwrap();
        library::tag_items(&s.db(), &[vid], &["fun".into()]).unwrap();

        let go = |ids: Vec<i64>, target: Target, replace: bool| {
            let mut last = 0.0;
            let d = run_convert(&s, &ff, &ConvertRequest { ids, target, replace }, &AtomicBool::new(false), &mut |p| {
                assert!(p.fraction >= last - 1e-9 || p.fraction == 0.0);
                last = p.fraction;
            });
            assert!(d.error.is_none(), "{d:?}");
            d
        };

        for (target, magic, kind) in [
            (Target::Mp4, &b"ftyp"[..], "video"),
            (Target::Webm, &[0x1A, 0x45, 0xDF, 0xA3][..], "video"),
            (Target::Gif, &b"GIF89a"[..], "gif"),
        ] {
            let d = go(vec![vid], target, false);
            assert_eq!(d.converted, 1, "{target:?}: {d:?}");
            let (name, k, data) = object(&s, d.created[0]);
            assert_eq!(name, format!("test.{}", target.ext()));
            assert_eq!(k, kind);
            let at = if target == Target::Mp4 { 4 } else { 0 };
            assert_eq!(&data[at..at + magic.len()], magic, "{target:?}");
            assert!(decodes(&ff, &data), "{target:?} output decodes");
            let folder_of: Option<i64> = s.db().query_row("SELECT folder_id FROM media WHERE id = ?", [d.created[0]], |r| r.get(0)).unwrap();
            assert_eq!(folder_of, Some(folder));
            if target == Target::Mp4 {
                // Plays in a browser: fragmented H.264 with an index at the end.
                assert!(data.windows(4).any(|w| w == b"moof"));
                assert!(data.windows(4).any(|w| w == b"mfra"));
                let tags = library::item_tags(&s.db(), d.created[0]).unwrap();
                assert_eq!(tags.own, vec!["fun".to_string()], "tags carry over");
            }
        }
        // Converting the same thing again doesn't add an exact duplicate.
        let before: i64 = s.db().query_row("SELECT COUNT(*) FROM media WHERE deleted_at IS NULL", [], |r| r.get(0)).unwrap();
        let again = go(vec![vid], Target::Gif, false);
        assert_eq!(again.converted, 1);
        let after: i64 = s.db().query_row("SELECT COUNT(*) FROM media WHERE deleted_at IS NULL", [], |r| r.get(0)).unwrap();
        assert_eq!(before, after);

        // GIF → PNG (first frame), then replace: the GIF goes to the trash.
        let gif_id = again.created[0];
        assert!(again.made.is_empty(), "it was there already: Ctrl+Z must not trash it");
        s.db().execute("UPDATE media SET favourite = 1, note = 'pier' WHERE id = ?", [gif_id]).unwrap();
        let d = go(vec![gif_id, vid, 999_999], Target::Png, true);
        assert_eq!(d.converted, 1);
        assert_eq!(d.replaced, 1);
        assert_eq!(d.failed.len(), 2, "a video can't become a PNG; a missing item is reported: {d:?}");
        assert_eq!((d.swaps.len(), d.swaps[0].old, d.swaps[0].new, d.swaps[0].made), (1, gif_id, d.created[0], true));
        assert!(d.made.is_empty());
        let (fav, note): (bool, Option<String>) =
            s.db().query_row("SELECT favourite, note FROM media WHERE id = ?", [d.created[0]], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((fav, note.as_deref()), (true, Some("pier")));
        let (_, kind, png) = object(&s, d.created[0]);
        assert_eq!(kind, "image");
        assert_eq!(&png[..4], b"\x89PNG");
        let trashed: Option<i64> = s.db().query_row("SELECT deleted_at FROM media WHERE id = ?", [gif_id], |r| r.get(0)).unwrap();
        assert!(trashed.is_some());

        // PNG → JPG and WebP.
        for (target, magic) in [(Target::Jpg, &[0xFF, 0xD8][..]), (Target::Webp, &b"RIFF"[..])] {
            let d = go(vec![d.created[0]], target, false);
            assert_eq!(d.converted, 1, "{d:?}");
            let (_, kind, data) = object(&s, d.created[0]);
            assert_eq!(kind, "image");
            assert_eq!(&data[..magic.len()], magic);
        }

        // Stopping.
        let stopped = run_convert(&s, &ff, &ConvertRequest { ids: vec![vid], target: Target::Webm, replace: false }, &AtomicBool::new(true), &mut |_| {});
        assert!(stopped.cancelled);
    }

    #[test]
    fn animation_from_three_pictures() {
        let Some(ff) = test_tool() else {
            eprintln!("ffmpeg not found: skipped");
            return;
        };
        let t = tempfile::tempdir().unwrap();
        let s = vault(&t);
        let folder = library::create_folder(&s.db(), None, "Trip").unwrap();
        let a = make(&ff, &["-f", "lavfi", "-i", "testsrc=size=320x240", "-frames:v", "1", "-f", "image2pipe", "-c:v", "mjpeg", "pipe:1"]);
        let b = make(&ff, &["-f", "lavfi", "-i", "mandelbrot=size=200x300", "-frames:v", "1", "-f", "image2pipe", "-c:v", "png", "pipe:1"]);
        let c = make(&ff, &["-f", "lavfi", "-i", "smptebars=size=640x360", "-frames:v", "1", "-f", "image2pipe", "-c:v", "png", "pipe:1"]);
        let ia = import::add_bytes(&s, Some(folder), "a.jpg", &a).unwrap();
        let ib = import::add_bytes(&s, None, "b.png", &b).unwrap();
        let ic = import::add_bytes(&s, None, "c.png", &c).unwrap();

        for (format, fit, magic) in [(AnimFormat::Gif, Fit::Bars, &b"GIF89a"[..]), (AnimFormat::Mp4, Fit::Crop, &b"ftyp"[..])] {
            let req = AnimationRequest {
                ids: vec![ia, ib, ic],
                format,
                seconds_per_image: 0.5,
                width: 161,
                quality: Quality::Medium,
                loop_forever: true,
                fit,
            };
            let mut seen = 0;
            let d = run_animation(&s, &ff, &req, &AtomicBool::new(false), &mut |_| seen += 1);
            assert!(d.error.is_none(), "{d:?}");
            assert!(seen >= 2);
            let id = d.id.unwrap();
            let (name, _, data) = object(&s, id);
            assert!(name.starts_with("Animation ") && name.ends_with(if format == AnimFormat::Gif { ".gif" } else { ".mp4" }), "{name}");
            let at = if format == AnimFormat::Mp4 { 4 } else { 0 };
            assert_eq!(&data[at..at + magic.len()], magic);
            assert!(decodes(&ff, &data));
            let (f, w, h, dur): (Option<i64>, i64, i64, i64) = s
                .db()
                .query_row("SELECT folder_id, width, height, duration_ms FROM media WHERE id = ?", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .unwrap();
            assert_eq!(f, Some(folder), "saved next to the first picture");
            assert_eq!((w, h, dur), (162, 122, 1500), "even size from the first picture's shape");
            if format == AnimFormat::Gif {
                // Three frames, each shown for 50 hundredths of a second.
                let delays = data.windows(4).filter(|w| w[0] == 0x21 && w[1] == 0xF9 && w[2] == 0x04).count();
                assert_eq!(delays, 3);
            }
        }

        let one = run_animation(
            &s,
            &ff,
            &AnimationRequest { ids: vec![ia], format: AnimFormat::Gif, seconds_per_image: 1.0, width: 0, quality: Quality::Low, loop_forever: true, fit: Fit::Bars },
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert!(one.error.is_some());
    }
}
