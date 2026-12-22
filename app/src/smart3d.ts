// Auto strength and Smart camera for 3D photos (still pictures only): each
// picture's depth map says how much movement it can take and which way of
// moving suits it. Pure maths on the map, once per picture (Depth3D.tsx).

import type { DepthMap } from './api';
import type { SmartShape } from './depth';

/** The map read as a small grid of depths (0–1, bigger = nearer), G × G. */
const G = 64;
function grid(m: DepthMap): Float32Array | null {
  const { w, h, data } = m;
  if (w < 8 || h < 8 || data.length < w * h) return null;
  const out = new Float32Array(G * G);
  for (let j = 0; j < G; j++)
    for (let i = 0; i < G; i++) {
      // The average of a few pixels of the cell.
      let s = 0;
      for (let b = 0; b < 3; b++)
        for (let a = 0; a < 3; a++) {
          const x = Math.min(w - 1, Math.floor(((i + (a + 0.5) / 3) / G) * w));
          const y = Math.min(h - 1, Math.floor(((j + (b + 0.5) / 3) / G) * h));
          s += data[y * w + x];
        }
      out[j * G + i] = s / 9 / 255;
    }
  return out;
}

/** A depth step this big between two cells is an edge something gets uncovered at. */
const STEP = 0.07;

/** How many full-depth edges a line across the picture meets on average (0 = smooth; a person before a wall about 1.5; leaves and crowds 5 and more). */
export function edgeLoad(m: DepthMap): number {
  const g = grid(m);
  if (!g) return 0;
  let s = 0;
  for (let j = 0; j < G; j++)
    for (let i = 1; i < G; i++) {
      const a = Math.abs(g[j * G + i] - g[j * G + i - 1]);
      const b = Math.abs(g[i * G + j] - g[(i - 1) * G + j]);
      if (a > STEP) s += a;
      if (b > STEP) s += b;
    }
  return s / (2 * G);
}

/**
 * Auto strength: how much of the chosen movement this picture gets (0.5–1.5). Every edge that something
 * is uncovered at is a place it can look stretched, so busy pictures move less and calm ones more.
 * `filled`: what is behind is filled in, so the edges matter less.
 */
export function autoStrength(m: DepthMap, filled: boolean): number {
  const load = edgeLoad(m) * (filled ? 0.5 : 1);
  return Math.min(1.5, Math.max(0.5, 1.5 / (1 + load * 0.35)));
}

export interface SmartMove {
  shape: SmartShape | 'side' | 'updown' | 'circle';
  /** Times the chosen amount and speed. */
  amount: number;
  speed: number;
}

/** Smart camera: the movement that suits this picture (`w`, `h`: its size). */
export function smartMove(m: DepthMap, w: number, h: number): SmartMove {
  const asp = w / Math.max(1, h);
  // Very wide or tall: along it.
  if (asp >= 2.1) return { shape: 'side', amount: 1.1, speed: 0.6 };
  if (asp <= 0.45) return { shape: 'updown', amount: 1.1, speed: 0.6 };
  const g = grid(m);
  if (!g) return { shape: 'circle', amount: 0.7, speed: 0.8 };
  const mean = (x0: number, x1: number, y0: number, y1: number) => {
    let s = 0;
    let n = 0;
    for (let j = Math.floor(y0 * G); j < y1 * G; j++)
      for (let i = Math.floor(x0 * G); i < x1 * G; i++) {
        s += g[j * G + i];
        n++;
      }
    return n ? s / n : 0;
  };
  // Something near in the middle with farther sides beside it, at the height of a head or a body.
  const middle = mean(0.35, 0.65, 0.3, 0.75);
  const sides = Math.min(mean(0, 0.14, 0.1, 0.6), mean(0.86, 1, 0.1, 0.6));
  const top = mean(0.1, 0.9, 0, 0.18);
  const bottom = mean(0.1, 0.9, 0.84, 1);
  if (middle - sides > 0.25) return { shape: 'arc', amount: 1, speed: 0.8 };
  // Ground running away into the distance: a slow move into it.
  if (bottom - top > 0.35) return { shape: 'push', amount: 1.1, speed: 0.55 };
  // Many things at many depths: small and slow.
  if (edgeLoad(m) > 4) return { shape: 'circle', amount: 0.7, speed: 0.7 };
  return { shape: 'sway', amount: 0.9, speed: 0.7 };
}
