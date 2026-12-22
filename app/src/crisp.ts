// Crisp depth edges and Sharper fill for 3D photos (still pictures only), the
// pixel maths (run in lookworker.ts, tested directly; drawn by Depth3D.tsx;
// docs/picture-3d-looks-plan.md, 2026-12-22):
//
// - Crisp edges: the depth model's own map is used without softening. It is
//   made bigger with the picture as a guide: at a depth jump each pixel goes to
//   the near or the far side, whichever its colour belongs to, so the jump lies
//   on the picture's own edge. Behind every near thing the farther surface is
//   carried on underneath it, with its colours filled in, so moving the camera
//   uncovers background there instead of stretching the edge.
// - Sharper fill: a fill model always works on a 512-pixel square. Instead of
//   the whole picture squeezed into one, it gets square cut-outs around what is
//   to be filled, at about the layer's own sharpness, and the rest of the
//   picture's grain is laid over what it painted.

import type { DepthMap } from './api';
import { boxBlur, resample } from './layers';
import { resizeRgba } from './platemath';

const clamp = (v: number, lo: number, hi: number) => (v < lo ? lo : v > hi ? hi : v);

/** The longest side of a crisp depth map (small pictures too: their edges would be stairs). */
export const CRISP_MAX = 1200;
/** A depth step this big (of 255) between neighbours is an edge: what is behind it gets uncovered. */
export const JUMP = 16;
/** How far under a near thing the background is carried on (share of the short side): further than the camera goes. */
export const BEHIND_REACH = 0.12;

/** The size a crisp depth map is made at. */
export function crispSize(w: number, h: number): { w: number; h: number } {
  const k = CRISP_MAX / Math.max(w, h, 1);
  return { w: Math.max(1, Math.round(w * k)), h: Math.max(1, Math.round(h * k)) };
}

