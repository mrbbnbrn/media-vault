//! End-to-end tests with a fake phone: a real vault, real sockets on this
//! computer, and the phone's side of MVTP/1 written out here from the
//! protocol document (so the PC side is checked against it, not against itself).

use std::io::Write;
use std::net::{TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use serde_json::Value;
use sha2::{Digest, Sha256};
use vault_core::{ObjectId, ObjectKind};

use super::mvtp::{self, KeyPair, Sealer, ty};
use super::server::{self, Hooks, PlayableFn, Ports, Queued};
use crate::session::{self, Session};

/// The transfer state is global: one test at a time.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

type Events = Arc<Mutex<Vec<(String, Value)>>>;

fn vault() -> (tempfile::TempDir, Arc<Session>, Events) {
    vault_with(Box::new(|_, _, _, _| (0, vec![])))
}

fn vault_with(playable: PlayableFn) -> (tempfile::TempDir, Arc<Session>, Events) {
    let t = tempfile::tempdir().unwrap();
    let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
    let s = Arc::new(s);
    let ev = unlocked(&s, playable);
    (t, s, ev)
}

/// The transfer starts with this vault, as after an unlock.
fn unlocked(s: &Arc<Session>, playable: PlayableFn) -> Events {
    unlocked_on(s, playable, Ports { tcp: 0, udp: 0 })
}

fn unlocked_on(s: &Arc<Session>, playable: PlayableFn, ports: Ports) -> Events {
    let ev: Events = Arc::default();
    let ev2 = ev.clone();
    server::on_unlock(
        s.clone(),
        Hooks {
            emit: Box::new(move |n, v| ev2.lock().unwrap().push((n.to_string(), v))),
            keep_awake: Box::new(|| {}),
            playable,
        },
        ports,
    );
    ev
}

fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(15);
    while !f() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The data of every event with this name so far.
fn events(ev: &Events, name: &str) -> Vec<Value> {
    ev.lock().unwrap().iter().filter(|(n, _)| n == name).map(|(_, v)| v.clone()).collect()
}

/// Run `f` on a thread of its own; it must be done within `secs` (a hang fails the test instead of stopping it).
fn within<T: Send + 'static>(secs: u64, what: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(Duration::from_secs(secs)).unwrap_or_else(|_| panic!("{what} took longer than {secs} s"))
}

fn done_events(ev: &Events, dir: &str) -> Vec<Value> {
    ev.lock()
        .unwrap()
        .iter()
        .filter(|(n, v)| n == "transfer-done" && v["dir"] == dir)
        .map(|(_, v)| v.clone())
        .collect()
}

fn udp_ask(port: u16, packet: &[u8]) -> Option<Vec<u8>> {
    let u = UdpSocket::bind("127.0.0.1:0").unwrap();
    u.set_read_timeout(Some(Duration::from_millis(700))).unwrap();
    u.send_to(packet, ("127.0.0.1", port)).unwrap();
    let mut buf = [0u8; 256];
    u.recv_from(&mut buf).ok().map(|(n, _)| buf[..n].to_vec())
}

/// What the phone keeps after pairing.
struct PhonePairing {
    id: KeyPair,
    pc_id: [u8; 65],
    pair_key: [u8; 32],
}

