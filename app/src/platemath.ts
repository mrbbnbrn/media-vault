// The 3D picture layers' pixel maths (run in layerworker.ts, tested directly):
// - the background plate: the picture with the subject filled in (Simple:
//   pushed and pulled in from the surroundings on a small copy; or a fill
//   model's result), with the depth filled the same way (a little wider) in alpha;
// - the subject's own layer: its colours with a clean rim, its own depth in alpha.

import type { DepthMap, SubjectMask } from './api';
import { fillDepth, fillRgba, holeFrom, outlineDistance, resample, subjectColours, subjectOwnDepth } from './layers';

/** Simple fills on a copy this big (longest side), then enlarges. */
export const SIMPLE_SIDE = 256;

/** RGBA pixels resized (bilinear, per channel). */
export function resizeRgba(src: ArrayLike<number>, sw: number, sh: number, dw: number, dh: number): Uint8ClampedArray {
  const out = new Uint8ClampedArray(dw * dh * 4);
  const n = sw * sh;
  const ch = new Float32Array(n);
  for (let c = 0; c < 4; c++) {
    for (let i = 0; i < n; i++) ch[i] = src[i * 4 + c];
    const r = resample(ch, sw, sh, dw, dh);
    for (let i = 0; i < dw * dh; i++) out[i * 4 + c] = r[i];
  }
  return out;
}

/** What a fill replaces: the outline grown a little (its soft edge too), fading out at the rim. */
function colourHole(mask: SubjectMask, distance = outlineDistance(mask)): Float32Array {
  const side = Math.min(mask.w, mask.h);
  return holeFrom(distance, side * 0.004, side * 0.004);
}

/** An outline's distances and what a fill replaces: worked out once for everything one frame needs. */
export interface HoleParts {
  /** layers.ts outlineDistance, at the outline's size. */
  distance: Float32Array;
  /** What a fill replaces, at the outline's size (0–1). */
  hole: Float32Array;
  /** The same at the plate's size. */
  sized: Float32Array;
}

export function holeParts(mask: SubjectMask, w: number, h: number): HoleParts {
  const distance = outlineDistance(mask);
  const hole = colourHole(mask, distance);
  return { distance, hole, sized: resample(hole, mask.w, mask.h, w, h) };
}

/**
 * For the drawing (still pictures): the outline (first byte) and what the plate's fill replaced
 * (second byte) per pixel, at the outline's size. Where the second is 0 the plate is the picture.
 */
export function holeTexture(mask: SubjectMask): Uint8Array {
  const hole = colourHole(mask);
  const out = new Uint8Array(mask.w * mask.h * 2);
  for (let i = 0; i < hole.length; i++) {
    out[i * 2] = mask.data[i];
    out[i * 2 + 1] = Math.round(hole[i] * 255);
  }
  return out;
}

/** The hole for a fill model at its square input size (0 / 255). */
export function holeSquare(mask: SubjectMask, s: number): Uint8Array {
  const hs = resample(colourHole(mask), mask.w, mask.h, s, s);
  const mb = new Uint8Array(s * s);
  for (let i = 0; i < mb.length; i++) mb[i] = hs[i] > 0.02 ? 255 : 0;
  return mb;
}

/** Background really seen in earlier frames (videos, video3dmath.ts): used before the fill where it's fresh. */
export interface Borrow {
  rgb: ArrayLike<number>;
  /** Frames since each pixel was seen. */
  age: ArrayLike<number>;
  /** Up to this many frames old counts (fading out towards it). */
  fresh: number;
}

/**
 * The background plate (RGBA, `w` × `h`): colour with the subject filled in (by `fill`,
 * any size, or Simple when null; for videos real background seen before comes first),
 * alpha = the depth with the subject filled in. `parts`: the outline's hole when it's known already.
 */
export function composePlate(orig: Uint8ClampedArray, w: number, h: number, mask: SubjectMask, depth: DepthMap, fill: { data: ArrayLike<number>; w: number; h: number } | null, borrow?: Borrow, parts = holeParts(mask, w, h)): Uint8Array {
  const { hole, sized: hf } = parts;
  let F: Uint8ClampedArray;
  if (fill) F = resizeRgba(fill.data, fill.w, fill.h, w, h);
  else {
    const ks = Math.min(1, SIMPLE_SIDE / Math.max(w, h));
    const sw = Math.max(1, Math.round(w * ks));
    const sh = Math.max(1, Math.round(h * ks));
    const small = resizeRgba(orig, w, h, sw, sh);
    const filled = fillRgba(small, sw, sh, resample(hole, mask.w, mask.h, sw, sh));
    F = resizeRgba(filled, sw, sh, w, h);
  }
  if (borrow) {
    for (let i = 0; i < w * h; i++) {
      const age = borrow.age[i];
      if (age >= borrow.fresh) continue;
      const k = 1 - age / borrow.fresh;
      for (let c = 0; c < 3; c++) F[i * 4 + c] = F[i * 4 + c] * (1 - k) + borrow.rgb[i * 3 + c] * k;
    }
  }
  // The depth: a wider area than the colour's (the depth model blurs the subject's depth a
  // little way out into the background, which would otherwise swim along with the subject).
  const side = Math.min(mask.w, mask.h);
  const depthHole = holeFrom(parts.distance, side * 0.015, side * 0.006);
  const pd = fillDepth(depth, resample(depthHole, mask.w, mask.h, depth.w, depth.h));
  const df = resample(pd.data, pd.w, pd.h, w, h);
  const data = new Uint8Array(w * h * 4);
  for (let i = 0; i < w * h; i++) {
    const a = hf[i];
    const j = i * 4;
    data[j] = orig[j] + (F[j] - orig[j]) * a;
    data[j + 1] = orig[j + 1] + (F[j + 1] - orig[j + 1]) * a;
    data[j + 2] = orig[j + 2] + (F[j + 2] - orig[j + 2]) * a;
    data[j + 3] = df[i];
  }
  return data;
}

/** The subject's own layer (RGBA, `w` × `h`): its colours with the rim cleaned, alpha = its own depth. */
export function composeFore(orig: Uint8ClampedArray, w: number, h: number, mask: SubjectMask, depth: DepthMap): Uint8Array {
  const m = resample(mask.data, mask.w, mask.h, w, h);
  const rgb = subjectColours(orig, m, w, h);
  const own = subjectOwnDepth(depth, mask);
  const od = resample(own.data, own.w, own.h, w, h);
  const data = new Uint8Array(w * h * 4);
  for (let i = 0; i < w * h; i++) {
    data[i * 4] = rgb[i * 3];
    data[i * 4 + 1] = rgb[i * 3 + 1];
    data[i * 4 + 2] = rgb[i * 3 + 2];
    data[i * 4 + 3] = Math.round(od[i]);
  }
  return data;
}