/** The unsoftened depth map at the picture's size (`rgba`, w × h), its jumps on the picture's own edges. */
export function crispDepth(depth: DepthMap, rgba: ArrayLike<number>, w: number, h: number): DepthMap {
  const { w: dw, h: dh, data: D } = depth;
  const out = new Uint8Array(w * h);
  const smooth = resample(D, dw, dh, w, h);
  if (dw < 8 || dh < 8) {
    for (let i = 0; i < out.length; i++) out[i] = Math.round(smooth[i]);
    return { w, h, data: out };
  }
  // The picture's colours at the depth map's size.
  const small = resizeRgba(rgba, w, h, dw, dh);
  const R = 3;
  // Where the map jumps from one pixel to the next (a slope never does). Its edge can lie a pixel beside the
  // picture's, so the pixels right at a jump say nothing sure about which colour is on which side.
  const pure = new Uint8Array(dw * dh);
  const range = (x: number, y: number, r: number, f: (lo: number, hi: number, jump: boolean) => void) => {
    let a = 255;
    let b = 0;
    let jump = false;
    for (let j = Math.max(0, y - r); j <= Math.min(dh - 1, y + r); j++)
      for (let i = Math.max(0, x - r); i <= Math.min(dw - 1, x + r); i++) {
        const v = D[j * dw + i];
        if (v < a) a = v;
        if (v > b) b = v;
        if (!pure[j * dw + i]) jump = true;
      }
    f(a, b, jump);
  };
  for (let y = 0; y < dh; y++) for (let x = 0; x < dw; x++) range(x, y, 1, (a, b) => (pure[y * dw + x] = b - a < JUMP ? 1 : 0));
  // The nearest and farthest depth around each of the map's pixels near a jump.
  const lo = new Uint8Array(dw * dh);
  const hi = new Uint8Array(dw * dh);
  for (let y = 0; y < dh; y++)
    for (let x = 0; x < dw; x++)
      range(x, y, R - 1, (a, b, jump) => {
        if (!jump) return;
        lo[y * dw + x] = a;
        hi[y * dw + x] = b;
      });
  // Near an edge (1): how sure it is that a pixel is on the near side (above 0) or the far one, and the depth of each side.
  const side = new Uint8Array(w * h);
  const sure = new Float32Array(w * h);
  const nearZ = new Uint8Array(w * h);
  const farZ = new Uint8Array(w * h);
  for (let y = 0; y < h; y++) {
    const fy = clamp(((y + 0.5) * dh) / h - 0.5, 0, dh - 1);
    const cy = Math.round(fy);
    for (let x = 0; x < w; x++) {
      const fx = clamp(((x + 0.5) * dw) / w - 0.5, 0, dw - 1);
      const c = cy * dw + Math.round(fx);
      const i = y * w + x;
      const a = lo[c];
      const b = hi[c];
      if (b - a < JUMP) {
        out[i] = Math.round(smooth[i]);
        continue;
      }
      const mid = (a + b) / 2;
      const cx = Math.round(fx);
      const o = i * 4;
      let nS = 1e-6;
      let fS = 1e-6;
      let nP = 1e-6;
      let fP = 1e-6;
      let nW = 1e-6;
      let fW = 1e-6;
      let nZ = 0;
      let fZ = 0;
      for (let jj = Math.max(0, cy - R); jj <= Math.min(dh - 1, cy + R); jj++)
        for (let ii = Math.max(0, cx - R); ii <= Math.min(dw - 1, cx + R); ii++) {
          const k = jj * dw + ii;
          const v = D[k];
          const near = v > mid;
          const s = Math.exp(-((ii - fx) * (ii - fx) + (jj - fy) * (jj - fy)) / 3);
          const dr = small[k * 4] - rgba[o];
          const dg = small[k * 4 + 1] - rgba[o + 1];
          const db = small[k * 4 + 2] - rgba[o + 2];
          const col = pure[k] ? s * Math.exp(-(dr * dr + dg * dg + db * db) / 1800) : 0;
          if (near) {
            nS += s;
            nZ += s * v;
            nW += col;
            nP += pure[k] ? s : 0;
          } else {
            fS += s;
            fZ += s * v;
            fW += col;
            fP += pure[k] ? s : 0;
          }
        }
      nearZ[i] = nS > 1e-3 ? Math.round(nZ / nS) : b;
      farZ[i] = fS > 1e-3 ? Math.round(fZ / fS) : a;
      // The colour decides, but only close to the map's own edge (its place is right to about a pixel).
      const p = clamp((smooth[i] - a) / (b - a), 0, 1);
      const colour = nP > 1e-3 && fP > 1e-3 ? clamp(Math.log((nW / nP + 0.01) / (fW / fP + 0.01)), -4, 4) : 0;
      side[i] = 1;
      sure[i] = colour + (p - 0.5) * 5;
    }
  }
  // The line between the two is smoothed (pixel by pixel it would be frayed): a few averages, near edges only.
  let S = sure;
  const r = Math.max(1, Math.round(Math.max(w, h) / 500));
  for (let pass = 0; pass < 4; pass++) {
    const T = new Float32Array(w * h);
    const step = pass % 2 ? w : 1;
    for (let y = 0; y < h; y++)
      for (let x = 0; x < w; x++) {
        const i = y * w + x;
        if (!side[i]) continue;
        const at = pass % 2 ? y : x;
        const end = pass % 2 ? h : w;
        let v = 0;
        let n = 0;
        for (let d = Math.max(-r, -at); d <= Math.min(r, end - 1 - at); d++) {
          const q = i + d * step;
          if (!side[q]) continue;
          v += S[q];
          n++;
        }
        T[i] = v / n;
      }
    S = T;
  }
  for (let i = 0; i < out.length; i++) if (side[i]) out[i] = S[i] > 0 ? nearZ[i] : farZ[i];
  // Where three surfaces meet, a few pixels end up at the wrong one: pits and dots a few pixels wide go.
  const pit = Math.max(1, Math.round(Math.max(w, h) / 500));
  const clean = most(least(most(out, w, h, pit), w, h, pit + 1), w, h, 1);
  for (let i = 0; i < out.length; i++) if (side[i] && Math.abs(clean[i] - out[i]) > JUMP) out[i] = clean[i];
  return { w, h, data: growNear(out, w, h, Math.max(1, Math.round(Math.min(w, h) / 450))) };
}