/// The phone's side of pairing (§5). The test plays the user on both sides.
fn pair(phone_says: bool, pc_says: bool) -> Result<PhonePairing, String> {
    // (The pairing before may still be closing.)
    wait_for("pairing to start", || server::pair_start().is_ok());
    let (tcp, udp) = server::test_ports().expect("listening while pairing");
    let udp = udp.expect("udp port");
    // §5.1: find the PC.
    let n: [u8; 16] = mvtp::random();
    let ans = udp_ask(udp, &mvtp::pair_discover(&n)).expect("PAIR_ANSWER");
    assert_eq!(ans, mvtp::pair_answer(&n, tcp));
    // §5.2
    let mut s = TcpStream::connect(("127.0.0.1", tcp)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let eph = KeyPair::generate();
    let np: [u8; 32] = mvtp::random();
    let c = mvtp::commit(&eph.public, &np);
    mvtp::write_plain(&mut s, ty::PAIR_COMMIT, &[&[1u8][..], &c].concat()).unwrap();
    let pcp = mvtp::read_plain(&mut s, ty::PAIR_PC).map_err(|e| e.to_string())?;
    let pc_eph: [u8; 65] = pcp[..65].try_into().unwrap();
    let npc: [u8; 32] = pcp[65..97].try_into().unwrap();
    mvtp::write_plain(&mut s, ty::PAIR_REVEAL, &[&eph.public[..], &np].concat()).unwrap();
    let z = eph.ecdh(&pc_eph).unwrap();
    let k = mvtp::pair_keys(&c, &pc_eph, &npc, &eph.public, &np, &z);
    let mut tx = Sealer::new(k.p2c.clone());
    let mut rx = Sealer::new(k.c2p.clone());
    // §5.3
    let id = KeyPair::generate();
    s.write_all(&tx.seal(ty::PAIR_ID, &mvtp::pair_id_payload(&id, 1, &k.t, "Telefon")).unwrap()).unwrap();
    let (l, body) = mvtp::read_body(&mut s).map_err(|e| e.to_string())?;
    let (t, p) = rx.open(l, &body).unwrap();
    assert_eq!(t, ty::PAIR_ID);
    let (pc_id, pc_name) = mvtp::parse_pair_id(&p, 2, &k.t).unwrap();
    assert_eq!(pc_name, "V");
    // The PC shows the same code.
    let code = mvtp::code6(&k.sas4);
    wait_for("the code on the PC", || server::status().pairing.and_then(|p| p.code) == Some(code.clone()));
    assert_eq!(server::status().pairing.unwrap().phone_name.as_deref(), Some("Telefon"));
    server::pair_confirm(pc_says).unwrap();
    s.write_all(&tx.seal(ty::PAIR_CONFIRM, &[phone_says as u8]).unwrap()).unwrap();
    // The PC's answer.
    if pc_says {
        let (l, body) = mvtp::read_body(&mut s).map_err(|e| e.to_string())?;
        let (t, p) = rx.open(l, &body).unwrap();
        assert_eq!((t, p.as_slice()), (ty::PAIR_CONFIRM, &[1u8][..]));
    }
    wait_for("pairing to end", || {
        server::status().pairing.is_some_and(|p| p.state == "done" || p.state == "failed")
    });
    let st = server::status().pairing.unwrap();
    if st.state != "done" {
        return Err(st.message.unwrap_or_default());
    }
    Ok(PhonePairing { id, pc_id, pair_key: *k.pair_key })
}

/// A connected fake phone (§6–§7).
struct Phone {
    s: TcpStream,
    tx: Sealer,
    rx: Sealer,
}

impl Phone {
    fn connect(pp: &PhonePairing) -> Phone {
        let (_, udp) = server::test_ports().unwrap();
        let dk = mvtp::disc_key(&pp.pair_key);
        let n: [u8; 16] = mvtp::random();
        let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
        let pkt = mvtp::discover(&dk, ts, &n);
        let ans = udp_ask(udp.unwrap(), &pkt).expect("DISCOVER_ANSWER");
        assert_eq!(ans.len(), 6 + 16 + 2 + 32);
        assert_eq!(&ans[6..22], &n);
        let port = u16::from_be_bytes([ans[22], ans[23]]);
        assert_eq!(&ans[24..], &mvtp::hmac256(&*dk, &[&ans[..24]])[..]);
        assert!(udp_ask(udp.unwrap(), &pkt).is_none(), "a replayed DISCOVER gets no answer");
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let eph = KeyPair::generate();
        let np: [u8; 32] = mvtp::random();
        let hello1 = [&[1u8][..], &eph.public, &np, &mvtp::hint(&dk, &np)].concat();
        mvtp::write_plain(&mut s, ty::HELLO1, &hello1).unwrap();
        let h2 = mvtp::read_plain(&mut s, ty::HELLO2).unwrap();
        let pc_eph: [u8; 65] = h2[..65].try_into().unwrap();
        let npc: [u8; 32] = h2[65..97].try_into().unwrap();
        let sig_pc: [u8; 64] = h2[97..161].try_into().unwrap();
        let th = mvtp::th(&hello1, &pc_eph, &npc);
        assert!(mvtp::verify(&pp.pc_id, &mvtp::hs_pc_msg(&th), &sig_pc), "the PC proves who it is");
        let th2 = mvtp::th2(&th, &sig_pc);
        mvtp::write_plain(&mut s, ty::HELLO3, &pp.id.sign(&mvtp::hs_phone_msg(&th2))).unwrap();
        let z = eph.ecdh(&pc_eph).unwrap();
        let (p2c, c2p) = mvtp::session_keys(&z, &pp.pair_key, &th2);
        let mut ph = Phone { s, tx: Sealer::new(p2c), rx: Sealer::new(c2p) };
        let (t, info) = ph.recv();
        assert_eq!(t, ty::INFO);
        let info: mvtp::Info = serde_json::from_slice(&info).unwrap();
        assert_eq!(info.app, "mediavault");
        ph.send(ty::INFO, br#"{"app":"baroalarm","proto":1,"name":"Telefon","free":99999999999,"kinds":["image","gif","video"]}"#);
        ph
    }

    fn send(&mut self, t: u8, p: &[u8]) {
        let f = self.tx.seal(t, p).unwrap();
        self.s.write_all(&f).unwrap();
    }

    /// The next frame, whatever it is.
    fn recv_any(&mut self) -> (u8, Vec<u8>) {
        let (l, body) = mvtp::read_body(&mut self.s).unwrap();
        let (t, p) = self.rx.open(l, &body).unwrap();
        (t, p.to_vec())
    }

    fn recv(&mut self) -> (u8, Vec<u8>) {
        loop {
            let (t, p) = self.recv_any();
            if t != ty::PING && t != ty::PONG {
                return (t, p);
            }
        }
    }

    fn recv_json(&mut self, want: u8) -> Value {
        let (t, p) = self.recv();
        assert_eq!(t, want, "message type");
        serde_json::from_slice(&p).unwrap()
    }

    /// The PC's next offer: its number, and (ref, name) of every item.
    fn recv_offer(&mut self) -> (u64, Vec<(u32, String)>) {
        let off = self.recv_json(ty::OFFER);
        let its = off["items"].as_array().unwrap().iter();
        (off["offer"].as_u64().unwrap(), its.map(|i| (i["i"].as_u64().unwrap() as u32, i["name"].as_str().unwrap().to_string())).collect())
    }

    /// Answer an offer of the PC: the same for every item.
    fn answer(&mut self, (offer, its): &(u64, Vec<(u32, String)>), what: &str) {
        let a: Vec<Value> = its.iter().map(|(i, _)| serde_json::json!({"i": i, "a": what})).collect();
        self.send(ty::ANSWER, &serde_json::to_vec(&serde_json::json!({"offer": offer, "answers": a})).unwrap());
    }

    /// Take one whole file from the PC (ITEM_START … ITEM_END) and confirm it.
    fn take_file(&mut self, r: u32) -> Vec<u8> {
        let (t, p) = self.recv();
        assert_eq!((t, mvtp::ref_of(&p)), (ty::ITEM_START, Some(r)));
        let mut got = Vec::new();
        loop {
            let (t, p) = self.recv();
            assert_eq!(mvtp::ref_of(&p), Some(r));
            match t {
                ty::DATA => got.extend_from_slice(&p[4..]),
                ty::ITEM_END => break,
                other => panic!("unexpected {other:#x}"),
            }
        }
        self.send(ty::ITEM_OK, &r.to_be_bytes());
        got
    }

    /// Send one file in DATA frames of `piece` bytes.
    fn send_file(&mut self, r: u32, data: &[u8], piece: usize, sha: &[u8; 32]) {
        self.send(ty::ITEM_START, &mvtp::item_start(r, data.len() as u64));
        for c in data.chunks(piece) {
            self.send(ty::DATA, &[&r.to_be_bytes()[..], c].concat());
        }
        self.send(ty::ITEM_END, &mvtp::item_end(r, sha));
    }
}

fn sha(b: &[u8]) -> [u8; 32] {
    Sha256::digest(b).into()
}

fn bytes(n: usize, seed: u8) -> Vec<u8> {
    (0..n).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect()
}

fn offer_json(offer: u32, items: &[(u32, &[u8], &str, &str, i64)]) -> Vec<u8> {
    let its: Vec<Value> = items
        .iter()
        .map(|(i, data, name, kind, folder)| {
            serde_json::json!({
                "i": i, "sha256": hex::encode(sha(data)), "name": name, "size": data.len(),
                "kind": kind, "mime": "", "w": 0, "h": 0, "dur_ms": 0, "taken": 1751371200000i64,
                "fav": true, "tags": ["deniz"], "marks": [], "folder": folder
            })
        })
        .collect();
    serde_json::to_vec(&serde_json::json!({
        "offer": offer, "last": true,
        "folders": [{"f": 0, "parent": -1, "name": "Tatil", "tags": ["yaz"]},
                    {"f": 1, "parent": 0, "name": "Bodrum 2026", "tags": []}],
        "items": its
    }))
    .unwrap()
}

fn stored(s: &Session, name: &str) -> Option<(i64, Vec<u8>, i64)> {
    let row: Option<(i64, String, i64)> = s
        .db()
        .query_row("SELECT id, object_id, folder_id FROM media WHERE original_name = ? AND deleted_at IS NULL", [name], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .ok();
    let (id, oid, folder) = row?;
    let data = s.vault().read_object(ObjectKind::Media, &ObjectId::from_hex(&oid).unwrap()).unwrap();
    Some((id, data.to_vec(), folder))
}

#[test]
fn pair_find_connect_and_transfer_both_ways() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (_t, s, ev) = vault();
    // Nothing paired: not listening at all.
    assert!(!server::status().listening);
    let pp = pair(true, true).unwrap();
    let st = server::status();
    assert_eq!(st.peers.len(), 1);
    assert_eq!(st.peers[0].name, "Telefon");
    assert!(st.listening, "keeps listening for the paired phone");

    let mut ph = Phone::connect(&pp);
    wait_for("connected", || server::status().connected.as_deref() == Some("Telefon"));

    // ---- phone → PC: two files (one in two DATA pieces) and a PDF it can't take.
    let a = bytes(100_000, 1);
    let b = bytes(10, 2);
    ph.send(
        ty::OFFER,
        &offer_json(7, &[(1, &a, "IMG_0001.HEIC", "image", 1), (2, &b, "b.jpg", "image", -1), (3, b"%PDF", "x.pdf", "pdf", -1)]),
    );
    let ansv = ph.recv_json(ty::ANSWER);
    assert_eq!(ansv["offer"], 7);
    let got: Vec<&str> = ansv["answers"].as_array().unwrap().iter().map(|x| x["a"].as_str().unwrap()).collect();
    assert_eq!(got, ["want", "want", "cant"]);
    ph.send_file(1, &a, 65_536, &sha(&a));
    let (t, p) = ph.recv();
    assert_eq!((t, &p[..]), (ty::ITEM_OK, &1u32.to_be_bytes()[..]));
    // A damaged file: the end hash doesn't match → refused, nothing kept.
    ph.send_file(2, &b, 64, &sha(b"something else"));
    let (t, p) = ph.recv();
    assert_eq!((t, &p[..]), (ty::ITEM_FAILED, &[0, 0, 0, 2, mvtp::fail::HASH_MISMATCH][..]));
    wait_for("receive done", || !done_events(&ev, "receive").is_empty());
    let d = &done_events(&ev, "receive")[0];
    assert_eq!((d["done"].as_u64(), d["cant"].as_u64()), (Some(1), Some(1)));
    assert_eq!(d["failed"].as_array().unwrap().len(), 1);
    let (got_id, data, folder) = stored(&s, "IMG_0001.HEIC").expect("stored");
    assert_eq!(d["ids"], serde_json::json!([got_id]), "what arrived, by number");
    assert_eq!(data, a, "the same bytes arrive");
    assert!(stored(&s, "b.jpg").is_none());
    // Landing folder / Tatil / Bodrum 2026, folder tag on Tatil, item tag and favourite.
    let path: (String, String, String) = s
        .db()
        .query_row(
            "SELECT f.name, p.name, g.name FROM folders f JOIN folders p ON p.id = f.parent_id JOIN folders g ON g.id = p.parent_id WHERE f.id = ?",
            [folder],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(path, ("Bodrum 2026".into(), "Tatil".into(), "Received from phone".into()));
    let fav: i64 = s.db().query_row("SELECT favourite FROM media WHERE id = ?", [got_id], |r| r.get(0)).unwrap();
    assert_eq!(fav, 1);

    // The same file offered again for the same folder: "have" (§9.2: only the target folder counts).
    ph.send(ty::OFFER, &offer_json(8, &[(4, &a, "again.heic", "image", 1)]));
    let ansv = ph.recv_json(ty::ANSWER);
    assert_eq!(ansv["answers"][0]["a"], "have");

    // ---- PC → phone: the received file (phone says "have") and a new one.
    let c = bytes(150_000, 3);
    let top = crate::library::get_or_create_folder(&s.db(), None, "Trips").unwrap();
    let new_id = crate::import::add_bytes(&s, Some(top), "c.jpg", &c).unwrap();
    assert_eq!(server::send(&[got_id, new_id], &[]).unwrap(), Queued { items: 2, skipped: 0, doubles: 0, waiting: false });
    let off = ph.recv_json(ty::OFFER);
    assert_eq!(off["last"], true);
    let items = off["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    let ra = items[0]["i"].as_u64().unwrap() as u32;
    let rc = items[1]["i"].as_u64().unwrap() as u32;
    assert_eq!(items[1]["sha256"], hex::encode(sha(&c)));
    assert_eq!(items[1]["name"], "c.jpg");
    // Folder paths: the received item's full path, and Trips.
    let names: Vec<&str> = off["folders"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"Received from phone") && names.contains(&"Trips"), "{names:?}");
    ph.send(
        ty::ANSWER,
        &serde_json::to_vec(&serde_json::json!({"offer": off["offer"], "answers": [{"i": ra, "a": "have"}, {"i": rc, "a": "want"}]}))
            .unwrap(),
    );
    let (t, p) = ph.recv();
    assert_eq!(t, ty::ITEM_START);
    assert_eq!(mvtp::ref_of(&p), Some(rc));
    assert_eq!(u64::from_be_bytes(p[4..12].try_into().unwrap()), c.len() as u64);
    let mut got = Vec::new();
    loop {
        let (t, p) = ph.recv();
        match t {
            ty::DATA => {
                assert!(p.len() - 4 <= mvtp::MAX_DATA);
                got.extend_from_slice(&p[4..]);
            }
            ty::ITEM_END => {
                assert_eq!(&p[4..], &sha(&c));
                break;
            }
            other => panic!("unexpected {other:#x}"),
        }
    }
    assert_eq!(got, c);
    ph.send(ty::ITEM_OK, &rc.to_be_bytes());
    wait_for("send done", || !done_events(&ev, "send").is_empty());
    let d = &done_events(&ev, "send")[0];
    assert_eq!((d["done"].as_u64(), d["have"].as_u64()), (Some(1), Some(1)));
    assert!(d["stopped"].is_null());

    // ---- Locking mid-file: the phone hears LOCKED, nothing half-received is kept.
    let big = bytes(400_000, 9);
    ph.send(ty::OFFER, &offer_json(9, &[(10, &big, "big.mov", "video", -1)]));
    assert_eq!(ph.recv_json(ty::ANSWER)["answers"][0]["a"], "want");
    ph.send(ty::ITEM_START, &mvtp::item_start(10, big.len() as u64));
    ph.send(ty::DATA, &[&10u32.to_be_bytes()[..], &big[..65_536]].concat());
    std::thread::sleep(Duration::from_millis(200));
    server::on_lock();
    let (t, _) = ph.recv();
    assert_eq!(t, ty::LOCKED);
    assert!(stored(&s, "big.mov").is_none());
    assert!(!server::status().listening);
    wait_for("the cut-short receive to report", || {
        done_events(&ev, "receive").iter().any(|d| d["stopped"].as_str() == Some("This vault locked.") && d["locked"] == true)
    });
    // What the window hears last names nobody.
    wait_for("the last status", || events(&ev, "transfer-status").last().unwrap()["peers"].as_array().unwrap().is_empty());
}

#[test]
fn strangers_and_refusals() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (_t, s, _ev) = vault();
    // The user says no on the PC: nothing saved.
    assert!(pair(true, false).is_err());
    assert!(server::status().peers.is_empty());
    // The phone says no.
    assert!(pair(false, true).is_err());
    assert!(server::status().peers.is_empty());
    // A real pairing, then a stranger with the wrong key.
    let pp = pair(true, true).unwrap();
    let (tcp, udp) = server::test_ports().unwrap();
    let wrong = mvtp::disc_key(&[7u8; 32]);
    let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    assert!(udp_ask(udp.unwrap(), &mvtp::discover(&wrong, ts, &mvtp::random())).is_none(), "strangers get no reply");
    // An old DISCOVER (clock 1 hour off) gets no reply either.
    let dk = mvtp::disc_key(&pp.pair_key);
    assert!(udp_ask(udp.unwrap(), &mvtp::discover(&dk, ts - 3_600_000, &mvtp::random())).is_none());
    // Pairing packets get no reply outside pairing mode.
    assert!(udp_ask(udp.unwrap(), &mvtp::pair_discover(&mvtp::random())).is_none());
    // A HELLO1 with a hint for no known phone: closed without a word.
    let mut tcp1 = TcpStream::connect(("127.0.0.1", tcp)).unwrap();
    tcp1.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let eph = KeyPair::generate();
    let np: [u8; 32] = mvtp::random();
    mvtp::write_plain(&mut tcp1, ty::HELLO1, &[&[1u8][..], &eph.public, &np, &[0u8; 8]].concat()).unwrap();
    assert!(mvtp::read_body(&mut tcp1).is_err());
    // The right phone, but a forged HELLO3: closed.
    let mut tcp2 = TcpStream::connect(("127.0.0.1", tcp)).unwrap();
    tcp2.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let hello1 = [&[1u8][..], &eph.public, &np, &mvtp::hint(&dk, &np)].concat();
    mvtp::write_plain(&mut tcp2, ty::HELLO1, &hello1).unwrap();
    mvtp::read_plain(&mut tcp2, ty::HELLO2).unwrap();
    mvtp::write_plain(&mut tcp2, ty::HELLO3, &KeyPair::generate().sign(b"nonsense")).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(server::status().connected.is_none());
    // Nothing to send is said at once, also while the phone is away.
    assert!(server::send(&[999], &[]).unwrap_err().contains("nothing to send"));
    // Forgetting the phone stops listening, and what waited for it goes.
    let pic = crate::import::add_bytes(&s, None, "waits.jpg", b"picture").unwrap();
    assert!(server::send(&[pic], &[]).unwrap().waiting);
    assert_eq!(server::status().waiting, 1);
    let id = server::status().peers[0].id.clone();
    server::forget(&id).unwrap();
    assert_eq!(server::status().waiting, 0);
    assert!(server::send(&[pic], &[]).unwrap_err().contains("No phone is paired"));
    assert!(server::status().peers.is_empty());
    assert!(!server::status().listening);
    server::on_lock();
}

#[test]
fn next_offer_right_after_the_last_item() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    // Playable copies take a while (ffmpeg): the phone must not have to wait for them.
    let running = Arc::new(AtomicUsize::new(0));
    let most = Arc::new(AtomicUsize::new(0));
    let (r2, m2) = (running.clone(), most.clone());
    let playable: PlayableFn = Box::new(move |_, ids, _, progress| {
        let now = r2.fetch_add(1, Ordering::SeqCst) + 1;
        m2.fetch_max(now, Ordering::SeqCst);
        progress(0, ids.len());
        std::thread::sleep(Duration::from_millis(1500));
        r2.fetch_sub(1, Ordering::SeqCst);
        (ids.len(), vec![])
    });
    let (_t, s, ev) = vault_with(playable);
    let pp = pair(true, true).unwrap();
    let mut ph = Phone::connect(&pp);
    wait_for("connected", || server::status().connected.as_deref() == Some("Telefon"));
    let a = bytes(70_000, 4);
    let b = bytes(5_000, 5);
    ph.send(ty::OFFER, &offer_json(1, &[(21, &a, "first.heic", "image", -1)]));
    assert_eq!(ph.recv_json(ty::ANSWER)["answers"][0]["a"], "want");
    ph.send_file(21, &a, 65_536, &sha(&a));
    let (t, p) = ph.recv();
    assert_eq!((t, &p[..]), (ty::ITEM_OK, &21u32.to_be_bytes()[..]));
    // At once, as r2 allows: the next offer while the PC still works on the first batch.
    ph.send(ty::OFFER, &offer_json(2, &[(22, &b, "second.heic", "image", -1)]));
    assert_eq!(ph.recv_json(ty::ANSWER)["answers"][0]["a"], "want");
    ph.send_file(22, &b, 65_536, &sha(&b));
    let (t, p) = ph.recv();
    assert_eq!((t, &p[..]), (ty::ITEM_OK, &22u32.to_be_bytes()[..]));
    // Both are reported at once; the copies are a job of their own.
    wait_for("both batches done", || done_events(&ev, "receive").len() == 2);
    let ds = done_events(&ev, "receive");
    assert!(ds.iter().all(|d| d["done"] == 1 && d["stopped"].is_null()), "{ds:?}");
    assert!(events(&ev, "transfer-copies-done").is_empty(), "the batches don't wait for the copies");
    wait_for("the copies", || !events(&ev, "transfer-copies-done").is_empty());
    let c = events(&ev, "transfer-copies-done");
    assert_eq!((c.len(), c[0]["made"].as_u64(), c[0]["stopped"].as_bool()), (1, Some(2), Some(false)), "one job for both batches");
    assert!(events(&ev, "transfer-copies").iter().all(|p| p["total"] == 1));
    assert_eq!(most.load(Ordering::SeqCst), 1, "playable copies: one batch at a time");
    assert!(stored(&s, "first.heic").is_some() && stored(&s, "second.heic").is_some());
    assert_eq!(server::status().connected.as_deref(), Some("Telefon"));
    assert!(!server::status().busy);
    server::on_lock();
}

#[test]
fn stop_from_the_window_ends_a_receive() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (_t, s, ev) = vault();
    let pp = pair(true, true).unwrap();
    let mut ph = Phone::connect(&pp);
    wait_for("connected", || server::status().connected.as_deref() == Some("Telefon"));
    let big = bytes(300_000, 6);
    ph.send(ty::OFFER, &offer_json(3, &[(31, &big, "big.mp4", "video", -1)]));
    assert_eq!(ph.recv_json(ty::ANSWER)["answers"][0]["a"], "want");
    ph.send(ty::ITEM_START, &mvtp::item_start(31, big.len() as u64));
    for c in big[..196_608].chunks(65_536) {
        ph.send(ty::DATA, &[&31u32.to_be_bytes()[..], c].concat());
    }
    wait_for("busy", || server::status().busy);
    let t0 = Instant::now();
    server::cancel().unwrap();
    assert!(t0.elapsed() < Duration::from_secs(1), "Stop never waits");
    let (t, p) = ph.recv();
    assert_eq!((t, &p[..]), (ty::CANCEL, &mvtp::CANCEL_ALL.to_be_bytes()[..]));
    let (t, p) = ph.recv();
    assert_eq!((t, &p[..]), (ty::ITEM_FAILED, &[0, 0, 0, 31, mvtp::fail::CANCELLED][..]));
    wait_for("receive done", || !done_events(&ev, "receive").is_empty());
    assert!(stored(&s, "big.mp4").is_none());
    // The rest of it that was already on its way: dropped without another word
    // (each piece used to be answered as bad data).
    for c in big[196_608..].chunks(65_536) {
        ph.send(ty::DATA, &[&31u32.to_be_bytes()[..], c].concat());
    }
    // The connection stays and takes the next offer.
    ph.send(ty::OFFER, &offer_json(4, &[(32, b"tiny", "t.jpg", "image", -1)]));
    assert_eq!(ph.recv_json(ty::ANSWER)["answers"][0]["a"], "want");
    server::on_lock();
}

