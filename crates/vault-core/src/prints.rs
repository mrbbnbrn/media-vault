//! How face fingerprints and the saved look-alike graph are kept in the
//! library (schema v23; see FORMAT.md, "faces" and "face_graph").
//!
//! A fingerprint is 512 (or 128) numbers. Kept as 32-bit floats it takes 2 KB
//! and fills a page of the library on its own; kept as one signed byte per
//! number with one common scale it takes 517 bytes, six to a page. How alike
//! two faces are moves by less than 0.003 then (see the tests), far below
//! what tells people apart. A fingerprint whose numbers don't suit that (a
//! few much bigger than the rest) stays as it was: the form is told by the
//! data itself, so both can always be read.

/// First byte of a packed fingerprint. Then: scale (f32 little-endian), one
/// signed byte per number; number = scale × byte. Its length is never a
/// multiple of four, which a fingerprint of 32-bit floats always is.
const PACKED: u8 = 8;
const PACKED_HEAD: usize = 5;

/// A fingerprint is packed only if what that changes (as a length, next to
/// the fingerprint's own) stays under this. So the likeness of two faces can
/// never move by more than twice this, whatever the numbers look like.
const MOST_CHANGED: f64 = 0.02;

/// A fingerprint as it is stored.
pub fn pack(v: &[f32]) -> Vec<u8> {
    packed(v).unwrap_or_else(|| v.iter().flat_map(|x| x.to_le_bytes()).collect())
}

fn length(v: impl Iterator<Item = f64>) -> f64 {
    v.map(|x| x * x).sum::<f64>().sqrt()
}

fn packed(v: &[f32]) -> Option<Vec<u8>> {
    if v.is_empty() || !v.len().is_multiple_of(4) || !v.iter().all(|x| x.is_finite()) {
        return None;
    }
    let most = v.iter().fold(0.0f32, |m, x| m.max(x.abs()));
    if most <= 0.0 {
        return None;
    }
    let bytes: Vec<i8> = v.iter().map(|x| (x / most * 127.0).round() as i8).collect();
    // The scale that keeps the fingerprint's length (they are compared as arrows of length 1).
    let long = length(v.iter().map(|x| *x as f64));
    let scale = (long / length(bytes.iter().map(|b| *b as f64))) as f32;
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let off = length(v.iter().zip(&bytes).map(|(x, b)| *x as f64 - (scale * *b as f32) as f64));
    if off > MOST_CHANGED * long {
        return None;
    }
    let mut out = Vec::with_capacity(PACKED_HEAD + v.len());
    out.push(PACKED);
    out.extend_from_slice(&scale.to_le_bytes());
    out.extend(bytes.iter().map(|b| *b as u8));
    Some(out)
}

fn is_packed(b: &[u8]) -> bool {
    b.len() > PACKED_HEAD && b.len() % 4 == 1 && b[0] == PACKED
}

/// A stored fingerprint, in either form.
pub fn unpack(b: &[u8]) -> Vec<f32> {
    if is_packed(b) {
        let scale = f32::from_le_bytes([b[1], b[2], b[3], b[4]]);
        return b[PACKED_HEAD..].iter().map(|x| scale * (*x as i8) as f32).collect();
    }
    b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}

/// A fingerprint stored as 32-bit floats in its smaller form (None: it already is, or it stays as it is).
pub fn smaller(b: &[u8]) -> Option<Vec<u8>> {
    if is_packed(b) || b.is_empty() || !b.len().is_multiple_of(4) {
        return None;
    }
    packed(&unpack(b))
}

/// A checksum of a fingerprint's exact bits as it reads back (FNV-1a; the same in every build).
pub fn check(v: &[f32]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for x in v {
        for byte in x.to_bits().to_le_bytes() {
            h ^= byte as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    h
}

// ---- the saved look-alike graph ------------------------------------------------------------

const MAGIC: &[u8; 4] = b"MVFG";
/// Version 1 (up to schema v22) kept how alike each pair is as well; it is
/// worked out from the fingerprints again when the graph is read (quick: only
/// for the pairs listed), which makes the graph about a quarter as big.
const OLD: u8 = 1;
const VERSION: u8 = 2;

/// One face of a saved graph.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedFace {
    pub id: i64,
    /// [`check`] of its fingerprint: a face whose fingerprint changed isn't trusted.
    pub check: u64,
    /// Its closest look-alikes: positions in [`SavedGraph::faces`], ascending.
    pub near: Vec<u32>,
}

/// The table `face_graph`: which faces of one model look alike.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedGraph {
    pub model: i64,
    /// Look-alikes kept per face, how alike they are at least, and numbers per
    /// fingerprint: when the app's differ, the graph is worked out again.
    pub keep: u32,
    pub link: f32,
    pub dim: u32,
    pub faces: Vec<SavedFace>,
}