/** The nearest (or farthest: `sign` -1) depth within `r` pixels each way. */
function within(D: Uint8Array, w: number, h: number, r: number, sign: 1 | -1): Uint8Array {
  if (r <= 0) return D;
  let a = D;
  for (const [step, len] of [[1, w], [w, h]] as const) {
    const b = new Uint8Array(a.length);
    for (let i = 0; i < a.length; i++) {
      const at = step === 1 ? i % w : (i - (i % w)) / w;
      let m = a[i];
      for (let d = -Math.min(r, at); d <= Math.min(r, len - 1 - at); d++) {
        const v = a[i + d * step];
        if ((v - m) * sign > 0) m = v;
      }
      b[i] = m;
    }
    a = b;
  }
  return a;
}
const most = (D: Uint8Array, w: number, h: number, r: number) => within(D, w, h, r, 1);
const least = (D: Uint8Array, w: number, h: number, r: number) => within(D, w, h, r, -1);

/**
 * Near things a few pixels bigger, at jumps only: their blurred rim belongs to them (left on the far side
 * it would stay behind as a faint outline when they move).
 */
function growNear(D: Uint8Array, w: number, h: number, r: number): Uint8Array {
  let a = D;
  for (let pass = 0; pass < r; pass++) {
    const b = a.slice();
    for (let y = 0; y < h; y++)
      for (let x = 0; x < w; x++) {
        const i = y * w + x;
        let m = a[i];
        if (x > 0 && a[i - 1] > m) m = a[i - 1];
        if (x < w - 1 && a[i + 1] > m) m = a[i + 1];
        if (y > 0 && a[i - w] > m) m = a[i - w];
        if (y < h - 1 && a[i + w] > m) m = a[i + w];
        if (m - a[i] > JUMP) b[i] = m;
      }
    a = b;
  }
  return a;
}

/** What is carried on behind near things: where (1), and how far away it is there (else the map's own depth). */
export interface Behind {
  w: number;
  h: number;
  zone: Uint8Array;
  depth: Uint8Array;
  /** The near things themselves, further in than the zone (1): nothing of them may be used for filling. */
  cover: Uint8Array;
  /** For each of those: the pixel at the edge it was reached from (its far side is what goes on behind). */
  from: Int32Array;
}

/** From every depth jump, `reach` pixels in under the near side, the far side's depth is carried on. */
export function planBehind(map: DepthMap, reach: number): Behind {
  const { w, h, data: D } = map;
  const n = w * h;
  const zone = new Uint8Array(n);
  const cover = new Uint8Array(n);
  const from = new Int32Array(n).fill(-1);
  const F = new Float32Array(n);
  const dist = new Uint16Array(n);
  let list: number[] = [];
  const around = (i: number, f: (q: number) => void) => {
    const x = i % w;
    if (x > 0) f(i - 1);
    if (x < w - 1) f(i + 1);
    if (i >= w) f(i - w);
    if (i < n - w) f(i + w);
  };
  for (let i = 0; i < n; i++) {
    let far = 255;
    around(i, (q) => {
      if (D[q] < far) far = D[q];
    });
    if (D[i] - far > JUMP) {
      zone[i] = 1;
      F[i] = far;
      from[i] = i;
      list.push(i);
    }
  }
  // On from the zone, only to know what belongs to the near thing.
  const deep = reach * 4;
  for (let d = 1; list.length && d <= deep; d++) {
    const next: number[] = [];
    for (const i of list)
      around(i, (q) => {
        if (D[q] <= F[i] + JUMP / 2) return;
        if (!zone[q] && !cover[q]) {
          if (d <= reach) zone[q] = 1;
          else cover[q] = 1;
          F[q] = F[i];
          from[q] = from[i];
          dist[q] = d;
          next.push(q);
        } else if (dist[q] === d && F[i] < F[q]) {
          // Two edges meet: the farther one goes on behind.
          F[q] = F[i];
          from[q] = from[i];
        }
      });
    list = next;
  }
  // The carried-on depth is smoothed inside the zone (each edge pixel had its own).
  let any = false;
  for (let i = 0; i < n && !any; i++) any = !!zone[i];
  let G: Float32Array = F;
  if (any)
    for (let pass = 0; pass < 6; pass++) {
      const H = G.slice();
      for (let i = 0; i < n; i++) {
        if (!zone[i]) continue;
        let s = G[i] * 2;
        let c = 2;
        around(i, (q) => {
          if (zone[q]) {
            s += G[q];
            c++;
          }
        });
        H[i] = s / c;
      }
      G = H;
    }
  const depth = new Uint8Array(n);
  for (let i = 0; i < n; i++) depth[i] = zone[i] ? Math.round(clamp(G[i], 0, 255)) : D[i];
  for (let i = 0; i < n; i++) if (zone[i]) cover[i] = 1;
  return { w, h, zone, depth, cover, from };
}

