//! A small zip reader for the downloads of our own releases (update.rs):
//! stored and deflated files, from a file on disk, never more than 4 GB.
//! Everything a zip says about itself is checked before it is believed;
//! names are checked by the caller.

use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicBool, Ordering};

/// More files than this is no download of ours (the web engine has about 250).
const MAX_FILES: usize = 5000;
/// The list of files (the central directory) is read into memory.
const MAX_LIST: u64 = 8 << 20;
/// Deflate can't shrink anything further than 1032 times.
const MAX_RATIO: u64 = 1032;

pub const NOT_WHOLE: &str = "This isn't a complete zip file. Download it again.";
pub const STOPPED: &str = "Stopped.";

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// As written in the zip, with "/" between folders.
    pub name: String,
    /// Unpacked size.
    pub size: u64,
    pub dir: bool,
    packed: u64,
    crc: u32,
    stored: bool,
    /// Where its own header starts.
    at: u64,
}

fn u16_at(b: &[u8], i: usize) -> u64 {
    u16::from_le_bytes([b[i], b[i + 1]]) as u64
}

fn u32_at(b: &[u8], i: usize) -> u64 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) as u64
}

fn broken<E>(_: E) -> String {
    NOT_WHOLE.into()
}

/// The files in the zip, from the list at its end.
pub fn entries(f: &mut (impl Read + Seek)) -> Result<Vec<Entry>, String> {
    let len = f.seek(SeekFrom::End(0)).map_err(|e| format!("Couldn't read the file: {e}"))?;
    // The end record: 22 bytes, then a comment of up to 65,535.
    let tail_len = len.min(22 + 0xffff);
    if tail_len < 22 {
        return Err(NOT_WHOLE.into());
    }
    f.seek(SeekFrom::Start(len - tail_len)).map_err(broken)?;
    let mut tail = vec![0u8; tail_len as usize];
    f.read_exact(&mut tail).map_err(broken)?;
    let end = (0..=tail.len() - 22)
        .rev()
        .find(|&i| tail[i..].starts_with(b"PK\x05\x06") && i as u64 + 22 + u16_at(&tail, i + 20) == tail_len)
        .ok_or(NOT_WHOLE)?;
    let (disk, list_disk, here, count) = (u16_at(&tail, end + 4), u16_at(&tail, end + 6), u16_at(&tail, end + 8), u16_at(&tail, end + 10));
    let (list_len, list_at) = (u32_at(&tail, end + 12), u32_at(&tail, end + 16));
    let end_at = len - tail_len + end as u64;
    if disk != 0 || list_disk != 0 || here != count {
        return Err("This is one part of a zip that was split. It can't be used here.".into());
    }
    if count == 0xffff || list_len == 0xffff_ffff || list_at == 0xffff_ffff || count as usize > MAX_FILES || list_len > MAX_LIST {
        return Err("This zip is too big to be a Media Vault download.".into());
    }
    if list_at + list_len > end_at {
        return Err(NOT_WHOLE.into());
    }
    f.seek(SeekFrom::Start(list_at)).map_err(broken)?;
    let mut list = vec![0u8; list_len as usize];
    f.read_exact(&mut list).map_err(broken)?;

    let mut out = Vec::with_capacity(count as usize);
    let mut p = 0usize;
    for _ in 0..count {
        let h = list.get(p..p + 46).filter(|h| h.starts_with(b"PK\x01\x02")).ok_or(NOT_WHOLE)?;
        let (made_by, flags, method) = (u16_at(h, 4) >> 8, u16_at(h, 8), u16_at(h, 10));
        let (name_len, extra_len, note_len) = (u16_at(h, 28) as usize, u16_at(h, 30) as usize, u16_at(h, 32) as usize);
        let attributes = u32_at(h, 38);
        let name = list.get(p + 46..p + 46 + name_len).ok_or(NOT_WHOLE)?;
        let name = std::str::from_utf8(name).map_err(|_| "A file name in this zip can't be read.".to_string())?.to_string();
        let e = Entry {
            size: u32_at(h, 24),
            packed: u32_at(h, 20),
            crc: u32_at(h, 16) as u32,
            stored: method == 0,
            at: u32_at(h, 42),
            dir: name.ends_with('/'),
            name,
        };
        if flags & 1 != 0 {
            return Err("This zip has a password. Media Vault downloads have none.".into());
        }
        if method != 0 && method != 8 {
            return Err("This zip is packed in a way that can't be read here.".into());
        }
        // A link would lead out of the folder: Unix (made by 3) and Windows (reparse point).
        let link = if made_by == 3 { (attributes >> 16) & 0o170000 == 0o120000 } else { attributes & 0x400 != 0 };
        if link {
            return Err(format!("There is a link in this zip ({}). Media Vault downloads have none.", e.name));
        }
        let too_big = e.size == 0xffff_ffff || e.packed == 0xffff_ffff;
        let wrong = (e.stored && e.packed != e.size) || e.size > e.packed.saturating_mul(MAX_RATIO).saturating_add(64) || e.at + 30 + e.packed > list_at;
        if too_big || wrong || (e.dir && e.size != 0) {
            return Err(NOT_WHOLE.into());
        }
        out.push(e);
        p += 46 + name_len + extra_len + note_len;
    }
    Ok(out)
}

