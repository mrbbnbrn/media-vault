//! Small, exact changes to MP4 files, without re-writing them:
//!
//! - [`turn`]: a video's rotation is nine numbers in its track header. They
//!   are changed in place: same size, every other byte as it was.
//! - [`add_index`]: the video tool writes MP4s to a pipe, as many small
//!   self-contained pieces with nothing saying where each one is, so a player
//!   hops through the whole file to open it. One `sidx` box after the header
//!   lists them: opening takes three reads instead of one per piece.
//!
//! Anything unusual is left alone (None / unchanged); the callers then do it
//! the old way. Boxes and fields: ISO/IEC 14496-12.

use std::io::{Read, Seek, SeekFrom};

use zeroize::Zeroizing;

/// A box: its type and where it starts, where its contents start, and where it ends.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Bx {
    kind: [u8; 4],
    start: usize,
    body: usize,
    end: usize,
}

fn u32_at(d: &[u8], o: usize) -> Option<u32> {
    d.get(o..o.checked_add(4)?).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn u64_at(d: &[u8], o: usize) -> Option<u64> {
    Some(((u32_at(d, o)? as u64) << 32) | u32_at(d, o + 4)? as u64)
}

/// The boxes filling `from..to` exactly; None when they don't.
fn boxes(d: &[u8], from: usize, to: usize) -> Option<Vec<Bx>> {
    let mut out = Vec::new();
    let mut a = from;
    while a + 8 <= to {
        let (mut n, mut head) = (u32_at(d, a)? as u64, 8);
        if n == 1 {
            n = u64_at(d, a + 8)?;
            head = 16;
        } else if n == 0 {
            n = (to - a) as u64;
        }
        let end = (a as u64).checked_add(n)?;
        if n < head || end > to as u64 {
            return None;
        }
        out.push(Bx { kind: d[a + 4..a + 8].try_into().ok()?, start: a, body: a + head as usize, end: end as usize });
        a = end as usize;
    }
    (a == to).then_some(out)
}

fn only(v: &[Bx], kind: &[u8; 4]) -> Option<Bx> {
    let mut it = v.iter().filter(|b| &b.kind == kind);
    let one = *it.next()?;
    it.next().is_none().then_some(one)
}

/// A field that sits after the version's two times: 32-bit ones in version 0, 64-bit in version 1.
fn after_times(d: &[u8], b: Bx) -> Option<usize> {
    match d.get(b.body)? {
        0 => Some(b.body + 12),
        1 => Some(b.body + 20),
        _ => None,
    }
}

/// The one video track of a `moov`: its track header and media header.
fn video_track(d: &[u8], moov: &[Bx]) -> Option<(Bx, Bx)> {
    let mut found = None;
    for t in moov.iter().filter(|b| &b.kind == b"trak") {
        let inner = boxes(d, t.body, t.end)?;
        let mdia = only(&inner, b"mdia")?;
        let media = boxes(d, mdia.body, mdia.end)?;
        let hdlr = only(&media, b"hdlr")?;
        if d.get(hdlr.body + 8..hdlr.body + 12)? != b"vide" {
            continue;
        }
        if found.is_some() {
            return None; // two pictures (a cover, a second angle): not for this
        }
        found = Some((only(&inner, b"tkhd")?, only(&media, b"mdhd")?));
    }
    found
}

// ---- rotation ------------------------------------------------------------------------------------

/// New bytes for one place in a file.
#[derive(Debug, Clone, PartialEq)]
pub struct Patch {
    pub at: u64,
    pub bytes: [u8; 36],
}

/// Biggest header (`moov`) read into memory.
const MAX_MOOV: u64 = 256 << 20;
const ONE: i32 = 0x1_0000;

/// What to change so the video shows turned `quarter` further clockwise quarter
/// turns. None: not an MP4 this can be done to (no or several pictures, a
/// matrix that isn't a plain turn).
pub fn turn(r: &mut (impl Read + Seek), quarter: u8) -> Option<Patch> {
    let len = r.seek(SeekFrom::End(0)).ok()?;
    let mut at = 0u64;
    let (moov_at, moov) = loop {
        if at + 8 > len {
            return None;
        }
        r.seek(SeekFrom::Start(at)).ok()?;
        let mut h = [0u8; 16];
        let have = (len - at).min(16) as usize;
        r.read_exact(&mut h[..have]).ok()?;
        let (n, head) = match u32_at(&h, 0)? {
            0 => (len - at, 8),
            1 if have == 16 => (u64_at(&h, 8)?, 16),
            n => (n as u64, 8),
        };
        if n < head || at.checked_add(n)? > len {
            return None;
        }
        if &h[4..8] == b"moov" {
            if n > MAX_MOOV {
                return None;
            }
            let mut d = vec![0u8; (n - head) as usize];
            r.seek(SeekFrom::Start(at + head)).ok()?;
            r.read_exact(&mut d).ok()?;
            break (at + head, d);
        }
        at += n;
    };
    let p = turn_moov(&moov, quarter)?;
    Some(Patch { at: moov_at + p.0 as u64, bytes: p.1 })
}

fn matrix(d: &[u8], o: usize) -> Option<[i32; 9]> {
    let mut m = [0i32; 9];
    for (i, v) in m.iter_mut().enumerate() {
        *v = u32_at(d, o + i * 4)? as i32;
    }
    Some(m)
}

fn turn_moov(d: &[u8], quarter: u8) -> Option<(usize, [u8; 36])> {
    let inner = boxes(d, 0, d.len())?;
    // The whole film's own matrix must be plain (it nearly always is).
    let mvhd = only(&inner, b"mvhd")?;
    let film = matrix(d, after_times(d, mvhd)? + if d[mvhd.body] == 0 { 8 + 16 } else { 12 + 16 })?;
    if film[..6] != [ONE, 0, 0, 0, ONE, 0] || film[8] != 1 << 30 {
        return None;
    }
    let (tkhd, _) = video_track(d, &inner)?;
    let o = tkhd.body + if *d.get(tkhd.body)? == 0 { 40 } else { 52 };
    if o + 44 > tkhd.end {
        return None;
    }
    let [a, b, u, c, dd, v, .., w] = matrix(d, o)?;
    // A plain turn (or mirror) only: no scaling, no slanting.
    let unit = |x: i32| x == ONE || x == -ONE;
    if u != 0 || v != 0 || w != 1 << 30 || !((unit(a) && unit(dd) && b == 0 && c == 0) || (unit(b) && unit(c) && a == 0 && dd == 0)) {
        return None;
    }
    let (mut a, mut b, mut c, mut dd) = (a, b, c, dd);
    for _ in 0..quarter % 4 {
        (a, b, c, dd) = (-b, a, -dd, c);
    }
    // Moved so the turned picture starts at the top left corner again.
    let (pw, ph) = (u32_at(d, o + 36)? as i64, u32_at(d, o + 40)? as i64);
    let shift = |x: i32, y: i32| {
        let least = (x as i64).signum().min(0) * pw + (y as i64).signum().min(0) * ph;
        i32::try_from(-least).unwrap_or(0)
    };
    let m = [a, b, 0, c, dd, 0, shift(a, c), shift(b, dd), 1 << 30];
    let mut bytes = [0u8; 36];
    for (i, v) in m.iter().enumerate() {
        bytes[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
    }
    Some((o, bytes))
}

/// A reader that shows `patch` in place of the bytes there.
pub struct Patched<R> {
    inner: R,
    patch: Patch,
    pos: u64,
}

impl<R: Read + Seek> Patched<R> {
    pub fn new(mut inner: R, patch: Patch) -> std::io::Result<Patched<R>> {
        inner.seek(SeekFrom::Start(0))?;
        Ok(Patched { inner, patch, pos: 0 })
    }
}

impl<R: Read> Read for Patched<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        let (from, to) = (self.pos, self.pos + n as u64);
        let (a, b) = (from.max(self.patch.at), to.min(self.patch.at + self.patch.bytes.len() as u64));
        if a < b {
            let src = (a - self.patch.at) as usize..(b - self.patch.at) as usize;
            buf[(a - from) as usize..(b - from) as usize].copy_from_slice(&self.patch.bytes[src]);
        }
        self.pos = to;
        Ok(n)
    }
}

