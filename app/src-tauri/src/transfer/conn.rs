//! One connected phone (§7 onwards): the encrypted frames, keep-alive, and
//! both directions — receiving into the vault and sending from it.
//!
//! Threads: the reader (owns the read half and hands every frame on), the
//! keep-alive (PINGs, whatever the others are busy with), the receiver (puts
//! incoming items into the vault) and the sender (offers and streams items to
//! the phone). Writing goes through one lock.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex, TryLockError};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use vault_core::{Incoming, ObjectId, ObjectKind};
use zeroize::Zeroizing;

use super::items::{self, Outgoing, Tree};
use super::mvtp::{self, Answer, Info, Offer, OfferFolder, OfferItem, Sealer, ans, bye, fail, ty};
use super::server::{Done, Progress, Rt, lock};
use crate::session::Session;

/// Nothing sent for this long: send a PING (§7).
const PING_AFTER: Duration = Duration::from_millis(if cfg!(test) { 700 } else { 15_000 });
/// How often the keep-alive looks.
const PING_LOOK: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 2_000 });
/// Nothing received for this long: the connection is gone.
const DEAD_AFTER: Duration = Duration::from_secs(45);
/// How long the phone may take to answer an offer. Before a first big send it
/// checksums everything it holds, and gives itself 15 minutes for that; a
/// phone that is gone is noticed much sooner (`DEAD_AFTER`).
const ANSWER_WAIT: Duration = Duration::from_secs(15 * 60);
/// How long it may take to confirm one item.
const ITEM_WAIT: Duration = Duration::from_secs(600);
/// After a Stop: how long the phone's last word about the cut-off item is waited for.
const STOP_WAIT: Duration = Duration::from_secs(5);
/// Between two batches the other phone still doesn't get its turn for this long.
const PAUSE: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 20 });
/// Saying goodbye never holds up locking for longer than this.
const BYE_WAIT: Duration = Duration::from_millis(200);
/// Received items are saved into the library at least this often.
const SAVE_EVERY: Duration = Duration::from_secs(20);
/// The window hears about received items at least this often.
const TELL_EVERY: Duration = Duration::from_millis(if cfg!(test) { 500 } else { 10_000 });
/// The phone may send its next offer right after the last ITEM_OK (r2): an
/// offer that arrives while the receiver is still wrapping up waits this long.
const OFFER_GRACE: Duration = Duration::from_secs(3);
/// How long an arrived file waits for its turn at the vault's pack, which an
/// import can hold for many minutes (one very big file); the phone gives up
/// after two. Then it is stored beside the packs, and so are the ones after
/// it, with hardly any waiting, until the pack is free again.
const PACK_WAIT: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 5_000 });
const PACK_WAIT_AGAIN: Duration = Duration::from_millis(50);
/// Files up to this size are collected in memory and stored in one go; bigger
/// ones wait in an (encrypted) file of their own. Either way the packs are
/// free for everything else while the file is still on its way.
const IN_MEMORY: u64 = if cfg!(test) { 1 << 20 } else { 64 << 20 };
/// An item during which the connection broke off this often is left out, so one
/// file can't hold up everything behind it for ever.
const MOST_BREAKS: u8 = 3;

const LOST: &str = "The connection to the phone was lost.";
const SILENT: &str = "The phone stopped answering.";
const LOCKED: &str = "This vault locked.";
const TAKEN_BACK: &str = "The phone couldn't read it.";

struct Writer {
    stream: TcpStream,
    sealer: Sealer,
}

/// Who pressed Stop ("Durdur" on the phone).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Who {
    Pc,
    Phone,
}

impl Who {
    fn text(self) -> String {
        match self {
            Who::Pc => "You stopped it.".into(),
            Who::Phone => "Stopped on the phone.".into(),
        }
    }
}

/// What the reader hands the receiver.
enum Rx {
    Start(u32, u64),
    Data(u32, Vec<u8>),
    End(u32, [u8; 32]),
    /// The phone takes one item back.
    Cancel(u32),
    /// Everything stops.
    Stop(Who),
    Abort,
}

/// What the reader hands the sender.
enum Tx {
    Answer(Answer),
    Ok(u32),
    Failed(u32, u8),
    Cancel(u32),
    /// Look again: someone pressed Stop.
    Wake,
    Abort,
}

/// One "Send to phone".
struct Job {
    folders: Vec<OfferFolder>,
    items: Vec<Outgoing>,
    /// `Conn::stops` when it was queued: a Stop pressed before that isn't meant for it.
    stops: u64,
    /// How often the connection already broke off during an item (by media id).
    breaks: HashMap<i64, u8>,
}

struct Sending {
    queue: VecDeque<Job>,
    /// To the sender thread, while it runs.
    tx: Option<Sender<Tx>>,
    /// Items of the job the sender is at that aren't over yet.
    doing: VecDeque<i64>,
}

pub struct Conn {
    rt: Arc<Rt>,
    pub peer_name: String,
    pub peer_id: String,
    writer: Mutex<Writer>,
    stream: TcpStream,
    closed: AtomicBool,
    last_tx: Mutex<Instant>,
    pub info: Mutex<Option<Info>>,
    // Receiving.
    rx: Mutex<Option<SyncSender<Rx>>>,
    recv_busy: AtomicBool,
    /// Received batches still being saved.
    finishing: AtomicUsize,
    /// Items that were stopped: what is still on its way of them is dropped quietly.
    dropped: Mutex<HashSet<u32>>,
    // Sending.
    sending: Mutex<Sending>,
    /// The sender thread runs (the same as `sending.tx.is_some()`, readable without waiting).
    send_busy: AtomicBool,
    /// When the last batch, either way, was done.
    worked: Mutex<Option<Instant>>,
    /// How often everything was stopped, by either side.
    stops: AtomicU64,
    stopped_by_phone: AtomicBool,
    /// "Stop everything" frames not written yet: no new offer may overtake them.
    stop_unsent: AtomicUsize,
    next_ref: Mutex<u32>,
    next_offer: Mutex<u32>,
    /// Why it ended (shown to the user).
    pub ended: Mutex<Option<String>>,
}