/** What a fill paints for it (0–1, w × h): the zone and a little of the far side, which holds the near thing's blurred rim. */
export function behindHole(b: Behind, w: number, h: number): Float32Array {
  return grownTo(b.zone, b.w, b.h, w, h);
}

/** How far beside an edge a near thing's blurred rim reaches. */
const rimOf = (w: number, h: number) => Math.max(2, Math.round(Math.min(w, h) / 140));

/** A mask grown a little, at another size. */
function grownTo(m: Uint8Array, mw: number, mh: number, w: number, h: number): Float32Array {
  const grown = new Float32Array(mw * mh);
  const G = rimOf(mw, mh);
  for (let y = 0; y < mh; y++)
    for (let x = 0; x < mw; x++) {
      if (!m[y * mw + x]) continue;
      for (let j = Math.max(0, y - G); j <= Math.min(mh - 1, y + G); j++)
        for (let i = Math.max(0, x - G); i <= Math.min(mw - 1, x + G); i++) grown[j * mw + i] = 1;
    }
  return mw === w && mh === h ? grown : resample(grown, mw, mh, w, h);
}

/**
 * The picture (RGBA, w × h) with every near thing painted over by what lies right beside it: the far side of its
 * edge, mirrored underneath. A fill model is shown this (beside a face it would paint more face), and Simple is
 * this. Each edge brings its own far side, so a thing before a thing before a wall gets the right one.
 */