// ---- the index of an MP4 written in pieces ---------------------------------------------------

/// An MP4 written to a pipe (videotool.rs `FRAG_MP4`) gets its index. Anything
/// else, or a file where something is out of the ordinary, stays as it is.
pub fn add_index(mut mp4: Zeroizing<Vec<u8>>) -> Zeroizing<Vec<u8>> {
    let Some(Index { at, sidx, moved }) = index(&mp4) else { return mp4 };
    // The list at the end (mfra) gives places in the file: those move along.
    for (o, long, v) in moved {
        if long {
            mp4[o..o + 8].copy_from_slice(&v.to_be_bytes());
        } else {
            mp4[o..o + 4].copy_from_slice(&(v as u32).to_be_bytes());
        }
    }
    mp4.splice(at..at, sidx);
    mp4
}

struct Index {
    /// Where the index goes: right after the header.
    at: usize,
    sidx: Vec<u8>,
    /// (place, 64-bit, new value) of the offsets in `mfra`.
    moved: Vec<(usize, bool, u64)>,
}

fn index(d: &[u8]) -> Option<Index> {
    if d.get(4..8)? != b"ftyp" {
        return None;
    }
    let tops = boxes(d, 0, d.len())?;
    if tops.iter().any(|b| &b.kind == b"sidx") {
        return None;
    }
    let moov = only(&tops, b"moov")?;
    let first = tops.iter().position(|b| &b.kind == b"moof")?;
    if tops[first].start < moov.end {
        return None;
    }
    let mfra = tops.last().copied().filter(|b| &b.kind == b"mfra");
    let end = mfra.map_or(d.len(), |b| b.start);
    let header = boxes(d, moov.body, moov.end)?;
    let (tkhd, mdhd) = video_track(d, &header)?;
    let track = u32_at(d, after_times(d, tkhd)?)?;
    let scale = u32_at(d, after_times(d, mdhd)?)?;
    let usual = usual_duration(d, &header, track).unwrap_or(0);

    // Each piece: where it starts, when its picture starts, how long it is.
    let mut pieces: Vec<(usize, Option<i64>, u64)> = Vec::new();
    for b in tops[first..].iter().filter(|b| &b.kind == b"moof") {
        let (start, long) = piece_time(d, *b, track, usual)?;
        pieces.push((b.start, start, long));
    }
    if pieces.len() < 2 || pieces.len() > u16::MAX as usize {
        return None;
    }
    let begin = pieces[0].1?;
    let mut refs = Vec::with_capacity(pieces.len());
    for (i, &(at, time, long)) in pieces.iter().enumerate() {
        let size = pieces.get(i + 1).map_or(end, |n| n.0).checked_sub(at)?;
        // Up to the next picture's start, so the times add up.
        let next = pieces[i + 1..].iter().find_map(|p| p.1);
        let long = match (time, next) {
            (None, _) => 0,
            (Some(t), Some(n)) => u64::try_from(n - t).ok()?,
            (Some(_), None) => long,
        };
        if size >= 1 << 31 {
            return None;
        }
        refs.push((size as u32, u32::try_from(long).ok()?, if time.is_some() { 0x9000_0000u32 } else { 0 }));
    }

    let mut s = Vec::with_capacity(40 + refs.len() * 12);
    s.extend_from_slice(&(40 + refs.len() as u32 * 12).to_be_bytes());
    s.extend_from_slice(b"sidx");
    s.extend_from_slice(&0x0100_0000u32.to_be_bytes()); // version 1
    s.extend_from_slice(&track.to_be_bytes());
    s.extend_from_slice(&scale.to_be_bytes());
    s.extend_from_slice(&(begin.max(0) as u64).to_be_bytes());
    s.extend_from_slice(&((pieces[0].0 - moov.end) as u64).to_be_bytes());
    s.extend_from_slice(&(refs.len() as u32).to_be_bytes()); // (reserved 16 bits, then the count)
    for (size, long, sap) in refs {
        s.extend_from_slice(&size.to_be_bytes());
        s.extend_from_slice(&long.to_be_bytes());
        s.extend_from_slice(&sap.to_be_bytes());
    }
    let moved = match mfra {
        Some(m) => moved_places(d, m, s.len() as u64)?,
        None => Vec::new(),
    };
    Some(Index { at: moov.end, sidx: s, moved })
}