/// Paired and connected, ready to send.
fn connected() -> (tempfile::TempDir, Arc<Session>, Events, PhonePairing, Phone) {
    let (t, s, ev) = vault();
    let pp = pair(true, true).unwrap();
    let ph = Phone::connect(&pp);
    wait_for("connected", || server::status().connected.as_deref() == Some("Telefon"));
    (t, s, ev, pp, ph)
}

fn add(s: &Session, name: &str, data: &[u8]) -> i64 {
    crate::import::add_bytes(s, None, name, data).unwrap()
}

/// The phone hangs up when it hears nothing for 45 s. While a file streams in
/// the PC's reads never time out, so its PING must not depend on that.
#[test]
fn pings_go_out_while_a_file_streams_in() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (_t, s, _ev, _pp, mut ph) = connected();
    let a = bytes(50_000, 1);
    ph.send(ty::OFFER, &offer_json(1, &[(1, &a, "slow.mp4", "video", -1)]));
    assert_eq!(ph.recv_json(ty::ANSWER)["answers"][0]["a"], "want");
    ph.send(ty::ITEM_START, &mvtp::item_start(1, a.len() as u64));
    // 2.5 s without a pause long enough for the PC to notice one.
    for c in a.chunks(1000) {
        ph.send(ty::DATA, &[&1u32.to_be_bytes()[..], c].concat());
        std::thread::sleep(Duration::from_millis(50));
    }
    ph.send(ty::ITEM_END, &mvtp::item_end(1, &sha(&a)));
    let mut pings = 0;
    loop {
        match ph.recv_any() {
            (ty::PING, _) => pings += 1,
            (ty::ITEM_OK, _) => break,
            (t, _) => panic!("unexpected {t:#x}"),
        }
    }
    assert!(pings >= 2, "the phone heard {pings} PINGs while its file was arriving");
    assert!(stored(&s, "slow.mp4").is_some());
    server::on_lock();
}

