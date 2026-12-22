// Border fill for 3D photos (still pictures only): made once per picture (the
// maths in lookworker.ts, the fill models' calls here), kept in memory for a
// few pictures (dropped on lock), and for pictures in the vault saved there
// (encrypted, packed like Layered 3D's plate: layerpack.ts, `derived` kind
// 'plate' with its own tag), so a picture seen once shows it at once next
// time. docs/picture-3d-looks-plan.md (More layers was removed 2026-11-27).
// Also Crisp edges (the depth map at the picture's edges, what lies behind near
// things) and Sharper fill (crisp.ts), made the same way.

import { api, vaultSession, type DepthMap, type SubjectMask } from './api';
import { noteSaveFailed, savedChanged } from './derived';
import { forgetEpoch, onForget3d } from './forget3d';
import { inpaintPack } from './inpaint';
import { borderPx } from './depthlook';
import { BEHIND_REACH, crispSize, type Crop } from './crisp';
import { layerSize, picturePixels } from './layerpixels';

export type LookJob =
  | { op: 'borderInput'; orig: Uint8ClampedArray; w: number; h: number; b: number; side: number }
  | { op: 'border'; orig: Uint8ClampedArray; w: number; h: number; b: number; depth: DepthMap; fill: { data: Uint8ClampedArray; w: number; h: number } | null }
  | { op: 'borderPack'; orig: Uint8ClampedArray; w: number; h: number; b: number; layer: Uint8Array }
  | { op: 'borderUnpack'; orig: Uint8ClampedArray; w: number; h: number; b: number; bytes: Uint8Array }
  | { op: 'crisp'; orig: Uint8ClampedArray; w: number; h: number; depth: DepthMap }
  | { op: 'crops'; orig: Uint8ClampedArray; w: number; h: number; hole: HoleOf; side: number }
  | { op: 'joinCrops'; orig: Uint8ClampedArray; w: number; h: number; hole: HoleOf; done: { crop: Crop; data: Uint8Array; w: number; h: number }[] }
  | { op: 'behind'; orig: Uint8ClampedArray; w: number; h: number; depth: DepthMap; reach: number; fill: Uint8ClampedArray | null }
  | { op: 'withoutNear'; orig: Uint8ClampedArray; w: number; h: number; depth: DepthMap; reach: number }
  | { op: 'pack'; orig: Uint8ClampedArray; w: number; h: number; layer: Uint8Array }
  | { op: 'unpack'; orig: Uint8ClampedArray; bytes: Uint8Array };

/** What a fill replaces: the subject (its outline), or what lies behind near things (from the crisp depth). */
export type HoleOf = { mask: SubjectMask } | { depth: DepthMap; reach: number };

let worker: Worker | null | undefined;
let jobId = 0;
const jobs = new Map<number, { ok: (v: unknown) => void; fail: (e: Error) => void }>();
function lookWorker(): Worker | null {
  if (worker !== undefined) return worker;
  try {
    worker = new Worker(new URL('./lookworker.ts', import.meta.url), { type: 'module' });
    worker.onmessage = (e: MessageEvent<{ id: number; out?: unknown; error?: string }>) => {
      const j = jobs.get(e.data.id);
      jobs.delete(e.data.id);
      if (!j) return;
      if (e.data.error != null) j.fail(new Error(e.data.error));
      else j.ok(e.data.out);
    };
    worker.onerror = () => {
      for (const j of jobs.values()) j.fail(new Error('worker failed'));
      jobs.clear();
      worker?.terminate();
      worker = null;
    };
  } catch {
    worker = null;
  }
  return worker;
}

/** A job in the worker (copies go there), else here. */
async function run<T>(j: LookJob): Promise<T> {
  const w = lookWorker();
  if (w) {
    const id = ++jobId;
    try {
      return (await new Promise<unknown>((ok, fail) => {
        jobs.set(id, { ok, fail });
        w.postMessage({ ...j, id });
      })) as T;
    } catch {
      // Here instead.
    }
  }
  const { runLook } = await import('./lookworker');
  return (await runLook(j)) as T;
}

function keep<T>(m: Map<string, T>, key: string, v: T, max: number) {
  m.delete(key);
  m.set(key, v);
  while (m.size > max) m.delete(m.keys().next().value as string);
}

const borders = new Map<string, Promise<Border | null>>();

