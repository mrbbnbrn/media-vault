// The pieces made once per picture for the picture layers of 3D photos
// (still pictures only), kept in memory (dropped on lock); the plate and the
// subject layer of pictures in the vault are also saved there (encrypted,
// packed: layerpack.ts), so a picture prepared once (prepare.ts) or seen once
// shows Lift-off and Layered 3D at once, without working anything out
// (they also go when a picture's file is replaced: forget3d.ts):
//
// - the depth map with sharper edges (layers.ts refineEdges), kept for a few pictures;
// - Layered 3D's background plate: the picture with the subject filled in
//   (Simple: pulled in from the surroundings on a small copy, then enlarged;
//   MI-GAN / LaMa: natively, on a square copy of their size), with the depth
//   map filled the same way in its alpha channel, ready for one texture;
// - the subject cut out at full size as a PNG with a transparent background
//   ("Save subject as PNG").

import { fetchBlob, wholePicture } from './wholepicture';
import { api, vaultSession, type DepthMap, type SubjectMask } from './api';
import { noteSaveFailed, savedChanged } from './derived';
import { forgetEpoch, onForget3d } from './forget3d';
import { layerSize, picturePixels } from './layerpixels';
import { packedSize, packLayer, unpackLayer } from './layerpack';
import { inpaintPack } from './inpaint';
import { refineEdges } from './layers';
import { pixelsOffThread } from './picturecache';
import { composeFore, composePlate, holeSquare, holeTexture } from './platemath';
import { fillTag, sharpFill } from './looklayers';

const REFINED_KEEP = 8;
const PLATES_KEEP = 4;

const refined = new Map<string, DepthMap>();
const plates = new Map<string, Promise<Plate | null>>();
const fores = new Map<string, Promise<Plate | null>>();
const holes = new Map<string, Promise<Uint8Array | null>>();

/** The saved ones were cleared (prepare again): the copies in memory go too. */
export function forgetLayers() {
  refined.clear();
  plates.clear();
  fores.clear();
  holes.clear();
}
onForget3d(forgetLayers);

/**
 * The names a picture's maps and layers are kept under in memory: what they are made from. The viewer, its
 * look-ahead and the idle preparing use the same ones, so what was made ahead is there when the picture
 * comes. `depth`: the depth model's tag, or 'flat'; `subject`: the outline model's tag.
 */
export function mapKey(src: string, depth: string, subject: string): string {
  return `${src}|${depth}|${subject}`;
}
export function layerKey(src: string, depth: string, subject: string, edges: number): string {
  return `${mapKey(src, depth, subject)}|${edges.toFixed(2)}`;
}

function keep<T>(m: Map<string, T>, key: string, v: T, max: number) {
  m.delete(key);
  m.set(key, v);
  while (m.size > max) m.delete(m.keys().next().value as string);
}

/** The depth map with sharper edges if it has been worked out already (undefined = not yet). */
export function peekRefined(key: string, strength: number): DepthMap | undefined {
  return refined.get(`${key}|${strength.toFixed(2)}`);
}

/** The depth map with sharper edges along the outline (worked out once per picture, outline and strength). */
export function refinedDepth(key: string, depth: DepthMap, mask: SubjectMask, strength: number): DepthMap {
  const k = `${key}|${strength.toFixed(2)}`;
  const known = refined.get(k);
  if (known) {
    keep(refined, k, known, REFINED_KEEP);
    return known;
  }
  const m = refineEdges(depth, mask, strength);
  keep(refined, k, m, REFINED_KEEP);
  return m;
}

/** A background plate: RGBA, the colour with the subject filled in, alpha = the depth with the subject filled in. */
export interface Plate {
  w: number;
  h: number;
  data: Uint8Array;
  /** How it was filled ('' = Simple). */
  model: string;
  /** The fill model is there but failed this time (Simple stands in): not saved, tried again next time. */
  failed?: boolean;
}

export interface PlateRequest {
  src: string;
  /** The picture's size as drawn (the plate is at most LAYER_MAX: layerpixels.ts). */
  w: number;
  h: number;
  mask: SubjectMask;
  depth: DepthMap;
  /** '' = Simple, else the fill model ('migan', 'lama'); one that can't be used falls back to Simple. */
  model: string;
  /** Sharper fill (crisp.ts): the model gets cut-outs around the subject. */
  sharp?: boolean;
  /** A picture in the vault: its saved layer is used (and a new one saved) under this tag. `wait`: saved before it is given (preparing). */
  save?: { id: number; tag: string; wait?: boolean };
  /** For the picture on screen. */
  urgent?: boolean;
}