/// Several files, stopped in the middle of the first one, by either side: the
/// receive is over at once and the next offer is taken.
#[test]
fn stopping_a_receive_of_several_files_ends_all_of_it() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (_t, s, ev, _pp, mut ph) = connected();
    let files: Vec<Vec<u8>> = (0..3).map(|i| bytes(300_000, 20 + i)).collect();
    for (round, on_the_phone) in [(0u32, true), (1, false)] {
        let r = |k: u32| 100 * (round + 1) + k;
        let before = done_events(&ev, "receive").len();
        let names = ["a.mp4", "b.mp4", "c.mp4"];
        let its: Vec<(u32, &[u8], &str, &str, i64)> = (0..3).map(|k| (r(k), &files[k as usize][..], names[k as usize], "video", -1)).collect();
        ph.send(ty::OFFER, &offer_json(10 + round, &its));
        assert_eq!(ph.recv_json(ty::ANSWER)["answers"].as_array().unwrap().len(), 3);
        ph.send(ty::ITEM_START, &mvtp::item_start(r(0), files[0].len() as u64));
        let data = [&r(0).to_be_bytes()[..], &files[0][..65_536]].concat();
        ph.send(ty::DATA, &data);
        wait_for("busy", || server::status().busy);
        if on_the_phone {
            ph.send(ty::CANCEL, &mvtp::CANCEL_ALL.to_be_bytes());
        } else {
            server::cancel().unwrap();
            let (t, p) = ph.recv();
            assert_eq!((t, &p[..]), (ty::CANCEL, &mvtp::CANCEL_ALL.to_be_bytes()[..]));
            ph.send(ty::DATA, &data); // was already on its way
        }
        wait_for("the receive to end", || done_events(&ev, "receive").len() == before + 1);
        let d = done_events(&ev, "receive").pop().unwrap();
        assert_eq!((d["done"].as_u64(), d["cancelled"].as_bool()), (Some(0), Some(true)), "{d}");
        assert_eq!(d["failed"].as_array().unwrap().len(), 0);
        wait_for("not busy", || !server::status().busy);
        // Every file is answered once (cancelled), nothing as bad data.
        let mut off: Vec<u32> = (0..3)
            .map(|_| {
                let (t, p) = ph.recv();
                assert_eq!((t, p[4]), (ty::ITEM_FAILED, mvtp::fail::CANCELLED));
                mvtp::ref_of(&p).unwrap()
            })
            .collect();
        off.sort();
        assert_eq!(off, [r(0), r(1), r(2)]);
        // The next send of the phone is taken at once.
        let small = bytes(500 + round as usize, 40);
        let name = format!("next{round}.jpg");
        ph.send(ty::OFFER, &offer_json(20 + round, &[(r(9), &small, &name, "image", -1)]));
        assert_eq!(ph.recv_json(ty::ANSWER)["answers"][0]["a"], "want");
        ph.send_file(r(9), &small, 65_536, &sha(&small));
        assert_eq!(ph.recv().0, ty::ITEM_OK);
        wait_for("the next receive", || done_events(&ev, "receive").len() == before + 2);
        assert!(stored(&s, &name).is_some() && stored(&s, "a.mp4").is_none());
    }
    server::on_lock();
}

