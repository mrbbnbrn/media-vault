//! .zip archives dropped onto the library: their files go straight into the
//! vault, like a .7z's (import.rs). Stored and deflated files, also in big
//! archives (Zip64), and with a password: WinZip's AES (AE-1 and AE-2) and the
//! old ZipCrypto. Everything a zip says about itself is checked before it is
//! believed. What can't be read here (another way of packing or locking, a
//! part of a split one, a damaged list) is found out before anything is
//! unpacked: the archive is then added as it is.
//!
//! (update/zip.rs reads the app's own downloads and is stricter.)

use std::io::{self, BufReader, Read, Seek, SeekFrom};

use aes::cipher::{KeyIvInit, StreamCipher};
use hmac::{Hmac, KeyInit as _, Mac};
use sha1::Sha1;
use zeroize::{Zeroize, Zeroizing};

/// The list of files (the central directory) is read into memory.
const MAX_LIST: u64 = 256 << 20;
/// Deflate can't shrink anything further than 1032 times.
const MAX_RATIO: u64 = 1032;

const BROKEN: &str = "its list of files is damaged";
const OTHER_LOCK: &str = "its password protection is of a kind that can't be read here";
/// What a file says that the password doesn't open.
pub const WRONG: &str = "the password doesn't open it";

/// How a file is locked.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Lock {
    No,
    /// ZipCrypto; the byte that must come out at the end of its 12 bytes in front.
    Old(u8),
    /// WinZip's AES: 1, 2 or 3 for 128, 192 or 256 bits.
    Aes(u8),
}

impl Lock {
    /// The bytes it takes beside the packed file.
    fn extra(self) -> u64 {
        match self {
            Lock::No => 0,
            Lock::Old(_) => 12,
            Lock::Aes(s) => salt_len(s) as u64 + 2 + TAG as u64,
        }
    }
}

fn salt_len(strength: u8) -> usize {
    4 + 4 * strength as usize
}

/// Length of the authentication code after a file.
const TAG: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    File,
    Dir,
    /// A link to somewhere else: never followed.
    Link,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// As written in the zip ("/" or "\" between folders; not to be trusted as a path).
    pub name: String,
    pub kind: Kind,
    /// Unpacked size.
    pub size: u64,
    /// When it was changed (seconds since 1970), if it says so.
    pub mtime: Option<i64>,
    packed: u64,
    /// (AE-2 leaves it out: its authentication code says it all.)
    crc: Option<u32>,
    stored: bool,
    lock: Lock,
    /// Where its own header starts.
    at: u64,
}

impl Entry {
    pub fn locked(&self) -> bool {
        self.lock != Lock::No
    }
}

fn u16_at(b: &[u8], i: usize) -> u64 {
    b.get(i..i + 2).map_or(0, |x| u16::from_le_bytes([x[0], x[1]]) as u64)
}

fn u32_at(b: &[u8], i: usize) -> u64 {
    u16_at(b, i) | u16_at(b, i + 2) << 16
}

fn u64_at(b: &[u8], i: usize) -> u64 {
    u32_at(b, i) | u32_at(b, i + 4) << 32
}

fn read_at(f: &mut (impl Read + Seek), at: u64, len: usize) -> Result<Vec<u8>, String> {
    let mut v = vec![0u8; len];
    f.seek(SeekFrom::Start(at)).and_then(|_| f.read_exact(&mut v)).map_err(|_| BROKEN.to_string())?;
    Ok(v)
}