export function withoutNear(orig: ArrayLike<number>, w: number, h: number, b: Behind, map: DepthMap): Uint8ClampedArray {
  const { w: W, h: H, cover, from } = b;
  const D = map.data;
  const n = W * H;
  const px = resizeRgba(orig, w, h, W, H);
  const G = rimOf(W, H);
  /** The colour of the far side, `away` pixels out from the edge pixel `e` (never the blurred rim right at it). */
  const out = new Float32Array(n * 3);
  const done = new Uint8Array(n);
  const dirX = new Int8Array(n);
  const dirY = new Int8Array(n);
  const level = new Uint8Array(n);
  const edges: number[] = [];
  for (let i = 0; i < n; i++) {
    if (from[i] !== i) continue;
    edges.push(i);
    // Which way its far side lies: the mean of the pixels near by that are as far away as the one right beside it.
    const x = i % W;
    const y = (i - x) / W;
    let sx = 0;
    let sy = 0;
    let far = 255;
    if (x > 0) far = Math.min(far, D[i - 1]);
    if (x < W - 1) far = Math.min(far, D[i + 1]);
    if (y > 0) far = Math.min(far, D[i - W]);
    if (y < H - 1) far = Math.min(far, D[i + W]);
    for (let dy = -2; dy <= 2; dy++)
      for (let dx = -2; dx <= 2; dx++) {
        const X = x + dx;
        const Y = y + dy;
        if (X < 0 || Y < 0 || X >= W || Y >= H) continue;
        if (Math.abs(D[Y * W + X] - far) <= JUMP) {
          sx += dx;
          sy += dy;
        }
      }
    const l = Math.hypot(sx, sy) || 1;
    dirX[i] = Math.round((sx / l) * 100);
    dirY[i] = Math.round((sy / l) * 100);
    level[i] = far;
  }
  // Neighbouring edge pixels look the same way (each on its own sees only stairs: rings in what is mirrored).
  const smoothX = new Int8Array(n);
  const smoothY = new Int8Array(n);
  for (const e of edges) {
    const x = e % W;
    const y = (e - x) / W;
    let sx = 0;
    let sy = 0;
    for (let dy = -5; dy <= 5; dy++)
      for (let dx = -5; dx <= 5; dx++) {
        const X = x + dx;
        const Y = y + dy;
        if (X < 0 || Y < 0 || X >= W || Y >= H || Math.abs(level[Y * W + X] - level[e]) > JUMP) continue;
        sx += dirX[Y * W + X];
        sy += dirY[Y * W + X];
      }
    const l = Math.hypot(sx, sy) || 1;
    smoothX[e] = Math.round((sx / l) * 100);
    smoothY[e] = Math.round((sy / l) * 100);
  }
  const take = (e: number, away: number, o: number) => {
    const ex = e % W;
    const ey = (e - ex) / W;
    // As far out as the far side goes on (another near thing in the way: nearer to the edge again).
    for (let a = away; ; a = a > 4 ? a * 0.6 : 0) {
      const d = G + 1 + a;
      const X = Math.round(clamp(ex + (smoothX[e] / 100) * d, 0, W - 1));
      const Y = Math.round(clamp(ey + (smoothY[e] / 100) * d, 0, H - 1));
      const q = Y * W + X;
      if (a > 0 && Math.abs(D[q] - level[e]) > JUMP * 1.5) continue;
      for (let c = 0; c < 3; c++) out[o * 3 + c] = px[q * 4 + c];
      return;
    }
  };
  for (let i = 0; i < n; i++) {
    if (!cover[i]) continue;
    const e = from[i];
    take(e, Math.hypot((i % W) - (e % W), Math.floor(i / W) - Math.floor(e / W)), i);
    done[i] = 1;
  }
  // The blurred rim just outside the near things too.
  for (const e of edges) {
    const ex = e % W;
    const ey = (e - ex) / W;
    for (let dy = -G; dy <= G; dy++)
      for (let dx = -G; dx <= G; dx++) {
        const X = ex + dx;
        const Y = ey + dy;
        if (X < 0 || Y < 0 || X >= W || Y >= H) continue;
        const q = Y * W + X;
        if (done[q] || Math.abs(D[q] - level[e]) > JUMP * 1.5) continue;
        take(e, 0, q);
        done[q] = 1;
      }
  }
  // Softened: neighbours came from different places.
  let A = out;
  const R = 3;
  for (let pass = 0; pass < 6; pass++) {
    const B = A.slice();
    const step = pass % 2 ? W : 1;
    for (let i = 0; i < n; i++) {
      if (!done[i]) continue;
      const at = pass % 2 ? Math.floor(i / W) : i % W;
      const end = pass % 2 ? H : W;
      let k = 0;
      let r = 0;
      let g = 0;
      let bl = 0;
      for (let d = -Math.min(R, at); d <= Math.min(R, end - 1 - at); d++) {
        const q = i + d * step;
        if (!done[q]) continue;
        r += A[q * 3];
        g += A[q * 3 + 1];
        bl += A[q * 3 + 2];
        k++;
      }
      B[i * 3] = r / k;
      B[i * 3 + 1] = g / k;
      B[i * 3 + 2] = bl / k;
    }
    A = B;
  }
  const mixed = new Uint8ClampedArray(n * 4);
  const where = new Float32Array(n);
  for (let i = 0; i < n; i++) {
    where[i] = done[i];
    for (let c = 0; c < 3; c++) mixed[i * 4 + c] = done[i] ? A[i * 3 + c] : px[i * 4 + c];
    mixed[i * 4 + 3] = 255;
  }
  const big = resizeRgba(mixed, W, H, w, h);
  const k = resample(where, W, H, w, h);
  const res = new Uint8ClampedArray(w * h * 4);
  for (let i = 0; i < w * h; i++) {
    for (let c = 0; c < 3; c++) res[i * 4 + c] = orig[i * 4 + c] + (big[i * 4 + c] - orig[i * 4 + c]) * k[i];
    res[i * 4 + 3] = 255;
  }
  return res;
}