/// The usual length of a frame of `track` (trex), in its own time units.
fn usual_duration(d: &[u8], header: &[Bx], track: u32) -> Option<u32> {
    let mvex = only(header, b"mvex")?;
    boxes(d, mvex.body, mvex.end)?.iter().filter(|b| &b.kind == b"trex").find(|b| u32_at(d, b.body + 4) == Some(track)).and_then(|b| u32_at(d, b.body + 12))
}

/// When the picture of a piece starts and how long it is (None, 0: only sound in it).
fn piece_time(d: &[u8], moof: Bx, track: u32, usual: u32) -> Option<(Option<i64>, u64)> {
    let (mut start, mut long) = (None, 0u64);
    for t in boxes(d, moof.body, moof.end)?.iter().filter(|b| &b.kind == b"traf") {
        let inner = boxes(d, t.body, t.end)?;
        let tfhd = only(&inner, b"tfhd")?;
        let flags = u32_at(d, tfhd.body)? & 0xff_ffff;
        if flags & 1 != 0 {
            return None; // places in the file counted from its start: they'd all move
        }
        if u32_at(d, tfhd.body + 4)? != track {
            continue;
        }
        let usual = if flags & 8 != 0 { u32_at(d, tfhd.body + 8 + if flags & 2 != 0 { 4 } else { 0 })? } else { usual };
        let tfdt = only(&inner, b"tfdt")?;
        let base = if *d.get(tfdt.body)? == 1 { u64_at(d, tfdt.body + 4)? } else { u32_at(d, tfdt.body + 4)? as u64 };
        for r in inner.iter().filter(|b| &b.kind == b"trun") {
            let f = u32_at(d, r.body)? & 0xff_ffff;
            let n = u32_at(d, r.body + 4)? as usize;
            let mut p = r.body + 8;
            p += if f & 1 != 0 { 4 } else { 0 };
            p += if f & 4 != 0 { 4 } else { 0 };
            let step = 4 * (f & 0xf00).count_ones() as usize;
            if p.checked_add(n.checked_mul(step)?)? > r.end {
                return None;
            }
            if start.is_none() && n > 0 {
                // The first frame is shown a little after it is decoded.
                let shown = if f & 0x800 != 0 { u32_at(d, p + 4 * (f & 0x700).count_ones() as usize)? as i32 } else { 0 };
                start = Some(i64::try_from(base).ok()? + shown as i64);
            }
            if f & 0x100 != 0 {
                for k in 0..n {
                    long += u32_at(d, p + k * step)? as u64;
                }
            } else {
                long += usual as u64 * n as u64;
            }
        }
    }
    Some((start, long))
}