/// The files in the zip, from the list at its end, in that order. The error
/// says why it can't be unpacked here ("its list of files is damaged").
pub fn list(f: &mut (impl Read + Seek)) -> Result<Vec<Entry>, String> {
    let len = f.seek(SeekFrom::End(0)).map_err(|e| e.to_string())?;
    // The end record: 22 bytes, then a comment of up to 65,535.
    let tail_len = len.min(22 + 0xffff);
    if tail_len < 22 {
        return Err("it isn't a complete zip file".into());
    }
    let tail = read_at(f, len - tail_len, tail_len as usize)?;
    let end = (0..=tail.len() - 22)
        .rev()
        .find(|&i| tail[i..].starts_with(b"PK\x05\x06") && i as u64 + 22 + u16_at(&tail, i + 20) == tail_len)
        .ok_or("it isn't a complete zip file")?;
    let r = &tail[end..];
    let (mut disk, mut list_disk, mut here, mut count) = (u16_at(r, 4), u16_at(r, 6), u16_at(r, 8), u16_at(r, 10));
    let (mut list_len, mut list_at) = (u32_at(r, 12), u32_at(r, 16));
    let mut end_at = len - tail_len + end as u64;
    // A big one has a second end record; a pointer to it stands just before the first.
    if (here == 0xffff || count == 0xffff || list_len == 0xffff_ffff || list_at == 0xffff_ffff) && end_at >= 20 {
        let p = read_at(f, end_at - 20, 20)?;
        if p.starts_with(b"PK\x06\x07") {
            let at = u64_at(&p, 8);
            if at.checked_add(56 + 20).is_none_or(|x| x > end_at) {
                return Err(BROKEN.into());
            }
            let b = read_at(f, at, 56)?;
            if !b.starts_with(b"PK\x06\x06") {
                return Err(BROKEN.into());
            }
            (disk, list_disk, here, count) = (u32_at(&b, 16), u32_at(&b, 20), u64_at(&b, 24), u64_at(&b, 32));
            (list_len, list_at, end_at) = (u64_at(&b, 40), u64_at(&b, 48), at);
        }
    }
    if disk != 0 || list_disk != 0 || here != count {
        return Err("it is one part of a zip that was split".into());
    }
    if list_len > MAX_LIST || count > list_len / 46 || list_at.checked_add(list_len).is_none_or(|x| x > end_at) {
        return Err(BROKEN.into());
    }
    // (A program that unpacks itself has something in front, and the places are counted from after that.)
    let front = end_at - (list_at + list_len);
    let list = read_at(f, front + list_at, list_len as usize)?;

    let mut out = Vec::with_capacity(count as usize);
    let mut p = 0usize;
    for _ in 0..count {
        let h = list.get(p..p + 46).filter(|h| h.starts_with(b"PK\x01\x02")).ok_or(BROKEN)?;
        let (made_by, flags, mut method) = (u16_at(h, 4) >> 8, u16_at(h, 8), u16_at(h, 10));
        let (name_len, extra_len, note_len) = (u16_at(h, 28) as usize, u16_at(h, 30) as usize, u16_at(h, 32) as usize);
        let attributes = u32_at(h, 38);
        let raw = list.get(p + 46..p + 46 + name_len).ok_or(BROKEN)?;
        let extra = list.get(p + 46 + name_len..p + 46 + name_len + extra_len).ok_or(BROKEN)?;
        let (mut size, mut packed, mut at) = (u32_at(h, 24), u32_at(h, 20), u32_at(h, 42));
        let mut mtime = dos_time(u16_at(h, 14), u16_at(h, 12));
        let mut told = None;
        let mut aes = None;
        let mut x = 0;
        while x + 4 <= extra.len() {
            let (id, n) = (u16_at(extra, x), u16_at(extra, x + 2) as usize);
            let Some(d) = extra.get(x + 4..x + 4 + n) else { break };
            match id {
                // Zip64: the numbers that didn't fit, in this order.
                1 => {
                    let mut q = 0;
                    for v in [&mut size, &mut packed, &mut at] {
                        if *v == 0xffff_ffff {
                            if q + 8 > d.len() {
                                return Err(BROKEN.into());
                            }
                            *v = u64_at(d, q);
                            q += 8;
                        }
                    }
                }
                // Its date in UTC.
                0x5455 if n >= 5 && d[0] & 1 != 0 => mtime = Some(u32_at(d, 1) as u32 as i32 as i64).filter(|t| *t > 0),
                // WinZip's AES: version, "AE", strength, how it is really packed.
                0x9901 if n >= 7 && &d[2..4] == b"AE" => aes = Some((u16_at(d, 0), d[4], u16_at(d, 5))),
                // Its name in UTF-8, beside an old one (whose checksum it holds).
                0x7075 if n > 5 && d[0] == 1 && u32_at(d, 1) == crc_of(raw) as u64 => told = std::str::from_utf8(&d[5..]).ok(),
                _ => {}
            }
            x += 4 + n;
        }
        let name = match told {
            Some(t) => t.to_string(),
            None => match std::str::from_utf8(raw) {
                // (Also without the mark for it: macOS leaves that out.)
                Ok(t) => t.to_string(),
                Err(_) if flags & 0x800 != 0 => String::from_utf8_lossy(raw).into_owned(),
                Err(_) => old_name(raw),
            },
        };
        // Links: Unix (made by 3, macOS 19) and Windows (reparse point).
        let unix = matches!(made_by, 3 | 19);
        let link = if unix { (attributes >> 16) & 0o170000 == 0o120000 } else { attributes & 0x400 != 0 };
        let dir = name.ends_with(['/', '\\']) || (!unix && attributes & 0x10 != 0 && size == 0);
        let kind = if dir { Kind::Dir } else if link { Kind::Link } else { Kind::File };
        let (mut lock, mut crc) = (Lock::No, Some(u32_at(h, 16) as u32));
        if kind == Kind::File {
            if flags & 1 != 0 {
                lock = match (method, aes) {
                    (99, Some((version @ 1..=2, strength @ 1..=3, real))) if flags & 0x40 == 0 => {
                        method = real;
                        if version == 2 {
                            crc = None;
                        }
                        Lock::Aes(strength)
                    }
                    (0 | 8, _) if flags & 0x40 == 0 => Lock::Old(if flags & 8 != 0 { h[13] } else { h[19] }),
                    _ => return Err(OTHER_LOCK.into()),
                };
            }
            if method != 0 && method != 8 {
                return Err("it is packed in a way that can't be read here".into());
            }
            let inside = packed.checked_sub(lock.extra()).ok_or(BROKEN)?;
            let wrong = (method == 0 && inside != size) || size > inside.saturating_mul(MAX_RATIO).saturating_add(64);
            if wrong || at.checked_add(30).and_then(|x| x.checked_add(packed)).is_none_or(|x| x > list_at) {
                return Err(BROKEN.into());
            }
        }
        out.push(Entry { name, kind, size, mtime, packed, crc, stored: method == 0, lock, at: front + at });
        p += 46 + name_len + extra_len + note_len;
    }
    // The same packed bytes listed again and again: small on the disk, endless when unpacked.
    let mut places: Vec<(u64, u64)> = out.iter().filter(|e| e.kind == Kind::File).map(|e| (e.at, e.at + 30 + e.packed)).collect();
    places.sort_unstable();
    if places.windows(2).any(|w| w[1].0 < w[0].1) {
        return Err(BROKEN.into());
    }
    Ok(out)
}