/** `fill` where its broad colours are the base's, else the base (RGBA, w × h). */
function agreed(base: ArrayLike<number>, fill: ArrayLike<number>, w: number, h: number): Uint8ClampedArray {
  const k = Math.min(1, 240 / Math.max(w, h));
  const sw = Math.max(1, Math.round(w * k));
  const sh = Math.max(1, Math.round(h * k));
  const a = resizeRgba(base, w, h, sw, sh);
  const b = resizeRgba(fill, w, h, sw, sh);
  const off = new Float32Array(sw * sh);
  for (let c = 0; c < 3; c++) {
    const d = new Float32Array(sw * sh);
    for (let i = 0; i < d.length; i++) d[i] = b[i * 4 + c] - a[i * 4 + c];
    const m = boxBlur(d, sw, sh, 2);
    for (let i = 0; i < off.length; i++) off[i] += m[i] * m[i];
  }
  for (let i = 0; i < off.length; i++) off[i] = clamp(1 - (Math.sqrt(off[i]) - 22) / 30, 0, 1);
  const t = resample(off, sw, sh, w, h);
  const out = new Uint8ClampedArray(w * h * 4);
  for (let i = 0; i < w * h; i++) {
    for (let c = 0; c < 3; c++) out[i * 4 + c] = base[i * 4 + c] + (fill[i * 4 + c] - base[i * 4 + c]) * t[i];
    out[i * 4 + 3] = 255;
  }
  return out;
}

/**
 * The surface behind (RGBA, w × h): its colours, alpha = its depth. `base`: `withoutNear`. `fill` (w × h): what a
 * model painted over it, taken where its colours are about the base's (its texture is better); where they aren't it
 * painted something else there (between many things it takes them all away), so the base stays.
 */
export function composeBehind(orig: ArrayLike<number>, w: number, h: number, b: Behind, hole: Float32Array, base: ArrayLike<number>, fill: ArrayLike<number> | null): Uint8Array {
  const F: ArrayLike<number> = fill ? agreed(base, fill, w, h) : base;
  const d = b.w === w && b.h === h ? b.depth : resample(b.depth, b.w, b.h, w, h);
  const out = new Uint8Array(w * h * 4);
  for (let i = 0; i < w * h; i++) {
    const o = i * 4;
    const a = hole[i];
    for (let c = 0; c < 3; c++) out[o + c] = Math.round(orig[o + c] + (F[o + c] - orig[o + c]) * a);
    out[o + 3] = Math.round(d[i]);
  }
  return out;
}

// ---- Sharper fill --------------------------------------------------------------------------------

export interface Crop {
  x: number;
  y: number;
  w: number;
  h: number;
}
/** At most this many pieces per picture (each is one run of the fill model). */
export const CROPS_MAX = 12;
/** Pieces aren't made smaller than this: the model's own size, so nothing is lost. */
const CROP_MIN = 512;

