//! Saved depth maps and outlines without the air in them. A map is one byte
//! per pixel, smooth, with a few sharp edges: as a greyscale PNG it is the
//! same, byte for byte, at about a third (depth) to a twelfth (outlines) of
//! the size, and reads back in 10 to 20 ms even in a debug build (measured
//! with made-up maps of 518 to 1024 pixels). So that is how derived.rs stores
//! them. Maps saved by builds before this stay readable as they are
//! (they start with their width, which is never the first four bytes of a
//! PNG), and [`start`] stores them again in the small form in quiet moments.

use std::sync::Arc;
use std::time::{Duration, Instant};

use rusqlite::{OptionalExtension, params};
use vault_core::{ObjectId, ObjectKind};
use zeroize::Zeroizing;

use crate::diaglog::{self, mb};
use crate::session::Session;
use crate::util::sql_err as e;
use crate::{Shared, derived, diskspace, storage, userbusy, util};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

/// A map (width u32 LE, height u32 LE, one byte per pixel) in its small form.
/// None when that isn't smaller or, whatever the reason, doesn't read back as
/// exactly the same map: then it is kept as it is.
pub fn pack(map: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    let (w, h) = (side(map, 0)?, side(map, 4)?);
    let px = map.get(8..)?;
    if px.len() as u64 != w as u64 * h as u64 {
        return None;
    }
    let mut out = Zeroizing::new(Vec::with_capacity(px.len() / 3));
    {
        let mut enc = png::Encoder::new(&mut *out, w, h);
        enc.set_color(png::ColorType::Grayscale);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Balanced);
        let mut wr = enc.write_header().ok()?;
        wr.write_image_data(px).ok()?;
        wr.finish().ok()?;
    }
    (out.len() < map.len() && unpack(&out).is_some_and(|back| back[..] == *map)).then_some(out)
}