/// One file of the zip, unpacked while it is read. It ends with an error when
/// it isn't as long as the list says, or its checksum (for AES: its
/// authentication code) is wrong. `WRONG`: the password isn't the right one.
pub fn open<'a, F: Read + Seek + 'a>(f: &'a mut F, e: &Entry, key: Option<&Key>) -> Result<impl Read + 'a, String> {
    let h = read_at(f, e.at, 30).map_err(|_| DAMAGED.to_string())?;
    if !h.starts_with(b"PK\x03\x04") {
        return Err(DAMAGED.into());
    }
    let mut at = e.at + 30 + u16_at(&h, 26) + u16_at(&h, 28);
    let mut piece = |at: u64, len: usize| read_at(f, at, len).map_err(|_| DAMAGED.to_string());
    let cipher = match (e.lock, key) {
        (Lock::No, _) => Cipher::None,
        (_, None) => return Err("it has a password".into()),
        (Lock::Old(check), Some(key)) => {
            let mut keys = OldKeys::new(&key.bytes);
            let mut front = piece(at, 12)?;
            keys.decrypt(&mut front);
            if front[11] != check {
                return Err(WRONG.into());
            }
            at += 12;
            Cipher::Old(keys)
        }
        (Lock::Aes(strength), Some(key)) => {
            let (salt, k) = (salt_len(strength), 8 + 8 * strength as usize);
            let front = piece(at, salt + 2)?;
            let made = derive(&key.bytes, &front[..salt], 2 * k + 2);
            if made[2 * k..] != front[salt..] {
                return Err(WRONG.into());
            }
            let tag = piece(at + e.packed - TAG as u64, TAG)?;
            at += salt as u64 + 2;
            let mac = <Hmac<Sha1>>::new_from_slice(&made[k..2 * k]).expect("any key length");
            Cipher::Aes(Box::new(Aes { ctr: Ctr::new(&made[..k]), mac, tag }))
        }
    };
    f.seek(SeekFrom::Start(at)).map_err(|x| x.to_string())?;
    let raw = Raw { from: BufReader::with_capacity(1 << 18, f.take(e.packed - e.lock.extra())), cipher };
    let from = if e.stored { Body::Stored(raw) } else { Body::Deflated(Box::new(flate2::read::DeflateDecoder::new(raw))) };
    Ok(Checked { from, crc: flate2::Crc::new(), want: e.crc, left: e.size })
}

// ---- passwords ----------------------------------------------------------------------------------

/// A password for one zip, in the letters it was made with. Wiped when dropped.
pub struct Key {
    bytes: Zeroizing<Vec<u8>>,
    /// A whole file came out right with it. (False: only the first part of a big one was tried.)
    pub sure: bool,
}

/// Of a big file only this much is read to try a password.
const TRY: usize = 64 << 20;

/// Does the password open this zip? The smallest files are tried, to their
/// end: ZipCrypto's own check lets one wrong password in 256 through, the
/// checksum doesn't. Several, as one could be damaged.
pub fn find_key(f: &mut (impl Read + Seek), list: &[Entry], password: &str) -> Option<Key> {
    let mut locked: Vec<&Entry> = list.iter().filter(|e| e.kind == Kind::File && e.locked()).collect();
    locked.sort_by_key(|e| (e.size == 0, e.packed));
    for bytes in spellings(password) {
        let mut key = Key { bytes, sure: false };
        for e in locked.iter().take(8) {
            if let Some(whole) = opens(f, e, &key) {
                // (An empty file has a checksum any password gives.)
                key.sure = whole && (e.size > 0 || matches!(e.lock, Lock::Aes(_)));
                return Some(key);
            }
        }
    }
    None
}

/// None: no. Else: was it read to its end?
fn opens(f: &mut (impl Read + Seek), e: &Entry, key: &Key) -> Option<bool> {
    let mut r = open(f, e, Some(key)).ok()?;
    let mut buf = Zeroizing::new(vec![0u8; 1 << 16]);
    let mut seen = 0;
    while seen < TRY {
        match r.read(&mut buf[..]).ok()? {
            0 => return Some(true),
            n => seen += n,
        }
    }
    Some(false)
}

/// The password as bytes: UTF-8, and for letters beyond English also the ways older programs wrote it.
fn spellings(password: &str) -> Vec<Zeroizing<Vec<u8>>> {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut out = vec![Zeroizing::new(password.as_bytes().to_vec())];
    #[cfg(windows)]
    if !password.is_ascii() {
        use windows::Win32::Globalization::{CP_ACP, CP_OEMCP, WideCharToMultiByte};
        let wide = Zeroizing::new(password.encode_utf16().collect::<Vec<u16>>());
        for page in [CP_OEMCP, CP_ACP] {
            let mut b = Zeroizing::new(vec![0u8; wide.len() * 4]);
            // SAFETY: both slices carry their lengths.
            let n = unsafe { WideCharToMultiByte(page, 0, &wide, Some(&mut b[..]), windows::core::PCSTR::null(), None) };
            b.truncate(n.max(0) as usize);
            if !b.is_empty() && !out.contains(&b) {
                out.push(b);
            }
        }
    }
    out
}

/// PBKDF2 with HMAC-SHA1, 1000 rounds, as WinZip does it.
fn derive(password: &[u8], salt: &[u8], len: usize) -> Zeroizing<Vec<u8>> {
    let mac = <Hmac<Sha1>>::new_from_slice(password).expect("any key length");
    let sum = |parts: &[&[u8]]| -> [u8; 20] {
        let mut m = mac.clone();
        parts.iter().for_each(|p| m.update(p));
        m.finalize().into_bytes().into()
    };
    let mut out = Zeroizing::new(Vec::with_capacity(len + 20));
    for block in 1u32.. {
        if out.len() >= len {
            break;
        }
        let mut u = sum(&[salt, &block.to_be_bytes()]);
        let mut t = u;
        for _ in 1..1000 {
            u = sum(&[&u]);
            t.iter_mut().zip(u).for_each(|(a, b)| *a ^= b);
        }
        out.extend_from_slice(&t);
        t.zeroize();
        u.zeroize();
    }
    out.truncate(len);
    out
}

/// AES in counter mode, counting from 1 with the lowest byte first.
#[allow(clippy::large_enum_variant)] // (boxed as a whole)
enum Ctr {
    A128(ctr::Ctr128LE<aes::Aes128>),
    A192(ctr::Ctr128LE<aes::Aes192>),
    A256(ctr::Ctr128LE<aes::Aes256>),
}

impl Ctr {
    fn new(key: &[u8]) -> Self {
        let mut one = [0u8; 16];
        one[0] = 1;
        const FITS: &str = "the key has the length its cipher takes";
        match key.len() {
            16 => Ctr::A128(KeyIvInit::new_from_slices(key, &one).expect(FITS)),
            24 => Ctr::A192(KeyIvInit::new_from_slices(key, &one).expect(FITS)),
            _ => Ctr::A256(KeyIvInit::new_from_slices(key, &one).expect(FITS)),
        }
    }

    fn apply(&mut self, b: &mut [u8]) {
        match self {
            Ctr::A128(c) => c.apply_keystream(b),
            Ctr::A192(c) => c.apply_keystream(b),
            Ctr::A256(c) => c.apply_keystream(b),
        }
    }
}

struct Aes {
    ctr: Ctr,
    mac: Hmac<Sha1>,
    tag: Vec<u8>,
}

/// ZipCrypto's three running numbers.
struct OldKeys([u32; 3]);

const CRC_TABLE: [u32; 256] = {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
};

impl OldKeys {
    fn new(password: &[u8]) -> Self {
        let mut k = OldKeys([0x1234_5678, 0x2345_6789, 0x3456_7890]);
        password.iter().for_each(|b| k.step(*b));
        k
    }

    fn step(&mut self, b: u8) {
        let crc = |c: u32, b: u8| CRC_TABLE[((c ^ b as u32) & 0xff) as usize] ^ (c >> 8);
        let k = &mut self.0;
        k[0] = crc(k[0], b);
        k[1] = k[1].wrapping_add(k[0] & 0xff).wrapping_mul(134_775_813).wrapping_add(1);
        k[2] = crc(k[2], (k[1] >> 24) as u8);
    }

    fn decrypt(&mut self, data: &mut [u8]) {
        for b in data {
            let t = (self.0[2] & 0xffff) | 2;
            *b ^= (t.wrapping_mul(t ^ 1) >> 8) as u8;
            self.step(*b);
        }
    }
}

impl Drop for OldKeys {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

enum Cipher {
    None,
    Old(OldKeys),
    Aes(Box<Aes>),
}

/// A file's packed bytes, unlocked while they are read.
struct Raw<'a, F> {
    from: BufReader<io::Take<&'a mut F>>,
    cipher: Cipher,
}

impl<F: Read> Read for Raw<'_, F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.from.read(buf)?;
        match &mut self.cipher {
            Cipher::None => {}
            Cipher::Old(k) => k.decrypt(&mut buf[..n]),
            Cipher::Aes(a) => {
                a.mac.update(&buf[..n]);
                a.ctr.apply(&mut buf[..n]);
            }
        }
        Ok(n)
    }
}