/** The cut-outs to fill one by one, so that everything in `hole` (> 0.02) is in one, with known picture around it. */
export function fillCrops(hole: Float32Array, w: number, h: number): Crop[] {
  // How much of any rectangle is hole, at once (a summed table).
  const S = new Float64Array((w + 1) * (h + 1));
  for (let y = 0; y < h; y++) {
    let row = 0;
    for (let x = 0; x < w; x++) {
      if (hole[y * w + x] > 0.02) row++;
      S[(y + 1) * (w + 1) + x + 1] = S[y * (w + 1) + x + 1] + row;
    }
  }
  const count = (c: Crop) => S[(c.y + c.h) * (w + 1) + c.x + c.w] - S[c.y * (w + 1) + c.x + c.w] - S[(c.y + c.h) * (w + 1) + c.x] + S[c.y * (w + 1) + c.x];
  if (!count({ x: 0, y: 0, w, h })) return [];
  /** The box of the hole inside `c`. */
  const box = (c: Crop): Crop => {
    let x0 = c.x;
    let x1 = c.x + c.w;
    let y0 = c.y;
    let y1 = c.y + c.h;
    while (x0 < x1 && !count({ x: x0, y: y0, w: 1, h: y1 - y0 })) x0++;
    while (x1 > x0 && !count({ x: x1 - 1, y: y0, w: 1, h: y1 - y0 })) x1--;
    while (y0 < y1 && !count({ x: x0, y: y0, w: x1 - x0, h: 1 })) y0++;
    while (y1 > y0 && !count({ x: x0, y: y1 - 1, w: x1 - x0, h: 1 })) y1--;
    return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
  };
  /** A square around `b` with `more` times its size, inside the picture. */
  const around = (b: Crop, least: number, more: number): Crop => {
    const s = Math.max(least, Math.ceil(Math.max(b.w, b.h) * more));
    const cw = Math.min(w, s);
    const ch = Math.min(h, s);
    return { x: Math.round(clamp(b.x + b.w / 2 - cw / 2, 0, w - cw)), y: Math.round(clamp(b.y + b.h / 2 - ch / 2, 0, h - ch)), w: cw, h: ch };
  };
  /** Enough of the picture itself is in it (nearly all hole: the model would only guess). */
  const sees = (c: Crop) => count(c) < 0.4 * c.w * c.h;
  /** The part in one piece, or in halves (and those in halves…) when every piece still sees enough. */
  const solve = (part: Crop, least: number, top: boolean): Crop[] => {
    const one = around(part, least, top ? 1.6 : 1.25);
    if (Math.max(one.w, one.h) <= least) return [one];
    const wide = part.w >= part.h;
    const cut = Math.ceil((wide ? part.w : part.h) / 2);
    const halves: Crop[] = wide
      ? [{ ...part, w: cut }, { ...part, x: part.x + cut, w: part.w - cut }]
      : [{ ...part, h: cut }, { ...part, y: part.y + cut, h: part.h - cut }];
    const pieces = halves.filter((p) => p.w > 0 && p.h > 0 && count(p)).flatMap((p) => solve(box(p), least, false));
    const biggest = Math.max(...pieces.map((c) => c.w * c.h));
    return pieces.every(sees) && biggest < 0.75 * one.w * one.h ? pieces : [one];
  };
  const whole = box({ x: 0, y: 0, w, h });
  // Bigger pieces when there would be too many.
  for (let least = CROP_MIN; ; least *= 1.3) {
    const got = solve(whole, Math.round(least), true);
    if (got.length <= CROPS_MAX || least > Math.max(w, h)) return got.slice(0, CROPS_MAX);
  }
}

/** One cut-out for the model: its square picture and its hole (0 / 255). */
export function cropInput(orig: ArrayLike<number>, w: number, hole: Float32Array, c: Crop, side: number): { rgba: Uint8Array; hole: Uint8Array } {
  const px = new Uint8ClampedArray(c.w * c.h * 4);
  const hp = new Float32Array(c.w * c.h);
  for (let y = 0; y < c.h; y++)
    for (let x = 0; x < c.w; x++) {
      const s = (y + c.y) * w + x + c.x;
      const o = y * c.w + x;
      hp[o] = hole[s] > 0.02 ? 1 : 0;
      for (let k = 0; k < 4; k++) px[o * 4 + k] = orig[s * 4 + k];
    }
  const rh = resample(hp, c.w, c.h, side, side);
  const mask = new Uint8Array(side * side);
  for (let i = 0; i < mask.length; i++) mask[i] = rh[i] > 0.02 ? 255 : 0;
  const r = resizeRgba(px, c.w, c.h, side, side);
  return { rgba: new Uint8Array(r.buffer, r.byteOffset, r.byteLength), hole: mask };
}

/**
 * What the model must not see (w × h, 0 or 1): the hole and its surroundings, `r` pixels each way. Close up it notices the
 * blurred rim and the stray hairs of what was cut out, and paints more of them.
 */