/// "Durdur" on the phone in the middle of a send: the phone forgets the file
/// and says nothing more. The send is over at once and a new one works.
#[test]
fn durdur_on_the_phone_ends_a_send_at_once() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (_t, s, ev, _pp, mut ph) = connected();
    let ids: Vec<i64> = (0..3).map(|i| add(&s, &format!("s{i}.jpg"), &bytes(200_000, 60 + i))).collect();
    server::send(&ids, &[]).unwrap();
    server::send(&ids[..1], &[]).unwrap(); // queued behind it: off too
    let off = ph.recv_offer();
    assert_eq!(off.1.len(), 3);
    ph.answer(&off, "want");
    assert_eq!(ph.recv().0, ty::ITEM_START);
    assert_eq!(ph.recv().0, ty::DATA);
    ph.send(ty::CANCEL, &mvtp::CANCEL_ALL.to_be_bytes());
    let t0 = Instant::now();
    wait_for("the send to end", || !done_events(&ev, "send").is_empty());
    assert!(t0.elapsed() < Duration::from_secs(3), "at once, not after the phone's answer that never comes");
    let d = done_events(&ev, "send").remove(0);
    assert_eq!((d["done"].as_u64(), d["cancelled"].as_bool(), d["waiting"].as_u64()), (Some(0), Some(true), Some(0)), "{d}");
    wait_for("not busy", || !server::status().busy);
    // A new send goes out: past what was still on its way of the old one.
    let again = add(&s, "again.jpg", &bytes(1000, 70));
    server::send(&[again], &[]).unwrap();
    let off = loop {
        let (t, p) = ph.recv();
        match t {
            ty::DATA | ty::ITEM_END => {}
            ty::OFFER => break serde_json::from_slice::<Value>(&p).unwrap(),
            other => panic!("unexpected {other:#x}"),
        }
    };
    let r = off["items"][0]["i"].as_u64().unwrap() as u32;
    assert_eq!(off["items"][0]["name"], "again.jpg");
    ph.answer(&(off["offer"].as_u64().unwrap(), vec![(r, String::new())]), "want");
    assert_eq!(ph.take_file(r), bytes(1000, 70));
    wait_for("the new send", || done_events(&ev, "send").len() == 2);
    assert_eq!(done_events(&ev, "send")[1]["done"], 1);
    server::on_lock();
}

/// The phone can't store a file part way (its storage is full): its reason is
/// told, and the next file follows at once.
#[test]
fn a_file_the_phone_cant_store_doesnt_hold_up_the_next() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (_t, s, ev, _pp, mut ph) = connected();
    // Bigger than what fits on the way, so the PC is still sending when it hears about it.
    let big = add(&s, "big.mp4", &bytes(20 << 20, 80));
    let small = add(&s, "small.jpg", &bytes(1000, 81));
    server::send(&[big, small], &[]).unwrap();
    let off = ph.recv_offer();
    ph.answer(&off, "want");
    let (rb, rs) = (off.1[0].0, off.1[1].0);
    assert_eq!(ph.recv().0, ty::ITEM_START);
    assert_eq!(ph.recv().0, ty::DATA);
    ph.send(ty::ITEM_FAILED, &[&rb.to_be_bytes()[..], &[mvtp::fail::NO_SPACE]].concat());
    let mut late = 0u64;
    loop {
        let (t, p) = ph.recv();
        match t {
            ty::DATA => late += p.len() as u64 - 4,
            ty::ITEM_START => {
                assert_eq!(mvtp::ref_of(&p), Some(rs), "the next file");
                break;
            }
            other => panic!("unexpected {other:#x}"),
        }
    }
    assert!(late < 19 << 20, "the rest of the refused file isn't sent ({late} bytes came)");
    assert_eq!(ph.recv().0, ty::DATA);
    assert_eq!(ph.recv().0, ty::ITEM_END);
    ph.send(ty::ITEM_OK, &rs.to_be_bytes());
    wait_for("send done", || !done_events(&ev, "send").is_empty());
    let d = done_events(&ev, "send").remove(0);
    assert_eq!((d["done"].as_u64(), d["stopped"].is_null()), (Some(1), true), "{d}");
    assert_eq!(d["failed"], serde_json::json!([["big.mp4", "There isn't enough space on the phone."]]));
    server::on_lock();
}

/// Stop in the window, and a new send right after it: the new one isn't stopped with the old one.
#[test]
fn a_send_right_after_stop_goes_out() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (_t, s, ev, _pp, mut ph) = connected();
    let a = add(&s, "old.jpg", &bytes(100_000, 90));
    let b = add(&s, "new.jpg", &bytes(2000, 91));
    server::send(&[a], &[]).unwrap();
    let off = ph.recv_offer();
    ph.answer(&off, "want");
    assert_eq!(ph.recv().0, ty::ITEM_START);
    server::cancel().unwrap();
    server::send(&[b], &[]).unwrap();
    let mut heard_stop = false;
    let off = loop {
        let (t, p) = ph.recv();
        match t {
            ty::DATA | ty::ITEM_END => {}
            ty::CANCEL => {
                assert_eq!(mvtp::ref_of(&p), Some(mvtp::CANCEL_ALL));
                heard_stop = true;
                // As the phone does: the file it was in the middle of is over.
                ph.send(ty::ITEM_FAILED, &[&off.1[0].0.to_be_bytes()[..], &[mvtp::fail::CANCELLED]].concat());
            }
            ty::OFFER => break serde_json::from_slice::<Value>(&p).unwrap(),
            other => panic!("unexpected {other:#x}"),
        }
    };
    assert!(heard_stop, "the phone hears the Stop before the new offer");
    assert_eq!(off["items"][0]["name"], "new.jpg");
    let r = off["items"][0]["i"].as_u64().unwrap() as u32;
    ph.answer(&(off["offer"].as_u64().unwrap(), vec![(r, String::new())]), "want");
    assert_eq!(ph.take_file(r), bytes(2000, 91));
    wait_for("both sends reported", || done_events(&ev, "send").len() == 2);
    let d = done_events(&ev, "send");
    assert_eq!((d[0]["cancelled"].as_bool(), d[1]["cancelled"].as_bool(), d[1]["done"].as_u64()), (Some(true), Some(false), Some(1)));
    server::on_lock();
}

/// The phone dropped off the Wi-Fi in the middle of a send: the PC is stuck
/// writing to it. Locking (the panic key) must not wait for that.
#[test]
fn locking_doesnt_wait_for_a_stuck_send() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (_t, s, ev, _pp, mut ph) = connected();
    let big = add(&s, "big.mp4", &bytes(40 << 20, 100));
    server::send(&[big], &[]).unwrap();
    let off = ph.recv_offer();
    ph.answer(&off, "want");
    assert_eq!(ph.recv().0, ty::ITEM_START);
    // The phone reads nothing more. Wait until nothing moves any more.
    let sent = || events(&ev, "transfer-progress").last().and_then(|p| p["bytes"].as_u64()).unwrap_or(0);
    let mut last = (sent(), Instant::now());
    wait_for("the send to be stuck", || {
        if sent() != last.0 {
            last = (sent(), Instant::now());
        }
        last.0 > 0 && last.1.elapsed() > Duration::from_millis(1500)
    });
    assert!(last.0 < 40 << 20, "stuck part way");
    assert!(server::status().busy);
    let took = within(20, "locking", || {
        let t0 = Instant::now();
        server::on_lock();
        t0.elapsed()
    });
    assert!(took < Duration::from_millis(1500), "locking waited {took:?} for the stuck send");
    drop(ph);
}