/** The saved ones were cleared (prepare again): the copies in memory go too. */
export function forgetLooks() {
  borders.clear();
  crisps.clear();
  behinds.clear();
}
onForget3d(forgetLooks);

/** A fill model's answer for the border. */
export interface BorderFill {
  /** What it painted (null: Simple paints, or there was nothing to paint). */
  fill: { data: Uint8ClampedArray; w: number; h: number } | null;
  /**
   * What's made with it is what the border's tag says, so it may be saved: Simple was wanted, the model
   * painted, or it wasn't needed (plain edges). Not when the model is missing or failed (Simple stands in).
   */
  asAsked: boolean;
  /** The model is there but failed: tried again next time. */
  failed: boolean;
}

/** What the fill model paints around the picture (`input`: its square picture and hole; null = nothing to paint). `urgent`: asked when it is the model's turn. */
export async function modelFill(model: string, input: () => Promise<{ rgba: Uint8Array; hole: Uint8Array } | null>, urgent: () => boolean = () => false): Promise<BorderFill> {
  if (!model) return { fill: null, asAsked: true, failed: false };
  const info = await inpaintPack(model).catch(() => null);
  if (!info?.available) return { fill: null, asAsked: false, failed: false };
  try {
    const got = await input();
    if (!got) return { fill: null, asAsked: true, failed: false };
    const s = Math.round(Math.sqrt(got.hole.length));
    const out = await api.inpaintEstimate({ width: s, height: s, model: info.model ?? model, urgent: urgent() }, got.rgba, got.hole);
    return { fill: { data: new Uint8ClampedArray(out.data), w: out.w, h: out.h }, asAsked: true, failed: false };
  } catch {
    return { fill: null, asAsked: false, failed: true };
  }
}

async function modelSide(model: string): Promise<number> {
  const info = model ? await inpaintPack(model).catch(() => null) : null;
  return info?.inputSide && info.inputSide > 0 ? info.inputSide : 512;
}

// ---- Sharper fill (crisp.ts) ---------------------------------------------------------------------

/**
 * The hole painted by the fill model in cut-outs at about the layer's own sharpness, put together at `w` × `h`
 * (null: nothing to paint). Throws when the model fails.
 */
export async function sharpFill(orig: Uint8ClampedArray, w: number, h: number, hole: HoleOf, model: string, side: number, urgent: () => boolean): Promise<Uint8ClampedArray | null> {
  const epoch = forgetEpoch();
  const parts = await run<{ crop: Crop; rgba: Uint8Array; hole: Uint8Array }[]>({ op: 'crops', orig, w, h, hole, side });
  if (!parts.length) return null;
  const done: { crop: Crop; data: Uint8Array; w: number; h: number }[] = [];
  for (const p of parts) {
    // (Locked or the picture changed meanwhile: no more of it.)
    if (epoch !== forgetEpoch()) throw new Error('stopped');
    const out = await api.inpaintEstimate({ width: side, height: side, model, urgent: urgent() }, p.rgba, p.hole);
    done.push({ crop: p.crop, data: new Uint8Array(out.data), w: out.w, h: out.h });
  }
  return run<Uint8ClampedArray>({ op: 'joinCrops', orig, w, h, hole, done });
}

// ---- Crisp edges (crisp.ts) ----------------------------------------------------------------------

const crisps = new Map<string, Promise<DepthMap | null>>();
const behinds = new Map<string, Promise<BehindLayer | null>>();

/** The unsoftened depth map with its edges on the picture's (`key`: plate.ts mapKey; quick, so made again each session). */
export function crispFor(key: string, src: string, natural: { w: number; h: number }, depth: DepthMap): Promise<DepthMap | null> {
  const known = crisps.get(key);
  if (known) {
    keep(crisps, key, known, 6);
    return known;
  }
  const p: Promise<DepthMap | null> = (async () => {
    const s = crispSize(natural.w, natural.h);
    const pic = await picturePixels(src, s.w, s.h);
    return pic ? run<DepthMap>({ op: 'crisp', orig: pic.data, w: pic.w, h: pic.h, depth }) : null;
  })().catch(() => null);
  keep(crisps, key, p, 6);
  void p.then((x) => {
    if (!x && crisps.get(key) === p) crisps.delete(key);
  });
  return p;
}

