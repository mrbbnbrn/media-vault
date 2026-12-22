//! .zip archives dropped onto the library: their files go straight into the
//! vault, like a .7z's (import.rs). Stored and deflated files, also in big
//! archives (Zip64). Everything a zip says about itself is checked before it is
//! believed. What can't be read here (a password, another way of packing, a
//! part of a split one, a damaged list) is found out before anything is
//! unpacked: the archive is then added as it is.
//!
//! (update/zip.rs reads the app's own downloads and is stricter.)

use std::io::{self, BufReader, Read, Seek, SeekFrom};

/// The list of files (the central directory) is read into memory.
const MAX_LIST: u64 = 256 << 20;
/// Deflate can't shrink anything further than 1032 times.
const MAX_RATIO: u64 = 1032;

const BROKEN: &str = "its list of files is damaged";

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
    crc: u32,
    stored: bool,
    /// Where its own header starts.
    at: u64,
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
/// says why it can't be unpacked here ("it has a password").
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
        let (made_by, flags, method) = (u16_at(h, 4) >> 8, u16_at(h, 8), u16_at(h, 10));
        let (name_len, extra_len, note_len) = (u16_at(h, 28) as usize, u16_at(h, 30) as usize, u16_at(h, 32) as usize);
        let attributes = u32_at(h, 38);
        let raw = list.get(p + 46..p + 46 + name_len).ok_or(BROKEN)?;
        let extra = list.get(p + 46 + name_len..p + 46 + name_len + extra_len).ok_or(BROKEN)?;
        let (mut size, mut packed, mut at) = (u32_at(h, 24), u32_at(h, 20), u32_at(h, 42));
        let mut mtime = dos_time(u16_at(h, 14), u16_at(h, 12));
        let mut told = None;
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
        if kind == Kind::File {
            if flags & 1 != 0 || method == 99 {
                return Err("it has a password (only .7z archives with a password can be unpacked here)".into());
            }
            if method != 0 && method != 8 {
                return Err("it is packed in a way that can't be read here".into());
            }
            let wrong = (method == 0 && packed != size) || size > packed.saturating_mul(MAX_RATIO).saturating_add(64);
            if wrong || at.checked_add(30).and_then(|x| x.checked_add(packed)).is_none_or(|x| x > list_at) {
                return Err(BROKEN.into());
            }
        }
        out.push(Entry { name, kind, size, mtime, packed, crc: u32_at(h, 16) as u32, stored: method == 0, at: front + at });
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
/// it isn't as long as the list says, or its checksum is wrong.
pub fn open<'a, F: Read + Seek>(f: &'a mut F, e: &Entry) -> Result<impl Read + 'a, String> {
    let h = read_at(f, e.at, 30).map_err(|_| DAMAGED.to_string())?;
    if !h.starts_with(b"PK\x03\x04") {
        return Err(DAMAGED.into());
    }
    f.seek(SeekFrom::Start(e.at + 30 + u16_at(&h, 26) + u16_at(&h, 28))).map_err(|x| x.to_string())?;
    let packed = BufReader::with_capacity(1 << 18, f.take(e.packed));
    let from: Box<dyn Read + 'a> = if e.stored { Box::new(packed) } else { Box::new(flate2::read::DeflateDecoder::new(packed)) };
    Ok(Checked { from, crc: flate2::Crc::new(), want: e.crc, left: e.size })
}

const DAMAGED: &str = "it is damaged in the zip file";

struct Checked<'a> {
    from: Box<dyn Read + 'a>,
    crc: flate2::Crc,
    want: u32,
    left: u64,
}

impl Read for Checked<'_> {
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
        if n == 0 && (left != 0 || self.crc.sum() != self.want) {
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
        let mut c = Cursor::new(z);
        list(&mut c)?
            .iter()
            .map(|e| {
                let mut v = Vec::new();
                open(&mut c, e)?.read_to_end(&mut v).map_err(|x| x.to_string())?;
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
        open(&mut c, &l[2]).unwrap().read_to_end(&mut got).unwrap();
        assert!(got == long);
        let mut got = Vec::new();
        open(&mut c, &l[3]).unwrap().read_to_end(&mut got).unwrap();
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
        assert!(with(l + 8, &[1]).contains("password"));
        assert!(with(l + 10, &[99]).contains("password"));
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
        for big in [z.clone(), make_big(&[("a.txt", b"hello")])] {
            for at in 0..big.len() {
                let mut b = big.clone();
                b[at] ^= 0xff;
                let _ = whole(&b);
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
