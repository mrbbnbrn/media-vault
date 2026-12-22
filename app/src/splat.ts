// Real 3D (SHARP), an experiment (still pictures only): the picture as a scene
// of about a million little coloured blobs (sharp.rs makes it, splatdraw.ts and
// components/Splat3D.tsx draw it). Working one out keeps the whole graphics card
// busy for 10-20 seconds, so only the picture you stay on is worked out, one at a time,
// and it is saved in the vault (encrypted, `derived` kind 'plate').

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
/** The saved ones were deleted, or the vault locked: the copies in memory go too. */
export function forgetScenes() {
  scenes.clear();
}
onForget3d(forgetScenes);

function keep(src: string, s: Uint8Array) {
  scenes.delete(src);
  scenes.set(src, s);
  while (scenes.size > KEEP) scenes.delete(scenes.keys().next().value as string);
}

/**
 * The scene of this picture: from memory, saved, or worked out now. `wanted`: still on screen (asked before
 * the slow part starts); `starting`: called when it does. `make` false: only one that is there already (in a
 * slideshow each would keep the card from the next pictures). Null: not wanted any more, or not there.
 */
export async function sceneFor(src: string, wanted: () => boolean, starting: () => void, make = true): Promise<Uint8Array | null> {
  const known = scenes.get(src);
  if (known) {
    keep(src, known);
    return known;
  }
  const id = savedId(src);
  const epoch = forgetEpoch();
  if (id != null) {
    const b = await api.derivedGet(id, 'plate', SHARP_TAG).then((x) => (x ? new Uint8Array(x) : null)).catch(() => null);
    // (Locked, or the picture was turned meanwhile: this was the old one's.)
    if (epoch !== forgetEpoch()) return null;
    if (isScene(b)) {
      keep(src, b);
      return b;
    }
  }
  if (!make) return null;
  const before = running;
  let done = () => {};
  running = new Promise<void>((r) => (done = r));
  try {
    await before;
    const again = scenes.get(src);
    if (again || !wanted()) return again ?? null;
    if (epoch !== forgetEpoch()) return null;
    const session = vaultSession();
    const side = (await sharpPack())?.side ?? 1536;
    const px = await pixelsOffThread(src, side, side);
    if (!px || !wanted()) return null;
    starting();
    const b = await api.sharpEstimate(new Uint8Array(px.data.buffer, px.data.byteOffset, px.data.byteLength));
    if (!isScene(b)) throw new Error('SHARP gave something unexpected back.');
    // (Locked, or the picture was changed meanwhile: not kept.)
    if (epoch !== forgetEpoch()) return null;
    keep(src, b);
    if (id != null) void api.derivedPut(id, 'plate', SHARP_TAG, b, session).then(savedChanged, noteSaveFailed);
    return b;
  } finally {
    done();
  }
}
