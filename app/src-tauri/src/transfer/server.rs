//! The PC side of the Wi-Fi transfer: listening on the home network while the
//! vault is unlocked, pairing (§5), finding (§6) and the session handshake
//! (§7). One connected phone at a time; `conn.rs` takes over after the handshake.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io;
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use zeroize::Zeroizing;

use super::conn::Conn;
use super::items;
use super::mvtp::{self, KeyPair, Sealer, ty};
use super::store::{self, Peer};
use crate::diaglog;
use crate::session::Session;

pub type EmitFn = Box<dyn Fn(&str, serde_json::Value) + Send + Sync>;
/// (the vault, the items, stop?, progress(done, of how many)) -> (copies made, what failed and why)
pub type PlayableFn =
    Box<dyn Fn(&Arc<Session>, &[i64], &AtomicBool, &mut dyn FnMut(usize, usize)) -> (usize, Vec<(String, String)>) + Send + Sync>;

/// A lock that a panic elsewhere doesn't spoil.
pub(super) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// How the transfer talks to the rest of the app (the window, auto-lock).
pub struct Hooks {
    pub emit: EmitFn,
    /// A transfer is running: counts as activity, so the vault doesn't auto-lock.
    pub keep_awake: Box<dyn Fn() + Send + Sync>,
    /// Make playable copies of these received items: how many were made, and failures.
    pub playable: PlayableFn,
}

/// Ports (0 = any free one; the tests use that).
#[derive(Clone, Copy)]
pub struct Ports {
    pub tcp: u16,
    pub udp: u16,
}

impl Default for Ports {
    fn default() -> Self {
        Ports { tcp: mvtp::TCP_PORT, udp: mvtp::UDP_PORT }
    }
}

/// How long pairing mode stays on.
const PAIRING_TIME: Duration = Duration::from_secs(120);
/// A DISCOVER's clock may be this far off (§6).
const CLOCK_SLACK_MS: i64 = 10 * 60 * 1000;
/// Seen DISCOVER nonces are remembered this long.
const REPLAY_KEEP: Duration = Duration::from_secs(20 * 60);
/// The whole handshake must be done within this.
const HANDSHAKE_TIME: Duration = Duration::from_secs(10);

/// While the port for being found is taken, it is asked for this often.
const PORT_AGAIN: Duration = Duration::from_millis(if cfg!(test) { 200 } else { 2000 });

fn port_of(u: &UdpSocket) -> Option<u16> {
    u.local_addr().ok().map(|a| a.port())
}

// ---- what the window sees --------------------------------------------------------

#[derive(Clone, Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PeerDto {
    pub id: String,
    pub name: String,
    pub paired_at: i64,
    pub connected: bool,
}

#[derive(Clone, Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PairingDto {
    pub state: String,
    pub code: Option<String>,
    pub phone_name: Option<String>,
    pub expires_at: i64,
    pub message: Option<String>,
}

#[derive(Clone, Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub listening: bool,
    pub port: Option<u16>,
    /// False: another program has the port phones look for this PC on (tried again by itself).
    pub findable: bool,
    pub peers: Vec<PeerDto>,
    pub connected: Option<String>,
    pub pairing: Option<PairingDto>,
    pub busy: bool,
    /// Items that go to the phone as soon as it is (back) here.
    pub waiting: usize,
}

impl Status {
    /// No vault is open (nobody is named).
    fn off() -> Self {
        Status { listening: false, port: None, findable: true, peers: vec![], connected: None, pairing: None, busy: false, waiting: 0 }
    }
}

#[derive(Clone, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub dir: &'static str,
    pub done: usize,
    pub total: usize,
    pub bytes: u64,
    pub total_bytes: u64,
    pub current: String,
}

#[derive(Clone, Serialize, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Done {
    pub dir: &'static str,
    pub done: usize,
    pub have: usize,
    pub cant: usize,
    pub failed: Vec<(String, String)>,
    /// Why it ended early, if it did.
    pub stopped: Option<String>,
    /// Someone pressed Stop (here or on the phone): that is why.
    pub cancelled: bool,
    /// The connection broke off: this many go by themselves when the phone is back.
    pub waiting: usize,
    /// The vault is locked now (set by `emit_done`): nothing to show any more.
    pub locked: bool,
    /// Where the received items are.
    pub folder: Option<i64>,
    /// "Received from phone" (when batches that went to different folders are told as one).
    pub landing: Option<i64>,
    /// The received items (to tag or sort them).
    pub ids: Vec<i64>,
    // For the log: how much, how long, and why files failed (ITEM_FAILED reasons).
    #[serde(skip)]
    pub bytes: u64,
    #[serde(skip)]
    pub codes: Vec<u8>,
    #[serde(skip)]
    pub started: Option<Instant>,
}

impl Done {
    pub fn new(dir: &'static str) -> Self {
        Done { dir, started: Some(Instant::now()), ..Default::default() }
    }

    /// A file that didn't make it: its name, why, and the reason as in ITEM_FAILED.
    pub fn fail(&mut self, name: String, why: impl Into<String>, code: u8) {
        self.failed.push((name, why.into()));
        self.codes.push(code);
    }

    /// One line for diagnostics.log: numbers only, no names.
    fn log_line(&self) -> String {
        let secs = self.started.map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0);
        let mut s = format!(
            "transfer: {} {} files, {:.1} MB in {secs:.1} s",
            if self.dir == "send" { "sent" } else { "received" },
            self.done,
            self.bytes as f64 / 1e6,
        );
        for (n, what) in [(self.have, "already there"), (self.cant, "not taken"), (self.waiting, "wait for the phone")] {
            if n > 0 {
                s.push_str(&format!(", {n} {what}"));
            }
        }
        if !self.codes.is_empty() {
            s.push_str(&format!(", {} failed (reasons {:?})", self.codes.len(), &self.codes[..self.codes.len().min(20)]));
        }
        if let Some(w) = &self.stopped {
            s.push_str(&format!(", ended early: {w}"));
        }
        s
    }
}

