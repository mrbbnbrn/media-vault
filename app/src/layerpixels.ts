// A picture's pixels at the size the 3D layers and the border are made at, read
// once for all of them (plate.ts, looklayers.ts, prepare.ts): each read means
// fetching, decrypting and decoding the whole file again. The last few are kept,
// in memory only; gone on lock and when a picture's file is replaced.

import { onForget3d } from './forget3d';
import { pixelsToFit } from './fitpicture';
import { bitmapOffThread, pixelsOffThread } from './picturecache';

/** The longest side of the background plate, the subject layer and the border (the fills are soft anyway; the picture itself is drawn elsewhere). */
export const LAYER_MAX = 1600;

export interface Pixels {
  data: Uint8ClampedArray;
  w: number;
  h: number;
}

/** A picture's size as the layers are made. */
export function layerSize(w: number, h: number): { w: number; h: number } {
  const k = Math.min(1, LAYER_MAX / Math.max(w, h, 1));
  return { w: Math.max(1, Math.round(w * k)), h: Math.max(1, Math.round(h * k)) };
}

/** About 7 MB each: the picture on screen, the next one, and one more. */
const KEEP = 3;
const kept = new Map<string, Promise<Pixels | null>>();
onForget3d(() => kept.clear());

const keyOf = (src: string, w: number, h: number) => `${src}|${w}x${h}`;

function remember(key: string, p: Promise<Pixels | null>) {
  kept.delete(key);
  kept.set(key, p);
  while (kept.size > KEEP) kept.delete(kept.keys().next().value as string);
  // One that couldn't be read is asked for again next time.
  void p.then((x) => {
    if (!x && kept.get(key) === p) kept.delete(key);
  });
}

let read: (src: string, w: number, h: number) => Promise<Pixels | null> = pixelsOffThread;
/** Tests only: read the pixels some other way (null puts the real way back). */
export function setPixelReader(f: typeof read | null) {
  read = f ?? pixelsOffThread;
}

/** The picture's pixels at `w` × `h`. */
export function picturePixels(src: string, w: number, h: number): Promise<Pixels | null> {
  const key = keyOf(src, w, h);
  const known = kept.get(key);
  if (known) {
    remember(key, known);
    return known;
  }
  const p = read(src, w, h).catch(() => null);
  remember(key, p);
  return p;
}

/**
 * The picture's real size, with its pixels at the layers' size read in the same go
 * (preparing: the stored size can be the other way round, and reading the whole
 * picture only for its size would be one more full decode).
 */
export async function pictureSize(src: string): Promise<{ w: number; h: number } | null> {
  const got = await pixelsToFit(src, LAYER_MAX);
  if (got) {
    remember(keyOf(src, got.w, got.h), Promise.resolve({ data: got.data, w: got.w, h: got.h }));
    return got.natural;
  }
  // Without that worker: decoded once just for its size.
  const bmp = await bitmapOffThread(src, 0, 0);
  if (!bmp) return null;
  const size = { w: bmp.width, h: bmp.height };
  bmp.close();
  return size;
}
