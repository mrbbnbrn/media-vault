// What the drawing (components/Depth3D.tsx) takes from the picture and what from
// the 3D layers: the same choices as in its shader, checked on the pixels.

import { describe, expect, it } from 'vitest';
import type { DepthMap, SubjectMask } from './api';
import { resample } from './layers';
import { composeFore, composePlate, holeParts, holeTexture } from './platemath';
import { fillStillGood, foreNeeded, motionBetween, onlyNeeded, plateNeeded } from './video3dmath';

const N = 160;
/** A soft round subject (its rim fades over a few pixels). */
const soft = (x: number, y: number, r: number, edge: number) => Math.min(1, Math.max(0, (r - Math.hypot(x - N / 2, y - N * 0.55)) / edge + 0.5));
const mask: SubjectMask = { w: N, h: N, data: Uint8Array.from({ length: N * N }, (_, i) => Math.round(255 * soft(i % N, Math.floor(i / N), 34, 5))) };
const depth: DepthMap = { w: N, h: N, data: Uint8Array.from(mask.data, (v) => 60 + Math.round(v * 0.6)) };
/** A picture with fine detail everywhere (what a smaller, filtered layer would lose). */
const picture = (w: number, h: number) => {
  const p = new Uint8ClampedArray(w * h * 4);
  for (let i = 0; i < w * h; i++) p.set([(i * 37) % 256, (i * 91) % 256, ((i % w) ^ Math.floor(i / w)) & 1 ? 255 : 0, 255], i * 4);
  return p;
};
const clamp = (v: number) => Math.min(1, Math.max(0, v));

describe('still pictures: the picture itself except in the filled hole and at the soft rim', () => {
  const orig = picture(N, N);
  const plate = composePlate(orig, N, N, mask, depth, null);
  const fore = composeFore(orig, N, N, mask, depth);
  const tex = holeTexture(mask);

  it('the hole texture holds the outline, and says everywhere the plate differs', () => {
    let filled = 0;
    /** The worst difference, and where the plate differs without the texture saying so (counted: an expect per pixel takes seconds). */
    let worst = 0;
    let unsaid = 0;
    let outline = 0;
    for (let i = 0; i < N * N; i++) {
      if (tex[i * 2] !== mask.data[i]) outline++;
      const a = clamp((tex[i * 2 + 1] / 255) * 8); // the shader's holeW
      if (a > 0) filled++;
      for (let c = 0; c < 3; c++) {
        const drawn = orig[i * 4 + c] + (plate[i * 4 + c] - orig[i * 4 + c]) * a;
        worst = Math.max(worst, Math.abs(drawn - plate[i * 4 + c]));
        if (a === 0 && plate[i * 4 + c] !== orig[i * 4 + c]) unsaid++;
      }
    }
    expect(outline).toBe(0);
    expect(unsaid).toBe(0);
    // Never the subject's old colours where it was filled in (and no seam at the hole's rim).
    expect(worst).toBeLessThanOrEqual(9);
    // Only around the subject (a circle of 34 px in 160 × 160 is 14 %).
    expect(filled / (N * N)).toBeGreaterThan(0.13);
    expect(filled / (N * N)).toBeLessThan(0.25);
  });

  it('inside the subject its layer is the picture, so drawing the picture there changes nothing but its sharpness', () => {
    let inside = 0;
    let worst = 0;
    let rim = 0;
    for (let i = 0; i < N * N; i++) {
      const solid = clamp((mask.data[i] / 255 - 0.843) / 0.137); // the shader's solid
      if (solid > 0.99) inside++;
      for (let c = 0; c < 3; c++) {
        const drawn = fore[i * 4 + c] + (orig[i * 4 + c] - fore[i * 4 + c]) * solid;
        if (solid > 0.99) worst = Math.max(worst, Math.abs(drawn - fore[i * 4 + c]));
        // At the rim the cleaned colours stay (the picture's hold the old background).
        if (mask.data[i] < 128 && drawn !== fore[i * 4 + c]) rim++;
      }
    }
    expect(worst).toBeLessThanOrEqual(4);
    expect(rim).toBe(0);
    expect(inside).toBeGreaterThan(2000);
  });
});