/// The connection breaks off in the middle of a send: the rest waits and goes
/// by itself when the same phone is back.
#[test]
fn the_rest_of_a_send_goes_when_the_phone_is_back() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (_t, s, ev, pp, mut ph) = connected();
    let ids: Vec<i64> = (0..4).map(|i| add(&s, &format!("r{i}.jpg"), &bytes(70_000, 110 + i))).collect();
    server::send(&ids, &[]).unwrap();
    let off = ph.recv_offer();
    ph.answer(&off, "want");
    assert_eq!(ph.take_file(off.1[0].0), bytes(70_000, 110));
    assert_eq!(ph.recv().0, ty::ITEM_START);
    drop(ph); // out of the Wi-Fi's reach in the middle of the second
    wait_for("the cut to be reported", || !done_events(&ev, "send").is_empty());
    let d = done_events(&ev, "send").remove(0);
    assert_eq!((d["done"].as_u64(), d["waiting"].as_u64(), d["cancelled"].as_bool()), (Some(1), Some(3), Some(false)), "{d}");
    assert_eq!(server::status().waiting, 3);
    assert!(server::status().connected.is_none());
    // One of them is deleted meanwhile: it simply doesn't go.
    crate::library::trash_items(&s.db(), &[ids[3]]).unwrap();
    let mut ph = Phone::connect(&pp);
    let off = ph.recv_offer();
    assert_eq!(off.1.iter().map(|x| x.1.as_str()).collect::<Vec<_>>(), ["r1.jpg", "r2.jpg"]);
    ph.answer(&off, "want");
    for (k, (r, _)) in off.1.iter().enumerate() {
        assert_eq!(ph.take_file(*r), bytes(70_000, 111 + k as u8));
    }
    wait_for("the rest", || done_events(&ev, "send").len() == 2);
    assert_eq!((done_events(&ev, "send")[1]["done"].as_u64(), server::status().waiting), (Some(2), 0));

    // Cut again, then Stop: nothing waits any more. And nothing outlives a lock.
    server::send(&ids[..2], &[]).unwrap();
    ph.recv_offer();
    drop(ph);
    wait_for("waiting again", || server::status().waiting == 2);
    server::cancel().unwrap();
    assert_eq!(server::status().waiting, 0);
    server::send(&ids[..2], &[]).unwrap();
    assert_eq!(server::status().waiting, 2);
    server::on_lock();
    assert_eq!(server::status().waiting, 0);
}

/// "Send to phone" while the phone is away: it goes when the phone connects.
#[test]
fn a_send_waits_for_a_phone_that_is_away() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (_t, s, ev) = vault();
    let a = add(&s, "a.jpg", &bytes(3000, 120));
    assert!(server::send(&[a], &[]).unwrap_err().contains("No phone is paired"));
    let pp = pair(true, true).unwrap();
    let b = add(&s, "b.jpg", &bytes(4000, 121));
    assert_eq!(server::send(&[a], &[]).unwrap(), Queued { items: 1, skipped: 0, doubles: 0, waiting: true });
    assert_eq!(server::send(&[b], &[]).unwrap(), Queued { items: 1, skipped: 0, doubles: 0, waiting: true });
    assert_eq!(server::status().waiting, 2);
    let mut ph = Phone::connect(&pp);
    for (name, data) in [("a.jpg", bytes(3000, 120)), ("b.jpg", bytes(4000, 121))] {
        let off = ph.recv_offer();
        assert_eq!(off.1[0].1, name);
        ph.answer(&off, "want");
        assert_eq!(ph.take_file(off.1[0].0), data);
    }
    wait_for("both sent", || done_events(&ev, "send").len() == 2);
    assert_eq!(server::status().waiting, 0);
    server::on_lock();
}

/// A file during which the connection breaks off every time is left out after
/// the third time, so what is behind it arrives.
#[test]
fn one_file_cant_block_the_rest_for_ever() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (_t, s, ev, pp, mut ph) = connected();
    let bad = add(&s, "bad.mp4", &bytes(50_000, 130));
    let good = add(&s, "good.jpg", &bytes(1000, 131));
    server::send(&[bad, good], &[]).unwrap();
    for round in 1..=3 {
        let off = ph.recv_offer();
        assert_eq!(off.1.len(), 2, "round {round}");
        ph.answer(&off, "want");
        assert_eq!(ph.recv().0, ty::ITEM_START);
        drop(ph);
        wait_for("the cut", || done_events(&ev, "send").len() == round);
        ph = Phone::connect(&pp);
    }
    let d = done_events(&ev, "send").pop().unwrap();
    assert_eq!((d["failed"][0][0].as_str(), d["waiting"].as_u64()), (Some("bad.mp4"), Some(1)), "{d}");
    let off = ph.recv_offer();
    assert_eq!((off.1.len(), off.1[0].1.as_str()), (1, "good.jpg"));
    ph.answer(&off, "want");
    assert_eq!(ph.take_file(off.1[0].0), bytes(1000, 131));
    server::on_lock();
}

/// While a file is still arriving, small or big, everything else that stores
/// files goes on, and so does whatever needs the vault for itself (a new password).
#[test]
fn others_store_files_while_one_arrives() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (_t, s, _ev, _pp, mut ph) = connected();
    let root = s.vault().root().to_path_buf();
    let parts = || {
        let dir = std::fs::read_dir(root.join(vault_core::vault::INCOMING_DIR));
        dir.map_or(0, |d| d.flatten().filter(|e| e.path().extension().is_some_and(|x| x == "part")).count())
    };
    for (n, len) in [(1u32, 200_000usize), (2, 3_500_000)] {
        let a = bytes(len, 140 + n as u8);
        let name = format!("big{n}.mp4");
        ph.send(ty::OFFER, &offer_json(n, &[(n, &a, &name, "video", -1)]));
        assert_eq!(ph.recv_json(ty::ANSWER)["answers"][0]["a"], "want");
        ph.send(ty::ITEM_START, &mvtp::item_start(n, a.len() as u64));
        let half = len / 2;
        for c in a[..half].chunks(65_536) {
            ph.send(ty::DATA, &[&n.to_be_bytes()[..], c].concat());
        }
        std::thread::sleep(Duration::from_millis(400)); // it has begun
        assert_eq!(parts(), usize::from(n == 2), "only the big one waits in a file of its own");
        let s2 = s.clone();
        let other = within(10, "storing another file", move || {
            let id = crate::import::add_bytes(&s2, None, &format!("edit{n}.jpg"), &bytes(5000, 150)).unwrap();
            drop(s2.vault_mut());
            s2.save().unwrap();
            id
        });
        assert!(other > 0);
        for c in a[half..].chunks(65_536) {
            ph.send(ty::DATA, &[&n.to_be_bytes()[..], c].concat());
        }
        ph.send(ty::ITEM_END, &mvtp::item_end(n, &sha(&a)));
        assert_eq!(ph.recv().0, ty::ITEM_OK);
        assert!(stored(&s, &name).unwrap().1 == a, "the same bytes");
        assert_eq!(parts(), 0, "nothing left over");
    }
    // A big one that is damaged, and one the phone takes back: not a byte stays.
    let packs = || std::fs::read_dir(root.join("packs")).unwrap().flatten().map(|e| e.metadata().unwrap().len()).sum::<u64>();
    let before = packs();
    let a = bytes(2_000_000, 160);
    // (Refs as the phone picks them: a CANCEL tells by the number whose item it means.)
    let [r1, r2, r3] = [0x4000_0001u32, 0x4000_0002, 0x4000_0003];
    ph.send(ty::OFFER, &offer_json(5, &[(r1, &a, "damaged.mp4", "video", -1), (r2, &a[1..], "gone.mp4", "video", -1), (r3, b"fine", "fine.jpg", "image", -1)]));
    assert_eq!(ph.recv_json(ty::ANSWER)["answers"].as_array().unwrap().len(), 3);
    let failed = |r: u32, why: u8| (ty::ITEM_FAILED, [&r.to_be_bytes()[..], &[why]].concat());
    ph.send_file(r1, &a, 65_536, &sha(b"something else"));
    assert_eq!(ph.recv(), failed(r1, mvtp::fail::HASH_MISMATCH));
    ph.send(ty::ITEM_START, &mvtp::item_start(r2, a.len() as u64 - 1));
    ph.send(ty::DATA, &[&r2.to_be_bytes()[..], &a[1..50_000]].concat());
    ph.send(ty::CANCEL, &r2.to_be_bytes());
    assert_eq!(ph.recv(), failed(r2, mvtp::fail::CANCELLED));
    assert_eq!(packs(), before);
    ph.send_file(r3, b"fine", 64, &sha(b"fine"));
    assert_eq!(ph.recv().0, ty::ITEM_OK);
    assert!(stored(&s, "damaged.mp4").is_none() && stored(&s, "gone.mp4").is_none() && stored(&s, "fine.jpg").is_some());
    assert_eq!(parts(), 0);
    server::on_lock();
}