/// A number in as many bytes as it needs, seven bits each, the lowest first (LEB128).
fn put_number(b: &mut Vec<u8>, mut n: u64) {
    while n >= 0x80 {
        b.push(n as u8 | 0x80);
        n >>= 7;
    }
    b.push(n as u8);
}

impl SavedGraph {
    pub fn to_bytes(&self) -> Vec<u8> {
        let edges: usize = self.faces.iter().map(|f| f.near.len()).sum();
        let mut b = Vec::with_capacity(32 + self.faces.len() * 12 + edges * 2);
        b.extend_from_slice(MAGIC);
        b.push(VERSION);
        b.extend_from_slice(&self.model.to_le_bytes());
        b.extend_from_slice(&self.keep.to_le_bytes());
        b.extend_from_slice(&self.link.to_le_bytes());
        b.extend_from_slice(&self.dim.to_le_bytes());
        b.extend_from_slice(&(self.faces.len() as u32).to_le_bytes());
        for f in &self.faces {
            put_number(&mut b, f.id as u64);
            b.extend_from_slice(&f.check.to_le_bytes());
            put_number(&mut b, f.near.len() as u64);
            // Each as the step from the one before it (from 0 for the first).
            let mut last = 0;
            for &n in &f.near {
                put_number(&mut b, (n - last) as u64);
                last = n;
            }
        }
        b
    }