/** What was asked for ahead and isn't there yet: it becomes urgent when its picture comes on screen. */
const asked = new WeakMap<object, { urgent?: boolean }>();

/** The plate for this picture (made once per key and fill, a few kept in memory). */
export function plateFor(layers: string, r: PlateRequest): Promise<Plate | null> {
  const key = `${layers}|${fillTag(r.model, !!r.sharp)}`;
  const known = plates.get(key);
  if (known) {
    keep(plates, key, known, PLATES_KEEP);
    const before = asked.get(known);
    if (r.urgent && before) before.urgent = true;
    return known;
  }
  const p: Promise<Plate | null> = savedOrMade('plate', r, () => makePlate(r), (x) => x.model === r.model, () => plates.get(key) === p && plates.delete(key)).catch(() => null);
  asked.set(p, r);
  keep(plates, key, p, PLATES_KEEP);
  void p.then((x) => {
    asked.delete(p);
    // (One whose fill model failed shows now with Simple, but the model gets another chance next time.)
    if ((!x || x.failed) && plates.get(key) === p) plates.delete(key);
  });
  return p;
}

/** Once every layer asked for so far is there (or didn't work out). */
export async function layersSettled(): Promise<void> {
  await Promise.all([...plates.values(), ...fores.values()]);
}

/**
 * The outline with where the plate was filled in beside it (two bytes per pixel, as the drawing reads them):
 * stills are drawn from the picture itself everywhere else, at its full sharpness.
 */
export function holeFor(subject: string, mask: SubjectMask): Promise<Uint8Array | null> {
  const known = holes.get(subject);
  if (known) return known;
  const p = runLayerJob({ op: 'holeTexture', mask }).catch(() => null);
  keep(holes, subject, p, PLATES_KEEP);
  void p.then((x) => {
    if (!x && holes.get(subject) === p) holes.delete(subject);
  });
  return p;
}

function canvas2d(w: number, h: number): { c: OffscreenCanvas; ctx: OffscreenCanvasRenderingContext2D } {
  const c = new OffscreenCanvas(Math.max(1, w), Math.max(1, h));
  const ctx = c.getContext('2d', { willReadFrequently: true });
  if (!ctx) throw new Error('No canvas.');
  ctx.imageSmoothingEnabled = true;
  ctx.imageSmoothingQuality = 'high';
  return { c, ctx };
}

// ---- the work, away from the window's thread ------------------------------------------------------
// The picture is decoded, resized and read in the decode worker (picturecache.ts), the maths
// runs in the layer worker (layerworker.ts, platemath.ts). Only the fill models' call is here.

