//! When was a photo or video taken? Read from the file itself: EXIF
//! DateTimeOriginal (JPEG, WebP, PNG) or the MP4 movie header. Used for the
//! timeline.
//!
//! A video says when it was taken in UTC. A photo says what the camera's clock
//! showed: with the time zone beside it when the camera wrote one, else it is
//! taken to be this PC's zone, by the rules of that day. Up to build 118 the
//! clock was taken for UTC; those dates are put right once ([`put_right`]).

use std::io::{Read, Seek, SeekFrom};
use std::sync::Arc;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};
use vault_core::{ObjectId, ObjectKind};

use crate::integrity;
use crate::session::Session;
use crate::util::{Step, conn_token, sql_err as e};

/// Earliest plausible date (1990-01-01); anything before is a camera with an unset clock.
const MIN_DATE: i64 = 631_152_000;

fn plausible(t: i64) -> Option<i64> {
    let max = crate::library::now_secs() + 2 * 86_400;
    (MIN_DATE..=max).contains(&t).then_some(t)
}

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date of a day counted from 1970-01-01 (the way back).
#[cfg_attr(not(windows), allow(dead_code))]
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, doy - (153 * mp + 2) / 5 + 1)
}

/// What a photo says about when it was taken.
#[derive(Debug, Clone, Copy, PartialEq)]
struct CameraTime {
    /// What the camera's clock showed, in seconds as if that were UTC.
    clock: i64,
    /// How many seconds that clock was ahead of UTC, when the photo says so.
    ahead: Option<i64>,
}

impl CameraTime {
    /// `zone` turns a clock time into UTC when the photo doesn't say its zone.
    fn utc(self, zone: &dyn Fn(i64) -> i64) -> i64 {
        self.ahead.map_or_else(|| zone(self.clock), |a| self.clock - a)
    }
}

/// A clock time in this PC's time zone → UTC, by the rules that held on that
/// day (Windows knows them year by year: summer times, and zones that changed).
#[cfg(windows)]
fn local_to_utc(clock: i64) -> i64 {
    zone_to_utc(None, clock).unwrap_or(clock)
}

/// (The app itself only runs on Windows.)
#[cfg(not(windows))]
fn local_to_utc(clock: i64) -> i64 {
    clock
}

/// A date and time on this PC's clock → seconds since 1970 (None: no sensible date).
pub(crate) fn local_time(y: i64, mo: i64, d: i64, h: i64, mi: i64, s: i64) -> Option<i64> {
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 {
        return None;
    }
    plausible(days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + s).map(local_to_utc)
}

/// The same for any zone; None: this PC's.
#[cfg(windows)]
fn zone_to_utc(zone: Option<&windows_sys::Win32::System::Time::DYNAMIC_TIME_ZONE_INFORMATION>, clock: i64) -> Option<i64> {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::Time::TzSpecificLocalTimeToSystemTimeEx;
    let (y, m, d) = civil_from_days(clock.div_euclid(86_400));
    let t = clock.rem_euclid(86_400);
    let time = |y: i64, m: i64, d: i64, t: i64| SYSTEMTIME {
        wYear: y as u16,
        wMonth: m as u16,
        wDayOfWeek: 0,
        wDay: d as u16,
        wHour: (t / 3600) as u16,
        wMinute: (t / 60 % 60) as u16,
        wSecond: (t % 60) as u16,
        wMilliseconds: 0,
    };
    let local = time(y, m, d, t);
    let mut utc = time(1970, 1, 1, 0);
    // SAFETY: all three point to values that live through the call (null: the zone now in use).
    if unsafe { TzSpecificLocalTimeToSystemTimeEx(zone.map_or(std::ptr::null(), std::ptr::from_ref), &local, &mut utc) } == 0 {
        return None;
    }
    let day = days_from_civil(utc.wYear.into(), utc.wMonth.into(), utc.wDay.into());
    Some(day * 86_400 + i64::from(utc.wHour) * 3600 + i64::from(utc.wMinute) * 60 + i64::from(utc.wSecond))
}

/// "+03:00" → seconds ahead of UTC.
fn parse_exif_offset(s: &[u8]) -> Option<i64> {
    let s = std::str::from_utf8(s.get(..6)?).ok()?;
    let sign = match s.get(..1)? {
        "+" => 1,
        "-" => -1,
        _ => return None,
    };
    let n = |a: usize| s.get(a..a + 2).filter(|x| x.bytes().all(|b| b.is_ascii_digit()))?.parse::<i64>().ok();
    let (h, m) = (n(1)?, n(4)?);
    (s.get(3..4)? == ":" && h <= 14 && m <= 59).then_some(sign * (h * 3600 + m * 60))
}