/// 'transfer-copies' while playable copies are made.
#[derive(Clone, Serialize, Debug)]
struct CopiesProgress {
    done: usize,
    total: usize,
}

/// 'transfer-copies-done'.
#[derive(Clone, Serialize, Debug)]
struct CopiesDone {
    made: usize,
    failed: Vec<(String, String)>,
    stopped: bool,
}

// ---- the running state ---------------------------------------------------------------

struct Pairing {
    until: Instant,
    expires_at: i64,
    state: &'static str,
    code: Option<String>,
    phone_name: Option<String>,
    message: Option<String>,
    /// A phone is going through pairing right now.
    busy: bool,
    /// What the user pressed for the shown code.
    user: Option<bool>,
}

struct Listeners {
    stop: Arc<AtomicBool>,
    tcp_port: u16,
    udp_port: Option<u16>,
}

/// Items for a phone that isn't here (now). Kept in the library too, see `Rt::keep_list`.
struct Waiting {
    /// None: the first paired phone that comes (several are paired, none was here yet).
    peer: Option<String>,
    ids: Vec<i64>,
    /// How often the connection already broke off during an item (see conn.rs).
    breaks: HashMap<i64, u8>,
}

/// Playable copies of received items: one job for all batches.
#[derive(Default)]
struct Copies {
    queue: Vec<i64>,
    running: bool,
    cancel: Arc<AtomicBool>,
}

pub struct Rt {
    s: Arc<Session>,
    hooks: Hooks,
    ports: Ports,
    // Read once when the vault opens and kept up to date here, so finding the
    // PC, the handshake and the window's status never wait for the library.
    name: String,
    root: PathBuf,
    peers: Mutex<Vec<Peer>>,
    identity: Mutex<Option<Arc<KeyPair>>>,
    /// The phone that was connected last (while this vault is open).
    last_peer: Mutex<Option<String>>,
    waiting: Mutex<Vec<Waiting>>,
    /// What waited is being handed to the phone that came: for a moment it is in neither place.
    handing: AtomicUsize,
    /// The list as the library has it (`store::unsent_text`). Held while it is written.
    kept: Mutex<String>,
    /// Connections that may still have something to send, also one that just closed.
    senders: Mutex<Vec<Arc<Conn>>>,
    copies: Mutex<Copies>,
    listeners: Mutex<Option<Listeners>>,
    pairing: Mutex<Option<Pairing>>,
    conn: Mutex<Option<Arc<Conn>>>,
    replay: Mutex<VecDeque<([u8; 16], Instant)>>,
    last_progress: Mutex<Instant>,
    /// Set by `on_lock`: this runtime is detached and must not take a new connection.
    stopped: AtomicBool,
}

static RT: Mutex<Option<Arc<Rt>>> = Mutex::new(None);

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn current() -> Option<Arc<Rt>> {
    RT.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn need() -> Result<Arc<Rt>, String> {
    current().ok_or_else(|| "The vault is locked.".to_string())
}

/// Addresses a phone at home can have (§6), plus this computer itself (tests).
pub fn is_home_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => v.is_private() || v.is_link_local() || v.is_loopback(),
        IpAddr::V6(_) => false, // IPv4 only (r2)
    }
}

// ---- public API (commands and lib.rs) -----------------------------------------------------

/// A vault was unlocked: listen if a phone is paired.
pub fn on_unlock(s: Arc<Session>, hooks: Hooks, ports: Ports) {
    on_lock(); // anything left from another vault
    let root = s.vault().root().to_path_buf();
    let (peers, identity, kept, unsent) = {
        let db = s.db();
        let kept = store::kept_unsent(&db);
        let unsent = store::read_unsent(&db, &kept);
        (store::peers(&db), store::identity(&db).map(Arc::new), kept, unsent)
    };
    // What waited when this vault was locked goes on waiting (for a phone that is still paired).
    let known: HashSet<String> = peers.iter().map(|p| p.id()).collect();
    let waiting: Vec<Waiting> = unsent
        .into_iter()
        .filter(|u| !known.is_empty() && u.peer.as_ref().is_none_or(|p| known.contains(p)))
        .map(|u| Waiting { peer: u.peer, ids: u.items.into_iter().map(|(id, _)| id).collect(), breaks: u.breaks.into_iter().collect() })
        .collect();
    if !waiting.is_empty() {
        diaglog::note(&format!("transfer: {} items still wait for the phone", waiting.iter().map(|w| w.ids.len()).sum::<usize>()));
    }
    let rt = Arc::new(Rt {
        s,
        hooks,
        ports,
        name: crate::session::folder_name(&root),
        root,
        peers: Mutex::new(peers),
        identity: Mutex::new(identity),
        last_peer: Mutex::new(None),
        waiting: Mutex::new(waiting),
        handing: AtomicUsize::new(0),
        kept: Mutex::new(kept),
        senders: Mutex::new(Vec::new()),
        copies: Mutex::new(Copies::default()),
        listeners: Mutex::new(None),
        pairing: Mutex::new(None),
        conn: Mutex::new(None),
        replay: Mutex::new(VecDeque::new()),
        last_progress: Mutex::new(Instant::now() - Duration::from_secs(1)),
        stopped: AtomicBool::new(false),
    });
    *RT.lock().unwrap_or_else(|e| e.into_inner()) = Some(rt.clone());
    rt.update_listening();
    rt.status_changed();
}