describe('videos: only what is drawn goes into the colour tiles', () => {
  // The tiles are smaller than the outline.
  const W = 96;
  const H = 96;
  const orig = picture(W, H);
  const parts = holeParts(mask, W, H);
  const plate = composePlate(orig, W, H, mask, depth, null, undefined, parts);
  const fore = composeFore(orig, W, H, mask, depth);
  const flatPlate = onlyNeeded(plate.slice(), plateNeeded(parts.distance, mask.w, mask.h, W, H));
  const flatFore = onlyNeeded(fore.slice(), foreNeeded(mask, W, H));
  const tile = resample(mask.data, N, N, W, H);
  const at = (x: number, y: number) => tile[Math.min(H - 1, Math.max(0, Math.round(y))) * W + Math.min(W - 1, Math.max(0, Math.round(x)))] / 255;
  /** The shader's outline for videos, its filled area (a ring of 8 around) and the subject's solid inside. */
  const read = (v: number) => {
    const t = clamp((v - 0.12) / 0.76);
    return t * t * (3 - 2 * t);
  };
  const holeW = (x: number, y: number) => {
    let g = read(at(x, y));
    for (let k = 0; k < 8; k++) g = Math.max(g, read(at(x + Math.cos((k * Math.PI) / 4) * 4, y + Math.sin((k * Math.PI) / 4) * 4)));
    return g;
  };
  const same = (a: Uint8Array, b: Uint8Array, i: number) => a[i * 4] === b[i * 4] && a[i * 4 + 1] === b[i * 4 + 1] && a[i * 4 + 2] === b[i * 4 + 2];

  it('every pixel the player can draw from them is unchanged (a pixel around too, for the filtering)', () => {
    const wrong: string[] = [];
    for (let y = 0; y < H; y++) {
      for (let x = 0; x < W; x++) {
        let hole = 0;
        let rim = 0;
        for (let dy = -1; dy <= 1; dy++) {
          for (let dx = -1; dx <= 1; dx++) {
            hole = Math.max(hole, holeW(x + dx, y + dy));
            // Lift-off and the grown outline read it outside the rim too.
            rim = Math.max(rim, 1 - clamp((at(x + dx, y + dy) - 0.843) / 0.1));
          }
        }
        const i = y * W + x;
        if (hole > 0 && !same(flatPlate, plate, i)) wrong.push(`plate ${x},${y}`);
        if (rim > 0 && !same(flatFore, fore, i)) wrong.push(`subject ${x},${y}`);
        // The depths (in the alpha) are read everywhere.
        if (flatPlate[i * 4 + 3] !== plate[i * 4 + 3] || flatFore[i * 4 + 3] !== fore[i * 4 + 3]) wrong.push(`depth ${x},${y}`);
      }
    }
    expect(wrong).toEqual([]);
  });

  it('the rest is one plain colour, the average of what is drawn', () => {
    // The corner is far from the subject; how much of the tile has exactly its colour.
    const corner = [flatPlate[0], flatPlate[1], flatPlate[2]];
    let plain = 0;
    for (let i = 0; i < W * H; i++) if (corner.every((v, c) => flatPlate[i * 4 + c] === v)) plain++;
    expect(plain / (W * H)).toBeGreaterThan(0.35); // the background the video itself shows
    const needed = plateNeeded(parts.distance, mask.w, mask.h, W, H);
    const sum = [0, 0, 0];
    let n = 0;
    for (let i = 0; i < W * H; i++) {
      if (needed[i] < 0.5) continue;
      n++;
      for (let c = 0; c < 3; c++) sum[c] += plate[i * 4 + c];
    }
    for (let c = 0; c < 3; c++) expect(Math.abs(corner[c] - sum[c] / n)).toBeLessThanOrEqual(0.5);
    // Deep inside the subject (this one is too small for that at the tile's size, so twice as big).
    expect(Math.min(...foreNeeded(mask, 2 * N, 2 * N))).toBe(0);
  });
});

describe('videos: the fill model only when something changed since its last fill', () => {
  const grid = (f: (i: number) => number) => Float32Array.from({ length: 64 * 36 }, (_, i) => f(i));
  it('compares with the frame of that fill, so slow changes add up', () => {
    const still = grid((i) => (i * 7) % 200);
    expect(fillStillGood(still, null)).toBe(false);
    expect(fillStillGood(still, still)).toBe(true);
    expect(fillStillGood(grid((i) => ((i * 7) % 200) + (i % 2)), still)).toBe(true); // noise
    const moved = grid((i) => (i < 200 ? 250 : (i * 7) % 200));
    expect(motionBetween(moved, still).moving).toBeGreaterThan(0.01);
    expect(fillStillGood(moved, still)).toBe(false);
  });
});