impl<F: Read> Raw<'_, F> {
    /// At the end: does the authentication code (over all of it, also what unpacking didn't need) fit?
    fn genuine(&mut self) -> io::Result<bool> {
        if let Cipher::Aes(_) = self.cipher {
            io::copy(self, &mut io::sink())?;
        }
        Ok(match &self.cipher {
            Cipher::Aes(a) => a.mac.clone().finalize().into_bytes()[..TAG] == a.tag[..],
            _ => true,
        })
    }
}

enum Body<'a, F> {
    Stored(Raw<'a, F>),
    Deflated(Box<flate2::read::DeflateDecoder<Raw<'a, F>>>),
}

impl<F: Read> Body<'_, F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Body::Stored(r) => r.read(buf),
            Body::Deflated(d) => d.read(buf),
        }
    }

    fn genuine(&mut self) -> io::Result<bool> {
        match self {
            Body::Stored(r) => r.genuine(),
            Body::Deflated(d) => d.get_mut().genuine(),
        }
    }
}

pub const DAMAGED: &str = "it is damaged in the zip file";

struct Checked<'a, F> {
    from: Body<'a, F>,
    crc: flate2::Crc,
    want: Option<u32>,
    left: u64,
}

impl<F: Read> Read for Checked<'_, F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let n = match self.from.read(buf) {
            Ok(n) => n,
            Err(e) if matches!(e.kind(), io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof) => return Err(io::Error::other(DAMAGED)),
            Err(e) => return Err(e),
        };
        // Never more than it said it would be.
        let Some(left) = self.left.checked_sub(n as u64) else { return Err(io::Error::other(DAMAGED)) };
        self.left = left;
        self.crc.update(&buf[..n]);
        if n == 0 && (left != 0 || self.want.is_some_and(|w| w != self.crc.sum()) || !self.from.genuine()?) {
            return Err(io::Error::other(DAMAGED));
        }
        Ok(n)
    }
}