/// "2023:07:14 18:22:05" → seconds, as if it were UTC.
fn parse_exif_time(s: &[u8]) -> Option<i64> {
    let s = std::str::from_utf8(s).ok()?.trim_end_matches('\0').trim();
    if s.len() < 19 {
        return None;
    }
    let n = |a: usize, b: usize| s.get(a..b)?.parse::<i64>().ok();
    let (y, mo, d, h, mi, se) = (
        n(0, 4)?,
        n(5, 7)?,
        n(8, 10)?,
        n(11, 13)?,
        n(14, 16)?,
        n(17, 19)?,
    );
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || se > 60 {
        return None;
    }
    plausible(days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + se)
}

/// One entry of a TIFF/EXIF block that matters here.
enum Entry {
    Date(Option<i64>),
    Ahead(Option<i64>),
    /// Where another list starts.
    List(usize),
}

/// The date in a TIFF/EXIF block: DateTimeOriginal, else DateTimeDigitized, else
/// DateTime, each with the time zone written for it (OffsetTime…), if any.
fn tiff_time(t: &[u8]) -> Option<CameraTime> {
    if t.len() < 8 {
        return None;
    }
    let le = match &t[0..2] {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |p: usize| -> Option<u16> {
        let b = t.get(p..p + 2)?;
        Some(if le {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        })
    };
    let u32_at = |p: usize| -> Option<u32> {
        let b = t.get(p..p + 4)?;
        let a = [b[0], b[1], b[2], b[3]];
        Some(if le {
            u32::from_le_bytes(a)
        } else {
            u32::from_be_bytes(a)
        })
    };
    // Look through one IFD for the tags we care about.
    let read_ifd = |off: usize| -> Vec<(u16, Entry)> {
        let mut out = Vec::new();
        let Some(count) = u16_at(off) else { return out };
        for i in 0..count.min(512) as usize {
            let e = off + 2 + i * 12;
            let (Some(tag), Some(typ), Some(cnt), Some(val)) =
                (u16_at(e), u16_at(e + 2), u32_at(e + 4), u32_at(e + 8))
            else {
                break;
            };
            let p = val as usize;
            match tag {
                0x9003 | 0x9004 | 0x0132 if typ == 2 && cnt >= 19 => {
                    out.push((tag, Entry::Date(t.get(p..p.saturating_add(19)).and_then(parse_exif_time))));
                }
                0x9010..=0x9012 if typ == 2 && cnt >= 6 => {
                    out.push((tag, Entry::Ahead(t.get(p..p.saturating_add(6)).and_then(parse_exif_offset))));
                }
                0x8769 => out.push((tag, Entry::List(p))),
                _ => {}
            }
        }
        out
    };
    let mut found = read_ifd(u32_at(4)? as usize);
    // (DateTimeOriginal and the others are only looked for in the EXIF list.)
    found.retain(|(tag, x)| *tag == 0x0132 || matches!(x, Entry::List(_)));
    let lists: Vec<usize> = found.iter().filter_map(|(_, x)| if let Entry::List(p) = x { Some(*p) } else { None }).collect();
    for p in lists {
        found.extend(read_ifd(p).into_iter().filter(|(tag, _)| *tag != 0x0132));
    }
    let time = |date: u16, offset: u16| -> Option<CameraTime> {
        let clock = found.iter().rev().find_map(|(tag, x)| if let (true, Entry::Date(d)) = (*tag == date, x) { Some(*d) } else { None })??;
        let ahead = found.iter().find_map(|(tag, x)| if let (true, Entry::Ahead(a)) = (*tag == offset, x) { *a } else { None });
        Some(CameraTime { clock, ahead })
    };
    time(0x9003, 0x9011).or_else(|| time(0x9004, 0x9012)).or_else(|| time(0x0132, 0x9010))
}

/// The EXIF date from the start of a JPEG, WebP or PNG file.
fn image_time(head: &[u8]) -> Option<CameraTime> {
    if head.starts_with(&[0xFF, 0xD8]) {
        let mut p = 2;
        while p + 4 <= head.len() {
            if head[p] != 0xFF {
                return None;
            }
            let marker = head[p + 1];
            if marker == 0xD8 || (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
                p += 2;
                continue;
            }
            if marker == 0xDA || marker == 0xD9 {
                return None; // image data starts; no EXIF before it
            }
            let len = u16::from_be_bytes([head[p + 2], head[p + 3]]) as usize;
            let body = head.get(p + 4..p + 2 + len)?;
            if marker == 0xE1 && body.starts_with(b"Exif\0\0") {
                return tiff_time(&body[6..]);
            }
            p += 2 + len;
        }
        return None;
    }
    if head.len() >= 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        let mut p = 12;
        while p + 8 <= head.len() {
            let id = &head[p..p + 4];
            let size =
                u32::from_le_bytes([head[p + 4], head[p + 5], head[p + 6], head[p + 7]]) as usize;
            if id == b"EXIF" {
                let body = head.get(p + 8..p + 8 + size)?;
                let body = body.strip_prefix(b"Exif\0\0").unwrap_or(body);
                return tiff_time(body);
            }
            p += 8 + size + (size & 1);
        }
        return None;
    }
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        let mut p = 8;
        while p + 8 <= head.len() {
            let size =
                u32::from_be_bytes([head[p], head[p + 1], head[p + 2], head[p + 3]]) as usize;
            let id = &head[p + 4..p + 8];
            if id == b"eXIf" {
                return tiff_time(head.get(p + 8..p + 8 + size)?);
            }
            if id == b"IDAT" || id == b"IEND" {
                return None;
            }
            p += 12 + size;
        }
    }
    None
}