let worker: Worker | null | undefined;
let jobId = 0;
const jobs = new Map<number, { ok: (b: ArrayBuffer) => void; fail: (e: Error) => void }>();
function layerWorker(): Worker | null {
  if (worker !== undefined) return worker;
  try {
    worker = new Worker(new URL('./layerworker.ts', import.meta.url), { type: 'module' });
    worker.onmessage = (e: MessageEvent<{ id: number; data?: ArrayBuffer; error?: string }>) => {
      const j = jobs.get(e.data.id);
      jobs.delete(e.data.id);
      if (!j) return;
      if (e.data.data) j.ok(e.data.data);
      else j.fail(new Error(e.data.error ?? 'failed'));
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

type LayerJob =
  | { op: 'plate'; orig: Uint8ClampedArray; w: number; h: number; mask: SubjectMask; depth: DepthMap; fill: { data: Uint8ClampedArray; w: number; h: number } | null }
  | { op: 'fore'; orig: Uint8ClampedArray; w: number; h: number; mask: SubjectMask; depth: DepthMap }
  | { op: 'holeSquare'; mask: SubjectMask; side: number }
  | { op: 'holeTexture'; mask: SubjectMask }
  | { op: 'pack'; orig: Uint8ClampedArray; layer: Uint8Array; w: number; h: number }
  | { op: 'unpack'; orig: Uint8ClampedArray; bytes: Uint8Array };

/** Run a layer job in the worker (copies of the arrays go there), else here. */
async function runLayerJob(j: LayerJob): Promise<Uint8Array> {
  const w = layerWorker();
  if (w) {
    const id = ++jobId;
    const msg: Record<string, unknown> = { ...j, id };
    const transfer: Transferable[] = [];
    if (j.op !== 'holeSquare' && j.op !== 'holeTexture') {
      const orig = j.orig.slice().buffer;
      msg.orig = orig;
      transfer.push(orig);
      if (j.op === 'pack') {
        const l = j.layer.slice().buffer;
        msg.layer = l;
        transfer.push(l);
      }
      if (j.op === 'unpack') {
        const b = j.bytes.slice().buffer;
        msg.bytes = b;
        transfer.push(b);
      }
      if (j.op === 'plate' && j.fill) {
        const f = j.fill.data.slice().buffer;
        msg.fill = { data: f, w: j.fill.w, h: j.fill.h };
        transfer.push(f);
      }
    }
    try {
      return new Uint8Array(await new Promise<ArrayBuffer>((ok, fail) => {
        jobs.set(id, { ok, fail });
        w.postMessage(msg, transfer);
      }));
    } catch {
      // Here instead.
    }
  }
  if (j.op === 'pack') return packLayer(j.orig, j.layer, j.w, j.h);
  if (j.op === 'unpack') return unpackLayer(j.orig, j.bytes);
  if (j.op === 'plate') return composePlate(j.orig, j.w, j.h, j.mask, j.depth, j.fill);
  if (j.op === 'fore') return composeFore(j.orig, j.w, j.h, j.mask, j.depth);
  if (j.op === 'holeTexture') return holeTexture(j.mask);
  return holeSquare(j.mask, j.side);
}

// ---- saved layers (pictures in the vault) -------------------------------------------------------

/** The saved layer (read back onto the picture at its saved size), else made now and saved (when `fits`; `unsaved`: that failed, so it doesn't stay in memory as if it were done). */
async function savedOrMade(kind: 'plate' | 'fore', r: { src: string; model?: string; save?: { id: number; tag: string; wait?: boolean } }, make: () => Promise<Plate | null>, fits: (made: Plate) => boolean, unsaved: () => void): Promise<Plate | null> {
  const session = vaultSession();
  if (r.save) {
    const got = await loadLayer(kind, r.src, r.save, r.model ?? '');
    if (got) return got;
  }
  const epoch = forgetEpoch();
  const made = await make();
  // (Not when the picture's file was replaced meanwhile: this was made from the old one.)
  if (made && r.save && fits(made) && epoch === forgetEpoch()) {
    const saving = saveLayer(kind, r.src, r.save, made, session).then((ok) => ok || unsaved());
    if (r.save.wait) await saving;
  }
  return made;
}

async function loadLayer(kind: 'plate' | 'fore', src: string, save: { id: number; tag: string }, model: string): Promise<Plate | null> {
  try {
    const bytes = await api.derivedGet(save.id, kind, save.tag);
    const size = bytes ? packedSize(bytes) : null;
    if (!bytes || !size) return null;
    const pic = await picturePixels(src, size.w, size.h);
    if (!pic || pic.w !== size.w || pic.h !== size.h) return null;
    const data = await runLayerJob({ op: 'unpack', orig: pic.data, bytes });
    return { w: size.w, h: size.h, data, model };
  } catch {
    return null; // made again
  }
}

/** Saves a layer just made (in the background; a failure only means it's made again next time). False: it couldn't be saved. */
async function saveLayer(kind: 'plate' | 'fore', src: string, save: { id: number; tag: string }, made: Plate, session: number): Promise<boolean> {
  try {
    const pic = await picturePixels(src, made.w, made.h);
    if (!pic || pic.w !== made.w || pic.h !== made.h) return true;
    const bytes = await runLayerJob({ op: 'pack', orig: pic.data, layer: made.data, w: made.w, h: made.h });
    await api.derivedPut(save.id, kind, save.tag, bytes, session);
    savedChanged();
    return true;
  } catch (e) {
    noteSaveFailed(e);
    console.warn(`Couldn't save the 3D layer (${kind}):`, e);
    return false;
  }
}

/** The tags saved layers go under: what they were made from (depth.ts depthTag, subject.ts subjectTag, edges, fill). */
export function layerTags(depthTag: string, subjectTag: string, edges: number, fill: string, sharp = false): { fore: string; plate: string } {
  const base = `${depthTag}_${subjectTag}_e${edges.toFixed(2)}`;
  return { fore: base, plate: `${base}_${fillTag(fill, sharp)}` };
}

async function makePlate(r: PlateRequest): Promise<Plate | null> {
  const { w, h } = layerSize(r.w, r.h);
  const pic = await picturePixels(r.src, w, h);
  if (!pic) return null;
  // A fill model's result (on a square copy of its size), else Simple (in the worker).
  let fill: { data: Uint8ClampedArray; w: number; h: number } | null = null;
  let used = '';
  let failed = false;
  if (r.model) {
    try {
      const info = await inpaintPack(r.model);
      if (info?.available) {
        const s = info.inputSide && info.inputSide > 0 ? info.inputSide : 512;
        const sq = r.sharp ? null : await pixelsOffThread(r.src, s, s);
        if (r.sharp) {
          const data = await sharpFill(pic.data, pic.w, pic.h, { mask: r.mask }, info.model ?? r.model, s, () => !!r.urgent);
          if (data) fill = { data, w: pic.w, h: pic.h };
          used = info.model ?? r.model;
        } else if (sq) {
          const mb = await runLayerJob({ op: 'holeSquare', mask: r.mask, side: s });
          const out = await api.inpaintEstimate({ width: s, height: s, model: info.model ?? r.model, urgent: !!r.urgent }, new Uint8Array(sq.data.buffer, sq.data.byteOffset, sq.data.byteLength), mb);
          fill = { data: new Uint8ClampedArray(out.data), w: out.w, h: out.h };
          used = info.model ?? r.model;
        }
      }
    } catch {
      fill = null; // Simple takes over
      failed = true;
    }
  }
  const data = await runLayerJob({ op: 'plate', orig: pic.data, w: pic.w, h: pic.h, mask: r.mask, depth: r.depth, fill });
  return { w: pic.w, h: pic.h, data, model: used, failed };
}

/**
 * The subject as its own layer (Lift-off, Layered 3D, 3D only on the subject): RGBA at
 * the plate's size, the colour with its soft rim cleaned (layers.ts subjectColours),
 * alpha = the subject's own depth carried out past its rim (subjectOwnDepth). Drawn with
 * the outline as its transparency, so it moves as one clean piece at its own depth.
 */
export function foreFor(key: string, r: Omit<PlateRequest, 'model'>): Promise<Plate | null> {
  const known = fores.get(key);
  if (known) {
    keep(fores, key, known, PLATES_KEEP);
    return known;
  }
  const p: Promise<Plate | null> = savedOrMade('fore', r, () => makeFore(r), () => true, () => fores.get(key) === p && fores.delete(key)).catch(() => null);
  keep(fores, key, p, PLATES_KEEP);
  void p.then((x) => {
    if (!x && fores.get(key) === p) fores.delete(key);
  });
  return p;
}

async function makeFore(r: Omit<PlateRequest, 'model'>): Promise<Plate | null> {
  const { w, h } = layerSize(r.w, r.h);
  const pic = await picturePixels(r.src, w, h);
  if (!pic) return null;
  const data = await runLayerJob({ op: 'fore', orig: pic.data, w: pic.w, h: pic.h, mask: r.mask, depth: r.depth });
  return { w: pic.w, h: pic.h, data, model: '' };
}

/**
 * The subject cut out of the picture at its full size, as a PNG with a
 * transparent background: the outline enlarged to the picture's size, its
 * soft edge kept.
 */
export async function subjectPng(src: string, mask: SubjectMask): Promise<Blob> {
  const bmp = await wholePicture(await fetchBlob(src));
  const { c, ctx } = canvas2d(bmp.width, bmp.height);
  try {
    ctx.drawImage(bmp, 0, 0);
  } finally {
    bmp.close();
  }
  const m = canvas2d(mask.w, mask.h);
  const a = new Uint8ClampedArray(mask.w * mask.h * 4);
  for (let i = 0; i < mask.w * mask.h; i++) a[i * 4 + 3] = mask.data[i];
  m.ctx.putImageData(new ImageData(a, mask.w, mask.h), 0, 0);
  ctx.globalCompositeOperation = 'destination-in';
  ctx.drawImage(m.c, 0, 0, c.width, c.height);
  return c.convertToBlob({ type: 'image/png' });
}