/** What lies behind near things: RGBA, alpha = its depth (elsewhere the picture and its own depth). */
export interface BehindLayer {
  w: number;
  h: number;
  data: Uint8Array;
  failed?: boolean;
}
export interface BehindRequest {
  src: string;
  natural: { w: number; h: number };
  /** The crisp depth map. */
  depth: DepthMap;
  /** '' = Simple. */
  model: string;
  /** Sharper fill. */
  sharp: boolean;
  save?: { id: number; tag: string };
  urgent?: boolean;
}

/** The tag what lies behind is saved under. */
export function behindTag(depthTag: string, fill: string, sharp: boolean): string {
  return `${depthTag}_h5_${fillTag(fill, sharp)}`;
}
/** A fill's name in a tag: with Sharper fill it is another one (`lama-s`). */
export function fillTag(fill: string, sharp: boolean): string {
  return `${fill || 'simple'}${sharp && fill ? '-s' : ''}`;
}

export function behindFor(key: string, r: BehindRequest): Promise<BehindLayer | null> {
  const k = `${key}|${fillTag(r.model, r.sharp)}`;
  const known = behinds.get(k);
  if (known) {
    keep(behinds, k, known, 3);
    const before = asked.get(known);
    if (r.urgent && before) before.urgent = true;
    return known;
  }
  const p: Promise<BehindLayer | null> = makeBehind(r).catch(() => null);
  asked.set(p, r);
  keep(behinds, k, p, 3);
  void p.then((x) => {
    asked.delete(p);
    if ((!x || x.failed) && behinds.get(k) === p) behinds.delete(k);
  });
  return p;
}

export async function behindsSettled(): Promise<void> {
  await Promise.all(behinds.values());
}

async function makeBehind(r: BehindRequest): Promise<BehindLayer | null> {
  const session = vaultSession();
  // (From before the picture is read: a rotation saved from here on means this is the old one.)
  const epoch = forgetEpoch();
  const { w, h } = layerSize(r.natural.w, r.natural.h);
  const pic = await picturePixels(r.src, w, h);
  if (!pic || pic.w !== w || pic.h !== h) return null;
  if (r.save) {
    try {
      const bytes = await api.derivedGet(r.save.id, 'plate', r.save.tag);
      if (bytes) {
        const data = await run<Uint8Array>({ op: 'unpack', orig: pic.data, bytes });
        if (data.length === w * h * 4) return { w, h, data };
      }
    } catch {
      // made again
    }
  }
  const reach = Math.max(4, Math.round(Math.min(r.depth.w, r.depth.h) * BEHIND_REACH));
  let fill: Uint8ClampedArray | null = null;
  let failed = false;
  let asAsked = !r.model;
  const info = r.model ? await inpaintPack(r.model).catch(() => null) : null;
  if (info?.available) {
    const side = info.inputSide && info.inputSide > 0 ? info.inputSide : 512;
    const model = info.model ?? r.model;
    const urgent = () => !!r.urgent;
    try {
      // The model sees the picture with the near things painted over (crisp.ts), and paints what the camera gets to see.
      const seen = await run<Uint8ClampedArray>({ op: 'withoutNear', orig: pic.data, w, h, depth: r.depth, reach });
      fill = await (r.sharp ? sharpFill : wholeFill)(seen, w, h, { depth: r.depth, reach }, model, side, urgent);
      asAsked = true;
    } catch {
      failed = true;
    }
  }
  const data = await run<Uint8Array>({ op: 'behind', orig: pic.data, w, h, depth: r.depth, reach, fill });
  if (r.save && asAsked && epoch === forgetEpoch()) {
    const save = r.save;
    void (async () => {
      try {
        const bytes = await run<Uint8Array>({ op: 'pack', orig: pic.data, w, h, layer: data });
        await api.derivedPut(save.id, 'plate', save.tag, bytes, session);
        savedChanged();
      } catch (e) {
        noteSaveFailed(e);
        console.warn("Couldn't save what lies behind:", e);
      }
    })();
  }
  return { w, h, data, failed };
}

/** The whole picture in one go for the model, as Layered 3D does without Sharper fill. */
async function wholeFill(orig: Uint8ClampedArray, w: number, h: number, hole: HoleOf, model: string, side: number, urgent: () => boolean): Promise<Uint8ClampedArray | null> {
  const [p] = await run<{ crop: Crop; rgba: Uint8Array; hole: Uint8Array }[]>({ op: 'crops', orig, w, h, hole, side: -side });
  if (!p) return null;
  const out = await api.inpaintEstimate({ width: side, height: side, model, urgent: urgent() }, p.rgba, p.hole);
  return run<Uint8ClampedArray>({ op: 'joinCrops', orig, w, h, hole, done: [{ crop: p.crop, data: new Uint8Array(out.data), w: out.w, h: out.h }] });
}