impl Conn {
    pub fn start(
        rt: Arc<Rt>,
        stream: TcpStream,
        p2c: Zeroizing<[u8; 32]>,
        c2p: Zeroizing<[u8; 32]>,
        peer_name: String,
        peer_id: String,
    ) -> io::Result<Arc<Conn>> {
        stream.set_nodelay(true).ok();
        stream.set_write_timeout(Some(Duration::from_secs(30)))?;
        stream.set_read_timeout(Some(Duration::from_millis(500)))?;
        let c = Arc::new(Conn {
            writer: Mutex::new(Writer { stream: stream.try_clone()?, sealer: Sealer::new(c2p) }),
            stream: stream.try_clone()?,
            rt,
            peer_name,
            peer_id,
            closed: AtomicBool::new(false),
            last_tx: Mutex::new(Instant::now()),
            info: Mutex::new(None),
            rx: Mutex::new(None),
            recv_busy: AtomicBool::new(false),
            finishing: AtomicUsize::new(0),
            dropped: Mutex::new(HashSet::new()),
            sending: Mutex::new(Sending { queue: VecDeque::new(), tx: None, doing: VecDeque::new() }),
            send_busy: AtomicBool::new(false),
            worked: Mutex::new(None),
            stops: AtomicU64::new(0),
            stopped_by_phone: AtomicBool::new(false),
            stop_unsent: AtomicUsize::new(0),
            next_ref: Mutex::new(1),
            next_offer: Mutex::new(1),
            ended: Mutex::new(None),
        });
        // Our INFO first (§7 step 5).
        let info = Info {
            app: "mediavault".into(),
            proto: 1,
            name: c.rt.vault_name(),
            free: c.rt.free_bytes().unwrap_or(0),
            kinds: items::KINDS.iter().map(|k| k.to_string()).collect(),
        };
        c.send(ty::INFO, &serde_json::to_vec(&info).unwrap_or_default())?;
        let weak = Arc::downgrade(&c);
        std::thread::Builder::new().name("transfer-alive".into()).spawn(move || {
            // Holds nothing of the connection while it sleeps.
            loop {
                std::thread::sleep(PING_LOOK);
                let Some(c) = weak.upgrade().filter(|c| !c.is_closed()) else { return };
                c.keep_alive();
            }
        })?;
        let reader = c.clone();
        std::thread::Builder::new().name("transfer-read".into()).spawn(move || {
            let mut rx = Sealer::new(p2c);
            let why = reader.read_loop(stream, &mut rx);
            reader.close(why);
        })?;
        Ok(c)
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    pub fn busy(&self) -> bool {
        self.recv_busy.load(Ordering::SeqCst)
            || self.send_busy.load(Ordering::SeqCst)
            || self.finishing.load(Ordering::SeqCst) > 0
    }

    /// Something is under way, or was a moment ago: the phone sends its files
    /// a thousand at a time, with a short pause in between.
    pub fn in_use(&self) -> bool {
        self.busy() || lock(&self.worked).is_some_and(|t| t.elapsed() < PAUSE)
    }

    /// Send one encrypted frame.
    pub fn send(&self, msg_type: u8, payload: &[u8]) -> io::Result<()> {
        if self.is_closed() {
            return Err(io::Error::new(io::ErrorKind::NotConnected, "closed"));
        }
        let wrote = {
            let mut w = lock(&self.writer);
            let frame = w.sealer.seal(msg_type, payload).map_err(|e| io::Error::other(e.to_string()))?;
            w.stream.write_all(&frame)
        };
        match wrote {
            Ok(()) => {
                *lock(&self.last_tx) = Instant::now();
                Ok(())
            }
            Err(e) => {
                // Part of the frame may be out: nothing can follow it on this connection.
                self.close(Some(LOST.into()));
                Err(e)
            }
        }
    }

    /// A PING when nothing was sent for a while. Its own thread does this: the
    /// phone hangs up after 45 s of silence, and neither the reader (data
    /// streaming in, or the vault busy) nor the receiver has anything to say
    /// for minutes while a big file arrives.
    fn keep_alive(&self) {
        let quiet = lock(&self.last_tx).elapsed();
        if quiet > PING_AFTER && !self.rt.is_stopped() {
            let _ = self.send(ty::PING, &[]);
        }
    }

    /// End the connection (once). `why` is shown to the user if a transfer was cut short.
    pub fn close(&self, why: Option<String>) {
        {
            let mut ended = lock(&self.ended);
            if self.closed.swap(true, Ordering::SeqCst) {
                return;
            }
            *ended = why;
        }
        let _ = self.stream.shutdown(Shutdown::Both);
        if let Some(tx) = lock(&self.rx).take() {
            let _ = tx.try_send(Rx::Abort);
        }
        self.to_sender(Tx::Abort);
        self.rt.conn_closed(self);
    }

    /// Say goodbye (BYE or LOCKED) and close. Never waits for a send that is
    /// stuck (the phone dropped off the Wi-Fi): locking the vault waits for this.
    pub fn bye(&self, locked: bool, why: Option<String>) {
        let until = Instant::now() + BYE_WAIT;
        while !self.is_closed() {
            let mut w = match self.writer.try_lock() {
                Ok(w) => w,
                Err(TryLockError::Poisoned(p)) => p.into_inner(),
                Err(TryLockError::WouldBlock) if Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
                Err(TryLockError::WouldBlock) => break, // closing the socket says it too (§12)
            };
            let _ = w.stream.set_write_timeout(Some(BYE_WAIT));
            let (t, p): (u8, &[u8]) = if locked { (ty::LOCKED, &[]) } else { (ty::BYE, &[bye::NORMAL]) };
            if let Ok(frame) = w.sealer.seal(t, p) {
                let _ = w.stream.write_all(&frame);
            }
            break;
        }
        self.close(why);
    }

    /// Why the connection ended, for the user.
    fn why_ended(&self) -> String {
        if self.rt.is_stopped() {
            return LOCKED.into();
        }
        lock(&self.ended).clone().unwrap_or_else(|| LOST.into())
    }

    // ---- reading -----------------------------------------------------------------------

    /// Read exactly `buf`, giving up when the other side has been silent too
    /// long or we are closing.
    fn read_full(&self, r: &mut TcpStream, buf: &mut [u8]) -> io::Result<()> {
        let mut got = 0;
        // From now: while this thread was busy with the last frame (a busy
        // vault), nothing was read, which says nothing about the phone.
        let mut last_rx = Instant::now();
        while got < buf.len() {
            if self.is_closed() {
                return Err(io::Error::new(io::ErrorKind::NotConnected, "closed"));
            }
            // The vault is locking (this connection may have missed the goodbye).
            if self.rt.is_stopped() {
                self.bye(true, Some(LOCKED.into()));
                return Err(io::Error::other(LOCKED));
            }
            match r.read(&mut buf[got..]) {
                Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the phone closed the connection")),
                Ok(n) => {
                    got += n;
                    last_rx = Instant::now();
                }
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                    if last_rx.elapsed() > DEAD_AFTER {
                        return Err(io::Error::new(io::ErrorKind::TimedOut, "nothing heard for 45 s"));
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Reading failed: what to tell the user (None: we closed it ourselves).
    fn read_error(&self, e: &io::Error) -> Option<String> {
        if self.is_closed() {
            return None;
        }
        crate::diaglog::note(&format!("transfer: reading from the phone ended: {e}"));
        Some(if e.kind() == io::ErrorKind::TimedOut { SILENT } else { LOST }.into())
    }

    fn read_loop(self: &Arc<Self>, mut r: TcpStream, rx: &mut Sealer) -> Option<String> {
        let mut pending: Option<(Vec<OfferFolder>, Vec<OfferItem>, u32)> = None;
        loop {
            let mut len = [0u8; 4];
            if let Err(e) = self.read_full(&mut r, &mut len) {
                return self.read_error(&e);
            }
            let l = u32::from_be_bytes(len);
            if !(17..=mvtp::MAX_FRAME).contains(&l) {
                return Some("The phone sent something unexpected.".into());
            }
            let mut body = vec![0u8; l as usize];
            if let Err(e) = self.read_full(&mut r, &mut body) {
                return self.read_error(&e);
            }
            let (t, p) = match rx.open(l, &body) {
                Ok(x) => x,
                Err(_) => return Some("The connection was damaged.".into()),
            };
            match t {
                ty::PING => {
                    let _ = self.send(ty::PONG, &[]);
                }
                ty::PONG => {}
                ty::INFO => {
                    if let Ok(i) = serde_json::from_slice::<Info>(&p) {
                        *lock(&self.info) = Some(i);
                        // Both said hello: what waited for this phone can go.
                        self.rt.send_waiting_soon();
                    }
                }
                ty::BYE => {
                    return match p.first() {
                        Some(&bye::LOCKED) => Some("Your phone locked its vault.".into()),
                        Some(&bye::USER_CLOSED) => Some("Aktarım was closed on the phone.".into()),
                        _ => None,
                    };
                }
                ty::LOCKED => return Some("Your phone locked its vault.".into()),
                ty::OFFER => {
                    let Ok(o) = serde_json::from_slice::<Offer>(&p) else {
                        return Some("The phone sent an offer this version doesn't understand.".into());
                    };
                    if self.recv_busy.load(Ordering::SeqCst) && !self.receive_ends_soon() {
                        // One offer at a time per direction (r2): a new one now is a mistake.
                        return Some("The phone sent a new offer too early.".into());
                    }
                    let (mut fs, mut is, _) = pending.take().unwrap_or((Vec::new(), Vec::new(), o.offer));
                    fs.extend(o.folders);
                    is.extend(o.items);
                    if is.len() > mvtp::MAX_OFFER_ITEMS {
                        return Some("The phone offered too many items at once.".into());
                    }
                    if o.last {
                        self.take_offer(o.offer, fs, is);
                    } else {
                        pending = Some((fs, is, o.offer));
                    }
                }
                ty::ITEM_START => {
                    if p.len() != 12 {
                        return Some("bad ITEM_START".into());
                    }
                    let r_ = mvtp::ref_of(&p).unwrap_or(0);
                    let size = u64::from_be_bytes(p[4..12].try_into().unwrap());
                    self.to_receiver(Rx::Start(r_, size));
                }
                ty::DATA => {
                    if p.len() < 5 {
                        return Some("bad DATA".into());
                    }
                    self.to_receiver(Rx::Data(mvtp::ref_of(&p).unwrap_or(0), p[4..].to_vec()));
                }
                ty::ITEM_END => {
                    if p.len() != 36 {
                        return Some("bad ITEM_END".into());
                    }
                    self.to_receiver(Rx::End(mvtp::ref_of(&p).unwrap_or(0), p[4..36].try_into().unwrap()));
                }
                ty::ANSWER => {
                    if let Ok(a) = serde_json::from_slice::<Answer>(&p) {
                        self.to_sender(Tx::Answer(a));
                    }
                }
                ty::ITEM_OK => {
                    if let Some(r_) = mvtp::ref_of(&p) {
                        self.to_sender(Tx::Ok(r_));
                    }
                }
                ty::ITEM_FAILED => {
                    if p.len() >= 5 {
                        self.to_sender(Tx::Failed(mvtp::ref_of(&p).unwrap_or(0), p[4]));
                    }
                }
                ty::CANCEL => {
                    if let Some(r_) = mvtp::ref_of(&p) {
                        if r_ == mvtp::CANCEL_ALL {
                            self.stop_sending(Who::Phone);
                            self.to_receiver(Rx::Stop(Who::Phone));
                        } else if r_ < mvtp::PC_REF_LIMIT {
                            // Our refs are below PC_REF_LIMIT, the phone's above it.
                            self.to_sender(Tx::Cancel(r_));
                        } else {
                            self.to_receiver(Rx::Cancel(r_));
                        }
                    }
                }
                _ => {} // unknown encrypted types are ignored (§4)
            }
        }
    }

    fn to_receiver(&self, m: Rx) {
        let tx = lock(&self.rx).clone();
        match tx {
            // Blocks when the vault is slower than the network: the phone then waits too.
            Some(tx) => {
                let _ = tx.send(m);
            }
            None => {
                // Data for nothing we expect (or the tail of something that was just stopped).
                if let Rx::Start(r, _) | Rx::Data(r, _) | Rx::End(r, _) = m {
                    let quiet = lock(&self.dropped).contains(&r);
                    if !quiet {
                        self.reply_failed(r, fail::BAD_DATA);
                    }
                }
            }
        }
    }

    /// Like `to_receiver`, but never waits (for the window's Stop button): when
    /// the receiver is behind, a helper thread hands the message over.
    fn to_receiver_soon(&self, m: Rx) {
        let tx = lock(&self.rx).clone();
        if let Some(tx) = tx
            && let Err(mpsc::TrySendError::Full(m)) = tx.try_send(m)
        {
            let _ = std::thread::Builder::new().name("transfer-cancel".into()).spawn(move || {
                let _ = tx.send(m);
            });
        }
    }

    /// An offer came while the receiver is busy: true when it finishes within
    /// a moment (the phone answered the last item's ITEM_OK at once).
    fn receive_ends_soon(&self) -> bool {
        let until = Instant::now() + OFFER_GRACE;
        while self.recv_busy.load(Ordering::SeqCst) {
            if self.is_closed() || Instant::now() > until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        true
    }

    fn to_sender(&self, m: Tx) {
        if let Some(tx) = lock(&self.sending).tx.as_ref() {
            let _ = tx.send(m);
        }
    }

    // ---- receiving -----------------------------------------------------------------------

    /// A whole offer arrived: answer it and get ready for the wanted items.
    fn take_offer(self: &Arc<Self>, offer: u32, folders: Vec<OfferFolder>, its: Vec<OfferItem>) {
        let o = Offer { offer, last: true, folders, items: its };
        let free = self.rt.free_bytes();
        let a = {
            let s = self.rt.session();
            let db = s.db();
            items::answer(&db, &o, free)
        };
        let mut done = Done::new("receive");
        let mut wanted = Vec::new();
        for x in &a.answers {
            match x.a.as_str() {
                ans::WANT => wanted.push(x.i),
                ans::HAVE => done.have += 1,
                ans::CANT => done.cant += 1,
                _ => {
                    let name = o.items.iter().find(|i| i.i == x.i).map(|i| i.name.clone()).unwrap_or_default();
                    done.fail(name, "There isn't enough free space on the vault's drive.", fail::NO_SPACE);
                }
            }
        }
        if self.send(ty::ANSWER, &serde_json::to_vec(&a).unwrap_or_default()).is_err() {
            return;
        }
        if wanted.is_empty() {
            self.rt.emit_done(&done);
            return;
        }
        // 3 MB at most, then the phone waits (see `to_receiver`).
        let (tx, rx_) = mpsc::sync_channel::<Rx>(48);
        lock(&self.dropped).clear();
        *lock(&self.rx) = Some(tx);
        self.recv_busy.store(true, Ordering::SeqCst);
        self.rt.status_changed();
        let me = self.clone();
        let started = std::thread::Builder::new().name("transfer-receive".into()).spawn(move || {
            me.receive(o, wanted, rx_, done);
            me.rt.status_changed();
        });
        if started.is_err() {
            self.end_receive();
        }
    }

    /// No more items come for the current offer: the phone may send its next
    /// one (r2). Called once per receive, before its slow wrap-up.
    fn end_receive(&self) {
        *lock(&self.rx) = None;
        self.recv_busy.store(false, Ordering::SeqCst);
    }

    fn reply_failed(&self, r: u32, why: u8) {
        let _ = self.send(ty::ITEM_FAILED, &[&r.to_be_bytes()[..], &[why]].concat());
    }

    fn receive(self: &Arc<Self>, o: Offer, wanted: Vec<u32>, rx: Receiver<Rx>, mut done: Done) {
        let s = self.rt.session();
        let by_ref: HashMap<u32, &OfferItem> = o.items.iter().map(|i| (i.i, i)).collect();
        let mut left: HashSet<u32> = wanted.iter().copied().collect();
        let total_bytes: u64 = wanted.iter().filter_map(|r| by_ref.get(r)).map(|i| i.size).sum();
        let mut prog = Progress {
            dir: "receive",
            done: 0,
            total: wanted.len(),
            bytes: 0,
            total_bytes,
            current: String::new(),
        };
        let mut tree = Tree::default();
        tree.add(&o.folders);
        let mut batch = Batch::new();
        let mut skip: Option<u32> = None; // an item being thrown away: ignore its frames
        let mut stopped: Option<Who> = None;
        loop {
            // Files the phone took back before they started.
            for r in std::mem::take(&mut batch.taken_back) {
                if left.remove(&r) {
                    self.reply_failed(r, fail::CANCELLED);
                    let name = by_ref.get(&r).map(|i| i.name.clone()).unwrap_or_default();
                    done.fail(name, TAKEN_BACK, fail::CANCELLED);
                    prog.done += 1;
                }
            }
            if left.is_empty() {
                break;
            }
            let m = match rx.recv_timeout(Duration::from_millis(500)) {
                Ok(m) => m,
                Err(RecvTimeoutError::Timeout) => {
                    if self.rt.is_stopped() {
                        break;
                    }
                    batch.tick(&self.rt, false);
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            };
            let (r, size) = match m {
                Rx::Start(r, size) => (r, size),
                Rx::Abort => break,
                Rx::Stop(who) => {
                    stopped = Some(who);
                    break;
                }
                Rx::Cancel(r) => {
                    batch.taken_back.push(r);
                    continue;
                }
                Rx::Data(r, _) => {
                    if skip != Some(r) {
                        self.reply_failed(r, fail::BAD_DATA); // an item that never started
                    }
                    continue;
                }
                Rx::End(r, _) => {
                    if skip == Some(r) {
                        skip = None;
                    } else {
                        self.reply_failed(r, fail::BAD_DATA);
                    }
                    continue;
                }
            };
            let Some(it) = by_ref.get(&r).copied().filter(|_| left.contains(&r)) else {
                self.reply_failed(r, fail::BAD_DATA);
                skip = Some(r);
                continue;
            };
            if size != it.size {
                self.reply_failed(r, fail::BAD_DATA);
                left.remove(&r);
                skip = Some(r);
                done.fail(it.name.clone(), "The phone sent a different size than it offered.", fail::BAD_DATA);
                prog.done += 1;
                continue;
            }
            prog.current = items::clean_item_name(&it.name);
            match self.receive_one(&s, &rx, it, &mut prog, &mut batch) {
                One::Stored(object_id, sha_hex) => {
                    // Noted with everything that belongs to it, before the phone hears "stored".
                    let put = keep(&s, &tree, it, &object_id, &mut batch, left.len() == 1).and_then(|_turn| {
                        let db = s.db();
                        tree.place(&db, it.folder)
                            .and_then(|f| items::insert_received(&db, f, &object_id, it, &sha_hex, it.size).map(|id| (id, f)))
                    });
                    match put {
                        Ok((id, folder)) => {
                            // Saved by this receive itself (every 20 s and at the end), not for every file.
                            s.mark_dirty_bg();
                            batch.got(id, folder);
                            done.done += 1;
                            done.bytes += it.size;
                            let _ = self.send(ty::ITEM_OK, &r.to_be_bytes());
                        }
                        Err(e) => {
                            if let Ok(oid) = ObjectId::from_hex(&object_id) {
                                let _ = s.vault().delete_object(ObjectKind::Media, &oid);
                            }
                            let One::Failed { code, why, .. } = One::not_written(e, false) else { unreachable!() };
                            done.fail(it.name.clone(), why, code);
                            self.reply_failed(r, code);
                        }
                    }
                }
                One::Failed { code, why, more } => {
                    self.reply_failed(r, code);
                    done.fail(it.name.clone(), why, code);
                    if more {
                        skip = Some(r);
                    }
                }
                One::TakenBack => {
                    self.reply_failed(r, fail::CANCELLED);
                    done.fail(it.name.clone(), TAKEN_BACK, fail::CANCELLED);
                    skip = Some(r);
                }
                One::Stopped(who) => {
                    stopped = Some(who);
                    break;
                }
                One::Gone => break,
            }
            left.remove(&r);
            prog.done += 1;
            self.rt.emit_progress(&prog, prog.done == prog.total);
            batch.tick(&self.rt, false);
        }
        if let Some(who) = stopped {
            // Everything unfinished is off (§11). What is still on its way of it is dropped quietly.
            lock(&self.dropped).extend(left.iter().copied());
            for r in left.drain() {
                self.reply_failed(r, fail::CANCELLED);
            }
            done.cancelled = true;
            done.stopped = Some(who.text());
        } else if !left.is_empty() {
            done.stopped = Some(self.why_ended());
        }
        // Every item has its ITEM_OK / ITEM_FAILED: the phone may offer more
        // now, while this batch is saved (still "busy").
        self.finishing.fetch_add(1, Ordering::SeqCst);
        lock(&self.dropped).extend(skip); // the rest of a file that failed part way
        drop(rx);
        self.end_receive();
        batch.tick(&self.rt, true);
        if !s.is_closed() && !batch.ids.is_empty() {
            let _ = s.save();
        }
        done.folder = batch.folder(&s);
        done.ids = batch.ids.clone();
        done.landing = super::store::landing_if_any(&s.db());
        *lock(&self.worked) = Some(Instant::now());
        self.finishing.fetch_sub(1, Ordering::SeqCst);
        self.rt.emit_done(&done);
        if batch.apart {
            crate::storage::pack_apart_soon(s.clone());
        }
        // Playable copies of formats this app can't show (the original stays): a job of their own.
        self.rt.queue_copies(batch.ids);
    }

    /// Take one item in: first all of it, then the check against the phone's
    /// SHA-256, and only then into the vault.
    fn receive_one(&self, s: &Arc<Session>, rx: &Receiver<Rx>, it: &OfferItem, prog: &mut Progress, batch: &mut Batch) -> One {
        let offered = it.sha256.to_ascii_lowercase();
        let mut p = Pieces {
            conn: self,
            rx,
            r: it.i,
            remaining: it.size,
            hasher: Sha256::new(),
            prog,
            batch,
            buf: Vec::new(),
            pos: 0,
            end: None,
        };
        let twice = it.size.saturating_mul(2).saturating_add(256 << 20);
        let mut held = if it.size <= IN_MEMORY {
            Held::Memory(Zeroizing::new(Vec::with_capacity(it.size as usize)))
        } else if self.rt.free_bytes().is_none_or(|free| free > twice) {
            match s.vault().incoming(ObjectKind::Media) {
                Ok(w) => Held::Aside(Box::new(w)),
                Err(e) => return One::not_written(e.to_string(), true),
            }
        } else {
            // No room for it twice, not even for a moment: straight into the pack.
            return self.receive_straight(s, it, p);
        };
        loop {
            let b = match p.piece() {
                Ok(Some(b)) => b,
                Ok(None) => break,
                Err(one) => return one,
            };
            match &mut held {
                Held::Memory(v) => v.extend_from_slice(&b),
                Held::Aside(w) => {
                    if let Err(e) = w.write_all(&b) {
                        return One::not_written(e.to_string(), true);
                    }
                }
            }
        }
        let ours: [u8; 32] = p.hasher.finalize().into();
        match self.item_end(rx, it.i, p.batch) {
            Ok(sha) if sha == ours && hex::encode(ours) == offered => {}
            Ok(_) => return One::damaged(),
            Err(one) => return one,
        }
        let wait = p.batch.pack_wait;
        let stored = match held {
            Held::Memory(v) => s.vault().add_received(&v, wait),
            Held::Aside(w) => s.vault().add_incoming(*w, wait, &|| self.rt.is_stopped()),
        };
        if let Ok((id, _)) = &stored {
            let apart = s.vault().is_apart(id);
            p.batch.apart |= apart;
            p.batch.pack_wait = if apart { PACK_WAIT_AGAIN } else { PACK_WAIT };
        }
        match stored {
            Ok((id, w)) if w.sha256_hex == offered && w.plaintext_len == it.size => One::Stored(id.to_hex(), offered),
            Ok((id, _)) => {
                let _ = s.vault().delete_object(ObjectKind::Media, &id);
                One::damaged()
            }
            Err(_) if self.rt.is_stopped() => One::Gone,
            Err(e) => One::not_written(e.to_string(), false),
        }
    }

    /// For a big file when the drive has no room for it twice: straight into
    /// the pack, which nothing else can write to meanwhile.
    fn receive_straight(&self, s: &Arc<Session>, it: &OfferItem, mut p: Pieces) -> One {
        let offered = it.sha256.to_ascii_lowercase();
        let stored = s.vault().add_object(ObjectKind::Media, &mut p);
        let (id, w) = match stored {
            Ok(x) => x,
            Err(e) => return p.end.take().unwrap_or_else(|| One::not_written(e.to_string(), true)),
        };
        let one = match self.item_end(p.rx, it.i, p.batch) {
            Ok(sha) if hex::encode(sha) == offered && w.sha256_hex == offered && w.plaintext_len == it.size => {
                return One::Stored(id.to_hex(), offered);
            }
            Ok(_) => One::damaged(),
            Err(one) => one,
        };
        let _ = s.vault().delete_object(ObjectKind::Media, &id);
        one
    }

    /// The end frame must come next: the phone's SHA-256 of the item.
    fn item_end(&self, rx: &Receiver<Rx>, want: u32, batch: &mut Batch) -> Result<[u8; 32], One> {
        loop {
            match rx.recv_timeout(Duration::from_millis(500)) {
                Ok(Rx::End(r, sha)) if r == want => return Ok(sha),
                Ok(Rx::Abort) | Err(RecvTimeoutError::Disconnected) => return Err(One::Gone),
                Ok(Rx::Cancel(r)) if r == want => return Err(One::TakenBack),
                Ok(Rx::Cancel(r)) => batch.taken_back.push(r),
                Ok(Rx::Stop(who)) => return Err(One::Stopped(who)),
                Ok(_) => return Err(One::wrong()),
                Err(RecvTimeoutError::Timeout) => {
                    if self.rt.is_stopped() || self.is_closed() {
                        return Err(One::Gone);
                    }
                }
            }
        }
    }

    // ---- sending ---------------------------------------------------------------------------

    /// Queue items to send to the phone. Returns how many, and how many were
    /// left out because the phone's vault can't keep them, or as doubles. `breaks`: see [`Job`].
    pub fn queue_send(self: &Arc<Self>, media: &[i64], folders: &[i64], breaks: HashMap<i64, u8>) -> Result<(usize, usize, usize), String> {
        let ob = {
            let s = self.rt.session();
            let db = s.db();
            items::outbox(&db, media, folders, 1)?
        };
        let (n, skipped, doubles) = (ob.items.len(), ob.skipped, ob.doubles);
        if n == 0 {
            return Err(items::nothing_to_send(skipped));
        }
        let ids: Vec<i64> = ob.items.iter().map(|o| o.media_id).collect();
        if !self.queue_job(ob.folders, ob.items, breaks.clone()) {
            // It closed a moment ago: they go when the phone is back.
            self.rt.keep_for_later(Some(&self.peer_id), ids, breaks);
        }
        self.rt.keep_list();
        Ok((n, skipped, doubles))
    }

    /// False when the connection is closed (nothing was queued).
    fn queue_job(self: &Arc<Self>, folders: Vec<OfferFolder>, mut its: Vec<Outgoing>, breaks: HashMap<i64, u8>) -> bool {
        let mut q = lock(&self.sending);
        if self.is_closed() {
            return false;
        }
        {
            let mut r = lock(&self.next_ref);
            for o in &mut its {
                o.item.i = *r;
                *r = mvtp::next_pc_ref(*r);
            }
        }
        q.queue.push_back(Job { folders, items: its, stops: self.stops.load(Ordering::SeqCst), breaks });
        if q.tx.is_some() {
            return true; // the sender takes it after what it is doing
        }
        let (tx, rx) = mpsc::channel::<Tx>();
        let me = self.clone();
        if std::thread::Builder::new().name("transfer-send".into()).spawn(move || me.send_all(rx)).is_err() {
            q.queue.clear();
            return false;
        }
        q.tx = Some(tx);
        self.send_busy.store(true, Ordering::SeqCst);
        drop(q);
        self.rt.status_changed();
        true
    }

    /// Stop everything in both directions (the connection stays).
    pub fn cancel_all(&self) {
        self.stop_unsent.fetch_add(1, Ordering::SeqCst);
        self.stop_sending(Who::Pc);
        let _ = self.send(ty::CANCEL, &mvtp::CANCEL_ALL.to_be_bytes());
        self.stop_unsent.fetch_sub(1, Ordering::SeqCst);
        // Our own receive stops too (without waiting: this runs for the window).
        self.to_receiver_soon(Rx::Stop(Who::Pc));
    }

    /// Everything queued up to now is off. What is queued from now on isn't.
    fn stop_sending(&self, who: Who) {
        let mut q = lock(&self.sending);
        q.queue.clear();
        q.doing.clear();
        self.stopped_by_phone.store(who == Who::Phone, Ordering::SeqCst);
        self.stops.fetch_add(1, Ordering::SeqCst);
        if let Some(tx) = &q.tx {
            let _ = tx.send(Tx::Wake);
        }
    }

    /// What is queued or on its way and not over yet.
    pub fn unsent(&self) -> Vec<i64> {
        let q = lock(&self.sending);
        q.doing.iter().copied().chain(q.queue.iter().flat_map(|j| j.items.iter().map(|o| o.media_id))).collect()
    }

    fn send_all(self: &Arc<Self>, rx: Receiver<Tx>) {
        loop {
            let job = {
                let mut q = lock(&self.sending);
                match q.queue.pop_front() {
                    Some(job) => {
                        q.doing = job.items.iter().map(|o| o.media_id).collect();
                        job
                    }
                    None => {
                        q.tx = None;
                        self.send_busy.store(false, Ordering::SeqCst);
                        break;
                    }
                }
            };
            let mut done = Done::new("send");
            let mut at = At::default();
            let cut = match self.send_job(&job, &rx, &mut done, &mut at) {
                Ok(()) => None,
                Err(Cut::Stopped) => {
                    let by_phone = self.stopped_by_phone.load(Ordering::SeqCst);
                    done.cancelled = true;
                    done.stopped = Some(if by_phone { Who::Phone } else { Who::Pc }.text());
                    None
                }
                Err(Cut::Locked) => {
                    // What isn't sent stays listed: `server::on_lock` keeps it for the next time.
                    done.stopped = Some(LOCKED.into());
                    self.rt.emit_done(&done);
                    lock(&self.sending).tx = None;
                    self.send_busy.store(false, Ordering::SeqCst);
                    break;
                }
                Err(Cut::Lost) => Some(self.why_ended()),
                // Still there but silent about this: start afresh, as the phone does too.
                Err(Cut::Silent) => {
                    self.close(Some(SILENT.into()));
                    Some(self.why_ended())
                }
            };
            if let Some(why) = cut {
                self.keep_rest(job, at, &mut done, why);
                self.rt.emit_done(&done);
                break;
            }
            *lock(&self.worked) = Some(Instant::now());
            self.rt.emit_done(&done);
            self.rt.keep_list();
        }
        self.rt.status_changed();
        // The phone may be back already (a new connection while this one was ending).
        self.rt.send_waiting_soon();
    }

    /// The connection broke off: what isn't sent yet waits for this phone.
    fn keep_rest(&self, job: Job, at: At, done: &mut Done, why: String) {
        let mut breaks = job.breaks;
        let mut rest: Vec<i64> = Vec::new();
        for (n, o) in job.items.iter().enumerate().skip(at.finished) {
            if n == at.finished && at.started {
                let b = breaks.entry(o.media_id).or_insert(0);
                *b += 1;
                if *b >= MOST_BREAKS {
                    done.fail(o.item.name.clone(), "The connection broke off every time this one was being sent.", fail::WRITE_ERROR);
                    continue;
                }
            }
            rest.push(o.media_id);
        }
        // Whatever was queued behind it too.
        {
            let mut q = lock(&self.sending);
            q.tx = None;
            self.send_busy.store(false, Ordering::SeqCst);
            for j in &q.queue {
                rest.extend(j.items.iter().map(|o| o.media_id));
                breaks.extend(j.breaks.iter().map(|(k, v)| (*k, *v)));
            }
        }
        done.stopped = Some(why);
        done.waiting = self.rt.keep_for_later(Some(&self.peer_id), rest, breaks);
        // Only now, and not while locking (`Rt::unsent` looks at both places).
        if !self.rt.is_stopped() {
            let mut q = lock(&self.sending);
            q.queue.clear();
            q.doing.clear();
        }
        self.rt.keep_list();
    }

    /// Stop pressed, or the vault locked, since this job was queued?
    fn still_on(&self, stops: u64) -> Result<(), Cut> {
        if self.rt.is_stopped() {
            return Err(Cut::Locked);
        }
        if self.stops.load(Ordering::SeqCst) != stops {
            return Err(Cut::Stopped);
        }
        Ok(())
    }

    fn lost(&self) -> Cut {
        if self.rt.is_stopped() { Cut::Locked } else { Cut::Lost }
    }

    /// Send a frame of a job.
    fn out(&self, t: u8, p: &[u8]) -> Result<(), Cut> {
        self.send(t, p).map_err(|_| self.lost())
    }

    /// The phone's next word about what is being sent, until `until`. `stops`:
    /// also end when someone presses Stop (None: that happened already).
    fn hear(&self, rx: &Receiver<Tx>, until: Instant, stops: Option<u64>) -> Result<Tx, Cut> {
        loop {
            if let Some(n) = stops {
                self.still_on(n)?;
            }
            match rx.recv_timeout(Duration::from_millis(300)) {
                Ok(Tx::Wake) => {}
                Ok(Tx::Abort) | Err(RecvTimeoutError::Disconnected) => return Err(self.lost()),
                Ok(m) => return Ok(m),
                Err(RecvTimeoutError::Timeout) => {
                    if self.rt.is_stopped() || self.is_closed() {
                        return Err(self.lost());
                    }
                    if Instant::now() > until {
                        return Err(Cut::Silent);
                    }
                    self.rt.still_busy();
                }
            }
        }
    }

    fn send_job(&self, job: &Job, rx: &Receiver<Tx>, done: &mut Done, at: &mut At) -> Result<(), Cut> {
        let s = self.rt.session();
        let total_bytes = job.items.iter().map(|i| i.item.size).sum();
        let mut prog = Progress { dir: "send", done: 0, total: job.items.len(), bytes: 0, total_bytes, current: String::new() };
        // At most 1000 items per offer; the next offer only after this one ends (r2).
        for chunk in job.items.chunks(mvtp::MAX_OFFER_ITEMS) {
            self.still_on(job.stops)?;
            // Stop was pressed just before this was queued: the phone must hear that first.
            while self.stop_unsent.load(Ordering::SeqCst) > 0 && !self.is_closed() {
                std::thread::sleep(Duration::from_millis(5));
            }
            let offer_no = {
                let mut n = lock(&self.next_offer);
                *n = n.wrapping_add(1);
                *n
            };
            let its: Vec<OfferItem> = chunk.iter().map(|o| o.item.clone()).collect();
            for f in mvtp::offer_frames(offer_no, &job.folders, &its) {
                self.out(ty::OFFER, &f)?;
            }
            let until = Instant::now() + ANSWER_WAIT;
            let answer = loop {
                match self.hear(rx, until, Some(job.stops))? {
                    Tx::Answer(a) if a.offer == offer_no => break a,
                    _ => continue,
                }
            };
            let said: HashMap<u32, &str> = answer.answers.iter().map(|a| (a.i, a.a.as_str())).collect();
            for o in chunk {
                let it = &o.item;
                let from = prog.bytes;
                let want = match said.get(&it.i).copied() {
                    Some(ans::WANT) => true,
                    Some(ans::HAVE) => {
                        done.have += 1;
                        false
                    }
                    Some(ans::NOSPACE) => {
                        done.fail(it.name.clone(), "There isn't enough space on the phone.", fail::NO_SPACE);
                        false
                    }
                    _ => {
                        done.cant += 1;
                        false
                    }
                };
                if want {
                    self.still_on(job.stops)?;
                    prog.current = it.name.clone();
                    match self.send_one(&s, o, job.stops, rx, &mut prog, at)? {
                        Sent::Stored => {
                            done.done += 1;
                            done.bytes += it.size;
                        }
                        Sent::Failed(why, code) => done.fail(it.name.clone(), why, code),
                    }
                }
                at.finished += 1;
                at.started = false;
                lock(&self.sending).doing.pop_front();
                prog.done += 1;
                prog.bytes = from + it.size;
                if want {
                    self.rt.emit_progress(&prog, prog.done == prog.total);
                }
            }
        }
        Ok(())
    }

    /// Stream one item to the phone and wait for its answer.
    fn send_one(&self, s: &Session, o: &Outgoing, stops: u64, rx: &Receiver<Tx>, prog: &mut Progress, at: &mut At) -> Result<Sent, Cut> {
        let it = &o.item;
        let opened = ObjectId::from_hex(&o.object_id).and_then(|oid| s.vault().open_object(ObjectKind::Media, &oid));
        let mut reader = match opened {
            Ok(r) => r,
            Err(e) => return self.leave_out(rx, it.i, e.to_string()),
        };
        at.started = true;
        self.out(ty::ITEM_START, &mvtp::item_start(it.i, it.size))?;
        let mut hasher = Sha256::new();
        let mut buf = Zeroizing::new(vec![0u8; mvtp::MAX_DATA]);
        let mut sent: u64 = 0;
        let start_bytes = prog.bytes;
        while sent < it.size {
            match self.still_on(stops) {
                Ok(()) => {}
                Err(Cut::Stopped) => return self.after_stop(rx, it.i),
                Err(c) => return Err(c),
            }
            while let Ok(m) = rx.try_recv() {
                match m {
                    // The phone can't take it (its storage is full, a write error): this one is over, the next can go.
                    Tx::Failed(r, why) if r == it.i => return self.refused(why, stops),
                    Tx::Cancel(r) if r == it.i => return Ok(Sent::Failed(Who::Phone.text(), fail::CANCELLED)),
                    Tx::Abort => return Err(self.lost()),
                    _ => {}
                }
            }
            let want = ((it.size - sent) as usize).min(buf.len());
            let n = match read_some(&mut reader, &mut buf[..want]) {
                Ok(0) => return self.leave_out(rx, it.i, "The file is shorter than the library says.".into()),
                Ok(n) => n,
                Err(e) => return self.leave_out(rx, it.i, e.to_string()),
            };
            hasher.update(&buf[..n]);
            self.out(ty::DATA, &[&it.i.to_be_bytes()[..], &buf[..n]].concat())?;
            sent += n as u64;
            prog.bytes = start_bytes + sent;
            self.rt.emit_progress(prog, false);
        }
        let sha: [u8; 32] = hasher.finalize().into();
        self.out(ty::ITEM_END, &mvtp::item_end(it.i, &sha))?;
        let until = Instant::now() + ITEM_WAIT;
        loop {
            match self.hear(rx, until, Some(stops)) {
                Ok(Tx::Ok(r)) if r == it.i => return Ok(Sent::Stored),
                Ok(Tx::Failed(r, why)) if r == it.i => return self.refused(why, stops),
                Ok(Tx::Cancel(r)) if r == it.i => return Ok(Sent::Failed(Who::Phone.text(), fail::CANCELLED)),
                Ok(_) => {}
                Err(Cut::Stopped) => return self.after_stop(rx, it.i),
                Err(c) => return Err(c),
            }
        }
    }

    /// The phone answered an item with ITEM_FAILED.
    fn refused(&self, why: u8, stops: u64) -> Result<Sent, Cut> {
        if why == fail::CANCELLED {
            self.still_on(stops)?; // its answer to Stop
        }
        let text = match why {
            fail::HASH_MISMATCH => "It arrived damaged on the phone.",
            fail::NO_SPACE => "There isn't enough space on the phone.",
            fail::WRITE_ERROR => "The phone couldn't save it.",
            fail::CANCELLED => "Stopped on the phone.",
            _ => "The phone refused it.",
        };
        Ok(Sent::Failed(text.into(), why))
    }

    /// Someone pressed Stop in the middle of item `r`. On the phone: it has
    /// forgotten the item, no answer comes. Here: its answer (ITEM_FAILED, or
    /// ITEM_OK when it was already done) comes at once, or not at all.
    fn after_stop(&self, rx: &Receiver<Tx>, r: u32) -> Result<Sent, Cut> {
        if self.stopped_by_phone.load(Ordering::SeqCst) {
            return Err(Cut::Stopped);
        }
        let until = Instant::now() + STOP_WAIT;
        loop {
            match self.hear(rx, until, None) {
                Ok(Tx::Ok(x)) if x == r => return Ok(Sent::Stored),
                Ok(Tx::Failed(x, _)) if x == r => return Err(Cut::Stopped),
                Ok(_) => {}
                Err(Cut::Silent) => return Err(Cut::Stopped),
                Err(c) => return Err(c),
            }
        }
    }

    /// Item `r` can't be read here: the phone is told not to expect it, and the next one can go.
    fn leave_out(&self, rx: &Receiver<Tx>, r: u32, why: String) -> Result<Sent, Cut> {
        self.out(ty::CANCEL, &r.to_be_bytes())?;
        let until = Instant::now() + STOP_WAIT;
        loop {
            match self.hear(rx, until, None) {
                Ok(Tx::Ok(x) | Tx::Failed(x, _)) if x == r => break,
                Ok(_) => {}
                Err(Cut::Silent) => break,
                Err(c) => return Err(c),
            }
        }
        Ok(Sent::Failed(why, fail::BAD_DATA))
    }
}

/// A file from the phone is in the vault: note what belongs to it (the library
/// itself is only saved every now and then), and make sure that both are on
/// the drive. That takes some 20 ms, so it goes on while the next file already
/// arrives, which is only confirmed once this one is safe; the `last` one is
/// waited for. At most the file sent just then can miss a power cut.
fn keep(s: &Arc<Session>, tree: &Tree, it: &OfferItem, object_id: &str, batch: &mut Batch, last: bool) -> Result<vault_core::vault::NoteTurn, String> {
    fn flush(s: &Session, id: &ObjectId) -> Result<(), String> {
        let v = s.vault();
        v.flush_object(id).and_then(|()| v.flush_notes()).map_err(|e| e.to_string())
    }
    let id = ObjectId::from_hex(object_id).map_err(|e| e.to_string())?;
    let note = Zeroizing::new(serde_json::to_vec(&tree.note(object_id, it)).map_err(|e| e.to_string())?);
    // (An error, or its thread is gone: the drive doesn't take it any more, and this file isn't taken either.)
    if let Some(before) = batch.flushing.take() {
        before.recv().map_err(|e| e.to_string())??;
    }
    let turn = s.vault().note_received(&note).map_err(|e| e.to_string())?;
    if last {
        flush(s, &id)?;
    } else {
        let (tx, rx) = mpsc::channel();
        let s = s.clone();
        let started = std::thread::Builder::new().name("transfer-flush".into()).spawn(move || {
            let _ = tx.send(flush(&s, &id));
        });
        started.map_err(|e| e.to_string())?;
        batch.flushing = Some(rx);
    }
    Ok(turn)
}

/// How far a job is.
#[derive(Default)]
struct At {
    /// Items that are over, one way or the other (they go in order).
    finished: usize,
    /// The next one was already on its way.
    started: bool,
}

/// Why a job ended early.
enum Cut {
    /// Someone pressed Stop.
    Stopped,
    /// This vault locked.
    Locked,
    /// The connection is gone.
    Lost,
    /// The phone is there but didn't answer.
    Silent,
}

/// How one item ended.
enum Sent {
    Stored,
    /// (for the user, the reason as in ITEM_FAILED)
    Failed(String, u8),
}

fn read_some(r: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut got = 0;
    while got < buf.len() {
        match r.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(got)
}

/// What a receive got so far. Saving the library and telling the window happen
/// every now and then on the way, not per file.
struct Batch {
    ids: Vec<i64>,
    /// The folder they went to, while it is the same for all.
    into: Option<i64>,
    several: bool,
    unsaved: bool,
    saved_at: Instant,
    untold: bool,
    told_at: Instant,
    /// Items the phone took back before they started.
    taken_back: Vec<u32>,
    /// How long the next file waits for the pack.
    pack_wait: Duration,
    /// Some were stored beside the packs.
    apart: bool,
    /// The file before this one is being written out to the drive (see `keep`).
    flushing: Option<Receiver<Result<(), String>>>,
}

impl Batch {
    fn new() -> Self {
        let now = Instant::now();
        Batch {
            ids: Vec::new(),
            into: None,
            several: false,
            unsaved: false,
            saved_at: now,
            untold: false,
            told_at: now,
            taken_back: Vec::new(),
            pack_wait: PACK_WAIT,
            apart: false,
            flushing: None,
        }
    }

    fn got(&mut self, id: i64, folder: i64) {
        self.several |= self.into.is_some_and(|f| f != folder);
        self.into = Some(folder);
        self.ids.push(id);
        self.unsaved = true;
        self.untold = true;
    }

    /// Called often. `over`: nothing more comes (the receive saves by itself then).
    fn tick(&mut self, rt: &Rt, over: bool) {
        if self.untold && (over || self.told_at.elapsed() >= TELL_EVERY) {
            self.untold = false;
            self.told_at = Instant::now();
            rt.emit_arrived(self.ids.len());
        }
        if self.unsaved && !over && self.saved_at.elapsed() >= SAVE_EVERY {
            self.unsaved = false;
            self.saved_at = Instant::now();
            // On a thread of its own: the next file can arrive meanwhile.
            rt.session().save_soon();
        }
    }

    /// Where to look for them: their folder when it is one, else the landing folder.
    fn folder(&self, s: &Session) -> Option<i64> {
        if self.several { super::store::landing_if_any(&s.db()) } else { self.into }
    }
}

/// How receiving one item ended.
enum One {
    /// (object id, SHA-256)
    Stored(String, String),
    /// `more`: the rest of its frames still come.
    Failed { code: u8, why: String, more: bool },
    /// The phone takes it back.
    TakenBack,
    Stopped(Who),
    /// The connection ended or the vault locked.
    Gone,
}

impl One {
    fn damaged() -> Self {
        One::Failed { code: fail::HASH_MISMATCH, why: "The file arrived damaged.".into(), more: false }
    }

    fn wrong() -> Self {
        One::Failed { code: fail::BAD_DATA, why: "The phone sent the file wrongly.".into(), more: true }
    }

    fn not_written(e: String, more: bool) -> Self {
        if crate::diskspace::is_full_error(&e) {
            One::Failed { code: fail::NO_SPACE, why: "The vault's drive is full.".into(), more }
        } else {
            One::Failed { code: fail::WRITE_ERROR, why: e, more }
        }
    }
}

/// Where a file is while it arrives.
enum Held {
    Memory(Zeroizing<Vec<u8>>),
    /// Encrypted, in a file of its own (see `vault_core::Incoming`).
    Aside(Box<Incoming>),
}

/// One item's DATA frames, in order.
struct Pieces<'a> {
    conn: &'a Conn,
    rx: &'a Receiver<Rx>,
    r: u32,
    remaining: u64,
    hasher: Sha256,
    prog: &'a mut Progress,
    batch: &'a mut Batch,
    // As a plain `Read` (`receive_straight`).
    buf: Vec<u8>,
    pos: usize,
    end: Option<One>,
}

impl Pieces<'_> {
    /// The next piece; None once all bytes are there.
    fn piece(&mut self) -> Result<Option<Vec<u8>>, One> {
        if self.remaining == 0 {
            return Ok(None);
        }
        loop {
            if self.conn.rt.is_stopped() {
                return Err(One::Gone);
            }
            match self.rx.recv_timeout(Duration::from_millis(500)) {
                Ok(Rx::Data(r, b)) if r == self.r => {
                    if b.is_empty() || b.len() as u64 > self.remaining {
                        return Err(One::wrong());
                    }
                    self.remaining -= b.len() as u64;
                    self.hasher.update(&b);
                    self.prog.bytes += b.len() as u64;
                    self.conn.rt.emit_progress(self.prog, false);
                    self.batch.tick(&self.conn.rt, false);
                    return Ok(Some(b));
                }
                Ok(Rx::Cancel(r)) if r == self.r => return Err(One::TakenBack),
                Ok(Rx::Cancel(r)) => self.batch.taken_back.push(r),
                Ok(Rx::Stop(who)) => return Err(One::Stopped(who)),
                Ok(Rx::Abort) | Err(RecvTimeoutError::Disconnected) => return Err(One::Gone),
                Ok(_) => return Err(One::wrong()),
                Err(RecvTimeoutError::Timeout) => {
                    if self.conn.is_closed() {
                        return Err(One::Gone);
                    }
                }
            }
        }
    }
}

impl Read for Pieces<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.buf.len() {
            match self.piece() {
                Ok(Some(b)) => {
                    self.buf = b;
                    self.pos = 0;
                }
                Ok(None) => return Ok(0),
                Err(one) => {
                    self.end = Some(one);
                    return Err(io::Error::other("transfer stopped"));
                }
            }
        }
        let n = (self.buf.len() - self.pos).min(out.len());
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}