/// The window hears about files as they arrive, not only at the end of the batch.
#[test]
fn files_show_up_while_the_batch_still_runs() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (_t, s, ev, _pp, mut ph) = connected();
    let (a, b) = (bytes(2000, 170), bytes(2000, 171));
    ph.send(ty::OFFER, &offer_json(1, &[(1, &a, "one.jpg", "image", 1), (2, &b, "two.jpg", "image", 1)]));
    assert_eq!(ph.recv_json(ty::ANSWER)["answers"][1]["a"], "want");
    ph.send_file(1, &a, 65_536, &sha(&a));
    assert_eq!(ph.recv().0, ty::ITEM_OK);
    wait_for("the first to be told", || !events(&ev, "transfer-arrived").is_empty());
    assert_eq!(events(&ev, "transfer-arrived"), [serde_json::json!({"items": 1})]);
    assert!(done_events(&ev, "receive").is_empty(), "the batch still runs");
    ph.send_file(2, &b, 65_536, &sha(&b));
    assert_eq!(ph.recv().0, ty::ITEM_OK);
    wait_for("receive done", || !done_events(&ev, "receive").is_empty());
    assert_eq!(events(&ev, "transfer-arrived").last().unwrap()["items"], 2);
    // "Open folder" leads to where they are.
    let folder = stored(&s, "two.jpg").unwrap().2;
    assert_eq!(done_events(&ev, "receive")[0]["folder"], folder);
    server::on_lock();
}

/// Finding the PC, the handshake and the window's status don't wait for the
/// library (something can hold it for half a minute).
#[test]
fn a_busy_library_doesnt_hide_the_pc_from_the_phone() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (_t, s, _ev) = vault();
    let pp = pair(true, true).unwrap();
    let held = s.db();
    let ph = within(10, "connecting", move || {
        let ph = Phone::connect(&pp);
        wait_for("connected", || server::status().connected.as_deref() == Some("Telefon"));
        ph
    });
    assert_eq!(server::status().peers.len(), 1);
    drop(held);
    drop(ph);
    server::on_lock();
}

/// Stop ends the playable copies too, and locking doesn't wait for them.
#[test]
fn copies_can_be_stopped() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let playable: PlayableFn = Box::new(|_, ids, cancel: &AtomicBool, progress| {
        for n in 0..1000 {
            progress(n, 1000);
            if cancel.load(Ordering::SeqCst) {
                return (n, vec![]);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        (ids.len(), vec![])
    });
    let (_t, _s, ev) = vault_with(playable);
    let pp = pair(true, true).unwrap();
    let mut ph = Phone::connect(&pp);
    for (n, name) in [(1u32, "a.heic"), (2, "b.heic")] {
        let a = bytes(1000, 180 + n as u8);
        ph.send(ty::OFFER, &offer_json(n, &[(n, &a, name, "image", -1)]));
        assert_eq!(ph.recv_json(ty::ANSWER)["answers"][0]["a"], "want");
        ph.send_file(n, &a, 65_536, &sha(&a));
        assert_eq!(ph.recv().0, ty::ITEM_OK);
        let had = events(&ev, "transfer-copies").len();
        wait_for("copies to start", || events(&ev, "transfer-copies").len() > had);
        if n == 1 {
            server::cancel_copies().unwrap();
            wait_for("copies to stop", || events(&ev, "transfer-copies-done").len() == 1);
            assert_eq!(events(&ev, "transfer-copies-done")[0]["stopped"], true);
        }
    }
    within(5, "locking", server::on_lock);
}

#[test]
fn lock_during_a_handshake_keeps_no_session() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (_t, s, _ev) = vault();
    let pp = pair(true, true).unwrap();
    let (tcp, _) = server::test_ports().unwrap();
    let dk = mvtp::disc_key(&pp.pair_key);
    let mut st = TcpStream::connect(("127.0.0.1", tcp)).unwrap();
    st.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let eph = KeyPair::generate();
    let np: [u8; 32] = mvtp::random();
    let hello1 = [&[1u8][..], &eph.public, &np, &mvtp::hint(&dk, &np)].concat();
    mvtp::write_plain(&mut st, ty::HELLO1, &hello1).unwrap();
    let h2 = mvtp::read_plain(&mut st, ty::HELLO2).unwrap();
    let pc_eph: [u8; 65] = h2[..65].try_into().unwrap();
    let npc: [u8; 32] = h2[65..97].try_into().unwrap();
    let sig_pc: [u8; 64] = h2[97..161].try_into().unwrap();
    let th2 = mvtp::th2(&mvtp::th(&hello1, &pc_eph, &npc), &sig_pc);
    // The vault starts locking: the transfer hears first, the session closes a moment later.
    server::on_lock();
    mvtp::write_plain(&mut st, ty::HELLO3, &pp.id.sign(&mvtp::hs_phone_msg(&th2))).unwrap();
    // No session starts on the detached transfer: the PC just closes.
    assert!(mvtp::read_body(&mut st).is_err(), "no INFO after the lock started");
    assert!(!s.is_closed());
    assert!(server::status().connected.is_none());
}

/// What waits for the phone goes on waiting after the vault was locked, and so
/// does the rest of a send the lock cut off. Stop ends it for good.
#[test]
fn what_waits_for_the_phone_outlives_a_lock() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (_t, s, _ev) = vault();
    let pp = pair(true, true).unwrap();
    let ids: Vec<i64> = (0..4).map(|i| add(&s, &format!("w{i}.jpg"), &bytes(70_000, 180 + i))).collect();
    let none = || -> PlayableFn { Box::new(|_, _, _, _| (0, vec![])) };
    server::send(&ids, &[]).unwrap();
    server::on_lock();
    assert_eq!(server::status().waiting, 0);
    // One was deleted for good meanwhile, and its number belongs to another item now.
    s.db().execute("UPDATE media SET object_id = ?1 WHERE id = ?2", rusqlite::params!["ab".repeat(16), ids[3]]).unwrap();
    let ev = unlocked(&s, none());
    assert_eq!(server::status().waiting, 3);

    // Locked in the middle of the second.
    let mut ph = Phone::connect(&pp);
    let off = ph.recv_offer();
    assert_eq!(off.1.iter().map(|x| x.1.as_str()).collect::<Vec<_>>(), ["w0.jpg", "w1.jpg", "w2.jpg"]);
    ph.answer(&off, "want");
    ph.take_file(off.1[0].0);
    assert_eq!(ph.recv().0, ty::ITEM_START);
    server::on_lock();
    drop(ph);
    wait_for("the cut to be reported", || !done_events(&ev, "send").is_empty());
    let ev = unlocked(&s, none());
    assert_eq!(server::status().waiting, 2);
    let mut ph = Phone::connect(&pp);
    let off = ph.recv_offer();
    ph.answer(&off, "want");
    for (k, (r, name)) in off.1.iter().enumerate() {
        assert_eq!((name.as_str(), ph.take_file(*r)), (["w1.jpg", "w2.jpg"][k], bytes(70_000, 181 + k as u8)));
    }
    wait_for("the rest", || !done_events(&ev, "send").is_empty());
    let kept = || super::store::kept_unsent(&s.db());
    wait_for("nothing kept", || kept().is_empty());
    drop(ph);
    wait_for("gone", || server::status().connected.is_none());

    // Stopped, or the phone forgotten: gone for good.
    server::send(&ids[..2], &[]).unwrap();
    assert!(!kept().is_empty());
    server::cancel().unwrap();
    assert!(kept().is_empty());
    server::send(&ids[..2], &[]).unwrap();
    server::forget(&server::status().peers[0].id.clone()).unwrap();
    assert!(kept().is_empty());
    server::on_lock();
}

/// The vault's folder as a power cut would leave it now.
fn as_after_a_power_cut(s: &Session) -> tempfile::TempDir {
    fn copy(from: &std::path::Path, to: &std::path::Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap().flatten() {
            let to = to.join(e.file_name());
            if e.path().is_dir() {
                copy(&e.path(), &to);
            } else {
                std::fs::copy(e.path(), to).unwrap();
            }
        }
    }
    let t = tempfile::tempdir().unwrap();
    copy(s.vault().root(), t.path());
    t
}

fn open(t: &tempfile::TempDir) -> Arc<Session> {
    let s = Arc::new(session::unlock(t.path().to_str().unwrap(), "long enough pw").unwrap());
    crate::strays::after_unlock(&s);
    s
}

