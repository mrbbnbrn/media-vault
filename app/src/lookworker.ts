// The heavy maths of Border fill (layersmath.ts), away from the window's
// thread (looklayers.ts sends the jobs). Pure arithmetic on pixel arrays plus
// the saved border's packing (layerpack.ts); nothing here touches the vault.
//
// In:  { id, op, ...args } (see LookJob in looklayers.ts)
// Out: { id, out } or { id, error }

import { behindHole, composeBehind, crispDepth, cropInput, fillCrops, hidden, joinCrops, planBehind, withoutNear } from './crisp';
import { packLayer, unpackLayer } from './layerpack';
import { borderCanvas, borderModelHole, borderNeedsFill, composeBorder } from './layersmath';
import { holeParts, resizeRgba } from './platemath';
import type { HoleOf, LookJob } from './looklayers';

/** What a fill replaces, at w × h (0–1). */
function holeAt(o: HoleOf, w: number, h: number): Float32Array {
  if ('mask' in o) return holeParts(o.mask, w, h).sized;
  return behindHole(planBehind(o.depth, o.reach), w, h);
}

const post = (msg: unknown, transfer: Transferable[] = []) => (self as unknown as Worker).postMessage(msg, transfer);

export async function runLook(j: LookJob): Promise<unknown> {
  switch (j.op) {
    case 'borderInput': {
      const c = borderCanvas(j.orig, j.w, j.h, j.b);
      if (!borderNeedsFill(c)) return null;
      return { rgba: new Uint8Array(resizeRgba(c.data, c.W, c.H, j.side, j.side).buffer), hole: borderModelHole(c, j.side) };
    }
    case 'border': {
      const c = borderCanvas(j.orig, j.w, j.h, j.b);
      return composeBorder(c, j.w, j.h, j.b, j.depth, j.fill);
    }
    case 'borderPack': {
      const c = borderCanvas(j.orig, j.w, j.h, j.b);
      return packLayer(c.data, j.layer, c.W, c.H);
    }
    case 'borderUnpack': {
      const c = borderCanvas(j.orig, j.w, j.h, j.b);
      return unpackLayer(c.data, j.bytes);
    }
    case 'crisp':
      return crispDepth(j.depth, j.orig, j.w, j.h);
    case 'crops': {
      const hole = holeAt(j.hole, j.w, j.h);
      const side = Math.abs(j.side);
      // (A negative side: the whole picture as one piece.)
      const cs = j.side < 0 ? (hole.some((v) => v > 0.02) ? [{ x: 0, y: 0, w: j.w, h: j.h }] : []) : fillCrops(hole, j.w, j.h);
      const unseen = j.side < 0 ? hole : hidden(hole, j.w, j.h, Math.max(3, Math.round(Math.min(j.w, j.h) / 80)));
      return cs.map((crop) => ({ crop, ...cropInput(j.orig, j.w, unseen, crop, side) }));
    }
    case 'joinCrops':
      return joinCrops(j.orig, j.w, j.h, holeAt(j.hole, j.w, j.h), j.done);
    case 'behind': {
      const b = planBehind(j.depth, j.reach);
      return composeBehind(j.orig, j.w, j.h, b, behindHole(b, j.w, j.h), withoutNear(j.orig, j.w, j.h, b, j.depth), j.fill);
    }
    case 'withoutNear':
      return withoutNear(j.orig, j.w, j.h, planBehind(j.depth, j.reach), j.depth);
    case 'pack':
      return packLayer(j.orig, j.layer, j.w, j.h);
    case 'unpack':
      return unpackLayer(j.orig, j.bytes);
  }
}

if (typeof self !== 'undefined' && typeof (self as { document?: unknown }).document === 'undefined') {
  self.onmessage = async (e: MessageEvent<LookJob & { id: number }>) => {
    try {
      const out = await runLook(e.data);
      post({ id: e.data.id, out });
    } catch (err) {
      post({ id: e.data.id, error: String(err) });
    }
  };
}