/// EXIF date of a HEIC / HEIF / AVIF picture: its EXIF block is one of the
/// file's items, "Exif\0\0" and then the TIFF data, near the start in what
/// phones and cameras write (found by looking for it, not through the item list).
fn heif_time(head: &[u8]) -> Option<CameraTime> {
    if head.get(4..8)? != b"ftyp" {
        return None;
    }
    let mut from = 0;
    while let Some(at) = head.get(from..)?.windows(6).position(|w| w == b"Exif\0\0") {
        let tiff = from + at + 6;
        if let Some(d) = tiff_time(head.get(tiff..)?) {
            return Some(d);
        }
        from = tiff;
    }
    None
}

/// Creation time from an MP4/M4V movie header, walking boxes with seeks so
/// a header at the end of a large file is found without reading the rest.
pub fn mp4_date<R: Read + Seek>(r: &mut R) -> Option<i64> {
    let end = r.seek(SeekFrom::End(0)).ok()?;
    let read_box = |r: &mut R, at: u64, limit: u64| -> Option<(u64, [u8; 4], u64)> {
        if at + 8 > limit {
            return None;
        }
        r.seek(SeekFrom::Start(at)).ok()?;
        let mut h = [0u8; 8];
        r.read_exact(&mut h).ok()?;
        let size32 = u32::from_be_bytes([h[0], h[1], h[2], h[3]]) as u64;
        let typ = [h[4], h[5], h[6], h[7]];
        let (size, header) = match size32 {
            1 => {
                let mut b = [0u8; 8];
                r.read_exact(&mut b).ok()?;
                (u64::from_be_bytes(b), 16)
            }
            0 => (limit - at, 8),
            s => (s, 8),
        };
        if size < header || at + size > limit {
            return None;
        }
        Some((size, typ, header))
    };
    let mut at = 0;
    let mut guard = 0;
    while let Some((size, typ, header)) = read_box(r, at, end) {
        guard += 1;
        if guard > 10_000 {
            return None;
        }
        if &typ == b"moov" {
            let moov_end = at + size;
            let mut inner = at + header;
            while let Some((isize, ityp, ih)) = read_box(r, inner, moov_end) {
                if &ityp == b"mvhd" {
                    r.seek(SeekFrom::Start(inner + ih)).ok()?;
                    let mut v = [0u8; 12];
                    r.read_exact(&mut v).ok()?;
                    let secs = if v[0] == 1 {
                        u64::from_be_bytes([v[4], v[5], v[6], v[7], v[8], v[9], v[10], v[11]])
                    } else {
                        u32::from_be_bytes([v[4], v[5], v[6], v[7]]) as u64
                    };
                    return plausible(secs as i64 - 2_082_844_800);
                }
                inner += isize;
            }
            return None;
        }
        at += size;
    }
    None
}

/// Date for a media file given its first bytes and a way to reach the rest.
pub fn media_date<R: Read + Seek>(ext: &str, head: &[u8], full: Option<&mut R>) -> Option<i64> {
    match ext {
        "mp4" | "m4v" | "mov" => {
            let mut c = std::io::Cursor::new(head);
            mp4_date(&mut c).or_else(|| full.and_then(|r| mp4_date(r)))
        }
        _ => camera_time(ext, head).map(|t| t.utc(&local_to_utc)),
    }
}

/// When a picture was taken, as its file says it. (None for videos.)
fn camera_time(ext: &str, head: &[u8]) -> Option<CameraTime> {
    match ext {
        "mp4" | "m4v" | "mov" | "webm" => None,
        "heic" | "heif" | "hif" | "avif" => heif_time(head),
        _ => image_time(head),
    }
}

/// A date taken that an older library had noted: put right when it is the
/// photo's own clock taken for UTC (see [`put_right`]).
pub fn noted_date(ext: &str, head: &[u8], taken: i64) -> i64 {
    camera_time(ext, head).filter(|t| t.clock == taken).map_or(taken, |t| t.utc(&local_to_utc))
}