fn crc_of(b: &[u8]) -> u32 {
    let mut c = flate2::Crc::new();
    c.update(b);
    c.sum()
}

/// A date as DOS wrote it, in the time zone of the PC that made it (taken to be this one's).
fn dos_time(date: u64, time: u64) -> Option<i64> {
    let (y, m, d) = (1980 + (date >> 9) as i64, (date >> 5 & 15) as i64, (date & 31) as i64);
    crate::meta::local_time(y, m, d, (time >> 11) as i64, (time >> 5 & 63) as i64, (time & 31) as i64 * 2)
}

/// A name that isn't UTF-8: in the PC's old (DOS) letters, as Windows' own zips are.
#[cfg(windows)]
fn old_name(raw: &[u8]) -> String {
    use windows::Win32::Globalization::{CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar};
    let mut w = vec![0u16; raw.len()];
    // SAFETY: both slices carry their lengths; one byte is never more than one unit in these code pages.
    let n = unsafe { MultiByteToWideChar(CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), raw, Some(&mut w)) };
    if n > 0 { String::from_utf16_lossy(&w[..n as usize]) } else { cp437(raw) }
}

#[cfg(not(windows))]
fn old_name(raw: &[u8]) -> String {
    cp437(raw)
}

/// The letters zip files were made with first.
fn cp437(raw: &[u8]) -> String {
    const HIGH: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}";
    let high: Vec<char> = HIGH.chars().collect();
    raw.iter().map(|b| if *b < 128 { *b as char } else { high[*b as usize - 128] }).collect()
}