/// Unpack one file into `to`, checking its size and its checksum. `step` is
/// told each piece's length. An error leaves `to` with part of the file.
pub fn unpack(f: &mut (impl Read + Seek), e: &Entry, to: &mut dyn Write, stop: &AtomicBool, step: &mut dyn FnMut(u64)) -> Result<(), String> {
    let damaged = || format!("“{}” in this zip is damaged. Download it again.", e.name);
    f.seek(SeekFrom::Start(e.at)).map_err(broken)?;
    let mut h = [0u8; 30];
    f.read_exact(&mut h).map_err(broken)?;
    if !h.starts_with(b"PK\x03\x04") {
        return Err(damaged());
    }
    // Its own header must name the same file as the list does.
    let mut name = vec![0u8; u16_at(&h, 26) as usize];
    f.read_exact(&mut name).map_err(broken)?;
    if name != e.name.as_bytes() {
        return Err(damaged());
    }
    f.seek(SeekFrom::Current(u16_at(&h, 28) as i64)).map_err(broken)?;
    let packed = BufReader::with_capacity(1 << 18, f.take(e.packed));
    let mut from: Box<dyn Read + '_> = if e.stored { Box::new(packed) } else { Box::new(flate2::read::DeflateDecoder::new(packed)) };
    let mut crc = flate2::Crc::new();
    let mut left = e.size;
    let mut buf = vec![0u8; 1 << 18];
    loop {
        if stop.load(Ordering::SeqCst) {
            return Err(STOPPED.into());
        }
        let n = match from.read(&mut buf) {
            Ok(n) => n,
            Err(x) if x.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(damaged()),
        };
        if n == 0 {
            break;
        }
        // Never more than it said it would be.
        left = left.checked_sub(n as u64).ok_or_else(damaged)?;
        crc.update(&buf[..n]);
        to.write_all(&buf[..n]).map_err(|x| format!("Couldn't unpack “{}”: {x}", e.name))?;
        step(n as u64);
    }
    if left != 0 || crc.sum() != e.crc {
        return Err(damaged());
    }
    Ok(())
}

/// One small file as a whole.
pub fn read(f: &mut (impl Read + Seek), e: &Entry, at_most: u64) -> Result<Vec<u8>, String> {
    if e.size > at_most {
        return Err(format!("“{}” in this zip is too big.", e.name));
    }
    let mut v = Vec::with_capacity(e.size as usize);
    unpack(f, e, &mut v, &AtomicBool::new(false), &mut |_| {})?;
    Ok(v)
}