/// The vault is locking: tell the phone, stop everything. Never waits for the
/// library or for a send that is stuck (the panic key waits for this).
pub fn on_lock() {
    let Some(rt) = RT.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    // Before taking the connection: a handshake finishing now sees this under the same lock.
    rt.stopped.store(true, Ordering::SeqCst);
    rt.keep_list_for_lock();
    lock(&rt.waiting).clear();
    lock(&rt.copies).cancel.store(true, Ordering::SeqCst);
    let conn = rt.conn.lock().unwrap_or_else(|e| e.into_inner()).take();
    // (After that: a handshake adds to these while it holds `conn`.)
    lock(&rt.senders).clear();
    // The keys go now, whoever still holds this for a moment.
    lock(&rt.peers).clear();
    *lock(&rt.identity) = None;
    if let Some(c) = conn {
        c.bye(true, Some("This vault locked.".into()));
    }
    rt.stop_listening();
}

pub fn status() -> Status {
    match current() {
        Some(rt) => rt.status(),
        None => Status::off(),
    }
}

/// The library was replaced by a backup: which phones are paired is read again.
pub fn reload() {
    if let Some(rt) = current() {
        let (peers, identity) = {
            let mut kept = lock(&rt.kept);
            let db = rt.s.db();
            // What waits goes on waiting, as far as it is still the same item in this library.
            let same: HashSet<i64> = store::read_unsent(&db, &kept).into_iter().flat_map(|u| u.items).map(|(id, _)| id).collect();
            let mut waiting = lock(&rt.waiting);
            for w in waiting.iter_mut() {
                w.ids.retain(|id| same.contains(id));
            }
            waiting.retain(|w| !w.ids.is_empty());
            *kept = store::kept_unsent(&db);
            (store::peers(&db), store::identity(&db).map(Arc::new))
        };
        *lock(&rt.peers) = peers;
        *lock(&rt.identity) = identity;
        rt.keep_list();
        rt.update_listening();
        rt.status_changed();
    }
}

pub fn pair_start() -> Result<(), String> {
    let rt = need()?;
    {
        let mut p = rt.pairing.lock().unwrap_or_else(|e| e.into_inner());
        if p.as_ref().is_some_and(|p| p.busy) {
            return Err("A phone is pairing right now.".into());
        }
        *p = Some(Pairing {
            until: Instant::now() + PAIRING_TIME,
            expires_at: now_ms() + PAIRING_TIME.as_millis() as i64,
            state: "waiting",
            code: None,
            phone_name: None,
            message: None,
            busy: false,
            user: None,
        });
    }
    rt.update_listening();
    if rt.listeners.lock().unwrap_or_else(|e| e.into_inner()).is_none() {
        *rt.pairing.lock().unwrap_or_else(|e| e.into_inner()) = None;
        return Err("Media Vault couldn't start listening on the network. Is another copy of it running?".into());
    }
    rt.status_changed();
    // Pairing mode ends by itself. (Holding nothing meanwhile: a vault that is locked is let go at once.)
    let rt2 = Arc::downgrade(&rt);
    std::thread::spawn(move || {
        std::thread::sleep(PAIRING_TIME + Duration::from_millis(200));
        let Some(rt2) = rt2.upgrade() else { return };
        let mut p = rt2.pairing.lock().unwrap_or_else(|e| e.into_inner());
        if p.as_ref().is_some_and(|p| p.state == "waiting" && p.until <= Instant::now()) {
            *p = None;
            drop(p);
            rt2.update_listening();
            rt2.status_changed();
        }
    });
    Ok(())
}

pub fn pair_confirm(yes: bool) -> Result<(), String> {
    let rt = need()?;
    let mut p = rt.pairing.lock().unwrap_or_else(|e| e.into_inner());
    match p.as_mut() {
        Some(p) if p.state == "code" => {
            p.user = Some(yes);
            if yes {
                p.state = "confirmed";
            }
        }
        _ => return Err("There's no pairing waiting for an answer.".into()),
    }
    drop(p);
    rt.status_changed();
    Ok(())
}

pub fn pair_cancel() -> Result<(), String> {
    let rt = need()?;
    {
        let mut p = rt.pairing.lock().unwrap_or_else(|e| e.into_inner());
        match p.as_mut() {
            Some(x) if x.busy => x.user = Some(false),
            _ => *p = None,
        }
    }
    rt.update_listening();
    rt.status_changed();
    Ok(())
}

pub fn forget(id: &str) -> Result<(), String> {
    let rt = need()?;
    let removed = {
        let db = rt.s.db();
        let removed = store::forget(&db, id)?;
        *lock(&rt.peers) = store::peers(&db);
        removed
    };
    if removed {
        // What waited for this phone goes with it.
        let none_left = lock(&rt.peers).is_empty();
        lock(&rt.waiting).retain(|w| !none_left && w.peer.as_deref() != Some(id));
        rt.keep_list();
        rt.s.mark_dirty();
        let _ = rt.s.save();
        let conn = rt.conn.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(c) = conn.filter(|c| c.peer_id == id) {
            c.bye(false, Some("This phone was forgotten.".into()));
        }
    }
    rt.update_listening();
    rt.status_changed();
    Ok(())
}

/// What became of a "Send to phone".
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Queued {
    pub items: usize,
    /// Left out: the phone's vault takes only pictures, GIFs and videos (`items::PHONE_KINDS`).
    pub skipped: usize,
    /// Left out: an original and its viewable copy go once (`playable::doubles`).
    pub doubles: usize,
    /// The phone isn't here: they go when it connects.
    pub waiting: bool,
}

/// Queue a send: now, or for when the phone connects.
pub fn send(media: &[i64], folders: &[i64]) -> Result<Queued, String> {
    let rt = need()?;
    let conn = rt.conn.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(c) = conn.filter(|c| !c.is_closed()) {
        let (items, skipped, doubles) = c.queue_send(media, folders, HashMap::new())?;
        return Ok(Queued { items, skipped, doubles, waiting: false });
    }
    let for_peer = {
        let peers = lock(&rt.peers);
        match peers.len() {
            0 => return Err("No phone is paired with this vault yet. Pair it in Settings → Phone transfer.".into()),
            1 => Some(peers[0].id()),
            // The one that was here last, else whichever comes first.
            _ => lock(&rt.last_peer).clone().filter(|id| peers.iter().any(|p| p.id() == *id)),
        }
    };
    let ob = items::outbox(&rt.s.db(), media, folders, 1)?;
    if ob.items.is_empty() {
        return Err(items::nothing_to_send(ob.skipped));
    }
    let ids: Vec<i64> = ob.items.iter().map(|o| o.media_id).collect();
    let items = ids.len();
    rt.keep_for_later(for_peer.as_deref(), ids, HashMap::new());
    rt.keep_list();
    rt.status_changed();
    rt.send_waiting_soon(); // it may have connected this moment
    Ok(Queued { items, skipped: ob.skipped, doubles: ob.doubles, waiting: true })
}