/// The phone heard "stored", and the power goes before the library is saved:
/// the file is there with its name, folder, date, tags and heart.
#[test]
fn a_power_cut_right_after_stored_loses_nothing() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (_t, s, ev, _pp, mut ph) = connected();
    let (a, b) = (bytes(20_000, 190), bytes(2_000, 191));
    ph.send(ty::OFFER, &offer_json(1, &[(1, &a, "sea.jpg", "image", 1), (2, &b, "never.jpg", "image", 1)]));
    assert_eq!(ph.recv_json(ty::ANSWER)["answers"][1]["a"], "want");
    ph.send_file(1, &a, 65_536, &sha(&a));
    assert_eq!(ph.recv().0, ty::ITEM_OK);
    let cut = as_after_a_power_cut(&s);
    let s2 = open(&cut);
    let (id, data, folder) = stored(&s2, "sea.jpg").expect("back in its place");
    assert!(data == a);
    let (name, parent): (String, i64) = s2.db().query_row("SELECT name, parent_id FROM folders WHERE id = ?", [folder], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    let above: String = s2.db().query_row("SELECT name FROM folders WHERE id = ?", [parent], |r| r.get(0)).unwrap();
    assert_eq!((above.as_str(), name.as_str()), ("Tatil", "Bodrum 2026"));
    let (taken, fav): (i64, i64) = s2.db().query_row("SELECT taken_at, favourite FROM media WHERE id = ?", [id], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!((taken, fav), (1_751_371_200, 1));
    let tag: String = s2.db().query_row("SELECT t.name FROM media_tags mt JOIN tags t ON t.id = mt.tag_id WHERE mt.media_id = ?", [id], |r| r.get(0)).unwrap();
    assert_eq!(tag, "deniz");
    assert_eq!(crate::strays::look(&s2).unwrap().count, 0, "nothing is asked");
    assert!(!cut.path().join(vault_core::vault::INCOMING_DIR).exists(), "saved: the notes are gone");
    drop(s2);
    assert!(stored(&open(&cut), "sea.jpg").is_some());

    // Its last bytes never reached the drive: it isn't given out as fine.
    let cut = as_after_a_power_cut(&s);
    let packs = cut.path().join("packs");
    let pack = std::fs::read_dir(&packs).unwrap().flatten().map(|e| e.path()).find(|p| p.to_string_lossy().contains("media-")).unwrap();
    let mut b2 = std::fs::read(&pack).unwrap();
    let end = b2.len();
    b2[end - 9_000..].fill(0);
    std::fs::write(&pack, b2).unwrap();
    let s2 = open(&cut);
    assert!(stored(&s2, "sea.jpg").is_none());
    drop(s2);

    // Deleted for good in this vault, then a crash: it doesn't come back.
    let gone = stored(&s, "sea.jpg").unwrap().0;
    crate::library::trash_items(&s.db(), &[gone]).unwrap();
    crate::cmd_library::delete_for_good(&s, |c| crate::library::delete_forever(c, &[gone])).unwrap();
    let cut = as_after_a_power_cut(&s);
    let s2 = open(&cut);
    assert!(stored(&s2, "sea.jpg").is_none());
    assert_eq!(crate::strays::look(&s2).unwrap().count, 0);
    // At the end of the batch the library is saved, and the notes go.
    ph.send_file(2, &b, 65_536, &sha(&b));
    assert_eq!(ph.recv().0, ty::ITEM_OK);
    wait_for("receive done", || !done_events(&ev, "receive").is_empty());
    assert!(!s.vault().root().join(vault_core::vault::INCOMING_DIR).exists());
    server::on_lock();
}

/// An import puts a very big file into the pack, for minutes: files from the
/// phone are stored meanwhile, and move into the pack when it is free.
#[test]
fn a_big_import_doesnt_keep_the_phone_waiting() {
    struct Slow(mpsc::Receiver<()>);
    impl std::io::Read for Slow {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            let _ = self.0.recv_timeout(Duration::from_secs(60));
            Ok(0)
        }
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (_t, s, ev, _pp, mut ph) = connected();
    let (go, wait) = mpsc::channel();
    let s2 = s.clone();
    let import = std::thread::spawn(move || {
        s2.vault().add_object(ObjectKind::Media, std::io::Read::chain(&b"the first part"[..], Slow(wait))).unwrap();
    });
    std::thread::sleep(Duration::from_millis(300)); // it has begun
    let (a, b) = (bytes(20_000, 200), bytes(2_500_000, 201));
    ph.send(ty::OFFER, &offer_json(1, &[(1, &a, "small.jpg", "image", 1), (2, &b, "big.mp4", "video", -1)]));
    assert_eq!(ph.recv_json(ty::ANSWER)["answers"][1]["a"], "want");
    for (r, data) in [(1, &a), (2, &b)] {
        ph.send_file(r, data, 65_536, &sha(data));
        assert_eq!(ph.recv(), (ty::ITEM_OK, u32::to_be_bytes(r).to_vec()));
    }
    wait_for("receive done", || !done_events(&ev, "receive").is_empty());
    let same = |s: &Session| stored(s, "small.jpg").unwrap().1 == a && stored(s, "big.mp4").unwrap().1 == b;
    let apart = || s.vault().loose_objects(ObjectKind::Media).unwrap().len();
    assert!(same(&s) && apart() == 2);
    // The power goes now: they are whole, and in a pack after the next unlock.
    let cut = as_after_a_power_cut(&s);
    let s3 = open(&cut);
    assert!(same(&s3));
    go.send(()).unwrap();
    import.join().unwrap();
    wait_for("all in the pack", || apart() == 0);
    // (One vault at a time: this waited for the other one's import too.)
    crate::storage::pack_apart(&s3, &|| false).unwrap();
    assert!(same(&s3) && !cut.path().join("media").exists());
    assert!(same(&s) && s.vault().second_source().is_ok());
    server::on_lock();
}

/// Locking right after "Pair a phone": nothing keeps the vault (and its key) in memory.
#[test]
fn pairing_doesnt_keep_a_locked_vault() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (_t, s, _ev) = vault();
    server::pair_start().unwrap();
    assert!(Arc::strong_count(&s) > 1);
    s.close();
    server::on_lock();
    wait_for("the vault to be let go", || Arc::strong_count(&s) == 1);
}

/// Another program has the port for being found: the window can say so, and
/// it is taken as soon as it is free.
#[test]
fn the_port_is_asked_for_again_until_it_is_free() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (_t, s, _ev) = vault();
    let pp = pair(true, true).unwrap();
    server::on_lock();
    let taken = UdpSocket::bind(("0.0.0.0", 0)).unwrap();
    let udp = taken.local_addr().unwrap().port();
    let _ev = unlocked_on(&s, Box::new(|_, _, _, _| (0, vec![])), Ports { tcp: 0, udp });
    std::thread::sleep(Duration::from_millis(600));
    assert!(server::status().listening && !server::status().findable);
    drop(taken);
    wait_for("the port", || server::status().findable);
    drop(Phone::connect(&pp)); // found through that port
    server::on_lock();
}

/// Two phones: one doesn't throw the other out in the middle of a send.
#[test]
fn a_second_phone_waits_while_the_first_is_busy() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (_t, s, ev) = vault();
    let (one, two) = (pair(true, true).unwrap(), pair(true, true).unwrap());
    let id = add(&s, "a.jpg", &bytes(50_000, 210));
    let mut ph = Phone::connect(&one);
    wait_for("connected", || server::status().connected.is_some());
    server::send(&[id], &[]).unwrap();
    let off = ph.recv_offer();
    // The other one says hello meanwhile: turned away, and nothing breaks off.
    let hello = |p: &PhonePairing| {
        let (tcp, _) = server::test_ports().unwrap();
        let mut s = TcpStream::connect(("127.0.0.1", tcp)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let (eph, np) = (KeyPair::generate(), mvtp::random::<32>());
        let hint = mvtp::hint(&mvtp::disc_key(&p.pair_key), &np);
        mvtp::write_plain(&mut s, ty::HELLO1, &[&[1u8][..], &eph.public, &np, &hint].concat()).unwrap();
        mvtp::read_plain(&mut s, ty::HELLO2).is_ok()
    };
    assert!(!hello(&two));
    ph.answer(&off, "want");
    assert_eq!(ph.take_file(off.1[0].0), bytes(50_000, 210));
    wait_for("sent", || !done_events(&ev, "send").is_empty());
    assert!(!hello(&two), "not in the short pause after it either");
    // The same phone may always come back, and the other one when nothing goes on.
    let _again = Phone::connect(&one);
    std::thread::sleep(Duration::from_millis(1200));
    let _other = Phone::connect(&two);
    server::on_lock();
}