// ---- Border fill ---------------------------------------------------------------------------------

/** The border plate: RGBA `W` × `H` (the picture `w` × `h` in the middle, `b` pixels each way), alpha = depth. */
export interface Border {
  w: number;
  h: number;
  b: number;
  W: number;
  H: number;
  data: Uint8Array;
  /** The fill model failed and Simple stands in: not saved, tried again next time. */
  failed?: boolean;
}

export interface BorderRequest {
  src: string;
  natural: { w: number; h: number };
  /** Share of the short side (Settings: Border size). */
  size: number;
  depth: DepthMap;
  /** '' = Simple. */
  model: string;
  /** `wait`: saved before it is given (preparing). */
  save?: { id: number; tag: string; wait?: boolean };
  /** For the picture on screen. */
  urgent?: boolean;
}

/** What was asked for ahead and isn't there yet: it becomes urgent when its picture comes on screen. */
const asked = new WeakMap<object, { urgent?: boolean }>();

/** The border tag (its depth model's tag, size, fill). */
export function borderTag(depthTag: string, size: number, fill: string): string {
  return `${depthTag}_b${Math.round(size * 100)}_${fill || 'simple'}`;
}

/** The border of the picture `layers` names (plate.ts layerKey, with its depth), made once per size and fill. */
export function borderFor(layers: string, r: BorderRequest): Promise<Border | null> {
  const key = `${layers}|b${r.size}|${r.model}`;
  const known = borders.get(key);
  if (known) {
    keep(borders, key, known, 3);
    const before = asked.get(known);
    if (r.urgent && before) before.urgent = true;
    return known;
  }
  const p: Promise<Border | null> = makeOrLoadBorder(r, () => borders.get(key) === p && borders.delete(key)).catch(() => null);
  asked.set(p, r);
  keep(borders, key, p, 3);
  void p.then((x) => {
    asked.delete(p);
    if ((!x || x.failed) && borders.get(key) === p) borders.delete(key);
  });
  return p;
}

/** Once every border asked for so far is there (or didn't work out). */
export async function bordersSettled(): Promise<void> {
  await Promise.all(borders.values());
}

/** `unsaved`: it couldn't be saved, so it doesn't stay in memory as if it were done. */
async function makeOrLoadBorder(r: BorderRequest, unsaved: () => void): Promise<Border | null> {
  const session = vaultSession();
  const epoch = forgetEpoch();
  const { w, h } = layerSize(r.natural.w, r.natural.h);
  const b = borderPx(w, h, r.size);
  const pic = await picturePixels(r.src, w, h);
  if (!pic || pic.w !== w || pic.h !== h) return null;
  const W = w + 2 * b;
  const H = h + 2 * b;
  if (r.save) {
    try {
      const bytes = await api.derivedGet(r.save.id, 'plate', r.save.tag);
      if (bytes) {
        const data = await run<Uint8Array>({ op: 'borderUnpack', orig: pic.data, w, h, b, bytes });
        if (data.length === W * H * 4) return { w, h, b, W, H, data };
      }
    } catch {
      // made again
    }
  }
  const side = await modelSide(r.model);
  const painted = await modelFill(r.model, () => run({ op: 'borderInput', orig: pic.data, w, h, b, side }), () => !!r.urgent);
  const data = await run<Uint8Array>({ op: 'border', orig: pic.data, w, h, b, depth: r.depth, fill: painted.fill });
  const made: Border = { w, h, b, W, H, data, failed: painted.failed };
  // (Not when the picture's file was replaced meanwhile: this was made from the old one.)
  if (r.save && painted.asAsked && epoch === forgetEpoch()) {
    const save = r.save;
    const saving = (async () => {
      try {
        const bytes = await run<Uint8Array>({ op: 'borderPack', orig: pic.data, w, h, b, layer: data });
        await api.derivedPut(save.id, 'plate', save.tag, bytes, session);
        savedChanged();
      } catch (e) {
        noteSaveFailed(e);
        unsaved();
        console.warn("Couldn't save the border fill:", e);
      }
    })();
    if (save.wait) await saving;
  }
  return made;
}