/// The places `mfra` gives for each piece, `by` bytes later.
fn moved_places(d: &[u8], mfra: Bx, by: u64) -> Option<Vec<(usize, bool, u64)>> {
    let mut out = Vec::new();
    for t in boxes(d, mfra.body, mfra.end)?.iter().filter(|b| &b.kind == b"tfra") {
        let long = *d.get(t.body)? == 1;
        let sizes = u32_at(d, t.body + 8)?;
        let n = u32_at(d, t.body + 12)? as usize;
        let tail: usize = [4, 2, 0].iter().map(|k| ((sizes >> k) & 3) as usize + 1).sum();
        let (head, step) = if long { (8, 16 + tail) } else { (4, 8 + tail) };
        if (t.body + 16).checked_add(n.checked_mul(step)?)? > t.end {
            return None;
        }
        for k in 0..n {
            let o = t.body + 16 + k * step + head;
            let v = if long { u64_at(d, o)? } else { u32_at(d, o)? as u64 } + by;
            if !long && v > u32::MAX as u64 {
                return None;
            }
            out.push((o, long, v));
        }
    }
    Some(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Cursor;

    fn bx(kind: &[u8; 4], body: &[&[u8]]) -> Vec<u8> {
        let n: usize = body.iter().map(|b| b.len()).sum();
        let mut v = ((n + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(kind);
        body.iter().for_each(|b| v.extend_from_slice(b));
        v
    }
    fn words(v: &[u32]) -> Vec<u8> {
        v.iter().flat_map(|x| x.to_be_bytes()).collect()
    }
    const PLAIN: [u32; 9] = [0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 1 << 30];

    fn tkhd(track: u32, w: u32, h: u32, m: [u32; 9], version: u8) -> Vec<u8> {
        let times = if version == 1 { words(&[0, 0, 0, 0, track, 0, 0, 0]) } else { words(&[0, 0, track, 0, 0]) };
        bx(b"tkhd", &[&[version, 0, 0, 3], &times, &[0; 16], &words(&m), &words(&[w << 16, h << 16])])
    }
    fn trak(track: u32, kind: &[u8; 4], tkhd: Vec<u8>) -> Vec<u8> {
        let mdhd = bx(b"mdhd", &[&words(&[0, 0, 0, 1000 * track, 0, 0])]);
        let hdlr = bx(b"hdlr", &[&words(&[0, 0]), kind, &[0; 13]]);
        bx(b"trak", &[&tkhd, &bx(b"mdia", &[&mdhd, &hdlr])])
    }
    fn mvhd(m: [u32; 9]) -> Vec<u8> {
        bx(b"mvhd", &[&words(&[0, 0, 0, 1000, 0, 0x10000, 0x0100_0000, 0, 0]), &words(&m), &[0; 28]])
    }

    /// A small MP4 with its header at the end, as phones write them: a video track (and sound).
    pub(crate) fn phone_mp4(m: [u32; 9], version: u8) -> Vec<u8> {
        let moov = bx(b"moov", &[&mvhd(PLAIN), &trak(1, b"soun", tkhd(1, 0, 0, PLAIN, 0)), &trak(2, b"vide", tkhd(2, 640, 360, m, version))]);
        [bx(b"ftyp", &[b"isom\0\0\0\0isom"]), bx(b"mdat", &[&[7; 100]]), moov].concat()
    }

    fn patched(d: &[u8], quarter: u8) -> Option<Vec<u8>> {
        let p = turn(&mut Cursor::new(d), quarter)?;
        let mut out = Vec::new();
        Patched::new(Cursor::new(d), p).unwrap().read_to_end(&mut out).unwrap();
        Some(out)
    }

    fn matrix_of(d: &[u8]) -> [i32; 9] {
        let at = d.windows(4).rposition(|w| w == b"tkhd").unwrap() + 4;
        matrix(d, at + if d[at] == 0 { 40 } else { 52 }).unwrap()
    }

    /// Where the picture's corner (x, y) is shown.
    fn shown(m: [i32; 9], x: i64, y: i64) -> (i64, i64) {
        let one = ONE as i64;
        (
            (m[0] as i64 * x + m[3] as i64 * y + m[6] as i64) / one,
            (m[1] as i64 * x + m[4] as i64 * y + m[7] as i64) / one,
        )
    }

    #[test]
    fn a_video_is_turned_by_its_matrix_alone() {
        for version in [0, 1] {
            let d = phone_mp4(PLAIN, version);
            let t = patched(&d, 1).unwrap();
            assert_eq!(t.len(), d.len(), "the same size");
            let diff: Vec<usize> = (0..d.len()).filter(|&i| d[i] != t[i]).collect();
            let at = d.windows(4).rposition(|w| w == b"tkhd").unwrap() + 4 + if version == 0 { 40 } else { 52 };
            assert!(diff.iter().all(|i| (at..at + 36).contains(i)), "only the matrix: {diff:?}");
            // A quarter clockwise: the top left corner goes to the top right (of a 360 × 640 picture).
            let m = matrix_of(&t);
            assert_eq!(shown(m, 0, 0), (360, 0));
            assert_eq!(shown(m, 640, 0), (360, 640));
            assert_eq!(shown(m, 0, 360), (0, 0));
            // Four quarters, or one and three, are none.
            assert_eq!(patched(&patched(&t, 1).unwrap(), 2).unwrap(), d);
            assert_eq!(patched(&t, 3).unwrap(), d);
            let h = matrix_of(&patched(&d, 2).unwrap());
            assert_eq!((shown(h, 0, 0), shown(h, 640, 360)), ((640, 360), (0, 0)));
        }
        // On top of the turn the phone had written (a quarter clockwise), and of a mirror.
        let phone = phone_mp4([0, 0x10000, 0, -0x10000i32 as u32, 0, 0, 360 << 16, 0, 1 << 30], 0);
        assert_eq!(matrix_of(&patched(&phone, 3).unwrap()), PLAIN.map(|v| v as i32));
        let mirror = phone_mp4([-0x10000i32 as u32, 0, 0, 0, 0x10000, 0, 640 << 16, 0, 1 << 30], 0);
        let m = matrix_of(&patched(&mirror, 1).unwrap());
        assert_eq!((shown(m, 0, 0), shown(m, 640, 0)), ((360, 640), (360, 0)));
    }

    #[test]
    fn unusual_videos_are_not_turned_this_way() {
        let odd = |m: [u32; 9]| patched(&phone_mp4(m, 0), 1);
        assert!(odd([0x20000, 0, 0, 0, 0x10000, 0, 0, 0, 1 << 30]).is_none(), "stretched");
        assert!(odd([0x10000, 0x10000, 0, 0, 0x10000, 0, 0, 0, 1 << 30]).is_none(), "slanted");
        let two = [
            bx(b"ftyp", &[b"isom\0\0\0\0isom"]),
            bx(b"moov", &[&mvhd(PLAIN), &trak(1, b"vide", tkhd(1, 10, 10, PLAIN, 0)), &trak(2, b"vide", tkhd(2, 640, 360, PLAIN, 0))]),
        ]
        .concat();
        assert!(patched(&two, 1).is_none(), "two pictures");
        let film = [bx(b"moov", &[&mvhd([0, 0x10000, 0, 0x10000, 0, 0, 0, 0, 1 << 30]), &trak(2, b"vide", tkhd(2, 640, 360, PLAIN, 0))])].concat();
        assert!(patched(&film, 1).is_none(), "the film itself is turned");
        let d = phone_mp4(PLAIN, 0);
        for cut in [0, 5, 20, d.len() / 2, d.len() - 1] {
            assert!(patched(&d[..cut], 1).is_none(), "cut off at {cut}");
        }
        assert!(patched(b"not an mp4 at all, just some text", 1).is_none());
    }

    #[test]
    fn patches_fall_anywhere_in_a_read() {
        let d: Vec<u8> = (0..200u8).collect();
        let p = Patch { at: 50, bytes: [255; 36] };
        for size in [1, 7, 49, 51, 64, 200] {
            let mut r = Patched::new(Cursor::new(&d), p.clone()).unwrap();
            let mut out = Vec::new();
            let mut buf = vec![0; size];
            loop {
                let n = r.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                out.extend_from_slice(&buf[..n]);
            }
            let mut want = d.clone();
            want[50..86].fill(255);
            assert_eq!(out, want, "reads of {size}");
        }
    }

    /// A piece: sound first, then `n` frames of 40 units starting at `base`, the first shown 80 later.
    fn piece(base: u32, n: u32, with_video: bool) -> Vec<u8> {
        let sound = bx(b"traf", &[&bx(b"tfhd", &[&words(&[0x02_0000, 1])]), &bx(b"tfdt", &[&words(&[0, base])]), &bx(b"trun", &[&words(&[0, 5])])]);
        let mut frames = words(&[0x00_0a00 | 1, n, 0]);
        for k in 0..n {
            frames.extend(words(&[1000 + k, if k == 0 { 80 } else { 40 }]));
        }
        let video = bx(b"traf", &[&bx(b"tfhd", &[&words(&[0x02_0000, 2])]), &bx(b"tfdt", &[&words(&[0, base])]), &bx(b"trun", &[&frames])]);
        let moof = if with_video { bx(b"moof", &[&bx(b"mfhd", &[&words(&[0, 1])]), &sound, &video]) } else { bx(b"moof", &[&sound]) };
        [moof, bx(b"mdat", &[&vec![1; 30 + n as usize]])].concat()
    }

    fn piped(pieces: &[Vec<u8>], mfra: bool) -> Vec<u8> {
        let mvex = bx(b"mvex", &[&bx(b"trex", &[&words(&[0, 1, 1, 10, 0, 0])]), &bx(b"trex", &[&words(&[0, 2, 1, 40, 0, 0])])]);
        let moov = bx(b"moov", &[&mvhd(PLAIN), &trak(1, b"soun", tkhd(1, 0, 0, PLAIN, 0)), &trak(2, b"vide", tkhd(2, 640, 360, PLAIN, 0)), &mvex]);
        let mut d = [bx(b"ftyp", &[b"isom\0\0\0\0isom"]), moov].concat();
        let mut places = Vec::new();
        for p in pieces {
            places.push(d.len() as u32);
            d.extend_from_slice(p);
        }
        if mfra {
            let mut t = words(&[0, 2, 0, places.len() as u32]);
            for p in &places {
                t.extend(words(&[0, *p]));
                t.extend([1, 1, 1]);
            }
            let size = 8 + 8 + t.len() as u32 + 16;
            d.extend(bx(b"mfra", &[&bx(b"tfra", &[&t]), &bx(b"mfro", &[&words(&[0, size])])]));
        }
        d
    }

    #[test]
    fn pieces_are_listed_right_after_the_header() {
        let p = [piece(0, 25, true), piece(1000, 25, true), piece(2000, 10, true), piece(2400, 1, false)];
        let d = piped(&p, true);
        let out = add_index(Zeroizing::new(d.clone()));
        let tops = boxes(&out, 0, out.len()).unwrap();
        let kinds: Vec<String> = tops.iter().map(|b| String::from_utf8_lossy(&b.kind).into_owned()).collect();
        assert_eq!(&kinds[..4], ["ftyp", "moov", "sidx", "moof"]);
        let s = tops[2];
        let w = |i: usize| u32_at(&out, s.body + i * 4).unwrap();
        // Version 1, the video's track and time units, its first picture at 80, the first piece right after.
        assert_eq!((w(0) >> 24, w(1), w(2), w(3), w(4), w(5), w(6), w(7)), (1, 2, 2000, 0, 80, 0, 0, 4));
        let refs: Vec<(usize, u32, u32)> = (0..4).map(|i| (w(8 + i * 3) as usize, w(9 + i * 3), w(10 + i * 3) >> 28)).collect();
        assert_eq!(refs.iter().map(|r| r.0).collect::<Vec<_>>(), p.iter().map(|x| x.len()).collect::<Vec<_>>());
        assert_eq!(refs.iter().map(|r| (r.1, r.2)).collect::<Vec<_>>(), [(1000, 9), (1000, 9), (400, 9), (0, 0)], "times, and a keyframe first (none in the sound)");
        // Added up they end exactly at the list at the end of the file.
        let mfra = *tops.last().unwrap();
        assert_eq!(s.end + refs.iter().map(|r| r.0).sum::<usize>(), mfra.start);
        // That list still points at the pieces.
        let places = moved_places(&out, mfra, 0).unwrap();
        assert_eq!(places.len(), 4);
        assert!(places.iter().all(|p| &out[p.2 as usize + 4..p.2 as usize + 8] == b"moof"));
        // Everything else is as it was.
        let mut without = out.to_vec();
        without.drain(s.start..s.end);
        for (o, _, v) in moved_places(&d, boxes(&d, 0, d.len()).unwrap().last().copied().unwrap(), 0).unwrap() {
            without[o..o + 4].copy_from_slice(&(v as u32).to_be_bytes());
        }
        assert_eq!(without, d);
        // Once is enough.
        assert_eq!(*add_index(out.clone()), *out);
    }

    #[test]
    fn other_files_stay_as_they_are() {
        let same = |d: Vec<u8>| assert_eq!(*add_index(Zeroizing::new(d.clone())), d);
        same(phone_mp4(PLAIN, 0));
        same(piped(&[piece(0, 25, true)], true)); // one piece needs no list
        same(b"\x1a\x45\xdf\xa3 a webm file, say".to_vec());
        same(Vec::new());
        let whole = piped(&[piece(0, 25, true), piece(1000, 25, true)], false);
        assert!(add_index(Zeroizing::new(whole.clone())).len() > whole.len());
        for cut in (0..whole.len()).step_by(13) {
            // (Cut exactly between two boxes it is a shorter, whole file.)
            if boxes(&whole, 0, cut).is_none() {
                same(whole[..cut].to_vec());
            }
        }
        // Pieces whose times go backwards.
        same(piped(&[piece(5000, 25, true), piece(1000, 25, true)], false));
    }
}