/// A zip for tests: (name, contents, deflated).
#[cfg(test)]
pub fn make(files: &[(&str, &[u8], bool)]) -> Vec<u8> {
    let (mut out, mut list) = (Vec::new(), Vec::new());
    for (name, data, deflated) in files {
        let mut crc = flate2::Crc::new();
        crc.update(data);
        let packed = if *deflated {
            let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            z.write_all(data).unwrap();
            z.finish().unwrap()
        } else {
            data.to_vec()
        };
        // Shared by both headers: version, flags, method, time, date, crc, sizes, name length, extra length.
        let mut common = vec![20, 0, 0, 0, if *deflated { 8 } else { 0 }, 0, 0, 0, 0x21, 0];
        common.extend(crc.sum().to_le_bytes());
        common.extend((packed.len() as u32).to_le_bytes());
        common.extend((data.len() as u32).to_le_bytes());
        common.extend((name.len() as u16).to_le_bytes());
        common.extend([0, 0]);
        list.extend(b"PK\x01\x02\x14\x00");
        list.extend(&common);
        list.extend([0u8; 10]); // comment length, disk, internal and external attributes
        list.extend((out.len() as u32).to_le_bytes());
        list.extend(name.as_bytes());
        out.extend(b"PK\x03\x04");
        out.extend(&common);
        out.extend(name.as_bytes());
        out.extend(packed);
    }
    let at = out.len() as u32;
    out.extend(&list);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((list.len() as u32).to_le_bytes());
    out.extend(at.to_le_bytes());
    out.extend([0, 0]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn whole(z: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
        let mut c = Cursor::new(z);
        entries(&mut c)?.iter().map(|e| read(&mut c, e, 1 << 24).map(|v| (e.name.clone(), v))).collect()
    }

    /// Where the list (central directory) starts.
    fn list_at(z: &[u8]) -> usize {
        u32_at(z, z.len() - 6) as usize
    }

    #[test]
    fn reads_stored_and_deflated_files() {
        let long: Vec<u8> = (0..700_000u32).flat_map(|i| (i / 7).to_le_bytes()).collect();
        let z = make(&[("a/", b"", false), ("a/one.txt", b"hello", false), ("a/two.bin", &long, true), ("empty", b"", true)]);
        assert!(z.len() < long.len() / 2, "really deflated");
        let got = whole(&z).unwrap();
        assert_eq!(got[1], ("a/one.txt".into(), b"hello".to_vec()));
        assert!(got[2].1 == long);
        assert_eq!(got[3].1, b"");
        assert!(entries(&mut Cursor::new(&z)).unwrap()[0].dir);
        // With a comment at the end, too.
        let mut c = z.clone();
        let n = c.len();
        c[n - 2] = 3;
        c.extend(b"abc");
        assert!(whole(&c).is_ok());
    }

    #[test]
    fn a_cut_or_changed_zip_is_refused() {
        // Numbers without a pattern, six bits each: it shrinks, but not to nothing.
        let mut x = 1u32;
        let data: Vec<u8> = (0..50_000)
            .map(|_| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (x >> 26) as u8
            })
            .collect();
        for deflated in [false, true] {
            let z = make(&[("a.bin", &data, deflated), ("b.txt", b"x", false)]);
            for cut in [0, 10, 21, z.len() / 2, z.len() - 1] {
                assert_eq!(whole(&z[..cut]).unwrap_err(), NOT_WHOLE, "cut at {cut}");
            }
            // One bit anywhere in the packed data: the checksum (or deflate) notices.
            for at in [40, 400, 4000] {
                let mut bad = z.clone();
                bad[at] ^= 4;
                assert!(whole(&bad).unwrap_err().contains("damaged"), "bit at {at}");
            }
            // A file that claims to be smaller or bigger than it is.
            for delta in [-1i64, 1] {
                let mut bad = z.clone();
                let at = list_at(&z) + 24;
                let n = (u32_at(&bad, at) as i64 + delta) as u32;
                bad[at..at + 4].copy_from_slice(&n.to_le_bytes());
                assert!(whole(&bad).is_err());
            }
        }
    }

    #[test]
    fn passwords_links_and_other_tricks_are_refused() {
        let z = make(&[("a.txt", b"hello", false)]);
        let l = list_at(&z);
        let with = |at: usize, v: &[u8]| {
            let mut b = z.clone();
            b[at..at + v.len()].copy_from_slice(v);
            whole(&b).unwrap_err()
        };
        assert!(with(l + 8, &[1]).contains("password"));
        assert!(with(l + 10, &[14]).contains("packed"));
        // A Unix link (made by 3, mode 0120777) and a Windows one.
        let mut b = z.clone();
        b[l + 5] = 3;
        b[l + 38..l + 42].copy_from_slice(&(0o120777u32 << 16).to_le_bytes());
        assert!(whole(&b).unwrap_err().contains("link"));
        assert!(with(l + 38, &0x400u32.to_le_bytes()).contains("link"));
        // Listed under one name, stored under another.
        let mut b = z.clone();
        b[30] = b'b';
        assert!(whole(&b).unwrap_err().contains("damaged"));
        // Sizes no deflate can reach, and data that would lie outside the file.
        let z2 = make(&[("a.txt", &[0u8; 5000], true)]);
        let l2 = list_at(&z2);
        let mut b = z2.clone();
        b[l2 + 24..l2 + 28].copy_from_slice(&500_000_000u32.to_le_bytes());
        assert_eq!(whole(&b).unwrap_err(), NOT_WHOLE);
        assert_eq!(with(l + 42, &5_000_000u32.to_le_bytes()), NOT_WHOLE);
        // More files than listed, more parts than one.
        let n = z.len();
        assert_eq!(with(n - 12, &[9]), "This is one part of a zip that was split. It can't be used here.");
        assert!(whole(b"MZ this is no zip at all, only some text that is long enough").is_err());
    }

    #[test]
    fn unpacking_stops_when_asked() {
        let z = make(&[("a.bin", &[7u8; 1000], false)]);
        let mut c = Cursor::new(&z);
        let e = entries(&mut c).unwrap().remove(0);
        let r = unpack(&mut c, &e, &mut Vec::new(), &AtomicBool::new(true), &mut |_| {});
        assert_eq!(r.unwrap_err(), STOPPED);
    }
}