fn side(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

pub fn is_packed(b: &[u8]) -> bool {
    b.starts_with(PNG)
}

/// The map again from its small form (None: damaged).
pub fn unpack(b: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    let mut r = png::Decoder::new(std::io::Cursor::new(b)).read_info().ok()?;
    let (w, h) = (r.info().width, r.info().height);
    if r.output_color_type() != (png::ColorType::Grayscale, png::BitDepth::Eight) || w > derived::MAX_SIDE || h > derived::MAX_SIDE {
        return None;
    }
    let px = w as usize * h as usize;
    let mut out = Zeroizing::new(vec![0u8; 8 + px]);
    out[..4].copy_from_slice(&w.to_le_bytes());
    out[4..8].copy_from_slice(&h.to_le_bytes());
    if r.output_buffer_size() != Some(px) {
        return None;
    }
    r.next_frame(&mut out[8..]).ok()?;
    Some(out)
}

// ---- maps from before --------------------------------------------------------------------------

/// In the library's settings once every map of it was looked at.
const DONE: &str = "derived:small";
/// Let unlocking and the first grids go first.
const AFTER_UNLOCK: Duration = Duration::from_secs(180);
/// The rest after each map stored again (that takes about as long, on one core).
const REST: Duration = Duration::from_millis(40);
/// The library is saved after this many new bytes. (They are only worth
/// something once it is, and after a crash the packs may not have grown by so
/// much that they look like those of a newer library.)
const SAVE_EVERY: u64 = 96 << 20;
/// Only while the drive has this much room: the old maps' space comes back later.
const ROOM: u64 = 3 << 30;

#[derive(Debug, Default, PartialEq)]
pub struct Repacked {
    /// Maps stored again, what they took and what they take.
    pub maps: u64,
    pub before: u64,
    pub after: u64,
    /// Every map was looked at (else it goes on after the next unlock).
    pub done: bool,
}

/// Once per library, in the background: the maps saved by builds before this
/// in their small form.
pub fn start(inner: Shared, s: Arc<Session>) {
    std::thread::spawn(move || {
        crate::analyse::polite_thread();
        let begin = Instant::now();
        while begin.elapsed() < AFTER_UNLOCK {
            if s.is_closed() {
                return;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        // Without the automatic reclaim the old maps' space wouldn't come back by itself: then nothing is gained.
        if !inner.config.lock().unwrap_or_else(|e| e.into_inner()).auto_reclaim {
            return;
        }
        let t0 = Instant::now();
        match repack(&s, &|| s.is_closed(), &|stored| {
            if stored {
                std::thread::sleep(REST);
            }
            userbusy::give_way(&|| s.is_closed());
        }) {
            Ok(r) if r.maps > 0 => {
                diaglog::note(&format!(
                    "3D data: {} saved maps stored smaller in {} s, {} -> {}{}",
                    r.maps,
                    t0.elapsed().as_secs(),
                    mb(r.before),
                    mb(r.after),
                    if r.done { "" } else { " (the rest another time)" }
                ));
                if !s.is_closed() {
                    storage::reclaim_soon(inner, s.clone(), Duration::from_secs(10));
                }
            }
            Ok(_) => {}
            Err(x) => diaglog::note(&format!("3D data: storing saved maps smaller stopped: {x}")),
        }
    });
}

/// Go through every saved map and store those that aren't small yet again,
/// under the id they have (`Vault::replace_object`). So it can be cut short
/// anywhere: a map is always found, in one form or the other, and nothing
/// has to be put right afterwards. `between` is called after each map (true:
/// it was stored again, false: it is small already).
pub fn repack(s: &Session, stop: &dyn Fn() -> bool, between: &dyn Fn(bool)) -> Result<Repacked, String> {
    let mut out = Repacked::default();
    let setting = || s.db().query_row("SELECT 1 FROM settings WHERE key = ?", [DONE], |_| Ok(())).optional().map_err(e);
    if setting()?.is_some() {
        return Ok(Repacked { done: true, ..out });
    }
    // (With an older library open no space is reclaimed by itself.)
    if s.vault().packs().is_older() {
        return Ok(out);
    }
    type Row = (i64, String, String, String);
    let rows: Vec<Row> = s
        .db()
        .prepare("SELECT media_id, kind, model, object_id FROM derived WHERE kind IN ('depth', 'outline')")
        .map_err(e)?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .map_err(e)?
        .collect::<rusqlite::Result<_>>()
        .map_err(e)?;
    // In the order they are stored: so the packs empty one after another, and reclaiming copies little.
    let mut todo: Vec<((u32, u64), ObjectId, Row)> = {
        let packs = s.vault().packs();
        let place = |row: Row| {
            let id = ObjectId::from_hex(&row.3).ok()?;
            packs.location(&id).map(|l| ((l.pack, l.offset), id, row))
        };
        rows.into_iter().filter_map(place).collect()
    };
    todo.sort_unstable_by_key(|x| x.0);
    let mut unsaved = 0u64;
    for (i, (_, id, (item, kind, model, hex))) in todo.into_iter().enumerate() {
        if stop() || (i % 50 == 0 && !diskspace::has_room(s.vault().root(), 0, ROOM)) {
            return Ok(out);
        }
        // (One that can't be read is left: the viewer makes it again when it is asked for.)
        let Ok(map) = s.vault().read_object(ObjectKind::Thumbnail, &id) else { continue };
        let small = if is_packed(&map) { None } else { pack(&map) };
        if let Some(small) = &small {
            // (At the ordinary priority: the window's thumbnails go into the same pack file, one after another.)
            let fast = crate::analyse::full_speed();
            let r = s.vault().replace_object(ObjectKind::Thumbnail, &id, small);
            drop(fast);
            if let Err(x) = r {
                if !s.vault().packs().contains(&id) {
                    continue; // deleted or made again meanwhile: there is nothing to store
                }
                return Err(x.to_string());
            }
            // (Only what Settings adds up. Nothing shown depends on it.)
            let size = "UPDATE derived SET bytes = ?5 WHERE media_id = ?1 AND kind = ?2 AND model = ?3 AND object_id = ?4";
            util::quietly(&s.db(), |c| c.execute(size, params![item, kind, model, hex, small.len() as i64])).map_err(e)?;
            s.mark_dirty_soft();
            out.maps += 1;
            out.before += map.len() as u64;
            out.after += small.len() as u64;
            unsaved += small.len() as u64;
            if unsaved >= SAVE_EVERY {
                s.save()?;
                unsaved = 0;
            }
        }
        between(small.is_some());
    }
    util::quietly(&s.db(), |c| c.execute("INSERT OR REPLACE INTO settings(key, value) VALUES (?, '1')", [DONE])).map_err(e)?;
    s.mark_dirty_soft();
    out.done = true;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session;

    /// A map like a model makes: slopes, a few things with soft edges, a little noise.
    fn made_up(n: u32, seed: u32, outline: bool) -> Vec<u8> {
        let mut x = seed | 1;
        let mut dice = || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x % 1000) as f32 / 1000.0
        };
        let things: Vec<[f32; 4]> = (0..9).map(|_| [dice(), dice(), 0.04 + dice() * 0.18, dice()]).collect();
        let mut b = n.to_le_bytes().to_vec();
        b.extend_from_slice(&n.to_le_bytes());
        for y in 0..n {
            for x in 0..n {
                let (u, v) = (x as f32 / n as f32, y as f32 / n as f32);
                let mut d = if outline { 0.0 } else { 0.15 + 0.5 * v + 0.05 * (u * 9.0 + seed as f32).sin() };
                for t in &things {
                    let far = ((u - t[0]).powi(2) + (v - t[1]).powi(2)).sqrt();
                    let inside = ((t[2] - far) * n as f32 / 3.0 + 0.5).clamp(0.0, 1.0);
                    d = d * (1.0 - inside) + inside * if outline { 1.0 } else { t[3] + 0.06 * (u * 23.0).cos() };
                }
                let noise = if outline { 0.0 } else { (dice() - 0.5) * 0.004 };
                b.push(((d + noise) * 255.0).round().clamp(0.0, 255.0) as u8);
            }
        }
        b
    }

    #[test]
    fn maps_are_the_same_afterwards_and_much_smaller() {
        let (depth, outline) = (made_up(518, 7, false), made_up(1024, 9, true));
        let (d, o) = (pack(&depth).unwrap(), pack(&outline).unwrap());
        assert!(unpack(&d).unwrap()[..] == depth[..] && unpack(&o).unwrap()[..] == outline[..]);
        println!("depth {} -> {}, outline {} -> {}", depth.len(), d.len(), outline.len(), o.len());
        assert!(d.len() * 2 < depth.len() && o.len() * 8 < outline.len(), "{} {}", d.len(), o.len());
    }

    #[test]
    fn what_doesnt_get_smaller_or_isnt_a_map_stays_as_it_is() {
        let mut tiny = 2u32.to_le_bytes().to_vec();
        tiny.extend_from_slice(&2u32.to_le_bytes());
        tiny.extend_from_slice(&[1, 2, 3, 4]);
        assert!(pack(&tiny).is_none(), "a PNG of four pixels is bigger");
        assert!(pack(&made_up(64, 3, false)[..4000]).is_none(), "cut off");
        assert!(pack(b"").is_none() && pack(b"MVL1").is_none());
        let good = pack(&made_up(200, 3, false)).unwrap();
        assert!(is_packed(&good));
        for cut in [0, 8, 20, 40, good.len() / 2] {
            assert!(unpack(&good[..cut]).is_none(), "{cut}");
        }
        // Another kind of picture, or a silly size, isn't a map.
        let mut colour = Vec::new();
        let mut enc = png::Encoder::new(&mut colour, 2, 1);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&[1, 2, 3, 4, 5, 6]).unwrap();
        assert!(is_packed(&colour) && unpack(&colour).is_none());
        let mut wide = Vec::new();
        let mut enc = png::Encoder::new(&mut wide, 5000, 1);
        enc.set_color(png::ColorType::Grayscale);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&[0; 5000]).unwrap();
        assert!(unpack(&wide).is_none());
    }

    const PW: &str = "long enough pw";

    /// Pictures with their maps stored whole, as builds before this did.
    fn old_maps(s: &Session, n: u32) -> Vec<(i64, &'static str, Vec<u8>)> {
        let mut out = Vec::new();
        for i in 0..n {
            let (oid, _) = s.vault().add_object(ObjectKind::Media, &b"a picture"[..]).unwrap();
            s.db()
                .execute("INSERT INTO media(object_id, kind, original_name, ext, size, sha256, imported_at) VALUES (?, 'image', 'a', 'jpg', 9, 'h', 0)", [oid.to_hex()])
                .unwrap();
            let item = s.db().last_insert_rowid();
            for kind in ["depth", "outline"] {
                let map = made_up(160, i * 2 + 1, kind == "outline");
                let (id, _) = s.vault().add_object(ObjectKind::Thumbnail, &map[..]).unwrap();
                s.db()
                    .execute("INSERT INTO derived VALUES (?1, ?2, 'm', ?3, ?4, ?5, 0)", params![item, kind, id.to_hex(), oid.to_hex(), map.len() as i64])
                    .unwrap();
                out.push((item, kind, map));
            }
        }
        s.mark_dirty();
        s.save().unwrap();
        out
    }

    fn small(s: &Session) -> usize {
        let ids: Vec<String> = s.db().prepare("SELECT object_id FROM derived").unwrap().query_map([], |r| r.get(0)).unwrap().flatten().collect();
        ids.iter().filter(|h| is_packed(&s.vault().read_object(ObjectKind::Thumbnail, &ObjectId::from_hex(h).unwrap()).unwrap())).count()
    }

    fn all_there(s: &Session, maps: &[(i64, &str, Vec<u8>)]) {
        for (item, kind, map) in maps {
            assert!(derived::get(s, *item, kind, "m").unwrap().is_some_and(|b| b[..] == map[..]), "{kind} of {item}");
        }
    }

    #[test]
    fn old_maps_are_read_for_good_and_stored_again_small_wherever_it_is_cut() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", PW, vault_core::KdfParams::TEST_ONLY).unwrap();
        let path = s.info().path;
        let maps = old_maps(&s, 10);
        all_there(&s, &maps);
        assert_eq!(small(&s), 0);

        // Cut after seven, and the app is gone before they were saved: as if nothing had happened.
        let left = std::cell::Cell::new(7);
        let cut = || left.replace(left.get() - 1) == 0;
        let r = repack(&s, &cut, &|_| {}).unwrap();
        assert_eq!((r.maps, r.done), (7, false));
        all_there(&s, &maps);
        assert_eq!(small(&s), 7);
        drop(s);
        let s = Arc::new(session::unlock(&path, PW).unwrap());
        all_there(&s, &maps);
        crate::strays::after_unlock(&s);
        all_there(&s, &maps);
        assert_eq!(small(&s), 0);

        // Cut and saved: it goes on from there next time, and is then never looked at again.
        left.set(7);
        repack(&s, &cut, &|_| {}).unwrap();
        s.save().unwrap();
        drop(s);
        let s = session::unlock(&path, PW).unwrap();
        assert_eq!(small(&s), 7);
        let used = |s: &Session| s.vault().pack_usage().unwrap().iter().map(|u| u.size).sum::<u64>();
        let size = used(&s);
        let r = repack(&s, &|| false, &|_| {}).unwrap();
        assert_eq!((r.maps, r.done, small(&s)), (13, true, 20));
        assert!(r.after * 2 < r.before);
        assert_eq!(repack(&s, &|| false, &|_| {}).unwrap(), Repacked { done: true, ..Default::default() });
        // What Settings adds up is what they take now.
        let st = derived::stats(&s.db()).unwrap();
        let real: usize = maps.iter().map(|m| pack(&m.2).unwrap().len()).sum();
        assert_eq!(st.depth_bytes + st.outline_bytes, real as u64);
        // The old ones' space comes back, and every map is still the same.
        s.save().unwrap();
        storage::reclaim_all_deleted(&s).unwrap();
        assert!(used(&s) * 2 < size, "{size} -> {}", used(&s));
        all_there(&s, &maps);
        drop(s);
        let s = session::unlock(&path, PW).unwrap();
        all_there(&s, &maps);
    }

    #[test]
    fn maps_deleted_or_made_again_meanwhile_are_left_alone() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", PW, vault_core::KdfParams::TEST_ONLY).unwrap();
        let maps = old_maps(&s, 3);
        let first = std::cell::Cell::new(true);
        let new = made_up(120, 77, false);
        repack(&s, &|| false, &|_| {
            if first.replace(false) {
                derived::remove(&s, &[maps[2].0], &[("depth".into(), "m".into())]).unwrap();
                derived::put(&s, maps[4].0, "depth", "m", &new).unwrap();
            }
        })
        .unwrap();
        assert!(derived::get(&s, maps[2].0, "depth", "m").unwrap().is_none(), "stays deleted");
        assert!(derived::get(&s, maps[4].0, "depth", "m").unwrap().unwrap()[..] == new[..]);
        let left = s.vault().list_objects(ObjectKind::Thumbnail).unwrap().len();
        assert_eq!(left, 5, "nothing without a row");
        assert_eq!(small(&s), 5, "a new one is small from the start");
    }

    #[test]
    fn without_room_on_the_drive_it_waits() {
        let _turn = diskspace::TEST_TURN.lock().unwrap_or_else(|e| e.into_inner());
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", PW, vault_core::KdfParams::TEST_ONLY).unwrap();
        old_maps(&s, 2);
        diskspace::set_test_free(t.path(), Some(1 << 30));
        let r = repack(&s, &|| false, &|_| {}).unwrap();
        diskspace::set_test_free(t.path(), None);
        assert_eq!(r, Repacked::default());
    }
}