/// Stop: what is being sent and received, and what waits for the phone.
pub fn cancel() -> Result<(), String> {
    let rt = need()?;
    lock(&rt.waiting).clear();
    let conn = rt.conn.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(c) = conn {
        c.cancel_all();
    }
    rt.keep_list();
    rt.status_changed();
    Ok(())
}

/// Received items that got their place back after a crash: playable copies of
/// those that need one (`s` is the open vault).
pub fn copies_for(s: &Arc<Session>, ids: Vec<i64>) {
    if let Some(rt) = current().filter(|rt| Arc::ptr_eq(&rt.s, s)) {
        rt.queue_copies(ids);
    }
}

/// Stop making playable copies (the originals stay as they are).
pub fn cancel_copies() -> Result<(), String> {
    let rt = need()?;
    let c = lock(&rt.copies);
    if c.running {
        c.cancel.store(true, Ordering::SeqCst);
    }
    Ok(())
}

// ---- Rt: shared helpers --------------------------------------------------------------------

impl Rt {
    pub fn session(&self) -> Arc<Session> {
        self.s.clone()
    }

    /// The vault is locking or locked: nothing may go on.
    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst) || self.s.is_closed()
    }

    pub fn vault_name(&self) -> String {
        self.name.clone()
    }

    pub fn free_bytes(&self) -> Option<u64> {
        crate::diskspace::free_bytes(&self.root)
    }

    // ---- what waits for the phone ----------------------------------------------------------

    /// Keep these items for this phone (None: for the first that comes) until
    /// it is (back) here. Returns how many now wait because of this (0 when
    /// the vault is locking).
    pub fn keep_for_later(&self, peer: Option<&str>, ids: Vec<i64>, breaks: HashMap<i64, u8>) -> usize {
        let mut seen = HashSet::new();
        let ids: Vec<i64> = ids.into_iter().filter(|i| seen.insert(*i)).collect();
        let n = ids.len();
        let mut w = lock(&self.waiting);
        // Looked at under the lock: `on_lock` sets it first, then empties the list.
        if n == 0 || self.is_stopped() {
            return 0;
        }
        w.push(Waiting { peer: peer.map(str::to_string), ids, breaks });
        n
    }

    /// Everything that still has to go to a phone: what waits, and what a
    /// connection hasn't sent yet.
    fn unsent(&self) -> Vec<store::Waits> {
        let mut out: Vec<store::Waits> = Vec::new();
        for c in lock(&self.senders).iter() {
            out.push((Some(c.peer_id.clone()), c.unsent(), BTreeMap::new()));
        }
        for w in lock(&self.waiting).iter() {
            out.push((w.peer.clone(), w.ids.clone(), w.breaks.iter().map(|(k, v)| (*k, *v)).collect()));
        }
        // Once per phone (while it changes places, an item can be in both).
        let mut seen: HashSet<(Option<String>, i64)> = HashSet::new();
        for (peer, ids, _) in &mut out {
            ids.retain(|id| seen.insert((peer.clone(), *id)));
        }
        out
    }

    /// Keep the list in the library, so it survives locking and closing.
    /// Called after every change of it, holding nothing.
    pub fn keep_list(&self) {
        let mut kept = lock(&self.kept);
        if self.is_stopped() || self.handing.load(Ordering::SeqCst) > 0 {
            return; // `on_lock` does it / it is done when they are handed over
        }
        let list = self.unsent();
        let db = self.s.db();
        if self.is_stopped() {
            return;
        }
        self.write_list(&db, list, &mut kept);
    }

    /// The same while the vault locks: how far a send got. Never waits long
    /// for the library: without this, the list from before the send began
    /// stays, and the phone says what it has already.
    fn keep_list_for_lock(&self) {
        let until = Instant::now() + Duration::from_millis(500);
        while self.handing.load(Ordering::SeqCst) == 0 {
            if let Ok(mut kept) = self.kept.try_lock()
                && let Some(db) = self.s.try_db()
            {
                self.write_list(&db, self.unsent(), &mut kept);
                return;
            }
            if Instant::now() > until {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn write_list(&self, db: &rusqlite::Connection, list: Vec<store::Waits>, kept: &mut String) {
        match store::unsent_text(db, list) {
            Ok(text) if text == *kept => {}
            Ok(text) => {
                if store::keep_unsent(db, &text).is_ok() {
                    *kept = text;
                    self.s.mark_dirty();
                }
            }
            Err(e) => diaglog::note(&format!("transfer: what waits for the phone couldn't be kept: {e}")),
        }
    }

    /// The phone that is here and has said hello.
    fn ready_conn(&self) -> Option<Arc<Conn>> {
        lock(&self.conn).clone().filter(|c| !c.is_closed() && lock(&c.info).is_some())
    }

    /// Send what waited, if its phone is here (on a thread of its own: this
    /// reads the library). Called whenever either side of that changes.
    pub fn send_waiting_soon(self: &Arc<Self>) {
        if lock(&self.waiting).is_empty() || self.is_stopped() {
            return;
        }
        let rt = self.clone();
        let _ = std::thread::Builder::new().name("transfer-resume".into()).spawn(move || {
            let Some(c) = rt.ready_conn() else { return };
            let mine: Vec<Waiting> = {
                let mut w = lock(&rt.waiting);
                let (mine, others) = std::mem::take(&mut *w).into_iter().partition(|x| x.peer.as_deref().is_none_or(|p| p == c.peer_id));
                *w = others;
                rt.handing.fetch_add(1, Ordering::SeqCst);
                mine
            };
            for x in mine {
                // Items deleted meanwhile are simply left out.
                let _ = c.queue_send(&x.ids, &[], x.breaks);
            }
            rt.handing.fetch_sub(1, Ordering::SeqCst);
            rt.keep_list();
            rt.status_changed();
        });
    }

    // ---- playable copies -------------------------------------------------------------------

    /// Make playable copies of these received items (those that need one). A
    /// job of its own, one for all batches: the phone and the next batch don't wait for it.
    pub fn queue_copies(self: &Arc<Self>, ids: Vec<i64>) {
        if ids.is_empty() || self.is_stopped() {
            return;
        }
        {
            let mut c = lock(&self.copies);
            c.queue.extend(ids);
            if std::mem::replace(&mut c.running, true) {
                return; // it takes them next
            }
            c.cancel = Arc::new(AtomicBool::new(false));
        }
        let rt = self.clone();
        if std::thread::Builder::new().name("transfer-copies".into()).spawn(move || rt.copies_loop()).is_err() {
            lock(&self.copies).running = false;
        }
    }

    fn copies_loop(&self) {
        let t0 = Instant::now();
        let mut d = CopiesDone { made: 0, failed: Vec::new(), stopped: false };
        loop {
            let (ids, cancel) = {
                let mut c = lock(&self.copies);
                if c.cancel.load(Ordering::SeqCst) {
                    d.stopped = true;
                    c.queue.clear();
                }
                if c.queue.is_empty() {
                    c.running = false;
                    break;
                }
                (std::mem::take(&mut c.queue), c.cancel.clone())
            };
            let (made, failed) = (self.hooks.playable)(&self.s, &ids, &cancel, &mut |done, total| {
                if self.is_stopped() {
                    return;
                }
                (self.hooks.keep_awake)();
                self.emit("transfer-copies", &CopiesProgress { done, total });
            });
            d.made += made;
            d.failed.extend(failed);
        }
        if self.is_stopped() || (d.made == 0 && d.failed.is_empty() && !d.stopped) {
            return;
        }
        diaglog::note(&format!(
            "transfer: {} playable copies made in {:.1} s, {} failed{}",
            d.made,
            t0.elapsed().as_secs_f64(),
            d.failed.len(),
            if d.stopped { ", stopped" } else { "" }
        ));
        self.emit("transfer-copies-done", &d);
    }

    fn emit<T: Serialize>(&self, name: &str, v: &T) {
        if let Ok(j) = serde_json::to_value(v) {
            (self.hooks.emit)(name, j);
        }
    }

    pub fn status_changed(&self) {
        // Left from a vault that was locked: the one that is open now (if any) speaks for itself.
        let st = if self.is_stopped() { status() } else { self.status() };
        self.emit("transfer-status", &st);
    }

    /// A few times a second at most (always when `force`).
    pub fn emit_progress(&self, p: &Progress, force: bool) {
        if self.is_stopped() {
            return; // the window has put it away already
        }
        let mut last = self.last_progress.lock().unwrap_or_else(|e| e.into_inner());
        if force || last.elapsed() >= Duration::from_millis(250) {
            *last = Instant::now();
            drop(last);
            (self.hooks.keep_awake)();
            self.emit("transfer-progress", p);
        }
    }

    pub fn emit_done(&self, d: &Done) {
        diaglog::note(&d.log_line());
        self.emit("transfer-done", &Done { locked: self.is_stopped(), ..d.clone() });
        self.status_changed();
    }

    /// Received items are in the library (so far `items` of this batch): the window can show them.
    pub fn emit_arrived(&self, items: usize) {
        self.emit("transfer-arrived", &serde_json::json!({ "items": items }));
    }

    /// Waiting for the phone's answer is using the vault too (no auto-lock in the middle of it).
    pub fn still_busy(&self) {
        (self.hooks.keep_awake)();
    }

    pub fn conn_closed(&self, c: &Conn) {
        let mut cur = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        if cur.as_ref().is_some_and(|x| std::ptr::eq(&**x, c)) {
            *cur = None;
        }
        drop(cur);
        let why = lock(&c.ended).clone().unwrap_or_else(|| "the phone said goodbye".into());
        diaglog::note(&format!("transfer: connection ended ({why})"));
        self.status_changed();
    }

    fn peers(&self) -> Vec<Peer> {
        lock(&self.peers).clone()
    }

    fn status(&self) -> Status {
        if self.is_stopped() {
            return Status::off();
        }
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner()).clone().filter(|c| !c.is_closed());
        let peers = self.peers();
        let l = self.listeners.lock().unwrap_or_else(|e| e.into_inner());
        let pairing = self.pairing.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|p| PairingDto {
            state: p.state.into(),
            code: p.code.clone(),
            phone_name: p.phone_name.clone(),
            expires_at: p.expires_at,
            message: p.message.clone(),
        });
        Status {
            listening: l.is_some(),
            port: l.as_ref().map(|l| l.tcp_port),
            findable: l.as_ref().is_none_or(|l| l.udp_port.is_some()),
            peers: peers
                .iter()
                .map(|p| PeerDto {
                    id: p.id(),
                    name: p.name.clone(),
                    paired_at: p.paired_at,
                    connected: conn.as_ref().is_some_and(|c| c.peer_id == p.id()),
                })
                .collect(),
            connected: conn.as_ref().map(|c| c.peer_name.clone()),
            pairing,
            busy: conn.as_ref().is_some_and(|c| c.busy()),
            waiting: lock(&self.waiting).iter().map(|w| w.ids.len()).sum(),
        }
    }

    fn pairing_on(&self) -> bool {
        self.pairing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|p| p.busy || p.until > Instant::now())
    }

    /// Listen while a phone is paired or pairing is on; stop otherwise.
    fn update_listening(self: &Arc<Self>) {
        if self.s.is_closed() {
            self.stop_listening();
            return;
        }
        let want = self.pairing_on() || !self.peers().is_empty();
        let running = self.listeners.lock().unwrap_or_else(|e| e.into_inner()).is_some();
        if want && !running {
            match self.start_listening() {
                Ok(l) => {
                    let found = if l.udp_port.is_some() { "" } else { " (the phone can't find it by itself: UDP port busy)" };
                    diaglog::note(&format!("transfer: listening on port {}{found}", l.tcp_port));
                    let missing = l.udp_port.is_none().then(|| (l.stop.clone(), l.tcp_port));
                    *self.listeners.lock().unwrap_or_else(|e| e.into_inner()) = Some(l);
                    if let Some((stop, tcp_port)) = missing {
                        self.become_findable(stop, tcp_port);
                    }
                }
                Err(e) => diaglog::note(&format!("transfer: can't listen ({e})")),
            }
        } else if !want && running {
            self.stop_listening();
        }
    }

    fn stop_listening(&self) {
        if let Some(l) = self.listeners.lock().unwrap_or_else(|e| e.into_inner()).take() {
            l.stop.store(true, Ordering::SeqCst);
        }
    }

    fn start_listening(self: &Arc<Self>) -> io::Result<Listeners> {
        let tcp = TcpListener::bind(("0.0.0.0", self.ports.tcp)).or_else(|_| TcpListener::bind(("0.0.0.0", 0)))?;
        tcp.set_nonblocking(true)?;
        let tcp_port = tcp.local_addr()?.port();
        // Without the UDP port the phone can still reach a known address directly.
        let udp = UdpSocket::bind(("0.0.0.0", self.ports.udp)).ok();
        let udp_port = udp.as_ref().and_then(port_of);
        let stop = Arc::new(AtomicBool::new(false));
        let (rt, st) = (self.clone(), stop.clone());
        std::thread::Builder::new().name("transfer-accept".into()).spawn(move || rt.accept_loop(tcp, st))?;
        if let Some(u) = udp {
            self.answer_on(u, stop.clone(), tcp_port)?;
        }
        Ok(Listeners { stop, tcp_port, udp_port })
    }

    fn answer_on(self: &Arc<Self>, u: UdpSocket, stop: Arc<AtomicBool>, tcp_port: u16) -> io::Result<()> {
        u.set_read_timeout(Some(Duration::from_millis(500)))?;
        let rt = self.clone();
        std::thread::Builder::new().name("transfer-find".into()).spawn(move || rt.udp_loop(u, stop, tcp_port)).map(|_| ())
    }

    /// Another program (or the vault locked just before) still has the port
    /// phones look for this PC on: asked for again until it is free.
    fn become_findable(self: &Arc<Self>, stop: Arc<AtomicBool>, tcp_port: u16) {
        let weak = Arc::downgrade(self);
        let _ = std::thread::Builder::new().name("transfer-port".into()).spawn(move || {
            loop {
                std::thread::sleep(PORT_AGAIN);
                let Some(rt) = weak.upgrade().filter(|rt| !rt.is_stopped() && !stop.load(Ordering::SeqCst)) else { return };
                let Ok(u) = UdpSocket::bind(("0.0.0.0", rt.ports.udp)) else { continue };
                let port = port_of(&u);
                if rt.answer_on(u, stop.clone(), tcp_port).is_ok() {
                    if let Some(l) = lock(&rt.listeners).as_mut().filter(|l| Arc::ptr_eq(&l.stop, &stop)) {
                        l.udp_port = port;
                    }
                    diaglog::note("transfer: the phone can find this PC now");
                    rt.status_changed();
                }
                return;
            }
        });
    }

    // ---- UDP: being found (§5.1, §6) -------------------------------------------------------

    fn udp_loop(self: Arc<Self>, u: UdpSocket, stop: Arc<AtomicBool>, tcp_port: u16) {
        let mut buf = [0u8; 256];
        while !stop.load(Ordering::SeqCst) && !self.s.is_closed() {
            let Ok((n, from)) = u.recv_from(&mut buf) else { continue };
            if !is_home_address(from.ip()) {
                continue;
            }
            if let Some(reply) = self.answer_udp(&buf[..n], tcp_port) {
                let _ = u.send_to(&reply, from);
            }
        }
    }

    /// The answer to one UDP packet, or None (no reply at all).
    pub fn answer_udp(&self, p: &[u8], tcp_port: u16) -> Option<Vec<u8>> {
        if let Some(nonce) = mvtp::parse_pair_discover(p) {
            let on = self.pairing.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|x| !x.busy && x.until > Instant::now());
            return on.then(|| mvtp::pair_answer(&nonce, tcp_port));
        }
        let (ts, nonce, body, mac) = mvtp::split_discover(p)?;
        if (ts as i64 - now_ms()).abs() > CLOCK_SLACK_MS {
            return None;
        }
        let peer_key = self.peers().into_iter().filter_map(|p| p.pair_key()).find_map(|pk| {
            let dk = mvtp::disc_key(&pk);
            mvtp::discover_matches(&dk, body, mac).then_some(dk)
        })?;
        {
            let mut seen = self.replay.lock().unwrap_or_else(|e| e.into_inner());
            while seen.front().is_some_and(|(_, t)| t.elapsed() > REPLAY_KEEP) {
                seen.pop_front();
            }
            if seen.iter().any(|(n, _)| *n == nonce) {
                return None;
            }
            seen.push_back((nonce, Instant::now()));
            if seen.len() > 4096 {
                seen.pop_front();
            }
        }
        Some(mvtp::discover_answer(&peer_key, &nonce, tcp_port))
    }

    // ---- TCP --------------------------------------------------------------------------------

    fn accept_loop(self: Arc<Self>, l: TcpListener, stop: Arc<AtomicBool>) {
        while !stop.load(Ordering::SeqCst) && !self.s.is_closed() {
            match l.accept() {
                Ok((stream, from)) => {
                    if !is_home_address(from.ip()) {
                        continue;
                    }
                    let rt = self.clone();
                    let _ = std::thread::Builder::new().name("transfer-hello".into()).spawn(move || {
                        let _ = stream.set_nonblocking(false);
                        rt.handle(stream, from);
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(100)),
                Err(_) => std::thread::sleep(Duration::from_millis(200)),
            }
        }
    }

    fn handle(self: Arc<Self>, mut stream: TcpStream, _from: SocketAddr) {
        let _ = stream.set_read_timeout(Some(HANDSHAKE_TIME));
        let _ = stream.set_write_timeout(Some(HANDSHAKE_TIME));
        let Ok((_, body)) = mvtp::read_body(&mut stream) else { return };
        match body[0] {
            ty::PAIR_COMMIT => {
                let _ = self.pair(stream, &body[1..]);
            }
            ty::HELLO1 => {
                let _ = self.handshake(stream, &body[1..]);
            }
            _ => {} // close without a word
        }
    }

    // ---- pairing (§5.2–5.4) ---------------------------------------------------------------

    fn set_pairing(&self, f: impl FnOnce(&mut Pairing)) {
        if let Some(p) = self.pairing.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            f(p);
        }
        self.status_changed();
    }

    fn pair(self: &Arc<Self>, mut stream: TcpStream, commit: &[u8]) -> mvtp::Result<()> {
        {
            let mut p = self.pairing.lock().unwrap_or_else(|e| e.into_inner());
            match p.as_mut() {
                Some(x) if !x.busy && x.until > Instant::now() && x.state == "waiting" => {
                    x.busy = true;
                    x.user = None;
                }
                _ => return Ok(()),
            }
        }
        let r = self.pair_inner(&mut stream, commit);
        if !matches!(r, Ok(Some(_))) {
            // Also ends the thread still waiting for the phone's PAIR_CONFIRM.
            let _ = stream.shutdown(Shutdown::Both);
        }
        let failed = match &r {
            Ok(Some(_)) => None,
            Ok(None) => Some("Pairing was cancelled.".to_string()),
            Err(mvtp::Error::Protocol(w)) => Some(format!("Pairing failed ({w}). Try again.")),
            Err(mvtp::Error::Io(_)) => Some("The phone stopped answering. Try again.".to_string()),
        };
        {
            let mut p = self.pairing.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(x) = p.as_mut() {
                x.busy = false;
                match (&r, failed) {
                    (Ok(Some(name)), _) => {
                        x.state = "done";
                        x.message = Some(format!("Paired with {name}."));
                        x.until = Instant::now();
                    }
                    (_, why) => {
                        x.state = "failed";
                        x.message = why;
                        x.until = Instant::now();
                    }
                }
            }
        }
        self.update_listening();
        self.status_changed();
        r.map(|_| ())
    }

    /// Ok(Some(phone name)) when paired and saved; Ok(None) when someone said no.
    fn pair_inner(self: &Arc<Self>, stream: &mut TcpStream, commit: &[u8]) -> mvtp::Result<Option<String>> {
        if commit.len() != 33 || commit[0] != mvtp::VERSION {
            return Err(mvtp::Error::Protocol("bad PAIR_COMMIT"));
        }
        let c: [u8; 32] = commit[1..].try_into().unwrap();
        let eph = KeyPair::generate();
        let npc: [u8; 32] = mvtp::random();
        mvtp::write_plain(stream, ty::PAIR_PC, &[&eph.public[..], &npc].concat())?;
        let reveal = mvtp::read_plain(stream, ty::PAIR_REVEAL)?;
        if reveal.len() != 97 {
            return Err(mvtp::Error::Protocol("bad PAIR_REVEAL"));
        }
        let phone_eph: [u8; 65] = reveal[..65].try_into().unwrap();
        let np: [u8; 32] = reveal[65..].try_into().unwrap();
        if mvtp::commit(&phone_eph, &np) != c {
            return Err(mvtp::Error::Protocol("the phone's commitment didn't match"));
        }
        let z = eph.ecdh(&phone_eph)?;
        let k = mvtp::pair_keys(&c, &eph.public, &npc, &phone_eph, &np, &z);
        let mut rx = Sealer::new(k.p2c.clone());
        let mut tx = Sealer::new(k.c2p.clone());
        let read_enc = |stream: &mut TcpStream, rx: &mut Sealer, want: u8| -> mvtp::Result<Zeroizing<Vec<u8>>> {
            let (l, body) = mvtp::read_body(stream)?;
            let (t, p) = rx.open(l, &body)?;
            if t != want {
                return Err(mvtp::Error::Protocol("unexpected message"));
            }
            Ok(p)
        };
        // Phone's identity first, then ours.
        let p = read_enc(stream, &mut rx, ty::PAIR_ID)?;
        let (phone_id, phone_name) = mvtp::parse_pair_id(&p, 1, &k.t)?;
        let known = lock(&self.identity).clone();
        let me = match known {
            Some(k) => k,
            None => {
                let k = Arc::new(store::identity_or_new(&self.s.db()).map_err(|_| mvtp::Error::Protocol("couldn't keep the pairing key"))?);
                self.s.mark_dirty();
                *lock(&self.identity) = Some(k.clone());
                k
            }
        };
        let pc_name = self.vault_name();
        let frame = tx.seal(ty::PAIR_ID, &mvtp::pair_id_payload(&me, 2, &k.t, &pc_name))?;
        std::io::Write::write_all(stream, &frame)?;
        let phone_name = if phone_name.is_empty() { "Phone".to_string() } else { phone_name };
        let code = mvtp::code6(&k.sas4);
        self.set_pairing(|p| {
            p.state = "code";
            p.code = Some(code.clone());
            p.phone_name = Some(phone_name.clone());
        });
        // Now both answers: the user's (here) and the phone's (a frame).
        let (ftx, frx) = std::sync::mpsc::channel::<mvtp::Result<bool>>();
        let mut rs = stream.try_clone()?;
        rs.set_read_timeout(Some(PAIRING_TIME))?;
        let mut rx2 = rx;
        std::thread::spawn(move || {
            let r = (|| {
                let (l, body) = mvtp::read_body(&mut rs)?;
                let (t, p) = rx2.open(l, &body)?;
                if t != ty::PAIR_CONFIRM || p.len() != 1 {
                    return Err(mvtp::Error::Protocol("unexpected message"));
                }
                Ok(p[0] == 1)
            })();
            let _ = ftx.send(r);
        });
        let until = Instant::now() + PAIRING_TIME;
        let mut user: Option<bool> = None;
        let mut phone: Option<bool> = None;
        let mut sent = false;
        loop {
            if self.s.is_closed() || Instant::now() > until {
                return Ok(None);
            }
            if user.is_none() {
                user = self.pairing.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|p| p.user);
            }
            if let Some(u) = user
                && !sent
            {
                let f = tx.seal(ty::PAIR_CONFIRM, &[u as u8])?;
                std::io::Write::write_all(stream, &f)?;
                sent = true;
                if !u {
                    return Ok(None);
                }
            }
            if phone.is_none() {
                match frx.recv_timeout(Duration::from_millis(100)) {
                    Ok(Ok(v)) => {
                        phone = Some(v);
                        if !v {
                            self.set_pairing(|p| p.message = Some("Cancelled on the phone.".into()));
                            return Ok(None);
                        }
                    }
                    Ok(Err(e)) => return Err(e),
                    Err(_) => {}
                }
            } else {
                std::thread::sleep(Duration::from_millis(100));
            }
            if sent && user == Some(true) && phone == Some(true) {
                break;
            }
        }
        let peer = Peer {
            key: hex::encode(phone_id),
            name: phone_name.clone(),
            pair_key: hex::encode(*k.pair_key),
            paired_at: now_ms() / 1000,
        };
        {
            let db = self.s.db();
            store::add_peer(&db, peer).map_err(|_| mvtp::Error::Protocol("couldn't save the pairing"))?;
            *lock(&self.peers) = store::peers(&db);
        }
        self.s.mark_dirty();
        let _ = self.s.save();
        Ok(Some(phone_name))
    }

    // ---- session handshake (§7) --------------------------------------------------------------

    fn handshake(self: &Arc<Self>, mut stream: TcpStream, hello1: &[u8]) -> mvtp::Result<()> {
        let (phone_eph, np, hint) = mvtp::parse_hello1(hello1)?;
        // Which paired phone is this?
        let peer = self
            .peers()
            .into_iter()
            .find(|p| p.pair_key().is_some_and(|pk| mvtp::hint(&mvtp::disc_key(&pk), &np) == hint))
            .ok_or(mvtp::Error::Protocol("unknown phone"))?;
        // Another phone is in the middle of something: this one tries again by itself in a while.
        let other = lock(&self.conn).clone().filter(|c| !c.is_closed() && c.peer_id != peer.id());
        if other.is_some_and(|c| c.in_use()) {
            return Err(mvtp::Error::Protocol("another phone is being served"));
        }
        let phone_id = peer.public().ok_or(mvtp::Error::Protocol("bad stored key"))?;
        let pair_key = peer.pair_key().ok_or(mvtp::Error::Protocol("bad stored key"))?;
        let me = lock(&self.identity).clone().ok_or(mvtp::Error::Protocol("no identity"))?;
        let eph = KeyPair::generate();
        let npc: [u8; 32] = mvtp::random();
        let th = mvtp::th(hello1, &eph.public, &npc);
        let sig_pc = me.sign(&mvtp::hs_pc_msg(&th));
        mvtp::write_plain(&mut stream, ty::HELLO2, &[&eph.public[..], &npc, &sig_pc].concat())?;
        let sig_phone = mvtp::read_plain(&mut stream, ty::HELLO3)?;
        let th2 = mvtp::th2(&th, &sig_pc);
        if !mvtp::verify(&phone_id, &mvtp::hs_phone_msg(&th2), &sig_phone) {
            return Err(mvtp::Error::Protocol("bad phone signature"));
        }
        let z = eph.ecdh(&phone_eph)?;
        let (p2c, c2p) = mvtp::session_keys(&z, &pair_key, &th2);
        if self.is_stopped() {
            return Ok(());
        }
        // One connection per phone: a new one replaces the old.
        let old = self.conn.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(o) = old {
            o.bye(false, Some("Your phone connected again.".into()));
        }
        let c = Conn::start(self.clone(), stream, p2c, c2p, peer.name.clone(), peer.id())?;
        let mut cur = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        // The vault started locking meanwhile: never keep a connection (and the keys) on a detached runtime.
        if self.is_stopped() {
            drop(cur);
            c.bye(true, Some("This vault locked.".into()));
            return Ok(());
        }
        {
            let mut senders = lock(&self.senders);
            senders.retain(|x| !x.unsent().is_empty());
            senders.push(c.clone());
        }
        *cur = Some(c);
        drop(cur);
        *lock(&self.last_peer) = Some(peer.id());
        diaglog::note("transfer: the phone is connected");
        self.status_changed();
        self.send_waiting_soon();
        Ok(())
    }
}

/// Test hook: the TCP and UDP ports actually listened on.
#[cfg(test)]
pub(crate) fn test_ports() -> Option<(u16, Option<u16>)> {
    let rt = current()?;
    let l = rt.listeners.lock().unwrap_or_else(|e| e.into_inner());
    l.as_ref().map(|l| (l.tcp_port, l.udp_port))
}