/// Tiny zips made with 7-Zip (password "secret"): a.txt "hello zip\n", stored, and b.txt, 20 times "abcabcabc", deflated.
#[cfg(test)]
pub mod samples {
    pub const OLD: &str = "504b0304140001000000a834965d48c91148160000000a00000005000000612e747874f4bff130e37e7a1b298f4552feb85431a9e57b50f366504b0304140001000800a834965d64353521\
        1e000000b400000005000000622e7478743ae430619d6b5a08b68f23a78030a43f6e1220ff1022a6a47fa8ca7a6984504b01023f00140001000000a834965d48c91148160000000a000000\
        050024000000000000002000000000000000612e7478740a00200000000000010018001b9270bcc591dd0100000000000000000000000000000000504b01023f00140001000800a834965d\
        643535211e000000b4000000050024000000000000002000000039000000622e7478740a00200000000000010018001b9270bcc591dd0100000000000000000000000000000000504b0506\
        0000000002000200ae0000007a0000000000";
    pub const AES128: &str = "504b0304330001006300a834965d000000001e0000000a00000005000b00612e7478740199070002004145010000207d5f5dd63305d998d2db723b1d2cfe8043576c9694666a4a383f92cc\
        e5504b0304330001006300a834965d0000000026000000b400000005000b00622e7478740199070002004145010800359ddcbf4a83e04bd4949140b8ad27ed380701b4195042b8c1c1d947\
        8e7de063ab11d99f153e504b01023f00330001006300a834965d000000001e0000000a00000005002f000000000000002000000000000000612e7478740a00200000000000010018001b92\
        70bcc591dd01000000000000000000000000000000000199070002004145010000504b01023f00330001006300a834965d0000000026000000b400000005002f0000000000000020000000\
        4c000000622e7478740a00200000000000010018001b9270bcc591dd01000000000000000000000000000000000199070002004145010800504b05060000000002000200c4000000a00000\
        000000";
    pub const AES192: &str = "504b0304330001006300a834965d00000000220000000a00000005000b00612e74787401990700020041450200006e4035275dc095b8e554d9f0873617675c18845429ecdab5ebd7b39900\
        9ece28200c504b0304330001006300a834965d000000002a000000b400000005000b00622e7478740199070002004145020800d56c9c0969d62028a5b402111a5b0daf63865097f5f2e281\
        01474ea570830f8330645be72cdb24a9bf01504b01023f00330001006300a834965d00000000220000000a00000005002f000000000000002000000000000000612e7478740a0020000000\
        0000010018001b9270bcc591dd01000000000000000000000000000000000199070002004145020000504b01023f00330001006300a834965d000000002a000000b400000005002f000000\
        000000002000000050000000622e7478740a00200000000000010018001b9270bcc591dd01000000000000000000000000000000000199070002004145020800504b050600000000020002\
        00c4000000a80000000000";
    pub const AES256: &str = "504b0304330001006300a834965d00000000260000000a00000005000b00612e747874019907000200414503000020541c6c521183fcff7969f1357e050faa7a1243d59535992c44f38783\
        b765ffad9979c6e3d7504b0304330001006300a834965d000000002e000000b400000005000b00622e74787401990700020041450308005f43e893b6459674598d54d5ecabb5d318edc851\
        018dbd2b25f3be86cdfa095933b955833bb4c58eb67cc0cb1298504b01023f00330001006300a834965d00000000260000000a00000005002f000000000000002000000000000000612e74\
        78740a00200000000000010018001b9270bcc591dd01000000000000000000000000000000000199070002004145030000504b01023f00330001006300a834965d000000002e000000b400\
        000005002f000000000000002000000054000000622e7478740a00200000000000010018001b9270bcc591dd01000000000000000000000000000000000199070002004145030800504b05\
        060000000002000200c4000000b00000000000";

    pub fn bytes(hex: &str) -> Vec<u8> {
        hex::decode(hex).unwrap()
    }

    /// The same as AE-1, the older form, which has the checksum too: (nothing vouches for the version, so it can simply be written in).
    pub fn ae1(hex: &str) -> Vec<u8> {
        let mut b = bytes(hex);
        let at: Vec<usize> = (0..b.len() - 6).filter(|&i| b[i..].starts_with(&[1, 0x99, 7, 0, 2, 0])).collect();
        at.iter().for_each(|&i| b[i + 4] = 1);
        for i in 0..b.len() - 30 {
            let crc = if b[i..].starts_with(b"PK\x03\x04") { i + 14 } else if b[i..].starts_with(b"PK\x01\x02") { i + 16 } else { continue };
            let name = if b[i + 2] == 3 { i + 30 } else { i + 46 };
            let sum: u32 = if b[name] == b'a' { 0x4811_c948 } else { 0x2135_3564 };
            b[crc..crc + 4].copy_from_slice(&sum.to_le_bytes());
        }
        b
    }
}

