// Real 3D (SHARP), an experiment (still pictures only): the picture as a scene
// of about a million little coloured blobs (sharp.rs makes it, splatdraw.ts and
// components/Splat3D.tsx draw it). It is saved in the vault (encrypted, `derived` kind
// 'plate') and shows at once from then on. Working one out keeps the whole graphics card
// busy for 10-35 seconds, so only the picture you stay on is worked out: after a few
// seconds with nothing playing and no other 3D work to do, one at a time, and leaving
// the picture calls it off (sharp.rs `stop`).

import { api, vaultSession, type SharpInfo } from './api';
import { noteSaveFailed, savedChanged, savedId } from './derived';
import { forgetEpoch, onForget3d } from './forget3d';
import { pixelsOffThread } from './picturecache';

/** Named after the model and the size it sees. */
export const SHARP_TAG = 'sharp@1536';
export const NO_SHARP =
  'SHARP has to be put in place by hand (its licence allows research and trying it out only): sharp_fp16.onnx in the app’s tools\\sharp folder.';

let info: Promise<SharpInfo | null> | null = null;
export function sharpPack(again = false): Promise<SharpInfo | null> {
  if (!info || again) info = api.sharpInfo().catch(() => null);
  return info;
}

/** A scene as sharp.rs packs it, checked. */
export function isScene(b: Uint8Array | null): b is Uint8Array {
  if (!b || b.length < 32 || b[0] !== 0x4d || b[1] !== 0x56 || b[2] !== 0x47 || b[3] !== 0x31) return false;
  const n = new DataView(b.buffer, b.byteOffset, b.byteLength).getUint32(4, true);
  return n > 0 && b.length === 32 + n * 20;
}

/** The last ones (about 23 MB each), in memory only. */
const KEEP = 2;
const scenes = new Map<string, Uint8Array>();
let running: Promise<unknown> = Promise.resolve();
/** The vault items with a saved scene (asked once, then kept up here). */
let saved: Promise<Set<number>> | null = null;
/** The saved ones were deleted, or the vault locked: the copies in memory go too. */
export function forgetScenes() {
  scenes.clear();
  saved = null;
}
onForget3d(forgetScenes);

function keep(src: string, s: Uint8Array) {
  scenes.delete(src);
  scenes.set(src, s);
  while (scenes.size > KEEP) scenes.delete(scenes.keys().next().value as string);
}

function savedIds(): Promise<Set<number>> {
  if (saved) return saved;
  const p: Promise<Set<number>> = api.derivedHave('plate', SHARP_TAG).then((ids) => new Set(ids ?? []), () => {
    if (saved === p) saved = null; // asked again next time
    return new Set<number>();
  });
  return (saved = p);
}

/** This picture has a scene already (in memory or saved): nothing else in 3D needs to be made for it. */
export async function hasScene(src: string): Promise<boolean> {
  if (scenes.has(src)) return true;
  const id = savedId(src);
  return id != null && (await savedIds()).has(id);
}

/** The scene of this picture if there is one, from memory or saved. */
export async function savedScene(src: string): Promise<Uint8Array | null> {
  const known = scenes.get(src);
  if (known) {
    keep(src, known);
    return known;
  }
  const id = savedId(src);
  if (id == null || !(await savedIds()).has(id)) return null;
  const epoch = forgetEpoch();
  const b = await api.derivedGet(id, 'plate', SHARP_TAG).then((x) => (x ? new Uint8Array(x) : null)).catch(() => null);
  // (Locked, or the picture was turned meanwhile: this was the old one's.)
  if (epoch !== forgetEpoch() || !isScene(b)) return null;
  keep(src, b);
  return b;
}

/** You stay on a picture this long before its scene is worked out (going through pictures never starts one). */
export const STAY_MS = 5000;

/** Returns once you have stayed, and `busy()` has nothing against it any more. False: `left` before that. */
export async function whenStayed(left: AbortSignal, busy: () => boolean): Promise<boolean> {
  const from = Date.now();
  while (!left.aborted && (Date.now() - from < STAY_MS || busy())) await new Promise((r) => setTimeout(r, 250));
  return !left.aborted;
}

/**
 * Works the scene of this picture out and saves it. `left`: aborted when the picture isn't wanted any more
 * (then it isn't started, or the run is asked to end, and null comes back: that is no failure).
 * `starting`: called when the slow part begins.
 */
export async function makeScene(src: string, left: AbortSignal, starting: () => void): Promise<Uint8Array | null> {
  const epoch = forgetEpoch();
  const gone = () => left.aborted || epoch !== forgetEpoch();
  const before = running;
  let done = () => {};
  running = new Promise<void>((r) => (done = r));
  try {
    await before;
    const again = scenes.get(src);
    if (again || gone()) return again ?? null;
    const session = vaultSession();
    const id = savedId(src);
    const side = (await sharpPack())?.side ?? 1536;
    const px = await pixelsOffThread(src, side, side, true);
    if (!px || gone()) return null;
    starting();
    // (Its name for calling it off: any number no other one has.)
    const job = 1 + Math.floor(Math.random() * 2 ** 52);
    const stop = () => void api.sharpCancel(job).catch(() => {});
    left.addEventListener('abort', stop, { once: true });
    let b: Uint8Array;
    try {
      b = await api.sharpEstimate(job, new Uint8Array(px.data.buffer, px.data.byteOffset, px.data.byteLength));
    } catch (e) {
      if (gone()) return null; // (called off)
      throw e;
    } finally {
      left.removeEventListener('abort', stop);
    }
    if (!isScene(b)) throw new Error('SHARP gave something unexpected back.');
    // (Locked, or the picture was changed meanwhile: not kept. Left just as it was done: kept.)
    if (epoch !== forgetEpoch()) return null;
    keep(src, b);
    if (id != null) {
      void api.derivedPut(id, 'plate', SHARP_TAG, b, session).then(() => {
        if (epoch === forgetEpoch()) void saved?.then((x) => x.add(id));
        savedChanged();
      }, noteSaveFailed);
    }
    return b;
  } finally {
    done();
  }
}
