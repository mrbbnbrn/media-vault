// Square copies of a video's frames at the size a model wants, made away from
// the window's thread (video3d.ts). The frames' pixels travel here and back
// without being copied.
//
// In:  { id, w, h, side, frames: ArrayBuffer[] (RGBA, transferred) }
// Out: { id, frames (given back), squares: ArrayBuffer[] (RGBA, side × side) } or { id, error }

import { squareCopier } from './squarecopy';

interface Job {
  id: number;
  w: number;
  h: number;
  side: number;
  frames: ArrayBuffer[];
}

let copier: { w: number; h: number; copy: ReturnType<typeof squareCopier> } | null = null;

self.onmessage = (e: MessageEvent<Job>) => {
  const { id, w, h, side, frames } = e.data;
  const post = (msg: unknown, transfer: Transferable[] = []) => (self as unknown as Worker).postMessage(msg, transfer);
  try {
    if (!copier || copier.w !== w || copier.h !== h) copier = { w, h, copy: squareCopier(w, h) };
    const { copy } = copier;
    const squares = frames.map((f) => copy(new Uint8ClampedArray(f), side).buffer as ArrayBuffer);
    post({ id, frames, squares }, [...frames, ...squares]);
  } catch (err) {
    post({ id, error: String(err) });
  }
};