/// The start of a stored file (enough for its date), and a way to read the rest.
fn start_of(s: &Session, object: &str) -> Option<(Vec<u8>, impl Read + Seek)> {
    let id = ObjectId::from_hex(object).ok()?;
    let mut r = s.vault().open_object(ObjectKind::Media, &id).ok()?;
    let mut head = vec![0u8; 256 * 1024];
    let mut n = 0;
    while n < head.len() {
        match r.read(&mut head[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(_) => return None,
        }
    }
    head.truncate(n);
    Some((head, r))
}

/// The vault's drive doesn't answer: what can't be read now isn't damaged.
struct DriveAway;

/// [`start_of`], read once more when it fails. None: it really can't be read.
fn start_if_there(s: &Session, object: &str) -> Result<Option<(Vec<u8>, impl Read + Seek)>, DriveAway> {
    for _ in 0..2 {
        let start = start_of(s, object);
        if start.is_some() {
            return Ok(start);
        }
        if !integrity::drive_answers(s) {
            return Err(DriveAway);
        }
    }
    Ok(None)
}

// ---- photo dates of older builds, put right once -----------------------------------------------

/// Settings key: how far that is ("last item looked at/last item to look at"),
/// or "done". It is inside the library, saved together with the dates it
/// speaks of: cut short, it goes on from there, and an older library put back
/// (which has none) gets its turn too.
const RIGHT: &str = "taken:zone";
/// Items looked at in one go.
const RIGHT_STEP: usize = 100;

/// (after this item, up to this one); None: nothing is left to do.
fn right_left(conn: &Connection) -> Result<Option<(i64, i64)>, String> {
    let v: Option<String> = conn.query_row("SELECT value FROM settings WHERE key = ?", [RIGHT], |r| r.get(0)).optional().map_err(e)?;
    match v {
        None => Ok(Some((0, conn.query_row("SELECT IFNULL(MAX(id), 0) FROM media", [], |r| r.get(0)).map_err(e)?))),
        Some(v) => Ok(v.split_once('/').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))),
    }
}

/// Photos added by build 118 and older have their camera's clock as if it had
/// been UTC. Puts the next `many` of them right; `Some(changed)`: call it
/// again, `None`: all are done (or the vault was closed, or its drive doesn't
/// answer: nothing is noted then, and these get their turn when it is back).
///
/// Only a date that is exactly what the photo's own clock says is touched, so
/// a date put right already never moves again. Videos say UTC themselves. What
/// came from the phone has the phone's own (right) date and no file date, and
/// is left out by that.
fn put_right(s: &Session, zone: &dyn Fn(i64) -> i64, many: usize) -> Result<Option<usize>, String> {
    struct Photo {
        id: i64,
        object: String,
        ext: String,
        taken: i64,
        mtime: i64,
    }
    let (photos, upto, token) = {
        let db = s.db();
        let Some((after, upto)) = right_left(&db)? else { return Ok(None) };
        let photos: Vec<Photo> = db
            .prepare_cached(
                "SELECT id, object_id, ext, taken_at, file_mtime FROM media WHERE id > ?1 AND id <= ?2 \
                 AND kind IN ('image', 'gif') AND taken_at > 0 AND file_mtime > 0 ORDER BY id LIMIT ?3",
            )
            .map_err(e)?
            .query_map(params![after, upto, many as i64], |r| {
                Ok(Photo { id: r.get(0)?, object: r.get(1)?, ext: r.get(2)?, taken: r.get(3)?, mtime: r.get(4)? })
            })
            .map_err(e)?
            .collect::<rusqlite::Result<_>>()
            .map_err(e)?;
        (photos, upto, conn_token(&db))
    };
    let mut wrong: Vec<(&Photo, i64)> = Vec::new();
    for p in &photos {
        // While you use the window, wait between items (userbusy.rs).
        crate::userbusy::give_way(&|| s.is_closed());
        let start = start_if_there(s, &p.object);
        if s.is_closed() {
            return Ok(None); // (perhaps that is why it couldn't be read)
        }
        let Ok(start) = start else { return Ok(None) };
        let said = start.and_then(|(head, _)| camera_time(&p.ext, &head));
        if let Some(t) = said.filter(|t| t.clock == p.taken) {
            let right = t.utc(zone);
            if right != p.taken {
                wrong.push((p, right));
            }
        }
    }
    let db = s.db();
    if conn_token(&db) != token {
        return Ok(Some(0)); // another library was put back meanwhile: from its own start
    }
    let tx = Step::begin(&db).map_err(e)?;
    let mut changed = 0;
    if !wrong.is_empty() {
        // What was made from a photo has its date without having it in the file: a viewable copy, and an
        // edited or converted one (which has its file date too). Free copies share its file.
        let dates: Vec<i64> = wrong.iter().map(|(p, _)| p.taken).collect();
        let same: Vec<(i64, String, i64, Option<i64>)> = tx
            .prepare(&format!(
                "SELECT id, object_id, taken_at, file_mtime FROM media WHERE kind IN ('image', 'gif') AND taken_at IN ({})",
                crate::util::id_list(&dates)
            ))
            .map_err(e)?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .map_err(e)?
            .collect::<rusqlite::Result<_>>()
            .map_err(e)?;
        for (p, right) in wrong {
            let copy = crate::transfer::playable::linked_copy(&tx, p.id).map_err(e)?;
            for (id, object, _, mtime) in same.iter().filter(|x| x.2 == p.taken) {
                if *object == p.object || *mtime == Some(p.mtime) || Some(*id) == copy {
                    changed += tx.execute("UPDATE media SET taken_at = ?1 WHERE id = ?2 AND taken_at = ?3", params![right, id, p.taken]).map_err(e)?;
                }
            }
        }
    }
    let state = match photos.last() {
        Some(p) if photos.len() == many => format!("{}/{upto}", p.id),
        _ => "done".to_string(),
    };
    tx.execute(
        "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![RIGHT, state],
    )
    .map_err(e)?;
    tx.commit().map_err(e)?;
    drop(db);
    s.mark_dirty_bg();
    Ok(Some(changed))
}