    /// None if these bytes aren't a whole graph.
    pub fn from_bytes(b: &[u8]) -> Option<SavedGraph> {
        let mut r = Reader { b, at: 0 };
        if r.take(4)? != MAGIC {
            return None;
        }
        let version = r.take(1)?[0];
        if version != OLD && version != VERSION {
            return None;
        }
        let (model, keep, link, dim) = (r.u64()? as i64, r.u32()?, f32::from_bits(r.u32()?), r.u32()?);
        let n = r.u32()?;
        // (A face takes at least ten bytes: no room is made for a number that can't be.)
        if n as usize > b.len() / 10 {
            return None;
        }
        let mut faces = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let id = if version == OLD { r.u64()? } else { r.number()? } as i64;
            let check = r.u64()?;
            let many = if version == OLD { r.u32()? as u64 } else { r.number()? };
            if many > n as u64 {
                return None;
            }
            let mut near = Vec::with_capacity(many as usize);
            let mut last = 0u64;
            for _ in 0..many {
                if version == OLD {
                    near.push(r.u32()?);
                    r.u32()?; // how alike: worked out again
                } else {
                    last = last.checked_add(r.number()?)?;
                    near.push(u32::try_from(last).ok()?);
                }
            }
            near.sort_unstable();
            near.dedup();
            if near.last().is_some_and(|l| *l >= n) {
                return None;
            }
            faces.push(SavedFace { id, check, near });
        }
        (r.at == b.len()).then_some(SavedGraph { model, keep, link, dim, faces })
    }
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.at..self.at.checked_add(n)?)?;
        self.at += n;
        Some(s)
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn number(&mut self) -> Option<u64> {
        let mut n = 0u64;
        for shift in (0..64).step_by(7) {
            let b = self.take(1)?[0];
            n |= ((b & 0x7f) as u64) << shift;
            if b & 0x80 == 0 {
                return Some(n);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Made-up numbers, the same every time, spread like a bell curve.
    struct Dice(u64);
    impl Dice {
        fn next(&mut self) -> f32 {
            let mut sum = 0.0;
            for _ in 0..12 {
                self.0 ^= self.0 << 13;
                self.0 ^= self.0 >> 7;
                self.0 ^= self.0 << 17;
                sum += (self.0 >> 40) as f32 / (1u64 << 24) as f32;
            }
            sum - 6.0
        }
        fn unit(&mut self, n: usize) -> Vec<f32> {
            unit((0..n).map(|_| self.next()).collect())
        }
    }

    fn unit(mut v: Vec<f32>) -> Vec<f32> {
        let l = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        v.iter_mut().for_each(|x| *x /= l);
        v
    }

    fn dot(a: &[f32], b: &[f32]) -> f32 {
        a.iter().zip(b).map(|(x, y)| x * y).sum()
    }

    /// Faces of a few people: the same person 0.3 - 0.95 alike, others around 0.05 (as real ones are).
    fn faces(n: usize, people: usize, dim: usize) -> Vec<Vec<f32>> {
        let mut d = Dice(0x1234_5678_9abc_def1);
        let all = d.unit(dim);
        let who: Vec<Vec<f32>> = (0..people).map(|_| unit(d.unit(dim).iter().zip(&all).map(|(x, a)| x + a * 0.25).collect())).collect();
        (0..n)
            .map(|i| {
                let k = 0.25 + (i % 7) as f32 * 0.17;
                let noise = d.unit(dim);
                unit(who[i % people].iter().zip(&noise).map(|(x, y)| x + k * y).collect())
            })
            .collect()
    }

    /// Every limit the app compares likenesses with (facegraph.rs, faces.rs).
    const LIMITS: [f32; 8] = [0.28, 0.34, 0.4, 0.42, 0.45, 0.5, 0.55, 0.8];

    /// Measured over 18 million pairs (6,000 made-up faces): 0.0027 at most,
    /// 0.0005 as a rule. (Half floats: 0.0001 at most, at twice the size.
    /// The same face in two copies of a picture differs by 0.01 and more.)
    const MOST: f32 = 0.004;

    #[test]
    fn how_alike_faces_are_hardly_moves() {
        let before = faces(360, 24, 512);
        let after: Vec<Vec<f32>> = before.iter().map(|v| unpack(&pack(v))).collect();
        assert!(before.iter().all(|v| pack(v).len() == 517), "all of them pack");
        let (mut most, mut crossed, mut pairs) = (0.0f32, 0, 0);
        for a in 0..before.len() {
            assert!((dot(&after[a], &after[a]) - 1.0).abs() < 1e-5, "still of length 1");
            for b in 0..a {
                let (x, y) = (dot(&before[a], &before[b]), dot(&after[a], &after[b]));
                most = most.max((x - y).abs());
                pairs += 1;
                for l in LIMITS {
                    if (x >= l) != (y >= l) {
                        crossed += 1;
                        assert!((x - l).abs() < MOST, "{x} -> {y} went over {l}");
                    }
                }
            }
        }
        println!("most {most}, {crossed} of {pairs} pairs on the other side of a limit");
        assert!(most < MOST, "{most}");
        assert!(most > 0.0001, "the test measures something");
        assert!(crossed * 1000 < pairs, "{crossed} of {pairs}");
        // The order of a face's look-alikes: only ones that were (nearly) equally alike change places.
        for a in (0..before.len()).step_by(9) {
            let mut order: Vec<(f32, usize)> = (0..before.len()).filter(|b| *b != a).map(|b| (dot(&after[a], &after[b]), b)).collect();
            order.sort_by(|p, q| q.0.total_cmp(&p.0));
            let mut least = f32::MAX;
            for (_, b) in order {
                let s = dot(&before[a], &before[b]);
                assert!(s <= least + 2.0 * MOST, "{s} after {least}");
                least = least.min(s);
            }
        }
    }

    #[test]
    fn the_old_models_distances_hardly_move_either() {
        let before = faces(120, 12, 128);
        let after: Vec<Vec<f32>> = before.iter().map(|v| unpack(&pack(v))).collect();
        let far = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum::<f32>().sqrt();
        for a in 0..before.len() {
            assert_eq!(pack(&before[a]).len(), 133);
            for b in 0..a {
                let (x, y) = (far(&before[a], &before[b]), far(&after[a], &after[b]));
                assert!((x - y).abs() < 0.01, "{x} -> {y}");
            }
        }
    }

    #[test]
    fn a_fingerprint_that_doesnt_suit_it_stays_as_it_is() {
        let mut d = Dice(99);
        let other = d.unit(512);
        // One number far bigger than the rest: the small ones would be lost.
        let mut v = d.unit(512);
        v[7] = 3.0;
        let odd = unit(v);
        let stored = pack(&odd);
        assert_eq!(stored.len(), 2048);
        assert_eq!(unpack(&stored), odd, "bit for bit");
        assert_eq!(smaller(&stored), None);
        assert!(pack(&other).len() < 600);
        for v in [vec![], vec![0.0; 512], vec![f32::NAN; 512], vec![1.0, 2.0, 3.0]] {
            let s = pack(&v);
            assert_eq!(s.len(), v.len() * 4, "kept as floats");
            assert_eq!(unpack(&s).len(), v.len());
        }
        // Whatever the numbers: the likeness never moves by more than twice the allowed change.
        for spike in [0.1f32, 0.2, 0.3, 0.5, 1.0, 2.0] {
            let mut v = d.unit(512);
            v[3] = spike;
            let v = unit(v);
            assert!((dot(&v, &other) - dot(&unpack(&pack(&v)), &other)).abs() <= 2.0 * MOST_CHANGED as f32 + 1e-5);
        }
    }

    #[test]
    fn both_forms_are_told_apart() {
        let v = Dice(5).unit(512);
        let floats: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
        assert_eq!(unpack(&floats), v);
        let small = smaller(&floats).unwrap();
        assert_eq!(small, pack(&v));
        assert_eq!(small.len(), 517);
        assert_eq!(smaller(&small), None, "never twice");
        assert_eq!(smaller(&[]), None);
        assert_eq!(smaller(&[0]), None);
        assert!(unpack(&[0]).is_empty());
        assert_ne!(check(&unpack(&small)), check(&v));
        // Packed floats whose first byte happens to be the mark are still floats.
        let mut first = v.clone();
        first[0] = f32::from_le_bytes([PACKED, 1, 2, 0x3c]);
        let b: Vec<u8> = first.iter().flat_map(|x| x.to_le_bytes()).collect();
        assert_eq!((b[0], unpack(&b)), (PACKED, first));
    }

    fn graph() -> SavedGraph {
        let faces = (0..300u32)
            .map(|i| SavedFace { id: 1000 + i as i64 * 3, check: (i as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15), near: (0..300).filter(|j| *j != i && (i + j) % 5 == 0).collect() })
            .collect();
        SavedGraph { model: 1, keep: 64, link: 0.28, dim: 512, faces }
    }

    /// As builds up to schema v22 wrote it.
    fn old_bytes(g: &SavedGraph) -> Vec<u8> {
        let mut b = b"MVFG\x01".to_vec();
        b.extend_from_slice(&g.model.to_le_bytes());
        b.extend_from_slice(&g.keep.to_le_bytes());
        b.extend_from_slice(&g.link.to_le_bytes());
        b.extend_from_slice(&g.dim.to_le_bytes());
        b.extend_from_slice(&(g.faces.len() as u32).to_le_bytes());
        for f in &g.faces {
            b.extend_from_slice(&f.id.to_le_bytes());
            b.extend_from_slice(&f.check.to_le_bytes());
            b.extend_from_slice(&(f.near.len() as u32).to_le_bytes());
            for n in f.near.iter().rev() {
                b.extend_from_slice(&n.to_le_bytes());
                b.extend_from_slice(&0.5f32.to_le_bytes());
            }
        }
        b
    }

    #[test]
    fn the_graph_reads_back_the_same_from_both_forms() {
        let g = graph();
        let (new, old) = (g.to_bytes(), old_bytes(&g));
        assert_eq!(SavedGraph::from_bytes(&new).unwrap(), g);
        assert_eq!(SavedGraph::from_bytes(&old).unwrap(), g);
        assert!(new.len() * 4 < old.len(), "{} of {}", new.len(), old.len());
        let empty = SavedGraph { faces: vec![], ..g };
        assert_eq!(SavedGraph::from_bytes(&empty.to_bytes()).unwrap(), empty);
    }

    #[test]
    fn a_damaged_graph_is_refused_and_never_a_crash() {
        let whole = graph().to_bytes();
        for cut in [0, 3, 4, 5, 20, 29, 40, whole.len() - 1] {
            assert!(SavedGraph::from_bytes(&whole[..cut]).is_none(), "{cut}");
        }
        let mut more = whole.clone();
        more.push(0);
        assert!(SavedGraph::from_bytes(&more).is_none());
        // A number of faces that can't be.
        let mut many = whole.clone();
        many[25..29].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(SavedGraph::from_bytes(&many).is_none());
        // One byte changed, anywhere: refused, or some other graph; never a panic, never a look-alike that isn't there.
        for i in (0..whole.len()).step_by(11) {
            let mut b = whole.clone();
            b[i] ^= 0xff;
            if let Some(g) = SavedGraph::from_bytes(&b) {
                assert!(g.faces.iter().all(|f| f.near.iter().all(|n| (*n as usize) < g.faces.len())));
            }
        }
    }
}