export function hidden(hole: Float32Array, w: number, h: number, r: number): Float32Array {
  let a = hole;
  for (const [step, len] of [[1, w], [w, h]] as const) {
    const b = new Float32Array(a.length);
    for (let l = 0; l < a.length / len; l++) {
      const start = step === 1 ? l * w : l;
      let last = -Infinity;
      for (let k = 0; k < len; k++) {
        if (a[start + k * step] > 0.02) last = k;
        if (k - last <= r) b[start + k * step] = 1;
      }
      last = Infinity;
      for (let k = len - 1; k >= 0; k--) {
        if (a[start + k * step] > 0.02) last = k;
        if (last - k <= r) b[start + k * step] = 1;
      }
    }
    a = b;
  }
  return a;
}

/** The painted cut-outs put back together (RGBA, w × h; outside the hole: the picture), with the picture's own grain. */
export function joinCrops(orig: ArrayLike<number>, w: number, h: number, hole: Float32Array, done: { crop: Crop; data: ArrayLike<number>; w: number; h: number }[]): Uint8ClampedArray {
  const n = w * h;
  const sum = new Float32Array(n * 3);
  const weight = new Float32Array(n);
  for (const d of done) {
    const c = d.crop;
    const big = resizeRgba(d.data, d.w, d.h, c.w, c.h);
    // Each fades out towards its own sides (not where the picture ends), so two that overlap blend.
    const rim = Math.max(8, Math.min(c.w, c.h) * 0.12);
    for (let y = 0; y < c.h; y++) {
      const wy = Math.min(c.y === 0 ? 1 : (y + 1) / rim, c.y + c.h === h ? 1 : (c.h - y) / rim, 1);
      for (let x = 0; x < c.w; x++) {
        const i = (y + c.y) * w + x + c.x;
        if (!(hole[i] > 0)) continue;
        const k = Math.max(1e-3, wy * Math.min(c.x === 0 ? 1 : (x + 1) / rim, c.x + c.w === w ? 1 : (c.w - x) / rim, 1));
        const o = (y * c.w + x) * 4;
        sum[i * 3] += big[o] * k;
        sum[i * 3 + 1] += big[o + 1] * k;
        sum[i * 3 + 2] += big[o + 2] * k;
        weight[i] += k;
      }
    }
  }
  const grain = grainOf(orig, w, h, hole);
  const out = new Uint8ClampedArray(n * 4);
  let seed = 12345;
  for (let i = 0; i < n; i++) {
    const o = i * 4;
    out[o + 3] = 255;
    if (!weight[i]) {
      out[o] = orig[o];
      out[o + 1] = orig[o + 1];
      out[o + 2] = orig[o + 2];
      continue;
    }
    seed = (Math.imul(seed, 1664525) + 1013904223) | 0;
    const g = ((seed >>> 8) / 0xffffff - 0.5) * 3.4 * grain;
    for (let c = 0; c < 3; c++) out[o + c] = sum[i * 3 + c] / weight[i] + g;
  }
  return out;
}

/** The fine grain of the picture outside the hole (typical difference from its neighbours, 0–6): a smooth fill in a grainy photo stands out. */
export function grainOf(rgba: ArrayLike<number>, w: number, h: number, hole: Float32Array): number {
  const hist = new Uint32Array(64);
  let n = 0;
  for (let y = 1; y < h - 1; y += 3)
    for (let x = 1; x < w - 1; x += 3) {
      const i = y * w + x;
      if (hole[i] > 0) continue;
      const g = (k: number) => rgba[k * 4 + 1];
      // (Slopes cancel out; only what changes from pixel to pixel is left.)
      const v = Math.abs(g(i) - (g(i - 1) + g(i + 1) + g(i - w) + g(i + w)) / 4);
      hist[Math.min(63, Math.round(v * 4))]++;
      n++;
    }
  if (n < 50) return 0;
  // The calmer part of the picture tells the grain; the busy part is real detail.
  let acc = 0;
  for (let v = 0; v < 64; v++) {
    acc += hist[v];
    if (acc >= n * 0.4) return Math.min(6, (v / 4) * 1.6);
  }
  return 0;
}