/// Items whose date taken hasn't been looked for yet (reads only those: db.rs "speed indexes").
pub(crate) const BACKFILL_SQL: &str = "SELECT id, object_id, ext, file_mtime FROM media WHERE taken_at IS NULL ORDER BY id LIMIT 40";

type Undated = (i64, String, String, Option<i64>);

/// Look for the dates of these items. False: the vault was closed or its drive
/// doesn't answer, and the rest is still to do.
fn find_dates(s: &Session, todo: Vec<Undated>) -> bool {
    for (id, obj, ext, _mtime) in todo {
        // While you use the window, wait between items (userbusy.rs).
        crate::userbusy::give_way(&|| s.is_closed());
        if s.is_closed() {
            return false;
        }
        let Ok(start) = start_if_there(s, &obj) else { return false };
        let date = start.and_then(|(head, mut r)| media_date(&ext, &head, Some(&mut r)));
        // (The end of a video is read later than its start.)
        if date.is_none() && (s.is_closed() || !integrity::drive_answers(s)) {
            return false;
        }
        let _ = s.db().prepare_cached("UPDATE media SET taken_at = ? WHERE id = ? AND taken_at IS NULL").and_then(|mut st| {
            st.execute(rusqlite::params![date.unwrap_or(0), id])
        });
        s.mark_dirty_bg();
    }
    true
}