/// A Zip64 archive for tests: every number that can be written the long way is.
#[cfg(test)]
pub fn make_big(files: &[(&str, &[u8])]) -> Vec<u8> {
    let (mut out, mut list) = (Vec::new(), Vec::new());
    for (name, data) in files {
        let at = out.len() as u64;
        out.extend(b"PK\x03\x04\x2d\0\0\x08\0\0\0\0\x21\x58");
        out.extend(crc_of(data).to_le_bytes());
        out.extend([0xff; 8]);
        out.extend((name.len() as u16).to_le_bytes());
        out.extend(20u16.to_le_bytes());
        out.extend(name.as_bytes());
        out.extend([1, 0, 16, 0]);
        out.extend((data.len() as u64).to_le_bytes());
        out.extend((data.len() as u64).to_le_bytes());
        out.extend(*data);
        list.extend(b"PK\x01\x02\x2d\0\x2d\0\0\x08\0\0\0\0\x21\x58");
        list.extend(crc_of(data).to_le_bytes());
        list.extend([0xff; 8]);
        list.extend((name.len() as u16).to_le_bytes());
        list.extend(28u16.to_le_bytes());
        list.extend([0u8; 10]);
        list.extend([0xff; 4]);
        list.extend(name.as_bytes());
        list.extend([1, 0, 24, 0]);
        for v in [data.len() as u64, data.len() as u64, at] {
            list.extend(v.to_le_bytes());
        }
    }
    let at = out.len() as u64;
    out.extend(&list);
    let end = out.len() as u64;
    out.extend(b"PK\x06\x06");
    out.extend(44u64.to_le_bytes());
    out.extend([0x2d, 0, 0x2d, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    for v in [files.len() as u64, files.len() as u64, list.len() as u64, at] {
        out.extend(v.to_le_bytes());
    }
    out.extend(b"PK\x06\x07\0\0\0\0");
    out.extend(end.to_le_bytes());
    out.extend([1, 0, 0, 0]);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend([0xff; 12]);
    out.extend([0, 0]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::zip::make;
    use std::io::Cursor;

    fn whole(z: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
        with_password(z, None)
    }

    fn with_password(z: &[u8], password: Option<&str>) -> Result<Vec<(String, Vec<u8>)>, String> {
        let mut c = Cursor::new(z);
        let l = list(&mut c)?;
        let key = password.map(|p| find_key(&mut c, &l, p).ok_or(WRONG)).transpose()?;
        l.iter()
            .map(|e| {
                let mut v = Vec::new();
                open(&mut c, e, key.as_ref())?.read_to_end(&mut v).map_err(|x| x.to_string())?;
                Ok((e.name.clone(), v))
            })
            .collect()
    }

    /// Where the list of a small zip starts.
    fn list_at(z: &[u8]) -> usize {
        u32_at(z, z.len() - 6) as usize
    }

    #[test]
    fn small_and_big_archives() {
        let long: Vec<u8> = (0..300_000u32).flat_map(|i| (i / 7).to_le_bytes()).collect();
        let z = make(&[("a/", b"", false), ("a/one.txt", b"hello", false), ("a/two.bin", &long, true), ("empty", b"", true)]);
        let mut c = Cursor::new(&z);
        let l = list(&mut c).unwrap();
        assert_eq!(l.iter().map(|e| e.kind).collect::<Vec<_>>(), vec![Kind::Dir, Kind::File, Kind::File, Kind::File]);
        let mut got = Vec::new();
        open(&mut c, &l[2], None).unwrap().read_to_end(&mut got).unwrap();
        assert!(got == long);
        let mut got = Vec::new();
        open(&mut c, &l[3], None).unwrap().read_to_end(&mut got).unwrap();
        assert!(got.is_empty());
        // Zip64, also with something in front (a program that unpacks itself).
        let big = make_big(&[("ä/b.jpg", b"bee"), ("c.jpg", b"see")]);
        let want = vec![("ä/b.jpg".to_string(), b"bee".to_vec()), ("c.jpg".to_string(), b"see".to_vec())];
        assert_eq!(whole(&big).unwrap(), want);
        let mut front = b"MZ a program".to_vec();
        front.extend(make(&[("c.jpg", b"see", true)]));
        assert_eq!(whole(&front).unwrap(), want[1..]);
    }

    #[test]
    fn names_of_old_and_new_zips() {
        let z = make(&[("x1.jpg", b"1", false)]);
        let l = list_at(&z);
        // Not UTF-8: the DOS letters. (0x81 is ü in all the western ones, Turkish too.)
        let mut old = z.clone();
        old[l + 46] = 0x81;
        assert_eq!(list(&mut Cursor::new(&old)).unwrap()[0].name, "ü1.jpg");
        assert_eq!(cp437(&[0x80, b'a', 0xff]), "Ça\u{a0}");
        // UTF-8 without the mark for it.
        let z = make(&[("Şişli/ğ.jpg", b"1", false)]);
        assert_eq!(list(&mut Cursor::new(&z)).unwrap()[0].name, "Şişli/ğ.jpg");
    }

    #[test]
    fn what_cant_be_unpacked_is_known_before() {
        let z = make(&[("a.txt", b"hello", false), ("b.txt", &[0u8; 5000], true)]);
        let l = list_at(&z);
        let with = |at: usize, v: &[u8]| {
            let mut b = z.clone();
            b[at..at + v.len()].copy_from_slice(v);
            list(&mut Cursor::new(&b)).unwrap_err()
        };
        assert_eq!(with(l + 8, &[1]), BROKEN, "too short to be locked");
        assert!(with(l + 8, &[0x41]).contains("password protection"), "a kind nobody reads");
        assert!(with(l + 10, &[99]).contains("packed in a way"));
        assert!(with(l + 10, &[14]).contains("packed in a way"));
        assert!(with(z.len() - 12, &[9]).contains("split"));
        // Sizes no deflate can reach, data outside the file, one place listed twice.
        let second = l + 46 + 5;
        assert_eq!(with(second + 24, &500_000_000u32.to_le_bytes()), BROKEN);
        assert_eq!(with(l + 42, &5_000_000u32.to_le_bytes()), BROKEN);
        assert_eq!(with(second + 42, &[3, 0, 0, 0]), BROKEN);
        for cut in [0, 10, z.len() / 2, z.len() - 1] {
            assert!(list(&mut Cursor::new(&z[..cut])).is_err());
        }
        assert!(list(&mut Cursor::new(b"only some text that is long enough")).is_err());
        // Every byte of the list and the end changed in turn: an answer, never a panic.
        for locked in [samples::OLD, samples::AES256] {
            let b = samples::bytes(locked);
            for at in 0..b.len() {
                let mut b = b.clone();
                b[at] ^= 0xff;
                let _ = list(&mut Cursor::new(&b));
            }
        }
        for big in [z.clone(), make_big(&[("a.txt", b"hello")])] {
            for at in 0..big.len() {
                let mut b = big.clone();
                b[at] ^= 0xff;
                let _ = whole(&b);
            }
        }
    }

    #[test]
    fn keys_are_made_as_the_standard_says() {
        // RFC 6070 has 1, 2 and 4096 rounds; these are for 1000 (from Python's hashlib.pbkdf2_hmac).
        assert_eq!(hex::encode(&derive(b"password", b"salt", 20)[..]), "6e88be8bad7eae9d9e10aa061224034fed48d03f");
        assert_eq!(hex::encode(&derive(b"secret", b"12345678", 66)[..]), "d2878255bae63bb2e0116a37f3024c4d81089709d4d3d45da6f82314d037c6636fab2d7d8e2e24b6ed83cebca872a4e88e4ffaf42e7e4d70fb7c821f947b482ebf9b");
    }

    #[test]
    fn zips_with_a_password() {
        use samples::{AES128, AES192, AES256, OLD, ae1, bytes};
        let want = vec![("a.txt".to_string(), b"hello zip\n".to_vec()), ("b.txt".to_string(), b"abcabcabc".repeat(20))];
        for (what, z) in [
            ("old", bytes(OLD)), ("AE-2 128", bytes(AES128)), ("AE-2 192", bytes(AES192)), ("AE-2 256", bytes(AES256)),
            ("AE-1 128", ae1(AES128)), ("AE-1 192", ae1(AES192)), ("AE-1 256", ae1(AES256)),
        ] {
            assert_eq!(with_password(&z, Some("secret")).as_ref(), Ok(&want), "{what}");
            assert_eq!(with_password(&z, None).unwrap_err(), "it has a password", "{what}");
            let mut c = Cursor::new(&z);
            let l = list(&mut c).unwrap();
            assert!(l.iter().all(Entry::locked) && find_key(&mut c, &l, "secret").unwrap().sure);
            for wrong in ["Secret", "", "şifre"] {
                assert!(find_key(&mut c, &l, wrong).is_none(), "{what} {wrong}");
            }
        }
    }

    /// One wrong password in 256 passes ZipCrypto's own check: the checksum tells.
    #[test]
    fn no_wrong_password_gets_through_the_old_check() {
        let z = samples::bytes(samples::OLD);
        let mut c = Cursor::new(&z);
        let l = list(&mut c).unwrap();
        let mut past_the_check = 0;
        for k in 0..3000 {
            let p = format!("wrong {k}");
            let key = Key { bytes: Zeroizing::new(p.clone().into_bytes()), sure: false };
            past_the_check += open(&mut c, &l[0], Some(&key)).is_ok() as usize;
            assert!(find_key(&mut c, &l, &p).is_none(), "{p}");
        }
        assert!(past_the_check > 0);
    }

    #[test]
    fn a_changed_byte_in_a_locked_file_is_noticed() {
        use samples::{AES128, OLD, ae1, bytes};
        for z in [bytes(OLD), bytes(AES128), ae1(AES128)] {
            let l = list(&mut Cursor::new(&z)).unwrap();
            for e in &l {
                // Its last bytes: of the packed file (ZipCrypto), of the authentication code (AES).
                let mut b = z.clone();
                let front = 30 + e.name.len() + if matches!(e.lock, Lock::Aes(_)) { 11 } else { 0 };
                let end = e.at as usize + front + e.packed as usize;
                b[end - if e.stored { 1 } else { 8 }] ^= 1;
                let mut c = Cursor::new(&b);
                // The other file still shows that the password is right.
                let key = find_key(&mut c, &l, "secret").unwrap();
                let got = open(&mut c, e, Some(&key)).unwrap().read_to_end(&mut Vec::new());
                assert_eq!(got.unwrap_err().to_string(), DAMAGED, "{e:?}");
            }
        }
    }

    #[test]
    fn a_damaged_file_ends_with_an_error() {
        for deflated in [false, true] {
            let z = make(&[("a.bin", b"some words, some words, some words", deflated)]);
            for at in [36, 40] {
                let mut b = z.clone();
                b[at] ^= 4;
                assert_eq!(whole(&b).unwrap_err(), DAMAGED, "{deflated} {at}");
            }
        }
        // A link isn't a file.
        let mut z = make(&[("a", b"/etc", false)]);
        let l = list_at(&z);
        z[l + 5] = 3;
        z[l + 38..l + 42].copy_from_slice(&(0o120777u32 << 16).to_le_bytes());
        assert_eq!(list(&mut Cursor::new(&z)).unwrap()[0].kind, Kind::Link);
    }
}