/// Fill in `taken_at` for items that haven't been looked at yet (older
/// vaults, and videos whose header is at the end of the file). Runs in the
/// background while the vault is open.
pub fn backfill(s: Arc<Session>) {
    std::thread::spawn(move || {
        crate::analyse::polite_thread();
        let (mut righted, mut trouble) = (0, false);
        // A few seconds until the next look.
        let rest = || {
            for _ in 0..10 {
                if s.is_closed() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        };
        while !s.is_closed() {
            let todo: Vec<Undated> = {
                let db = s.db();
                let Ok(mut st) = db.prepare_cached(BACKFILL_SQL) else {
                    return;
                };
                st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                    .and_then(|it| it.collect())
                    .unwrap_or_default()
            };
            if todo.is_empty() {
                // Then the dates older builds got wrong (also when an older library was put back meanwhile).
                let step = if trouble { Ok(None) } else { put_right(&s, &local_to_utc, RIGHT_STEP) };
                match step {
                    Ok(Some(n)) => {
                        righted += n;
                        continue;
                    }
                    Ok(None) if righted > 0 => {
                        crate::diaglog::note(&format!("photo dates: {righted} moved from the camera's clock to its time zone"));
                        righted = 0;
                    }
                    Ok(None) => {}
                    Err(x) => {
                        trouble = true;
                        crate::diaglog::note(&format!("photo dates couldn't be put right: {x}"));
                    }
                }
                rest();
                continue;
            }
            if !find_dates(&s, todo) {
                rest(); // (a drive that is away: they are looked at again when it is back)
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiff_with_date(le: bool, tag: u16, date: &str) -> Vec<u8> {
        // Header, IFD0 with one entry pointing to an Exif IFD with the date.
        let w16 = |v: u16| if le { v.to_le_bytes() } else { v.to_be_bytes() };
        let w32 = |v: u32| if le { v.to_le_bytes() } else { v.to_be_bytes() };
        let mut t = Vec::new();
        t.extend_from_slice(if le { b"II" } else { b"MM" });
        t.extend_from_slice(&w16(42));
        t.extend_from_slice(&w32(8));
        // IFD0 at 8: 1 entry (ExifIFD pointer → 26)
        t.extend_from_slice(&w16(1));
        t.extend_from_slice(&w16(0x8769));
        t.extend_from_slice(&w16(4));
        t.extend_from_slice(&w32(1));
        t.extend_from_slice(&w32(26));
        t.extend_from_slice(&w32(0));
        // Exif IFD at 26: 1 entry (date string at 44)
        t.extend_from_slice(&w16(1));
        t.extend_from_slice(&w16(tag));
        t.extend_from_slice(&w16(2));
        t.extend_from_slice(&w32(20));
        t.extend_from_slice(&w32(44));
        t.extend_from_slice(&w32(0));
        t.extend_from_slice(date.as_bytes());
        t.push(0);
        t
    }

    #[test]
    fn exif_dates_in_jpeg_and_webp() {
        let tiff = tiff_with_date(true, 0x9003, "2023:07:14 18:22:05");
        let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        let len = (2 + 6 + tiff.len()) as u16;
        jpg.extend_from_slice(&len.to_be_bytes());
        jpg.extend_from_slice(b"Exif\0\0");
        jpg.extend_from_slice(&tiff);
        jpg.extend_from_slice(&[0xFF, 0xDA, 0, 2]);
        // 2023-07-14T18:22:05Z
        let clock = |t: Option<CameraTime>| t.map(|t| t.clock);
        assert_eq!(clock(image_time(&jpg)), Some(1_689_358_925));
        assert_eq!(clock(tiff_time(&tiff_with_date(false, 0x9004, "2001:02:03 04:05:06"))), Some(981_173_106));
        assert_eq!(tiff_time(&tiff_with_date(true, 0x9003, "0000:00:00 00:00:00")), None);

        let mut webp = b"RIFF\0\0\0\0WEBPEXIF".to_vec();
        webp.extend_from_slice(&(tiff.len() as u32).to_le_bytes());
        webp.extend_from_slice(&tiff);
        assert_eq!(clock(image_time(&webp)), Some(1_689_358_925));
        assert_eq!(image_time(b"GIF89a"), None);

        // HEIC: the same block somewhere after the header (the first "Exif" here is only the item's type).
        let mut heic = b"\0\0\0\x18ftypheic\0\0\0\0mif1heicinfeExif\0\0junk".to_vec();
        heic.extend_from_slice(&[7; 300]);
        assert_eq!(media_date::<std::io::Cursor<&[u8]>>("heic", &heic, None), None);
        heic.extend_from_slice(b"\0\0\0\x06Exif\0\0");
        heic.extend_from_slice(&tiff);
        assert_eq!(clock(camera_time("heic", &heic)), Some(1_689_358_925));
        assert_eq!(media_date::<std::io::Cursor<&[u8]>>("heic", &heic, None), Some(local_to_utc(1_689_358_925)));
        assert_eq!(media_date::<std::io::Cursor<&[u8]>>("heic", b"", None), None);
    }

    /// A photo taken at `date` on the camera's clock, in the zone `offset` if it says one; `tail` makes it different.
    fn photo(date: &str, offset: Option<&str>, tail: &str) -> Vec<u8> {
        let mut t = b"II".to_vec();
        let entry = |t: &mut Vec<u8>, tag: u16, typ: u16, count: u32, val: u32| {
            t.extend_from_slice(&tag.to_le_bytes());
            t.extend_from_slice(&typ.to_le_bytes());
            t.extend_from_slice(&count.to_le_bytes());
            t.extend_from_slice(&val.to_le_bytes());
        };
        t.extend_from_slice(&42u16.to_le_bytes());
        t.extend_from_slice(&8u32.to_le_bytes());
        t.extend_from_slice(&1u16.to_le_bytes());
        entry(&mut t, 0x8769, 4, 1, 26);
        t.extend_from_slice(&0u32.to_le_bytes());
        // The EXIF list at 26: two entries, then the date at 56 and the zone at 76.
        t.extend_from_slice(&2u16.to_le_bytes());
        entry(&mut t, 0x9003, 2, 20, 56);
        entry(&mut t, 0x9011, 2, 7, 76);
        t.extend_from_slice(&0u32.to_le_bytes());
        t.extend_from_slice(date.as_bytes());
        t.push(0);
        t.extend_from_slice(offset.unwrap_or("   :  ").as_bytes());
        t.push(0);
        let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        jpg.extend_from_slice(&((2 + 6 + t.len()) as u16).to_be_bytes());
        jpg.extend_from_slice(b"Exif\0\0");
        jpg.extend_from_slice(&t);
        jpg.extend_from_slice(&[0xFF, 0xDA, 0, 2]);
        jpg.extend_from_slice(tail.as_bytes());
        jpg
    }

    /// 2023-07-14 18:22:05 on the clock.
    const CLOCK: i64 = 1_689_358_925;
    const SHOT: &str = "2023:07:14 18:22:05";
    /// A PC three hours ahead of UTC.
    fn three_ahead(clock: i64) -> i64 {
        clock - 3 * 3600
    }

    #[test]
    fn a_photo_is_in_its_own_time_zone_or_the_pcs() {
        assert_eq!(parse_exif_offset(b"+03:00"), Some(10_800));
        assert_eq!(parse_exif_offset(b"-09:30"), Some(-34_200));
        for bad in ["   :  ", "+3:00", "Z", "+99:00", "+03-00", "++1:00"] {
            assert_eq!(parse_exif_offset(bad.as_bytes()), None, "{bad}");
        }
        let utc = |offset| image_time(&photo(SHOT, offset, "")).unwrap().utc(&three_ahead);
        assert_eq!(utc(None), CLOCK - 10_800);
        assert_eq!(utc(Some("-05:00")), CLOCK + 18_000);
        assert_eq!(utc(Some("+00:00")), CLOCK);
        // Days there and back.
        for day in [-1, 0, 58, 59, 60, 11_016, 11_017, 19_552, 20_514] {
            let (y, m, d) = civil_from_days(day);
            assert_eq!(days_from_civil(y, m, d), day);
        }
        assert_eq!(civil_from_days(CLOCK / 86_400), (2023, 7, 14));
    }

    /// Windows' own rules for the day of the photo: Turkey had summer time until 2016 and is always at +3 since.
    #[cfg(windows)]
    #[test]
    fn windows_knows_the_rules_of_that_day() {
        use windows_sys::Win32::System::Time::{DYNAMIC_TIME_ZONE_INFORMATION, EnumDynamicTimeZoneInformation};
        let mut z: DYNAMIC_TIME_ZONE_INFORMATION = unsafe { std::mem::zeroed() };
        let name: Vec<u16> = "Turkey Standard Time".encode_utf16().collect();
        let mut k = 0;
        loop {
            assert_eq!(unsafe { EnumDynamicTimeZoneInformation(k, &mut z) }, 0, "Windows has no such zone");
            if z.TimeZoneKeyName.starts_with(&name) {
                break;
            }
            k += 1;
        }
        let ahead = |date: &str| {
            let clock = parse_exif_time(date.as_bytes()).unwrap();
            (clock - zone_to_utc(Some(&z), clock).unwrap()) / 3600
        };
        assert_eq!(ahead("2012:01:15 12:00:00"), 2);
        assert_eq!(ahead("2012:07:15 12:00:00"), 3);
        assert_eq!(ahead("2018:01:15 12:00:00"), 3);
        assert_eq!(ahead("2023:07:14 23:30:00"), 3);
    }

    #[test]
    fn dates_of_older_builds_are_put_right_once() {
        use crate::{import, library, organize, session};
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        // As build 118 left them: (name, the file, taken_at, file date).
        let add = |s: &Session, name: &str, bytes: &[u8], taken: i64, mtime: Option<i64>| {
            let id = import::add_bytes(s, None, name, bytes).unwrap();
            s.db().execute("UPDATE media SET taken_at = ?1, file_mtime = ?2 WHERE id = ?3", params![taken, mtime, id]).unwrap();
            id
        };
        let a = add(&s, "a.jpg", &photo(SHOT, None, "a"), CLOCK, Some(500));
        let free = organize::free_copy(&s.db(), &[a], None).unwrap()[0];
        let edited = add(&s, "a (edited).png", b"\x89PNG\r\n\x1a\n no date", CLOCK, Some(500));
        let zoned = add(&s, "b.jpg", &photo(SHOT, Some("+01:00"), "b"), CLOCK, Some(501));
        let gone = add(&s, "c.jpg", &photo(SHOT, None, "c"), CLOCK, Some(502));
        library::trash_items(&s.db(), &[gone]).unwrap();
        let moved = [a, free, edited, gone];
        // Not these: from the phone (no file date), a video, one whose date isn't the photo's own, an unknown one.
        let phone = add(&s, "p.jpg", &photo(SHOT, None, "p"), CLOCK, None);
        let video = add(&s, "v.mp4", b"video", CLOCK, Some(500));
        let other = add(&s, "o.jpg", &photo(SHOT, None, "o"), CLOCK + 7, Some(503));
        let none = add(&s, "n.jpg", b"\xff\xd8\xff\xda", 0, Some(504));
        // Another photo of the very same second, from another day's file.
        let twin = add(&s, "t.jpg", b"\xff\xd8\xff\xda twin", CLOCK, Some(777));
        let all = |s: &Session| -> Vec<(i64, i64)> {
            let db = s.db();
            let mut st = db.prepare("SELECT id, taken_at FROM media ORDER BY id").unwrap();
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap()
        };
        let before = all(&s);
        let want: Vec<(i64, i64)> = before
            .iter()
            .map(|&(id, d)| (id, if moved.contains(&id) { CLOCK - 10_800 } else if id == zoned { CLOCK - 3600 } else { d }))
            .collect();
        assert!([phone, video, other, none, twin].iter().all(|id| want.contains(before.iter().find(|x| x.0 == *id).unwrap())));

        // Two at a time, and cut short after the first two: saved, closed, opened again.
        assert_eq!(put_right(&s, &three_ahead, 2).unwrap(), Some(3));
        s.save().unwrap();
        let path = s.info().path;
        drop(s);
        let s = session::unlock(&path, "long enough pw").unwrap();
        // One added meanwhile isn't looked at: it has its right date already.
        let new = add(&s, "new.jpg", &photo(SHOT, None, "new"), CLOCK, Some(900));
        let finish = |s: &Session| {
            let mut n = 0;
            while let Some(k) = put_right(s, &three_ahead, 2).unwrap() {
                n += k;
            }
            n
        };
        assert_eq!(finish(&s), 2);
        let now = |s: &Session| -> Vec<(i64, i64)> { all(s).into_iter().filter(|x| x.0 != new).collect() };
        assert_eq!(now(&s), want);
        assert_eq!(all(&s).last(), Some(&(new, CLOCK)));
        // Never again, not even when it is looked at from the start.
        assert_eq!(finish(&s), 0);
        s.db().execute("DELETE FROM media WHERE id = ?", [new]).unwrap();
        s.db().execute("DELETE FROM settings WHERE key = ?", [RIGHT]).unwrap();
        assert_eq!(finish(&s), 0);
        assert_eq!(all(&s), want);
        // An older library put back (its old dates, and nothing noted): it gets its turn.
        s.db().execute("DELETE FROM settings WHERE key = ?", [RIGHT]).unwrap();
        for (id, d) in &before {
            s.db().execute("UPDATE media SET taken_at = ?1 WHERE id = ?2", params![d, id]).unwrap();
        }
        assert_eq!(finish(&s), 5);
        assert_eq!(all(&s), want);
        // Closed: nothing is noted as done.
        s.db().execute("DELETE FROM settings WHERE key = ?", [RIGHT]).unwrap();
        s.close();
        assert_eq!(put_right(&s, &three_ahead, 2).unwrap(), None);
        assert!(right_left(&s.db()).unwrap().is_some());
    }

    /// A photo that can't be read is passed over; a drive that is away for a moment isn't taken for that.
    #[test]
    fn a_drive_that_is_away_for_a_moment_costs_no_dates() {
        use crate::{import, session};
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        let ids: Vec<i64> = ["a", "b", "c"].iter().map(|n| import::add_bytes(&s, None, &format!("{n}.jpg"), &photo(SHOT, None, n)).unwrap()).collect();
        s.save().unwrap();
        s.db().execute("UPDATE media SET taken_at = ?1, file_mtime = 500 + id", [CLOCK]).unwrap();
        let dates = || -> Vec<Option<i64>> { ids.iter().map(|id| s.db().query_row("SELECT taken_at FROM media WHERE id = ?", [id], |r| r.get(0)).unwrap()).collect() };
        let object = |id: i64| -> String { s.db().query_row("SELECT object_id FROM media WHERE id = ?", [id], |r| r.get(0)).unwrap() };
        // The second one is damaged for good.
        let (path, off, len) = s.vault().object_location(ObjectKind::Media, &ObjectId::from_hex(&object(ids[1])).unwrap()).unwrap();
        let mut raw = std::fs::read(&path).unwrap();
        raw[(off + len / 2) as usize] ^= 1;
        std::fs::write(&path, raw).unwrap();

        #[cfg(unix)] // Windows doesn't rename a folder with an open file in it
        {
            let root = s.vault().root().to_path_buf();
            let away = t.path().join("unplugged");
            let undated = || ids.iter().map(|&id| (id, object(id), "jpg".to_string(), None)).collect::<Vec<Undated>>();
            std::fs::rename(&root, &away).unwrap();
            assert_eq!(put_right(&s, &three_ahead, 100).unwrap(), None);
            assert_eq!(right_left(&s.db()).unwrap(), Some((0, ids[2])), "nothing is noted as looked at");
            s.db().execute("UPDATE media SET taken_at = NULL", []).unwrap();
            assert!(!find_dates(&s, undated()));
            assert_eq!(dates(), vec![None; 3], "nor as having no date");
            std::fs::rename(&away, &root).unwrap();
            assert!(find_dates(&s, undated()));
            let right = Some(local_to_utc(CLOCK));
            assert_eq!(dates(), vec![right, Some(0), right]);
            s.db().execute("UPDATE media SET taken_at = ?", [CLOCK]).unwrap();
        }
        while put_right(&s, &three_ahead, 100).unwrap().is_some() {}
        let right = Some(CLOCK - 10_800);
        assert_eq!(dates(), vec![right, Some(CLOCK), right]);
        assert_eq!(right_left(&s.db()).unwrap(), None);
    }

    #[test]
    fn mp4_header_found_at_the_end() {
        let bx = |typ: &[u8], body: &[u8]| {
            let mut b = ((body.len() + 8) as u32).to_be_bytes().to_vec();
            b.extend_from_slice(typ);
            b.extend_from_slice(body);
            b
        };
        let created: u32 = (1_689_358_925i64 + 2_082_844_800) as u32;
        let mut mvhd = vec![0, 0, 0, 0];
        mvhd.extend_from_slice(&created.to_be_bytes());
        mvhd.extend_from_slice(&[0; 92]);
        let mut file = bx(b"ftyp", b"isom\0\0\0\0");
        file.extend(bx(b"mdat", &vec![7u8; 100_000]));
        file.extend(bx(b"moov", &bx(b"mvhd", &mvhd)));
        let mut c = std::io::Cursor::new(&file);
        assert_eq!(mp4_date(&mut c), Some(1_689_358_925));
        // Only the start available: not found from the head, found with the full reader.
        let head = &file[..4096];
        assert_eq!(
            media_date::<std::io::Cursor<&Vec<u8>>>("mp4", head, None),
            None
        );
        let mut c = std::io::Cursor::new(&file);
        assert_eq!(media_date("mp4", head, Some(&mut c)), Some(1_689_358_925));
        // Garbage doesn't loop or panic.
        let mut g = std::io::Cursor::new(vec![0u8; 64]);
        assert_eq!(mp4_date(&mut g), None);
    }
}
